"""The Python API: a thin, typed wrapper over the highball command protocol.

Every method builds one protocol command (a JSON object with a ``cmd`` field)
and hands it to a transport. There are two transports with the same commands:

* in-process, on the Rust core compiled into this package (``Session()``);
* HTTP, to a running ``highball serve`` (``attach(url)``), which is the same
  session the browser UI is showing.

Anything not wrapped here can be sent with :meth:`Session.command`.
"""

from __future__ import annotations

import base64
import json
import os
import re
import struct
import urllib.error
import urllib.request
import zlib
from typing import Any, Callable

__all__ = ["HighballError", "Picture", "Session", "attach", "load"]

Transport = Callable[[dict[str, Any]], dict[str, Any]]


class HighballError(Exception):
    """A command was rejected.

    ``code`` is a stable, machine-readable identifier (``"hole_occupied"``,
    ``"not_settled"``, ...); ``message`` explains it for a person.
    A rejected command never changes the session.
    """

    def __init__(self, code: str, message: str) -> None:
        super().__init__(f"{message} [{code}]")
        self.code = code
        self.message = message


class Picture:
    """What a screen shows: ``width`` x ``height`` pixels.

    ``rgba`` holds four bytes a pixel (red, green, blue, 255), the top row
    first. ``source`` is the computer the picture comes from, and ``frame``
    a checksum that changes when the picture does.
    """

    def __init__(self, width: int, height: int, rgba: bytes, source: str, frame: str) -> None:
        self.width = width
        self.height = height
        self.rgba = rgba
        self.source = source
        self.frame = frame

    def __repr__(self) -> str:
        return f"<highball.Picture {self.width}x{self.height} from {self.source}, frame {self.frame}>"

    def pixel(self, x: int, y: int) -> tuple[int, int, int]:
        """The color at column ``x`` of row ``y``, as (red, green, blue)."""
        if not (0 <= x < self.width and 0 <= y < self.height):
            raise IndexError(f"({x}, {y}) is not on a {self.width}x{self.height} screen")
        at = (y * self.width + x) * 4
        return tuple(self.rgba[at : at + 3])

    def png(self) -> bytes:
        """The picture as a PNG file."""
        rgb = bytearray(self.width * self.height * 3)
        for channel in range(3):
            rgb[channel::3] = self.rgba[channel::4]
        row = self.width * 3
        rows = b"".join(b"\x00" + rgb[at : at + row] for at in range(0, len(rgb), row))

        def chunk(kind: bytes, data: bytes) -> bytes:
            return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

        header = struct.pack(">IIBBBBB", self.width, self.height, 8, 2, 0, 0, 0)
        return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b"")

    def save(self, path: str | os.PathLike[str]) -> None:
        """Write the picture to ``path`` as a PNG file."""
        with open(path, "wb") as file:
            file.write(self.png())


# What a terminal would not show as text: color and cursor sequences, a
# window title, and the other things that start with an escape.
_ESCAPES = re.compile(r"(\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[ -/]*[0-Z\\^-~])")
# The start of one of those, at the very end: the rest is yet to come.
_HALF_ESCAPE = re.compile(r"\x1b(?:\[[0-?]{0,32}[ -/]{0,4}|\][^\x07\x1b]{0,256}\x1b?|[ -/]{0,4})?\Z")
# The few of them that change what the text is: rubbing out (the rest of
# the line, its start, all of it, the rest of the screen), and the cursor
# moving: along its row, and from row to row.
_EDIT = re.compile(r"\x1b\[(\d{0,4})([KJABCD])\Z")
# In the text itself: what moves the cursor, and what shows nothing.
_MOVES = re.compile(r"([\n\r\x08])")
_UNSHOWN = re.compile(r"[\x00-\x08\x0a-\x1f]")
# How wide a terminal is, as far as anything that prints to one can tell
# when nothing says otherwise (and on a serial port nothing does). A shell
# goes by it: when what is typed reaches the last column it carries on in
# the next row, and comes back up to change what was typed.
_COLUMNS = 80


def _plain(text: str) -> str:
    """Console output as the text a terminal would end up showing."""
    # A terminal's rows, as many as have been printed on; whether each
    # carries on from the one above, which is one line of text too long for
    # a row; and the cursor. `held` is the cursor after the last column has
    # been printed in: it waits there, and the next character begins the
    # next row.
    rows: list[list[str]] = [[]]
    carries: list[bool] = [False]
    at = column = 0
    held = False
    # What has been printed so far may stop in the middle of an escape
    # sequence: that is not shown by halves.
    for n, piece in enumerate(_ESCAPES.split(_HALF_ESCAPE.sub("", text))):
        if n % 2:
            edit = _EDIT.match(piece)
            if not edit:
                continue
            count, what = edit[1], edit[2]
            times = max(int(count or 1), 1)
            row = rows[at]
            if what in "ABCD":
                held = False
                if what == "A":
                    at = max(at - times, 0)
                elif what == "B":  # down, as far as there are rows
                    at = min(at + times, len(rows) - 1)
                elif what == "C":
                    column = min(column + times, _COLUMNS - 1)
                else:
                    column = max(column - times, 0)
            elif count in ("", "0"):  # K or J: from the cursor on, and for J the rows below
                del row[column:]
                if what == "J":
                    del rows[at + 1 :], carries[at + 1 :]
            elif what == "K" and count == "1":  # up to the cursor
                row[: column + 1] = " " * min(column + 1, len(row))
            elif what == "K" and count == "2":  # the whole row; the cursor stays
                row.clear()
            if what in "KJ" and len(row) < _COLUMNS and at + 1 < len(rows):
                # A row that no longer reaches the last column does not go
                # on in the next one: that is a line of its own again.
                carries[at + 1] = False
            continue
        for m, part in enumerate(_MOVES.split(piece)):
            if not m % 2:
                # Text goes where the cursor is, over what is there, and on
                # into the next row when this one is full.
                shown = _UNSHOWN.sub("", part)
                done = 0
                while done < len(shown):
                    if held:
                        at, column, held = at + 1, 0, False
                        if at == len(rows):
                            rows.append([])
                            carries.append(True)
                        carries[at] = True
                    row = rows[at]
                    if column > len(row):  # the cursor was moved out past the text
                        row.extend(" " * (column - len(row)))
                    some = shown[done : done + _COLUMNS - column]
                    row[column : column + len(some)] = some
                    done, column = done + len(some), column + len(some)
                    if column == _COLUMNS:
                        column, held = _COLUMNS - 1, True
            elif part == "\n":  # down a row, a new one at the bottom, and to its start
                at, column, held = at + 1, 0, False
                if at == len(rows):
                    rows.append([])
                    carries.append(False)
            elif part == "\r":  # back to the start of the row, which stays as it is
                column, held = 0, False
            else:  # a backspace: one back, rubbing nothing out
                column, held = max(column - 1, 0), False
    lines: list[list[str]] = []
    for row, carried in zip(rows, carries):
        if carried and lines:
            lines[-1].extend(row)
        else:
            lines.append(row[:])
    return "\n".join("".join(line) for line in lines)


class _Local:
    """Runs commands on the simulator core inside this process."""

    def __init__(self) -> None:
        from ._core import Core

        self._core = Core()

    def __call__(self, request: dict[str, Any]) -> dict[str, Any]:
        return json.loads(self._core.command(json.dumps(request)))


class _Remote:
    """Sends commands to a running ``highball serve``."""

    def __init__(self, url: str, timeout: float) -> None:
        self.url = url.rstrip("/")
        self._endpoint = self.url + "/api/command"
        self._timeout = timeout

    def __call__(self, request: dict[str, Any]) -> dict[str, Any]:
        http_request = urllib.request.Request(
            self._endpoint,
            data=json.dumps(request).encode(),
            headers={"Content-Type": "application/json"},
        )
        try:
            with urllib.request.urlopen(http_request, timeout=self._timeout) as response:
                return json.loads(response.read())
        except urllib.error.HTTPError as error:
            # The server answers command errors with the usual envelope.
            try:
                return json.loads(error.read())
            except ValueError:
                raise ConnectionError(f"{self._endpoint} answered HTTP {error.code}") from error
        except urllib.error.URLError as error:
            raise ConnectionError(
                f"cannot reach a highball server at {self.url}: {error.reason}"
            ) from error


class Session:
    """A breadboard and its running simulation.

    >>> s = Session()
    >>> s.place("power", vcc="T+1", gnd="T-1")
    'PWR1'
    >>> s.place("74HC00", at="F10")
    'U1'
    >>> s.connect("U1.VCC", "T+"), s.connect("U1.GND", "T-")
    ('W1', 'W2')
    >>> s.drive("U1.1A", 1); s.drive("U1.1B", 1)
    >>> s.settle()
    >>> s.read("U1.1Y")
    '0'

    **Targets** name a net by anything on it: a hole (``"A5"``, ``"T+3"``), a
    rail (``"T+"``, ``"B-"``) or a pin (``"U1.3"``, ``"U1.1Y"``,
    ``"LED1.anode"``).

    **Times** are strings with a unit (``"20ns"``, ``"1.5us"``, ``"3ms"``); a
    bare number means nanoseconds.

    **Simulated time only moves when you say so**, with :meth:`step` or
    :meth:`settle`. Driving a signal or pressing a button takes effect at the
    current instant, and chip outputs follow after their propagation delay,
    so call :meth:`settle` before reading a result.
    """

    def __init__(self, board: str = "half", *, _transport: Transport | None = None) -> None:
        self._send: Transport = _transport if _transport is not None else _Local()
        # How far `expect` has read each computer's console: of which start
        # of the computer, from where what is kept of it begins, and up to
        # which character of its text.
        self._expected: dict[str, tuple[Any, int, int]] = {}
        if _transport is None and board != "half":
            self.new(board)

    def __repr__(self) -> str:
        where = self._send.url if isinstance(self._send, _Remote) else "in-process"
        return f"<highball.Session {where}>"

    # ------------------------------------------------------------ protocol

    def command(self, cmd: str, **args: Any) -> Any:
        """Send one protocol command and return its result.

        Arguments whose value is ``None`` are left out. Raises
        :class:`HighballError` if the command is rejected.
        """
        request = {"cmd": cmd, **{key: value for key, value in args.items() if value is not None}}
        reply = self._send(request)
        if reply.get("ok"):
            return reply["result"]
        error = reply["error"]
        raise HighballError(error["code"], error["message"])

    def help(self) -> dict[str, Any]:
        """Every protocol command with a one-line description."""
        return self.command("help")

    # ------------------------------------------------------------ project

    def new(self, board: str = "half") -> None:
        """Start over with an empty ``"half"`` (400-point) or ``"full"`` (830-point) board."""
        self.command("new", board=board)

    def save(self, path: str | os.PathLike[str] | None = None) -> dict[str, Any]:
        """Return the project as a dict, and write it to ``path`` if given.

        The file is plain JSON with one part per line, so it reads and diffs
        like a parts list.

        A project names its computers' firmware from where the project file
        is. One that lives nowhere yet lives beside ``path`` from now on.
        One that is written somewhere else than it lives (see
        :meth:`set_dir`) goes on living where it did, and in the file the
        firmware is named from there: ``firmware/blink.elf`` beside the
        project is ``examples/firmware/blink.elf`` in a copy one directory
        up. That is also what is returned then.
        """
        if path is None:
            return self.command("save")["project"]
        if isinstance(self._send, _Local):
            saved = self.command("save", dir=os.path.dirname(os.path.abspath(path)))
        else:
            saved = self.command("save")  # a server knows where its own project file is
        with open(path, "w", encoding="utf-8") as file:
            file.write(saved["text"])
        return saved["project"]

    def _lives_beside(self, path: str | os.PathLike[str]) -> None:
        """The project is the file at ``path``: firmware it names by a
        relative path is looked for next to that file. (A server knows
        where its own project file is.)"""
        if isinstance(self._send, _Local):
            self.set_dir(os.path.dirname(os.path.abspath(path)))

    def set_dir(self, path: str | os.PathLike[str] | None) -> None:
        """Say where the project lives: the directory in which firmware files
        named by a relative path are looked for first. :meth:`load` does
        this for the file it is given, and so does the first :meth:`save`
        of a project that lives nowhere yet; a script that builds a board
        from nothing does it itself. ``None`` forgets the place."""
        self.command("dir", path=None if path is None else os.path.abspath(path))

    def load(self, project: dict[str, Any] | str | os.PathLike[str]) -> None:
        """Replace the project with a saved one (a dict or a path to a JSON file).

        The simulation restarts from time zero.
        """
        path = None
        if not isinstance(project, dict):
            path = project
            with open(path, encoding="utf-8") as file:
                project = json.load(file)
        self.command("load", project=project)
        if path is not None:
            self._lives_beside(path)

    # ------------------------------------------------------------ editing

    def place(self, kind: str, *, id: str | None = None, dry_run: bool = False, **fields: Any) -> str:
        """Plug a part into the board and return its id.

        ``kind`` and the fields it takes:

        * ``"power"``: ``vcc``, ``gnd`` (holes), ``volts``
        * a chip name such as ``"74HC00"``: ``at`` (the hole of pin 1; put it
          in row F so the chip straddles the centre channel)
        * ``"computer"``: ``at`` (pin 1; a 0.6" wide module, so e.g. row G),
          ``firmware`` (see :meth:`flash`). Pins ``GP0``-``GP15``, ``VIDEO``,
          ``RST``, ``VCC``, ``GND``
        * ``"raspberry_pi"``: ``at`` (pin 1 of its forty-pin header, in row
          G), ``firmware``. Pins by the Pi's own numbers (``PI1.11``) or
          names: ``GPIO0``-``GPIO27``, ``3V3``, ``5V``, ``GND``. It has a
          supply of its own, and brings it to the board on those pins
        * ``"esp32"``: ``at`` (pin 1 of an ESP32-DevKitC; its two rows of
          nineteen pins are an inch apart, so row I or J), ``firmware``.
          Pins by number (``ESP1.24``) or name: ``GPIO2`` and the other
          GPIO numbers the board brings out, ``EN``, ``3V3``, ``5V``,
          ``GND``. It has a supply of its own as well, and two buttons on
          its board, EN and Boot (see :meth:`press`). Wires run under its
          board: a hole there takes the end of a wire and no other lead
        * ``"screen"``: ``at`` (pin 1 of three in a row: ``VCC``, ``GND``,
          ``IN``)
        * ``"resistor"``: ``a``, ``b``, ``ohms``
        * ``"led"``: ``anode``, ``cathode``, ``color``
        * ``"seven_segment"``: ``at`` (pin 1; a 0.6" wide package, so e.g.
          row H), ``color``. Pins ``a``-``g``, ``dp``, ``com``, ``com2``
        * ``"button"`` (momentary) and ``"switch"`` (toggle): ``a``, ``b``
        * ``"wire"``: ``from_``, ``to``, ``color`` (or use :meth:`wire`)

        One lead per hole: placing into an occupied hole raises
        ``HighballError("hole_occupied")``, and into one that a part covers
        ``HighballError("hole_blocked")``.

        With ``dry_run=True`` nothing is placed: the call only checks that
        the part would fit (raising if not) and returns the id it would get.
        ``command("place", ..., dry_run=True)`` also reports the holes its
        pins would land in.
        """
        if "from_" in fields:
            fields["from"] = fields.pop("from_")
        return self.command("place", kind=kind, id=id, dry_run=dry_run or None, **fields)["id"]

    def wire(self, a: str, b: str, color: str | None = None) -> str:
        """Add a jumper wire between exactly these two holes; returns its id."""
        return self.place("wire", **{"from": a, "to": b, "color": color})

    def connect(self, a: str, b: str, color: str | None = None, *, dry_run: bool = False) -> str | None:
        """Join two nets with a wire, choosing free holes for you.

        ``a`` and ``b`` are targets (hole, rail or pin). Returns the new
        wire's id, or ``None`` if the two were already connected. With
        ``dry_run=True`` the wire is only planned, not added.

        A hole in the open is chosen before one under the board of an
        ESP32; where a pin's strip has only those, the wire starts there.
        """
        return self.command("connect", a=a, b=b, color=color, dry_run=dry_run or None)["id"]

    def update(self, id: str, *, dry_run: bool = False, **fields: Any) -> None:
        """Move a part or change its parameters: ``update("U1", at="F20")``,
        ``update("R1", ohms=220)``. With ``dry_run=True`` the change is only
        checked (raising if it is not allowed)."""
        if "from_" in fields:
            fields["from"] = fields.pop("from_")
        self.command("update", id=id, dry_run=dry_run or None, **fields)

    def remove(self, *ids: str) -> None:
        """Pull parts out of the board."""
        self.command("remove", ids=list(ids))

    def undo(self) -> None:
        self.command("undo")

    def redo(self) -> None:
        self.command("redo")

    def define_chip(self, spec: dict[str, Any] | str | os.PathLike[str]) -> dict[str, Any]:
        """Add a custom chip from a spec.

        ``spec`` is a dict, TOML text, or a path to a ``.toml`` file. The
        spec's own test vectors are run first; if any fails the chip is
        refused with ``HighballError("spec_test_failed")``.
        """
        if isinstance(spec, dict):
            return self.command("define_chip", spec=spec)
        text = os.fspath(spec)
        if "\n" not in text and os.path.exists(text):
            with open(text, encoding="utf-8") as file:
                text = file.read()
        return self.command("define_chip", toml=text)

    # ------------------------------------------------------------ computers

    def flash(
        self,
        id: str,
        elf: str | os.PathLike[str] | None = None,
        *,
        kernel: str | os.PathLike[str] | None = None,
        dtb: str | os.PathLike[str] | None = None,
        initrd: str | os.PathLike[str] | None = None,
        bootargs: str | None = None,
        sd: str | os.PathLike[str] | None = None,
        image: str | os.PathLike[str] | None = None,
    ) -> None:
        """Say what a computer runs: its firmware, by file name.

        For the computer module, ``elf`` is a bare-metal program, or the
        boot firmware (OpenSBI) that starts the ``kernel`` with its
        ``initrd`` and ``bootargs``. A Raspberry Pi starts in the ``kernel``
        itself, which needs the Pi's device tree (``dtb``), and may have an
        SD card image in its slot (``sd``); or in an ``elf``, a program with
        no system under it. An ESP32 starts in the ``image`` of its flash,
        as ESP-IDF, Arduino or MicroPython make it; or in an ``elf``, a
        program with nothing under it. It takes one of the two and none of
        the other fields, and only an ESP32 takes an ``image``. With no
        file at all the computer is wiped.

        The files are named, not copied: the project remembers the names. A
        relative name is looked for next to the project file (if the session
        was loaded from or saved to one), then in the current directory, then
        in the directory the ``HIGHBALL_FIRMWARE`` environment variable names.

        A flashed computer starts from the beginning the next time simulated
        time moves, if it has power. The module needs the Spike simulator,
        a Raspberry Pi a QEMU with highball's bridge in it, and an ESP32
        Espressif's QEMU with the same; without, :meth:`diagnostics` says
        what is missing.
        """
        names = {"elf": elf, "kernel": kernel, "dtb": dtb, "initrd": initrd, "sd": sd, "image": image}
        files = {key: os.fspath(name) for key, name in names.items() if name is not None}
        self.command("flash", id=id, bootargs=bootargs, **files)

    def console(self, id: str, *, raw: bool = False) -> str:
        """Everything a computer has printed on its serial port since it started.

        As the text a terminal eighty columns wide would end up showing: a
        line that was typed and rubbed out reads as it was left, and one
        that ran on into the next row is one line. Color codes are taken
        out. ``raw=True`` keeps the bytes as they were sent.
        """
        text = self.command("console", id=id)["text"]
        return text if raw else _plain(text)

    def type(self, id: str, text: str) -> None:
        """Type at a running computer, as at its console: the text arrives on
        its serial port.

        End a line with ``"\\n"`` (or ``"\\r"``, which is what a terminal
        sends for Enter). Nothing is typed in no time: the characters go in
        one at a time as simulated time moves, so :meth:`step` or
        :meth:`expect` afterwards. Raises ``HighballError("not_running")`` if
        the computer is not running.

            s.expect("CPU1", "# ")                  # its prompt
            s.type("CPU1", "gp 8 1\\n")
            s.expect("CPU1", "# ", within="1s")     # the next one: it is done
        """
        self.command("type", id=id, text=text)

    def expect(self, id: str, text: str, within: str | float = "10s", *, every: str | float = "10ms") -> str:
        """Let time pass until ``text`` shows in the console of computer
        ``id``, and return the console so far.

        It reads on from where it left off: what counts is what the computer
        printed after the text that the last ``expect`` found (since the
        computer last started). Expecting a prompt twice waits for two
        prompts, not twice for the first; and text that is already there is
        found without any time passing.

        Time advances ``every`` at a time, for at most ``within``; if the
        text has not appeared by then, ``HighballError("timeout")`` says what
        the console held instead.
        """
        limit = self.time_ps + _picoseconds(within)
        while True:
            reply = self.command("console", id=id)
            seen = _plain(reply["text"])
            life = (reply.get("boot"), reply["from"])
            boot, kept_from, read = self._expected.get(reply["id"], (*life, 0))
            if (boot, kept_from) != life:
                read = 0  # another start of the computer, or its console has been cut: another text
            found = seen.find(text, min(read, len(seen)))
            if found >= 0:
                self._expected[reply["id"]] = (*life, found + len(text))
                return seen
            if self.time_ps >= limit:
                status = self.part(id).get("state", {}).get("status")
                earlier = " (it did before that: each expect() reads on from what the last one found)"
                raise HighballError(
                    "timeout",
                    f"{id} ({status}) did not print {text!r} within {within}{earlier if text in seen else ''}; "
                    "its console ends:\n" + "\n".join(seen.splitlines()[-8:]),
                )
            self.step(every)

    def screen(self, id: str) -> Picture | None:
        """The picture on a screen, or ``None`` while it has nothing to show
        (no power, no video signal, or a computer that is not running).

        ``id`` may also name a computer, for its picture whether or not a
        screen is wired to it (an ESP32 has none: this is ``None`` for it).
        ``screen("SCR1").save("screen.png")`` writes the picture to a file.
        """
        reply = self.command("screen", id=id)
        if reply["data"] is None:
            return None
        return Picture(reply["width"], reply["height"], base64.b64decode(reply["data"]), reply["source"], reply["frame"])

    # ------------------------------------------------------------ stimulus

    def drive(self, target: str, value: int | bool | str | None) -> None:
        """Clip a strong 0 or 1 onto a net, as a signal generator would.

        It overrides pull-ups and pull-downs, and fights (with a diagnostic)
        anything else that drives the net. ``None`` lets go again.
        """
        # JSON has no way to say "the key is present and null" once None
        # arguments are dropped, so spell "let go" as "z".
        self.command("drive", target=target, value="z" if value is None else value)

    def undrive(self, target: str) -> None:
        """Stop driving a net."""
        self.drive(target, None)

    def clock(
        self,
        target: str,
        period: str | float | None = None,
        *,
        freq: str | float | None = None,
        duty: float | None = None,
    ) -> None:
        """Clip a square wave onto a net: ``clock("U1.1A", "1us")`` or
        ``clock("U1.1A", freq="1MHz")``. It starts low."""
        self.command("clock", target=target, period=period, freq=freq, duty=duty)

    def set_switch(self, id: str, closed: bool, button: str | None = None) -> None:
        """Close or open a toggle switch (or hold / let go of a push button).
        ``button`` is for an ESP32, as it is for :meth:`press`."""
        self.command("set_switch", id=id, closed=closed, button=button)

    def press(self, id: str, button: str | None = None) -> None:
        """Hold a button down (or close a switch).

        An ESP32 has two buttons on its board, and ``button`` says which:
        ``press("ESP1", "en")`` holds it in reset, and its firmware starts
        again when :meth:`release` lets the button go. ``"boot"`` puts
        ``GPIO0`` at ground: a button that firmware can read, and with which
        an ESP32 that comes out of reset starts no firmware but waits for a
        program on its serial port.
        """
        self.command("press", id=id, button=button)

    def release(self, id: str, button: str | None = None) -> None:
        """Let a button go (or open a switch). ``button`` is for an ESP32, as
        it is for :meth:`press`."""
        self.command("release", id=id, button=button)

    # ------------------------------------------------------------ time

    def step(self, duration: str | float, max_events: int | None = None) -> None:
        """Advance simulated time by ``duration``.

        Raises ``HighballError("event_budget")`` if the circuit is so busy
        (usually: oscillating) that the event budget runs out first, or if a
        computer on the board is started over and over.
        """
        self.command("step", duration=duration, max_events=max_events)

    def settle(self, max: str | float | None = None, max_events: int | None = None) -> None:
        """Advance until no chip output is still on its way to a new value.

        Raises ``HighballError("not_settled")`` if that does not happen within
        ``max`` (default 1 ms of simulated time), or if a computer on the
        board is started over and over.
        """
        self.command("settle", max=max, max_events=max_events)

    def reset(self) -> None:
        """Back to time zero: chips forget, drivers are removed, traces are cleared."""
        self.command("reset")

    @property
    def time(self) -> str:
        """Current simulated time, e.g. ``"1.5us"``."""
        return self.state()["time"]

    @property
    def time_ps(self) -> int:
        """Current simulated time in picoseconds."""
        return self.state()["time_ps"]

    # ------------------------------------------------------------ observing

    def read(self, target: str) -> str:
        """The logic level on a net: ``"0"``, ``"1"``, ``"X"`` (unknown) or
        ``"Z"`` (nothing is driving it)."""
        return self.command("read", target=target)["level"]

    def probe(self, target: str) -> dict[str, Any]:
        """Like :meth:`read`, with the details: net name, drive strength
        (``supply`` / ``strong`` / ``weak`` / ``high_z``) and the hole."""
        return self.command("read", target=target)

    def state(self) -> dict[str, Any]:
        """Everything at once: parts with pin levels, nets, drivers, probes,
        diagnostics and the time."""
        return self.command("state")

    def part(self, id: str) -> dict[str, Any]:
        """One part from :meth:`state`: its fields, its pins with their holes
        and levels, and its live ``state`` (an LED's ``lit``, a button's
        ``closed``, a chip's ``powered`` and the ``registers`` it holds,
        which ``buttons`` of an ESP32 are held)."""
        for part in self.state()["parts"]:
            if part["id"].lower() == id.lower():
                return part
        raise HighballError("unknown_part", f"there is no part called {id!r}")

    def lit(self, id: str) -> bool:
        """Whether an LED is on."""
        state = self.part(id).get("state", {})
        if "lit" not in state:
            raise HighballError("bad_target", f"{id} is not an LED")
        return state["lit"]

    def pcb(self) -> dict[str, Any]:
        """A printed circuit board laid out from the circuit.

        The parts are placed and their nets routed as tracks on two layers,
        automatically; nothing of the breadboard's arrangement carries over,
        only what is connected to what. Lengths are in millimetres from the
        board's top left corner.

        The result has ``width`` and ``height``; ``parts`` (each with its
        ``footprint``, ``rotation``, ``body`` outline and ``pads``, and each
        pad with its position and ``net``); ``tracks`` (``net``, ``layer``
        "top" or "bottom", ``width`` and the ``points`` the track runs
        through); ``vias``; ``nets``; ``unrouted``, the connections no way
        was found for (empty on a finished board); and ``stats``.
        """
        return self.command("pcb")

    def diagnostics(self) -> list[dict[str, Any]]:
        """What is wrong with the circuit right now, most severe first.

        Each entry has a ``severity`` (``error``, ``warning`` or ``info``), a
        stable ``code`` such as ``floating_input``, a ``message`` in words,
        and the ``parts`` and ``nets`` involved (each left out if there are
        none).

        The codes and what they mean are listed in the documentation, under
        "Diagnostics": those of any circuit in ``docs/simulation.md``, what
        computers and screens add to them in ``docs/computers.md``, and what
        an ESP32 adds in ``docs/esp32.md``.
        """
        return self.command("diagnostics")

    def netlist(self, all: bool = False) -> list[dict[str, Any]]:
        """The nets and the pins on each. ``all=True`` also lists empty strips."""
        return self.command("netlist", all=all)["nets"]

    def library(self) -> dict[str, Any]:
        """The chips that can be placed, with their pins."""
        return self.command("library")

    def layout(self) -> dict[str, Any]:
        """Board geometry: every hole with its position and strip."""
        return self.command("layout")

    def watch(self, target: str, name: str | None = None) -> str:
        """Start recording a net over time; returns the probe's name."""
        return self.command("watch", target=target, name=name)["name"]

    def unwatch(self, name: str) -> None:
        self.command("unwatch", name=name)

    def trace(self) -> dict[str, list[tuple[int, str]]]:
        """Recorded changes of each watched net: ``{name: [(time_ps, level), ...]}``.

        Levels are ``0 1 X Z``, with ``L H W`` for weakly driven 0, 1 and X.
        """
        probes = self.command("trace")["probes"]
        return {probe["name"]: [(t, level) for t, level in probe["changes"]] for probe in probes}

    def vcd(self, path: str | os.PathLike[str] | None = None) -> str:
        """The recorded traces as a VCD document (for GTKWave, Surfer, ...)."""
        text = self.command("trace", format="vcd")["vcd"]
        if path is not None:
            with open(path, "w", encoding="utf-8") as file:
                file.write(text)
        return text

    # ------------------------------------------------------------ live server

    def _server_only(self, cmd: str, **args: Any) -> Any:
        if not isinstance(self._send, _Remote):
            raise HighballError(
                "not_attached",
                f"{cmd!r} controls a server's real-time clock; this session runs in-process, "
                "where time only moves with step() and settle()",
            )
        return self.command(cmd, **args)

    def pause(self) -> None:
        """Attached sessions only: stop the server's clock, so that time moves
        only with :meth:`step` and :meth:`settle` (and runs are repeatable)."""
        self._server_only("pause")

    def run(self, speed: float | None = None) -> None:
        """Attached sessions only: let the server advance time on its own.
        ``speed`` is simulated seconds per real second."""
        self._server_only("run", speed=speed)


_UNITS = {"ps": 1, "ns": 10**3, "us": 10**6, "µs": 10**6, "ms": 10**9, "s": 10**12}


def _picoseconds(time: str | float) -> int:
    """A time as the protocol writes it, in picoseconds: a number with a
    unit, or a bare number of nanoseconds."""
    if isinstance(time, (int, float)):
        return round(time * 1000)
    match = re.fullmatch(r"\s*([0-9.]+)\s*([a-zµ]*)\s*", time)
    if not match or match[2] not in _UNITS | {"": 0}:
        raise HighballError("bad_time", f"{time!r} is not a time such as \"20ns\" or \"3ms\"")
    return round(float(match[1]) * _UNITS.get(match[2], 1000))


def load(path: str | os.PathLike[str]) -> Session:
    """Open a saved project in a new in-process session."""
    session = Session()
    session.load(path)
    return session


def attach(url: str = "http://127.0.0.1:7878", *, timeout: float = 30.0) -> Session:
    """Attach to a running ``highball serve``.

    The returned session is the one the browser shows: parts you place appear
    on screen, and you see what the person at the UI does. The server normally
    advances time on its own; call :meth:`Session.pause` first if you need
    exact, repeatable timing.
    """
    session = Session(_transport=_Remote(url, timeout))
    session.command("help")  # fail now, not later, if nothing is listening
    return session
