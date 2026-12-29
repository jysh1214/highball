"""`highball serve` end to end: the HTTP command API, the WebSocket the UI
uses, the real-time clock, and the two small CLI commands."""

import base64
import json
import os
import pathlib
import re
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
example = runpy.run_path(str(machines.script("nand_led")))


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


def test_a_server_started_paused_moves_time_only_when_asked(serve):
    s = hb.attach(serve(None, "--paused"))
    assert s.state()["running"] is False and s.time_ps == 0
    s.step("1us")
    assert s.time == "1us"


def test_a_speed_that_is_not_a_positive_number_is_refused_and_starts_nothing(server):
    url, _ = server
    s = hb.attach(url)
    s.pause()
    before = s.state()
    for speed in (0, -1, "fast"):
        with pytest.raises(hb.HighballError) as rejected:
            s.run(speed=speed)
        assert rejected.value.code == "bad_value", speed
        assert s.state() == before, speed


def test_a_paused_clock_goes_on_at_the_speed_it_had(serve):
    url = serve(None, "--paused")
    s, page = hb.attach(url), WebSocket(url)
    # The state is that of a session in the script's own process. Besides it
    # says how the clock runs, and which file the project is in: here, none.
    assert s.state() == {**hb.Session().state(), "running": False, "speed": 1, "file": None}
    # On the page, a menu sets the speed. The button next to it only stops
    # the clock and lets it go on.
    for request, reply in [
        ({"cmd": "run"}, {"running": True, "speed": 1}),
        ({"cmd": "run", "speed": 1e-3}, {"running": True, "speed": 1e-3}),
        ({"cmd": "pause"}, {"running": False}),
        ({"cmd": "run"}, {"running": True, "speed": 1e-3}),
    ]:
        assert s.command(**request) == reply, request
        # The state says the same from then on, and is sent to every page.
        assert reply.items() <= s.state().items(), request
        page.recv_until(lambda m: m.get("event") == "state" and reply.items() <= m["state"].items())


def test_a_clock_that_has_fallen_far_behind_does_not_leap_ahead(serve):
    url = serve(None, "--paused")
    s, ui = hb.attach(url), WebSocket(url)
    ui.sock.settimeout(60)  # the ticks here are long ones, and many times longer on a busy machine
    # A gigahertz at a million times real time is more than any machine can
    # follow: after a single tick, hours of simulated time are due.
    s.clock("A5", freq="1GHz")
    s.run(speed=1e6)
    ui.recv_until(lambda m: m.get("event") == "state" and m["state"]["time_ps"] > 0)
    # Back to real time, and then nothing is left on the board to hold it up.
    s.run(speed=1)
    s.undrive("A5")
    stopped = ui.recv_until(lambda m: m.get("event") == "state" and not m["state"]["drivers"])
    later = ui.recv_until(lambda m: m.get("event") == "time")
    # A short lapse is made up for, a long one is time lost: a quarter of a
    # second comes back, no more. To that come the ticks until the time was
    # told. Every eighth one tells it, and none counts for more than a tenth
    # of a second, however long it took.
    seconds = (later["time_ps"] - stopped["state"]["time_ps"]) / 1e12
    assert seconds < 2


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


def test_the_project_file_is_named_by_its_whole_path(serve, tmp_path):
    # However it was named to the server: a page tells one project from
    # another by it, and every directory may have a board.json.
    s = hb.attach(serve("board.json", "--new", "--paused", cwd=tmp_path))
    project = str(tmp_path / "board.json")
    assert s.state()["file"] == project
    assert s.command("save_file") == {"file": project}
    assert pathlib.Path(project).is_file()


def test_a_project_that_cannot_be_written_is_not_said_to_be_saved(serve, tmp_path):
    project = tmp_path / "board.json"
    s = hb.attach(serve(project, "--new"))
    s.place("led", anode="A1", cathode="A2")
    project.mkdir()  # nobody can write a file where a directory is, not even root
    with pytest.raises(hb.HighballError) as refused:
        s.command("save_file")
    assert refused.value.code == "io_error" and str(project) in refused.value.message
    # The server still has the board: once the directory is gone, there is the file.
    project.rmdir()
    s.command("save_file")
    assert hb.load(project).save() == s.save()
    # Nor is one that has no file to be written to.
    with pytest.raises(hb.HighballError) as refused:
        hb.attach(serve()).command("save_file")
    assert refused.value.code == "no_file"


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


def test_what_only_resembles_the_servers_own_address_is_refused(server, monkeypatch):
    url, _ = server
    port = url.rsplit(":", 1)[1]
    for headers in (
        # A name that ends, and one that begins, like one of the server's.
        {"Host": f"evil-localhost:{port}"},
        {"Host": f"localhost.evil.example:{port}"},
        # What a browser says of a sandboxed frame, on whatever page it is.
        {"Origin": "null"},
        # Other servers on this machine. One that names no port is on port 80.
        {"Origin": "http://127.0.0.1:1"},
        {"Origin": "http://127.0.0.1"},
        {"Host": "localhost"},
    ):
        assert post(url, {"cmd": "state"}, headers)[0] == 403, headers
    # A script is told as well. (This address leads here, but is not one that
    # the server has. Where there is a proxy, `no_proxy` is likely to except
    # 127.0.0.1 from it, but not this one.)
    monkeypatch.setenv("no_proxy", "*")
    with pytest.raises(ConnectionError, match="HTTP 403"):
        hb.attach(f"http://0.0.0.0:{port}")


def test_the_server_answers_to_its_own_names_however_they_are_written(server):
    url, _ = server
    port = url.rsplit(":", 1)[1]
    # Capitals make no difference in the name of a host (RFC 3986, section
    # 3.2.2). A browser writes it small, but not everybody is a browser.
    for name in ("127.0.0.1", "localhost", "LocalHost", "LOCALHOST"):
        own = f"{name}:{port}"
        for headers in ({"Host": own}, {"Host": own, "Origin": f"http://{own}"}):
            status, reply = post(url, {"cmd": "state"}, headers)
            assert status == 200 and reply["ok"] is True, headers


def test_http_replies_are_always_envelopes(server):
    url, _ = server
    status, reply = post(url, {"cmd": "frobnicate"})
    assert status == 200
    assert reply["ok"] is False and reply["error"]["code"] == "unknown_command"
    request = urllib.request.Request(url + "/api/command", data=b"{not json")
    with urllib.request.urlopen(request, timeout=5) as response:
        reply = json.loads(response.read())
    assert reply["error"]["code"] == "bad_request"


def test_a_request_is_refused_alike_whichever_way_it_comes(serve):
    # In a script's own process, over HTTP, and over the page's WebSocket:
    # programs go by the code, so it is the same one.
    url = serve(None, "--paused")
    script, attached, page = hb.Session(), hb.attach(url), WebSocket(url)
    for s in (script, attached):
        s.place("led", anode="A1", cathode="A2")
    before = script.state(), attached.state()

    def refusals(request: dict) -> list[dict]:
        """The error that each of the three gets for it: an empty one, if it is not refused."""
        errors = []
        for s in (script, attached):
            try:
                s.command(**request)
                errors.append({})
            except hb.HighballError as refused:
                errors.append({"code": refused.code, "message": refused.message})
        page.send(request)
        return [*errors, page.recv_until(lambda m: "ok" in m).get("error", {})]

    for code, requests in {
        "unknown_command": [{"cmd": "frobnicate"}],
        "hole_occupied": [{"cmd": "place", "kind": "led", "anode": "A1", "cathode": "A3"}],
        "bad_request": [
            {"cmd": None},
            {"cmd": "step"},
            # Python writes this as Infinity, and then the request is not JSON.
            {"cmd": "step", "duration": float("inf")},
            # No command that all three have takes an argument that it does not know.
            *({"cmd": name, "no_such_argument": 1} for name in script.help()["commands"] if name not in ("place", "update")),
        ],
        # What these two take depends on the part.
        "bad_part": [
            {"cmd": "place", "kind": "led", "anode": "B1", "cathode": "B2", "no_such_argument": 1},
            {"cmd": "update", "id": "LED1", "no_such_argument": 1},
        ],
    }.items():
        for request in requests:
            errors = refusals(request)
            assert [error.get("code") for error in errors] == [code] * 3, request
            # Many of these also lack an argument that the command needs, and
            # the code for that is the same: it has to be the unknown one that
            # they are refused for.
            if "no_such_argument" in request:
                assert all("no_such_argument" in error["message"] for error in errors), errors
    assert (script.state(), attached.state()) == before


def test_help_describes_the_commands_that_the_documentation_names(serve):
    page = (ROOT / "docs" / "protocol.md").read_text()
    rows = re.findall(r"^\| ([\w ]+) \| (`.*`) \|$", page, re.MULTILINE)
    documented = {row: re.findall(r"`(\w+)`", names) for row, names in rows}
    servers_own = documented.pop("Server only")
    everywhere = [name for names in documented.values() for name in names]

    script, server = hb.Session().help()["commands"], hb.attach(serve()).help()["commands"]
    assert sorted(script) == sorted(everywhere)
    assert sorted(server) == sorted(everywhere + servers_own)
    # Each has a description of its own, and that of `run` says what it takes.
    assert len(set(server.values())) == len(server)
    assert "speed" in server["run"]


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


def test_every_file_of_the_page_is_served_as_what_it_is(server):
    url, _ = server
    # A browser does not take a script or a style sheet that is said to be
    # something else.
    for suffix, kind in {".html": "text/html", ".css": "text/css", ".js": "text/javascript"}.items():
        files = list((ROOT / "web").glob(f"*{suffix}"))
        assert files, suffix
        for file in files:
            status, headers, body = get(f"{url}/{file.name}")
            assert (status, headers["content-type"].split(";")[0]) == (200, kind), file.name
            assert body == file.read_bytes(), file.name


def test_the_page_is_served_from_the_directory_given_and_from_nowhere_else(serve, tmp_path):
    index = tmp_path / "index.html"
    index.write_text("<title>first try</title>")
    url = serve(None, "--web-dir", str(tmp_path))
    status, headers, body = get(url + "/")
    assert status == 200 and body == b"<title>first try</title>"
    assert headers["content-type"].startswith("text/html")
    # An edit shows at once, which is what the option is for. (A browser is
    # told to ask again before it shows what it has kept.)
    index.write_text("<title>second try</title>")
    assert get(url + "/")[2] == b"<title>second try</title>"
    assert "no-cache" in headers["cache-control"]
    # The copy in the binary does not stand in for a file that is missing.
    status, _, body = get(url + "/app.js")
    assert status == 404 and b"app.js" in body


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


def test_a_change_of_speed_is_pushed(server):
    url, _ = server
    s, ui = hb.attach(url), WebSocket(url)
    assert ui.recv()["state"]["speed"] == 1
    # As in the page's speed menu: 1 ms, 1 us and 10 ns a second.
    for speed in (1e-3, 1e-6, 1e-8):
        s.run(speed=speed)
        ui.recv_until(lambda m: m.get("event") == "state" and m["state"]["speed"] == speed)


def test_what_becomes_of_a_computer_is_pushed(server):
    url, _ = server
    s, ui = hb.attach(url), WebSocket(url)
    s.place("power", vcc="T+1", gnd="T-1")
    s.place("computer", at="G3")
    s.connect("CPU1.VCC", "T+")
    s.connect("CPU1.GND", "T-")
    s.flash("CPU1", "nowhere/prog.elf")

    def computer_is(status):
        return lambda m: m.get("event") == "state" and any(
            part["id"] == "CPU1" and part["state"]["status"] == status for part in m["state"]["parts"]
        )

    # The computer starts as time moves, and here it cannot: the program is
    # not there. That happens without a command, and without a change on any net.
    ui.recv_until(computer_is("ready"))
    ui.recv_until(computer_is("failed"))


def test_the_time_is_told_while_it_moves_and_only_then(serve):
    stopped = serve(None, "--paused")
    s, ui = hb.attach(stopped), WebSocket(stopped)
    assert ui.recv()["state"]["time_ps"] == 0
    s.step("1us")
    assert ui.recv() == {"event": "time", "time_ps": 1_000_000, "time": "1us"}

    # Another server's clock creeps along at eight picoseconds a second: at
    # no tick is a whole one due. It moves all the same, and the time is told
    # a few times a second.
    creeping = serve(None, "--paused")
    other = WebSocket(creeping)
    hb.attach(creeping).run(speed=8e-12)
    told = [other.recv_until(lambda m: m.get("event") == "time")["time_ps"] for _ in range(2)]
    assert 0 < told[0] < told[1]

    # In all that while the stopped one has had nothing new to tell. The next
    # that is heard of it is the next change.
    s.place("led", anode="A1", cathode="A2")
    assert ui.recv()["event"] == "state"


def test_the_time_is_told_a_few_times_a_second(server):
    url, _ = server
    ui = WebSocket(url)
    ui.sock.settimeout(60)
    # That is less often than the clock ticks. This one keeps the pace of a
    # real clock, so it shows in how far the board gets from one time that is
    # told to the next. How busy this machine is makes no difference to that:
    # a tick that comes late counts for a tenth of a second at most, however
    # late it is.
    first, second = (ui.recv_until(lambda m: m.get("event") == "time")["time_ps"] for _ in range(2))
    assert 0.1 < (second - first) / 1e12 < 1


def test_a_heartbeat_does_not_end_the_connection(server):
    url, _ = server
    ui = WebSocket(url)
    # Clients that are not browsers send these to keep a connection open: a
    # ping, or a pong that nobody has asked for (RFC 6455, section 5.5).
    for opcode in (0x9, 0xA):
        ui.sock.sendall(bytes([0x80 | opcode, 0x80, 0, 0, 0, 0]))  # no payload, and a mask of zeros
        ui.send({"tag": opcode, "cmd": "read", "target": "A5"})
        assert ui.recv_until(lambda m: m.get("tag") == opcode)["ok"] is True


def test_a_client_that_falls_behind_is_brought_up_to_date(serve):
    url = serve(None, "--paused")
    s, ui = hb.attach(url), WebSocket(url)
    # A long command line makes the state long: fifty thousand characters,
    # sent with every change.
    s.place("computer", at="G3", firmware={"elf": "fw_jump.elf", "bootargs": "x" * 50_000})
    # The client does not read them. That is more than the connection holds,
    # and then more changes than the server keeps for a client.
    for n in range(150):
        s.drive("A30", n % 2)
    s.place("led", anode="J28", cathode="J29")
    # When it reads on it has missed some of them, but it is still connected
    # and gets to see the board as it is now.
    state = ui.recv()["state"]
    while not any(part["id"] == "LED1" for part in state["parts"]):
        state = ui.recv()["state"]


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
        shutil.copy(machines.FIRMWARE / "blink.elf", tmp_path / "firmware" / "blink.elf")
        status, lines = check({"elf": "firmware/blink.elf"})
        assert (status, lines) == (0, [f"{tmp_path / 'board.json'}: 4 parts, 0 diagnostics, 0 errors"])


@machines.needs_spike
def test_check_finds_firmware_beside_the_project_wherever_it_is_run(binary, tmp_path):
    # The example names its firmware from where it lives: ../firmware/blink.elf.
    ran = subprocess.run(
        [str(binary), "check", str(machines.project("computer_blink"))],
        cwd=tmp_path, capture_output=True, text=True, timeout=120,
    )
    assert ran.stdout.strip().endswith(" parts, 0 diagnostics, 0 errors"), ran.stdout


def test_a_missing_project_file_is_an_error_not_an_empty_board(binary, tmp_path):
    # The path is right, but relative to some other directory.
    wrong_place = subprocess.run(
        [str(binary), "serve", "examples/nand_led/nand_led.json", "--port", "0"],
        cwd=tmp_path, capture_output=True, text=True, timeout=10,
    )
    assert wrong_place.returncode == 1
    assert wrong_place.stdout == ""
    assert f"examples/nand_led/nand_led.json: no such file (looked in {tmp_path})" in wrong_place.stderr
    assert "--new" in wrong_place.stderr


def test_the_server_says_what_it_opened(serve, tmp_path):
    example = machines.project("nand_led")
    serve(example)
    assert serve.lines == [f"opened {example}: 13 parts"]
    fresh = tmp_path / "fresh.json"
    serve(fresh, "--new")
    assert serve.lines == [f"{fresh} does not exist yet; it will be created when you save"]


def test_check_command(binary, tmp_path):
    good = subprocess.run(
        [str(binary), "check", str(machines.project("nand_led"))],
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


def test_check_says_whether_the_board_settles(binary, tmp_path):
    def check(session: hb.Session, *flags: str) -> str:
        project = tmp_path / "board.json"
        session.save(project)
        return subprocess.run([str(binary), "check", str(project), *flags], capture_output=True, text=True).stdout

    # A gate whose output is one of its own inputs. The other one is held low
    # until a second gate has pulled it up: from then on the first oscillates.
    ring = hb.Session()
    ring.place("power", vcc="T+1", gnd="T-1")
    ring.place("74HC00", at="F10")
    ring.place("resistor", a="J11", b="T-9", ohms=10000)
    for a, b in [
        ("U1.VCC", "T+"), ("U1.GND", "T-"), ("U1.1Y", "U1.1A"),
        ("U1.2A", "T-"), ("U1.2B", "T-"), ("U1.2Y", "U1.1B"),
    ]:
        ring.connect(a, b)
    said = check(ring)
    assert any(line.startswith("warning: ") and line.endswith("[not_settled]") for line in said.splitlines()), said
    report = json.loads(check(ring, "--json"))
    assert report["settled"] is False
    assert "error" not in [d["severity"] for d in report["diagnostics"]]

    # Errors are another matter: this board has one, and comes to rest.
    short = hb.Session()
    short.place("power", vcc="T+1", gnd="T-1")
    short.wire("T+5", "T-5")
    report = json.loads(check(short, "--json"))
    assert report["settled"] is True and report["diagnostics"][0]["severity"] == "error"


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


def test_chip_lists_the_pins_by_their_numbers(binary):
    spec = ROOT / "crates" / "highball-core" / "chips" / "74HC00.toml"
    ran = subprocess.run([str(binary), "chip", str(spec)], capture_output=True, text=True)
    # The pinout of any 7400, from pin 1 on.
    pinout = ["1A", "1B", "1Y", "2A", "2B", "2Y", "GND", "3Y", "3A", "3B", "4Y", "4A", "4B", "VCC"]
    listed = [line.split()[:2] for line in ran.stdout.splitlines() if line.startswith(" ")]
    assert listed == [[str(number), name] for number, name in enumerate(pinout, 1)]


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
    url = serve(machines.project("pin_monitor"))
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
    url = serve(machines.project("computer_blink"))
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
    url = serve(machines.project("pin_monitor"))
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
    first = hb.attach(serve(machines.project("pin_monitor")))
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
    second = hb.attach(serve(machines.project("pin_monitor")))
    wait_until(lambda: second.part("CPU1")["state"]["status"] == "running")
    in_use = tmp_path / f"highball-{serve.processes[-1].pid}-0"
    assert left.is_dir() and in_use.is_dir()
    for directory in (left, in_use):
        os.utime(directory, (time.time() - 60, time.time() - 60))

    # The next server to start a computer finds the one nobody has, and
    # leaves the one somebody has.
    third = hb.attach(serve(machines.project("pin_monitor")))
    wait_until(lambda: third.part("CPU1")["state"]["status"] == "running")
    assert not left.exists()
    assert in_use.is_dir() and second.screen("SCR1") is not None
    assert sorted(path.name for path in tmp_path.iterdir()) == sorted(
        f"highball-{process.pid}-0" for process in serve.processes[1:]
    )
