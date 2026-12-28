"""`highball serve` end to end: the HTTP command API, the WebSocket the UI
uses, the real-time clock, and the two small CLI commands."""

import base64
import json
import os
import pathlib
import runpy
import shutil
import signal
import socket
import struct
import subprocess
import time
import urllib.error
import urllib.request

import pytest

import highball as hb
import machines

ROOT = pathlib.Path(__file__).resolve().parent.parent
example = runpy.run_path(str(ROOT / "examples" / "nand_led.py"))


@pytest.fixture
def server(serve, tmp_path):
    """A server on a free port, started empty on a project file that does not exist yet."""
    project = tmp_path / "board.json"
    return serve(project, "--new"), project


def post(url: str, body: dict, headers: dict | None = None) -> tuple[int, dict | str]:
    request = urllib.request.Request(
        url + "/api/command", data=json.dumps(body).encode(), headers=headers or {}
    )
    try:
        with urllib.request.urlopen(request, timeout=5) as response:
            return response.status, json.loads(response.read())
    except urllib.error.HTTPError as error:
        return error.code, error.read().decode()


class WebSocket:
    """Just enough of RFC 6455 to talk to the server the way a browser does."""

    def __init__(self, url: str, origin: str | None = None) -> None:
        host, port = url.removeprefix("http://").split(":")
        self.sock = socket.create_connection((host, int(port)), timeout=5)
        key = base64.b64encode(os.urandom(16)).decode()
        lines = [
            "GET /api/ws HTTP/1.1",
            f"Host: {host}:{port}",
            "Upgrade: websocket",
            "Connection: Upgrade",
            f"Sec-WebSocket-Key: {key}",
            "Sec-WebSocket-Version: 13",
        ]
        if origin:
            lines.append(f"Origin: {origin}")
        self.sock.sendall(("\r\n".join(lines) + "\r\n\r\n").encode())
        self.buffer = b""
        while b"\r\n\r\n" not in self.buffer:
            chunk = self.sock.recv(4096)
            assert chunk, "connection closed during the handshake"
            self.buffer += chunk
        head, self.buffer = self.buffer.split(b"\r\n\r\n", 1)
        self.status = int(head.split()[1])

    def _take(self, count: int) -> bytes:
        while len(self.buffer) < count:
            chunk = self.sock.recv(65536)
            assert chunk, "connection closed"
            self.buffer += chunk
        data, self.buffer = self.buffer[:count], self.buffer[count:]
        return data

    def send(self, message: dict) -> None:
        payload = json.dumps(message).encode()
        mask = os.urandom(4)
        if len(payload) < 126:
            header = bytes([0x81, 0x80 | len(payload)])
        else:
            header = bytes([0x81, 0x80 | 126]) + struct.pack(">H", len(payload))
        masked = bytes(byte ^ mask[i % 4] for i, byte in enumerate(payload))
        self.sock.sendall(header + mask + masked)

    def recv(self) -> dict:
        while True:
            first, second = self._take(2)
            length = second & 0x7F
            if length == 126:
                (length,) = struct.unpack(">H", self._take(2))
            elif length == 127:
                (length,) = struct.unpack(">Q", self._take(8))
            payload = self._take(length)
            if first & 0x0F == 1:
                return json.loads(payload)

    def recv_until(self, wanted) -> dict:
        for _ in range(50):
            message = self.recv()
            if wanted(message):
                return message
        raise AssertionError("the expected message never arrived")

    def close(self) -> None:
        self.sock.close()


def test_attached_session_has_the_same_api(server):
    url, _ = server
    s = hb.attach(url)
    assert repr(s) == f"<highball.Session {url}>"
    # Stop the clock first: from here on time moves only when asked, exactly
    # as it does in-process.
    s.pause()
    example["build"](s)
    assert example["truth_table"](s) == [
        (0, 0, "1", True),
        (0, 1, "1", True),
        (1, 0, "1", True),
        (1, 1, "0", False),
    ]
    # The same commands in-process leave an identical board behind.
    local = hb.Session()
    example["build"](local)
    example["truth_table"](local)
    assert s.save() == local.save()
    assert s.netlist() == local.netlist()
    assert s.diagnostics() == local.diagnostics()
    with pytest.raises(hb.HighballError) as rejected:
        s.place("resistor", a="J10", b="A1")
    assert rejected.value.code == "hole_occupied"


def test_clients_share_one_board(server):
    url, _ = server
    agent, human = hb.attach(url), hb.attach(url)
    agent.place("led", anode="A1", cathode="A2")
    assert human.part("LED1")["anode"] == "A1"
    human.remove("LED1")
    with pytest.raises(hb.HighballError):
        agent.part("LED1")


def test_the_clock_runs_until_paused(server):
    url, _ = server
    s = hb.attach(url)
    assert s.state()["running"] is True
    before = s.time_ps
    time.sleep(0.25)
    assert s.time_ps > before
    s.pause()
    assert s.state()["running"] is False
    frozen = s.time_ps
    time.sleep(0.15)
    assert s.time_ps == frozen
    s.step("1us")
    assert s.time_ps == frozen + 1_000_000

    # Slow motion: one simulated microsecond per real second.
    s.run(speed=1e-6)
    assert s.state()["speed"] == 1e-6
    start = s.time_ps
    time.sleep(0.3)
    advanced = s.time_ps - start
    assert 100_000 < advanced < 600_000  # about 0.3 us, with slack for a busy machine
    with pytest.raises(hb.HighballError) as rejected:
        s.run(speed=-1)
    assert rejected.value.code == "bad_value"


def test_a_running_board_reacts_by_itself(server):
    url, _ = server
    s = hb.attach(url)
    example["build"](s)
    time.sleep(0.15)  # no settle(): the clock is running
    assert s.lit("LED1")
    s.press("SW1")
    s.press("SW2")
    time.sleep(0.15)
    assert not s.lit("LED1")


def test_save_file_writes_the_project_back(server):
    url, project = server
    s = hb.attach(url)
    assert s.state()["file"] == str(project)
    assert not project.exists()
    example["build"](s)
    assert s.command("save_file") == {"file": str(project)}
    text = project.read_text()
    assert text == s.command("save")["text"]
    assert '{"id": "U1", "kind": "chip", "chip": "74HC00", "at": "F10"}' in text
    assert "save_file" in s.help()["commands"]
    # The file opens again, in-process.
    assert hb.load(project).save() == s.save()


def test_pages_from_elsewhere_cannot_drive_the_board(server):
    url, _ = server
    status, reply = post(url, {"cmd": "state"})
    assert status == 200 and reply["ok"] is True
    # A browser on another site announces where the request came from.
    status, reply = post(url, {"cmd": "state"}, {"Origin": "http://evil.example"})
    assert status == 403
    status, reply = post(url, {"cmd": "state"}, {"Origin": url})
    assert status == 200
    assert WebSocket(url, origin="http://evil.example").status == 403
    assert WebSocket(url, origin=url).status == 101

    # DNS rebinding: the attacker's page is "same origin" by its own name, but
    # that name is not one of ours.
    port = url.rsplit(":", 1)[1]
    rebound = {"Host": f"evil.example:{port}", "Origin": f"http://evil.example:{port}"}
    status, reply = post(url, {"cmd": "state"}, rebound)
    assert status == 403
    status, reply = post(url, {"cmd": "state"}, {"Host": f"localhost:{port}"})
    assert status == 200


def test_http_replies_are_always_envelopes(server):
    url, _ = server
    status, reply = post(url, {"cmd": "frobnicate"})
    assert status == 200
    assert reply["ok"] is False and reply["error"]["code"] == "unknown_command"
    request = urllib.request.Request(url + "/api/command", data=b"{not json")
    with urllib.request.urlopen(request, timeout=5) as response:
        reply = json.loads(response.read())
    assert reply["error"]["code"] == "bad_request"


def test_static_files(server):
    url, _ = server
    with urllib.request.urlopen(url + "/", timeout=5) as response:
        assert response.status == 200
        assert response.headers["Content-Type"].startswith("text/html")
    with urllib.request.urlopen(url + "/app.js", timeout=5) as response:
        assert response.headers["Content-Type"].startswith("text/javascript")
    for missing in ("/nope.js", "/../Cargo.toml", "/api/nope"):
        with pytest.raises(urllib.error.HTTPError) as not_found:
            urllib.request.urlopen(url + missing, timeout=5)
        assert not_found.value.code == 404


def test_websocket_pushes_every_change(server):
    url, _ = server
    ui = WebSocket(url, origin=url)
    hello = ui.recv()
    assert hello["event"] == "state"
    assert hello["state"]["parts"] == [] and hello["state"]["running"] is True

    # A command from this socket: a reply paired by tag, then the new state.
    ui.send({"tag": 7, "cmd": "place", "kind": "led", "anode": "A1", "cathode": "A2"})
    reply = ui.recv_until(lambda m: m.get("tag") == 7)
    assert reply["ok"] is True and reply["result"]["id"] == "LED1"
    pushed = ui.recv_until(lambda m: m.get("event") == "state" and m["state"]["parts"])
    assert [part["id"] for part in pushed["state"]["parts"]] == ["LED1"]

    # A change made by someone else (here: over HTTP) is pushed as well.
    hb.attach(url).place("resistor", a="B1", b="B5")
    pushed = ui.recv_until(lambda m: m.get("event") == "state" and len(m["state"]["parts"]) == 2)
    assert pushed["state"]["parts"][1]["id"] == "R1"

    # Errors come back on the socket too, and push nothing.
    ui.send({"tag": 8, "cmd": "place", "kind": "led", "anode": "A1", "cathode": "A3"})
    reply = ui.recv_until(lambda m: m.get("tag") == 8)
    assert reply["ok"] is False and reply["error"]["code"] == "hole_occupied"

    # A command's own "id" argument travels untouched next to the tag.
    ui.send({"tag": 9, "cmd": "remove", "id": "R1"})
    reply = ui.recv_until(lambda m: m.get("tag") == 9)
    assert reply["ok"] is True and reply["result"] == {"removed": 1}

    # While the clock runs, the time is pushed even when nothing else moves.
    tick = ui.recv_until(lambda m: m.get("event") == "time")
    assert tick["time_ps"] > 0
    ui.close()


def test_ctrl_c_stops_the_server_even_with_a_page_open(serve):
    url = serve()
    ui = WebSocket(url, origin=url)
    assert ui.recv()["event"] == "state"
    process = serve.processes[-1]
    process.send_signal(signal.SIGINT)
    assert process.wait(timeout=3) == 0
    ui.close()


def test_check_says_what_a_computer_has_to_say(binary, tmp_path):
    def check(firmware: dict | None) -> tuple[int, list[str]]:
        s = hb.Session()
        s.place("power", vcc="T+1", gnd="T-1")
        s.place("computer", at="G3", **({"firmware": firmware} if firmware else {}))
        s.connect("CPU1.VCC", "T+")
        s.connect("CPU1.GND", "T-")
        project = tmp_path / "board.json"
        project.write_text(json.dumps(s.save()))
        ran = subprocess.run([str(binary), "check", str(project)], capture_output=True, text=True, cwd=tmp_path, timeout=120)
        return ran.returncode, ran.stdout.splitlines()

    # Nothing flashed: said, and no error.
    status, lines = check(None)
    assert status == 0
    assert lines[0] == "note: CPU1 (computer) has nothing to run: flash a program into it [no_firmware]"
    assert lines[-1].endswith("board.json: 4 parts, 1 diagnostics, 0 errors")
    # A program that is not there: found next to the project file, or not.
    status, lines = check({"elf": "firmware/no-such.elf"})
    assert status == 0
    assert lines[0].startswith('warning: CPU1 (computer) cannot run: the firmware file "firmware/no-such.elf" was not found')
    assert lines[0].endswith("[emulator_failed]")
    if machines.missing() is None:
        (tmp_path / "firmware").mkdir()
        shutil.copy(ROOT / "examples" / "firmware" / "blink.elf", tmp_path / "firmware" / "blink.elf")
        status, lines = check({"elf": "firmware/blink.elf"})
        assert (status, lines) == (0, [f"{tmp_path / 'board.json'}: 4 parts, 0 diagnostics, 0 errors"])


def test_a_missing_project_file_is_an_error_not_an_empty_board(binary, tmp_path):
    # The path is right, but relative to some other directory.
    wrong_place = subprocess.run(
        [str(binary), "serve", "examples/nand_led.json", "--port", "0"],
        cwd=tmp_path, capture_output=True, text=True, timeout=10,
    )
    assert wrong_place.returncode == 1
    assert wrong_place.stdout == ""
    assert f"examples/nand_led.json: no such file (looked in {tmp_path})" in wrong_place.stderr
    assert "--new" in wrong_place.stderr


def test_the_server_says_what_it_opened(serve, tmp_path):
    example = ROOT / "examples" / "nand_led.json"
    serve(example)
    assert serve.lines == [f"opened {example}: 13 parts"]
    fresh = tmp_path / "fresh.json"
    serve(fresh, "--new")
    assert serve.lines == [f"{fresh} does not exist yet; it will be created when you save"]


def test_check_command(binary, tmp_path):
    good = subprocess.run(
        [str(binary), "check", str(ROOT / "examples" / "nand_led.json")],
        capture_output=True, text=True,
    )
    assert good.returncode == 0, good.stdout + good.stderr
    assert "note: U1 (74HC00): unused inputs" in good.stdout
    assert good.stdout.strip().endswith("13 parts, 1 diagnostics, 0 errors")

    # Supply shorted by a wire from the + rail to the - rail.
    short = tmp_path / "short.json"
    s = hb.Session()
    s.place("power", vcc="T+1", gnd="T-1")
    s.wire("T+5", "T-5")
    s.save(short)
    bad = subprocess.run([str(binary), "check", str(short), "--json"], capture_output=True, text=True)
    assert bad.returncode == 1
    report = json.loads(bad.stdout)
    assert report["diagnostics"][0]["code"] == "power_short"

    missing = subprocess.run([str(binary), "check", str(tmp_path / "nope.json")], capture_output=True, text=True)
    assert missing.returncode == 1 and "nope.json" in missing.stderr


def test_chip_command(binary, tmp_path):
    spec = ROOT / "crates" / "highball-core" / "chips" / "74HC138.toml"
    good = subprocess.run([str(binary), "chip", str(spec)], capture_output=True, text=True)
    assert good.returncode == 0, good.stdout + good.stderr
    assert "74HC138 (DIP-16, 16 pins)" in good.stdout
    assert "12 test vectors, 0 failed checks" in good.stdout

    wrong = tmp_path / "wrong.toml"
    wrong.write_text(spec.read_text().replace('expr = "!(E3 & !E1_n & !E2_n & A2 & A1 & A0)"', 'expr = "0"'))
    bad = subprocess.run([str(binary), "chip", str(wrong)], capture_output=True, text=True)
    assert bad.returncode == 1
    assert "FAIL" in bad.stdout and "Y7_n is 0, expected 1" in bad.stdout


def get(url: str, headers: dict | None = None) -> tuple[int, dict, bytes]:
    """A GET that reports refusals too: (status, headers by lower-case name, body)."""
    request = urllib.request.Request(url, headers=headers or {})
    lower = lambda found: {name.lower(): value for name, value in found.items()}
    try:
        with urllib.request.urlopen(request, timeout=5) as response:
            return response.status, lower(response.headers), response.read()
    except urllib.error.HTTPError as error:
        return error.code, lower(error.headers), error.read()


def wait_until(condition, seconds: float = 20.0) -> None:
    deadline = time.monotonic() + seconds
    while not condition():
        assert time.monotonic() < deadline, "timed out"
        time.sleep(0.05)


@machines.needs_spike
def test_a_computer_runs_on_the_server_and_its_screen_is_served(serve):
    url = serve(ROOT / "examples" / "pin_monitor.json")
    s = hb.attach(url)
    # The server's clock is running: the computer boots by itself, from the
    # firmware that the project names relative to where it lives.
    wait_until(lambda: s.part("SCR1")["state"]["source"] == "CPU1")
    assert s.part("CPU1")["state"]["status"] == "running"
    s.pause()
    s.step("5ms")
    assert "paint: color bars" in s.console("CPU1")

    # The picture, as the protocol gives it and as plain bytes for the page.
    picture = s.screen("SCR1")
    assert picture.pixel(40, 100) == (255, 255, 255)
    status, headers, body = get(url + "/api/screen/SCR1")
    assert status == 200 and body == picture.rgba
    assert headers["content-type"] == "application/octet-stream"
    assert (headers["x-frame"], headers["x-width"], headers["x-height"], headers["x-source"]) == (picture.frame, "640", "480", "CPU1")
    # Asked again by someone who has that picture: nothing to send.
    assert get(url + f"/api/screen/SCR1?seen={picture.frame}")[0] == 304
    assert get(url + "/api/screen/SCR1?seen=0123456789abcdef")[0] == 200
    assert get(url + "/api/screen/CPU1")[2] == picture.rgba

    # Close a switch (the clock is stopped, so step): another picture.
    s.set_switch("SW2", True)
    s.step("3ms")
    status, headers, body = get(url + f"/api/screen/SCR1?seen={picture.frame}")
    assert status == 200 and headers["x-frame"] != picture.frame and body != picture.rgba

    # A screen with no signal has no picture; what is not a screen is refused.
    wire = next(part["id"] for part in s.state()["parts"] if part.get("to") == "C24")
    s.remove(wire)
    assert get(url + "/api/screen/SCR1")[0] == 204
    assert s.screen("SCR1") is None
    status, _, body = get(url + "/api/screen/SW2")
    assert status == 400 and json.loads(body)["error"]["code"] == "bad_target"
    assert get(url + "/api/screen/NOPE")[0] == 404
    # Like the rest of the API, it is not for pages from elsewhere.
    assert get(url + "/api/screen/CPU1", {"Origin": "http://evil.example"})[0] == 403


@machines.needs_spike
def test_a_computer_keeps_time_with_the_servers_clock(serve):
    url = serve(ROOT / "examples" / "computer_blink.json")
    s = hb.attach(url)
    s.watch("CPU1.GP0", "led")
    wait_until(lambda: s.time_ps > 1_200_000_000_000)
    s.pause()
    # Twice a second in simulated time, whatever the pace of the real clock.
    # (The first entry is what the pin read when the probe went on, not a change.)
    rises = [time for time, level in s.trace()["led"][1:] if level == "1"]
    assert len(rises) >= 2
    assert all(abs(b - a - 500_000_000_000) < 20_000_000 for a, b in zip(rises, rises[1:])), rises


def simulators(process) -> list[str]:
    """The processes that a server has started: its computers' simulators."""
    found = subprocess.run(["pgrep", "-P", str(process.pid)], capture_output=True, text=True)
    return found.stdout.split()


@machines.needs_spike
@pytest.mark.parametrize("asked", [signal.SIGINT, signal.SIGTERM, signal.SIGHUP])
def test_a_server_that_is_stopped_stops_its_simulators_and_clears_up(serve, tmp_path, monkeypatch, asked):
    # Each computer has a directory of its own where such things are kept,
    # which is memory: here, somewhere to look.
    monkeypatch.setenv("XDG_RUNTIME_DIR", str(tmp_path))
    url = serve(ROOT / "examples" / "pin_monitor.json")
    s = hb.attach(url)
    wait_until(lambda: s.part("CPU1")["state"]["status"] == "running")
    process = serve.processes[-1]
    running = simulators(process)
    assert len(running) == 1
    (kept,) = tmp_path.iterdir()
    assert kept.name == f"highball-{process.pid}-0"
    assert {"console", "screen", "lock"} <= {path.name for path in kept.iterdir()}

    # By Ctrl+C, by `kill`, by the terminal going away: all the same.
    process.send_signal(asked)
    assert process.wait(timeout=5) == 0
    wait_until(lambda: not any(pathlib.Path(f"/proc/{pid}").exists() for pid in running), 5)
    assert list(tmp_path.iterdir()) == []


@machines.needs_spike
def test_what_a_killed_server_leaves_behind_is_cleared_by_the_next(serve, tmp_path, monkeypatch):
    monkeypatch.setenv("XDG_RUNTIME_DIR", str(tmp_path))
    first = hb.attach(serve(ROOT / "examples" / "pin_monitor.json"))
    wait_until(lambda: first.part("CPU1")["state"]["status"] == "running")
    killed = serve.processes[-1]
    (left,) = tmp_path.iterdir()
    # No chance to clear up; the simulator notices that nobody is there.
    running = simulators(killed)
    killed.kill()
    killed.wait(timeout=5)
    wait_until(lambda: not any(pathlib.Path(f"/proc/{pid}").exists() for pid in running), 5)
    assert left.is_dir() and (left / "screen").stat().st_size == 640 * 480 * 4

    # A directory is not judged while it is new: it could be one that is
    # just being made. So: one that is in use, and has been for a while.
    second = hb.attach(serve(ROOT / "examples" / "pin_monitor.json"))
    wait_until(lambda: second.part("CPU1")["state"]["status"] == "running")
    in_use = tmp_path / f"highball-{serve.processes[-1].pid}-0"
    assert left.is_dir() and in_use.is_dir()
    for directory in (left, in_use):
        os.utime(directory, (time.time() - 60, time.time() - 60))

    # The next server to start a computer finds the one nobody has, and
    # leaves the one somebody has.
    third = hb.attach(serve(ROOT / "examples" / "pin_monitor.json"))
    wait_until(lambda: third.part("CPU1")["state"]["status"] == "running")
    assert not left.exists()
    assert in_use.is_dir() and second.screen("SCR1") is not None
    assert sorted(path.name for path in tmp_path.iterdir()) == sorted(
        f"highball-{process.pid}-0" for process in serve.processes[1:]
    )
