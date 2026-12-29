"""Drive a headless Firefox for the UI tests, with the standard library only.

Firefox speaks Marionette, a small JSON-over-TCP protocol (it is what
geckodriver itself uses), so no WebDriver package is needed. The browser runs
with a throw-away profile, never touches the one you browse with, and is
forced to software rendering so it stays off the GPU.

What a page's scripts throw and nobody catches is written to the browser's
console, which a page cannot read back; `errors()` reads it from outside the
page. Firefox lets Marionette do that only when it is started with
MOZ_REMOTE_ALLOW_SYSTEM_ACCESS, so this browser is.
"""

from __future__ import annotations

import base64
import json
import os
import shutil
import socket
import subprocess
import tempfile
import time
from typing import Any

# WebDriver key codes.
SHIFT, CONTROL, ESCAPE, DELETE = "\ue008", "\ue009", "\ue00c", "\ue017"
BACKSPACE, TAB, ENTER = "\ue003", "\ue004", "\ue007"

PREFS = {
    "marionette.port": None,  # filled in per instance
    "gfx.webrender.software": True,
    "layers.acceleration.disabled": True,
    "webgl.disabled": True,
    # A finger that is down for longer than this makes no click. As Firefox
    # comes it is 0.3 s, which is soon over on a machine that is busy.
    "apz.max_tap_time": 5000,
    "media.hardware-video-decoding.enabled": False,
    "browser.shell.checkDefaultBrowser": False,
    "browser.startup.homepage_override.mstone": "ignore",
    "datareporting.policy.dataSubmissionEnabled": False,
    "toolkit.telemetry.reportingpolicy.firstRun": False,
    "app.update.enabled": False,
    "browser.aboutwelcome.enabled": False,
    # Downloads go to a directory of this instance (filled in below), without asking.
    "browser.download.folderList": 2,
    "browser.download.dir": None,
    "browser.download.useDownloadDir": True,
    "browser.download.always_ask_before_handling_new_types": False,
    "browser.download.alwaysOpenPanel": False,
    "browser.helperApps.neverAsk.saveToDisk": "image/png,image/jpeg,image/svg+xml,application/json",
}


def available() -> bool:
    return shutil.which("firefox") is not None


def _free_port() -> int:
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        return probe.getsockname()[1]


class Firefox:
    def __init__(self, width: int = 1500, height: int = 900) -> None:
        self.profile = tempfile.mkdtemp(prefix="highball-firefox-")
        self.downloads = os.path.join(self.profile, "downloads")
        os.mkdir(self.downloads)
        port = _free_port()
        settings = {**PREFS, "marionette.port": port, "browser.download.dir": self.downloads}
        with open(os.path.join(self.profile, "user.js"), "w", encoding="utf-8") as prefs:
            for name, value in settings.items():
                prefs.write(f"user_pref({json.dumps(name)}, {json.dumps(value)});\n")
        environment = dict(
            os.environ,
            MOZ_HEADLESS="1",
            MOZ_HEADLESS_WIDTH=str(width),
            MOZ_HEADLESS_HEIGHT=str(height),
            LIBGL_ALWAYS_SOFTWARE="1",
            MOZ_REMOTE_ALLOW_SYSTEM_ACCESS="1",
        )
        self.process = subprocess.Popen(
            ["firefox", "--headless", "--no-remote", "--marionette", "--profile", self.profile],
            env=environment,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        self._buffer = b""
        self._id = 0
        self.sock = self._connect(port)
        self._read()  # the server's greeting
        self.command("WebDriver:NewSession", {})

    def _connect(self, port: int) -> socket.socket:
        deadline = time.monotonic() + 60
        while True:
            try:
                return socket.create_connection(("127.0.0.1", port), timeout=30)
            except OSError:
                if self.process.poll() is not None:
                    raise RuntimeError("firefox exited before it could be driven") from None
                if time.monotonic() > deadline:
                    raise RuntimeError("firefox did not start listening in time") from None
                time.sleep(0.2)

    def _read(self) -> Any:
        """One message: the payload length in decimal, a colon, then the JSON."""
        while b":" not in self._buffer:
            self._buffer += self._receive()
        length, self._buffer = self._buffer.split(b":", 1)
        while len(self._buffer) < int(length):
            self._buffer += self._receive()
        payload, self._buffer = self._buffer[: int(length)], self._buffer[int(length) :]
        return json.loads(payload)

    def _receive(self) -> bytes:
        chunk = self.sock.recv(1 << 16)
        if not chunk:
            raise RuntimeError("firefox closed the connection")
        return chunk

    def command(self, name: str, params: dict[str, Any] | None = None) -> Any:
        self._id += 1
        payload = json.dumps([0, self._id, name, params or {}]).encode()
        self.sock.sendall(str(len(payload)).encode() + b":" + payload)
        while True:
            kind, message_id, error, result = self._read()
            if kind == 1 and message_id == self._id:
                if error:
                    raise RuntimeError(f"{name}: {error.get('message', error)}")
                return result

    # ------------------------------------------------------------ browsing

    def goto(self, url: str) -> None:
        self.command("WebDriver:Navigate", {"url": url})

    def js(self, script: str, *args: Any) -> Any:
        """Run a function body in the page and return what it returns."""
        return self.command("WebDriver:ExecuteScript", {"script": script, "args": list(args)})["value"]

    def js_async(self, script: str, *args: Any) -> Any:
        """Run a function body that may `await`, and return what it returns."""
        wrapped = (
            "const done = arguments[arguments.length - 1];"
            "(async () => {" + script + "})().then("
            "(value) => done({ value }), (error) => done({ error: String(error) }));"
        )
        result = self.command("WebDriver:ExecuteAsyncScript", {"script": wrapped, "args": list(args)})["value"]
        if "error" in result:
            raise RuntimeError(result["error"])
        return result.get("value")

    def wait_for(self, condition: str, timeout: float = 10.0) -> Any:
        """Poll a JavaScript expression until it is truthy; returns its value.

        A DOM node is reported as plain `True`: handing the node itself back
        would fail whenever the page happens to redraw it in the meantime.
        """
        deadline = time.monotonic() + timeout
        script = f"const value = ({condition}); return value instanceof window.Node ? true : value;"
        while True:
            value = self.js(script)
            if value:
                return value
            if time.monotonic() > deadline:
                raise AssertionError(f"timed out waiting for: {condition}")
            time.sleep(0.05)

    def errors(self) -> list[str]:
        """What the scripts of pages have thrown, uncaught, since the last
        call (or since the browser started): each as "file:line: message".

        A promise that was rejected and never handled counts; a warning does
        not, and neither does anything a page only printed.
        """
        # The console is the browser's own, not the page's: read it there.
        self.command("Marionette:SetContext", {"value": "chrome"})
        try:
            return self.js(
                "const thrown = [];"
                "for (const message of Services.console.getMessageArray()) {"
                "  if (!(message instanceof Ci.nsIScriptError) || message.category !== 'content javascript') continue;"
                "  if (message.flags & Ci.nsIScriptError.warningFlag) continue;"
                "  thrown.push(`${message.sourceName.split('/').pop()}:${message.lineNumber}: ${message.errorMessage}`);"
                "}"
                "Services.console.reset();"
                "return thrown;"
            )
        finally:
            self.command("Marionette:SetContext", {"value": "content"})

    def resize(self, width: int, height: int) -> None:
        """Make the window just so large that the page has this size, in pixels."""
        around = self.js("return [outerWidth - innerWidth, outerHeight - innerHeight];")
        self.command("WebDriver:SetWindowRect", {"width": width + around[0], "height": height + around[1]})
        self.wait_for(f"innerWidth === {width} && innerHeight === {height}")

    def screenshot(self, path: str | os.PathLike[str]) -> None:
        data = self.command("WebDriver:TakeScreenshot", {"full": False})["value"]
        with open(path, "wb") as image:
            image.write(base64.b64decode(data))

    # ------------------------------------------------------------ input

    def _pointer(self, *steps: dict[str, Any], kind: str = "mouse", finger: int = 1) -> None:
        name = kind if finger == 1 else f"{kind} {finger}"
        source = {"type": "pointer", "id": name, "parameters": {"pointerType": kind}, "actions": list(steps)}
        self.command("WebDriver:PerformActions", {"actions": [source]})

    @staticmethod
    def _to(x: float, y: float) -> dict[str, Any]:
        return {"type": "pointerMove", "x": round(x), "y": round(y), "duration": 0}

    def move(self, x: float, y: float) -> None:
        self._pointer(self._to(x, y))

    def press(self, x: float, y: float, kind: str = "mouse", button: int = 0, finger: int = 1) -> None:
        """Put a button of the mouse down at a point, or a finger (`kind="touch"`): the
        first, or the second while the first is down."""
        self._pointer(self._to(x, y), {"type": "pointerDown", "button": button}, kind=kind, finger=finger)

    def release(self, kind: str = "mouse", button: int = 0, finger: int = 1) -> None:
        self._pointer({"type": "pointerUp", "button": button}, kind=kind, finger=finger)

    def finger(self, x: float, y: float, does: str) -> None:
        """A finger that touches the screen ("CONTACT"), is lifted ("REMOVE") or
        is taken for something else than a touch ("CANCEL").

        `press(kind="touch")` gives the page the events of a finger and that
        is all. This one comes in where a real one does, and the browser makes
        of it what it makes of those: a long press, if it stays.
        """
        left, top, ratio = self.js("return [mozInnerScreenX, mozInnerScreenY, devicePixelRatio];")
        self.command("Marionette:SetContext", {"value": "chrome"})
        try:
            self.js(
                "const { windowUtils } = Services.wm.getMostRecentWindow('navigator:browser');"
                "windowUtils.sendNativeTouchPoint(0, windowUtils[arguments[0]], arguments[1], arguments[2], 1, 90, null);",
                f"TOUCH_{does}",
                round((left + x) * ratio),
                round((top + y) * ratio),
            )
        finally:
            self.command("Marionette:SetContext", {"value": "content"})

    def scroll(self, x: float, y: float, down: int) -> None:
        """Turn the wheel over a point, by so many pixels."""
        turn = {"type": "scroll", "x": round(x), "y": round(y), "deltaX": 0, "deltaY": down, "duration": 0}
        self.command("WebDriver:PerformActions", {"actions": [{"type": "wheel", "id": "wheel", "actions": [turn]}]})

    def click(self, x: float, y: float, held: str | None = None) -> None:
        """Click at a point, optionally with a modifier key held down."""
        steps = [self._to(x, y), {"type": "pointerDown", "button": 0}, {"type": "pointerUp", "button": 0}]
        if held is None:
            self._pointer(*steps)
            return
        # Input sources advance together, one action per tick: the key goes
        # down with the pointer move and comes up after the click.
        pause = {"type": "pause", "duration": 0}
        pointer = {"type": "pointer", "id": "mouse", "parameters": {"pointerType": "mouse"}, "actions": [*steps, pause]}
        keyboard = {
            "type": "key",
            "id": "keyboard",
            "actions": [{"type": "keyDown", "value": held}, pause, pause, {"type": "keyUp", "value": held}],
        }
        self.command("WebDriver:PerformActions", {"actions": [keyboard, pointer]})

    def double_click(self, x: float, y: float) -> None:
        down, up = {"type": "pointerDown", "button": 0}, {"type": "pointerUp", "button": 0}
        self._pointer(self._to(x, y), down, up, down, up)

    def drag(self, start: tuple[float, float], end: tuple[float, float], steps: int = 6) -> None:
        (x0, y0), (x1, y1) = start, end
        path = [self._to(x0 + (x1 - x0) * i / steps, y0 + (y1 - y0) * i / steps) for i in range(1, steps + 1)]
        self._pointer(self._to(x0, y0), {"type": "pointerDown", "button": 0}, *path)
        # Let the page finish its dry run for the final position before dropping.
        time.sleep(0.15)
        self.release()

    def keys(self, *keys: str, held: str | None = None) -> None:
        actions: list[dict[str, Any]] = []
        if held:
            actions.append({"type": "keyDown", "value": held})
        for key in keys:
            actions += [{"type": "keyDown", "value": key}, {"type": "keyUp", "value": key}]
        if held:
            actions.append({"type": "keyUp", "value": held})
        self.command("WebDriver:PerformActions", {"actions": [{"type": "key", "id": "keyboard", "actions": actions}]})

    def close(self) -> None:
        try:
            self.command("Marionette:Quit", {"flags": ["eForceQuit"]})
        except Exception:
            pass
        try:
            self.process.wait(timeout=10)
        except subprocess.TimeoutExpired:
            self.process.terminate()
            self.process.wait(timeout=10)
        self.sock.close()
        shutil.rmtree(self.profile, ignore_errors=True)
