"""The Python API, in-process: the same scenario the Rust tests run, but
driven the way a script or an agent would drive it."""

import concurrent.futures
import doctest
import json
import os
import pathlib
import random
import re
import runpy
import shutil
import socket
import subprocess
import sys
import time
import zlib

import pytest

import console_text
import highball as hb
import highball._session
import machines
import pcb_rules

ROOT = pathlib.Path(__file__).resolve().parent.parent
example = runpy.run_path(str(machines.script("nand_led")))

AND_SPEC = """
name = "MYAND"
package = "DIP-8"
pins = ["A", "B", "Y", "GND", "NC", "NC", "NC", "VCC"]
delay_ns = 5

[power]
vcc = "VCC"
gnd = "GND"

[[output]]
pin = "Y"
expr = "A & B"

[[test]]
inputs = ["A", "B"]
outputs = ["Y"]
vectors = ["00 0", "01 0", "10 0", "11 1"]
"""


@pytest.fixture
def demo() -> hb.Session:
    s = hb.Session()
    example["build"](s)
    return s


def test_truth_table(demo):
    assert example["truth_table"](demo) == [
        (0, 0, "1", True),
        (0, 1, "1", True),
        (1, 0, "1", True),
        (1, 1, "0", False),
    ]
    # A healthy board: only a note about the three spare gates.
    assert [d["code"] for d in demo.diagnostics()] == ["unused_input"]


def test_bcd_display_example_counts_from_0_to_9():
    display = runpy.run_path(str(machines.script("bcd_display")))
    s = hb.Session()
    display["build"](s)
    assert [display["show"](s, number) for number in range(10)] == list("0123456789")
    # 6 is drawn the 74LS48 way, without its top bar.
    display["show"](s, 6)
    assert s.part("DS1")["state"] == {"segments": "c d e f g", "shows": "6", "overcurrent": False}
    # Past 9 the decoder shows its own symbols, which are not digits; 15 is blank.
    assert display["show"](s, 12) is None
    assert display["show"](s, 15) == ""
    # Nothing is wrong with the board: every input is tied or switched.
    assert s.diagnostics() == []
    display["show"](s, 0)
    saved = json.loads(machines.project("bcd_display").read_text())
    assert saved == s.save(), "re-run: bcd_display.py --save examples/bcd_display/bcd_display.json"


# What an example with a computer on it needs before it can check itself.
COMPUTERS = {
    "computer_blink": machines.missing,
    "pin_monitor": machines.missing,
    "computer_shell": machines.missing,
    "linux_board": machines.linux_missing,
    "pi_blink": machines.pi_missing,
    "pi_linux": machines.pi_linux_missing,
    "pi_raspios": machines.pi_os_missing,
    "esp32_blink": machines.esp32_missing,
    "esp32_micropython": machines.esp32_micropython_missing,
    "esp32_idf": machines.esp32_idf_missing,
}
# Raspberry Pi OS takes half a minute to get to a shell, and an ESP32 two
# seconds at each of its starts: once is enough. (`esp32_blink`, the quickest
# of the three, is run again for them all.)
SLOW = {"pi_raspios", "esp32_micropython", "esp32_idf"}


@pytest.mark.parametrize(
    "name",
    ["sr_latch", "full_adder", "decoder_chaser", "shared_bus", "hex_display", *COMPUTERS],
)
def test_example_builds_checks_itself_and_matches_its_saved_project(name):
    module = runpy.run_path(str(machines.script(name)))
    s = hb.Session()
    module["build"](s)
    saved = json.loads(machines.project(name).read_text())
    assert saved == s.save(), f"re-run: {name}.py --save examples/{name}/{name}.json"
    # The saved file loads back as the same project.
    assert hb.load(machines.project(name)).save() == saved
    if name in COMPUTERS and (reason := COMPUTERS[name]()):
        pytest.skip(f"built and saved as expected, but it cannot run here: {reason}")
    module["check"](s)  # each example walks through its own behaviour
    # ...and leaves a board with nothing wrong on it.
    assert [d for d in s.diagnostics() if d["severity"] != "info"] == []


EXAMPLES = [
    "nand_led",
    "bcd_display",
    "sr_latch",
    "full_adder",
    "decoder_chaser",
    "shared_bus",
    "hex_display",
    "computer_blink",
    "pin_monitor",
    "computer_shell",
    "linux_board",
    "pi_blink",
    "pi_linux",
    "pi_raspios",
    "esp32_blink",
    "esp32_micropython",
    "esp32_idf",
]


@pytest.mark.parametrize("name", EXAMPLES)
def test_every_example_makes_a_sound_circuit_board(name):
    s = hb.load(machines.project(name))
    board = s.pcb()
    # Everything is connected and the copper keeps its distance: measured on
    # the finished board, not taken on the router's word.
    assert board["unrouted"] == []
    assert board["stats"]["unrouted"] == 0
    assert pcb_rules.problems(board) == []

    # The board carries the project's parts (a wire is not one)...
    parts = {part["id"]: part["kind"] for part in s.state()["parts"] if part["kind"] != "wire"}
    assert {part["id"]: part["kind"] for part in board["parts"]} == parts

    # ...joined into the circuit's nets, under the same names.
    def pins(net: dict, key: str) -> list[str]:
        return sorted(f"{pin['part']}.{pin['n']}" for pin in net[key])

    expected = {net["name"]: pins(net, "pins") for net in s.netlist() if len(net["pins"]) >= 2}
    assert {net["name"]: pins(net, "pads") for net in board["nets"]} == expected
    on_board = {name: [] for name in expected}
    for part in board["parts"]:
        for pad in part["pads"]:
            if pad["net"] is not None:
                on_board[pad["net"]].append(f"{part['id']}.{pad['n']}")
    assert {name: sorted(pads) for name, pads in on_board.items()} == expected

    # Laid out again from scratch, it is the same board.
    assert hb.load(machines.project(name)).pcb() == board


def random_circuit(seed: int) -> hb.Session:
    """A few chips with resistors, LEDs and switches hung on them and wires
    strung between their pins, all at random: nothing that works, but a
    netlist like no hand-made example has."""
    rng = random.Random(seed)
    s = hb.Session()
    s.new("full")
    s.place("power", vcc="T+1", gnd="T-1")
    column = 3
    for _ in range(rng.randint(1, 4)):
        s.place(rng.choice(["74HC00", "74HC04", "74HC86", "74HC125", "74HC138", "74HC74", "74HC161", "74HC595", "74LS48"]), at=f"F{column}")
        column += 10
    if rng.random() < 0.5:
        s.place("seven_segment", at=f"H{column}")
        column += 8
    pins = [f"{part['id']}.{pin['n']}" for part in s.state()["parts"] if part["kind"] != "power" for pin in part["pins"]]
    free = [f"{row}{c}" for c in range(column + 1, 62) for row in "ABCDEFGHIJ"]
    rng.shuffle(free)
    leads = {"resistor": ("a", "b"), "led": ("anode", "cathode"), "switch": ("a", "b"), "button": ("a", "b")}
    wanted = []
    for _ in range(rng.randint(2, 14)):
        kind = rng.choice(["resistor", "resistor", "led", "switch", "button"])
        a, b = free.pop(), free.pop()
        s.place(kind, **dict(zip(leads[kind], (a, b))))
        wanted += [(a, rng.choice([*pins, "T+", "T-", "T-"])), (b, rng.choice([*pins, "T+", "T-", "T-"]))]
    wanted += [(rng.choice(pins), rng.choice([*pins, "T+", "T-"])) for _ in range(rng.randint(2, 16))]
    for a, b in wanted:
        try:
            s.connect(a, b)
        except hb.HighballError:
            pass  # a strip with no hole left: one connection fewer
    return s


@pytest.mark.parametrize("seed", range(12))
def test_random_circuits_make_sound_circuit_boards(seed):
    s = random_circuit(seed)
    board = s.pcb()
    assert board["unrouted"] == []
    assert pcb_rules.problems(board) == []
    joined = {net["name"]: len(net["pins"]) for net in s.netlist() if len(net["pins"]) >= 2}
    assert {net["name"]: len(net["pads"]) for net in board["nets"]} == joined
    assert board["stats"]["parts"] == sum(part["kind"] != "wire" for part in s.state()["parts"])


def test_the_design_rule_check_can_tell_a_broken_board():
    board = hb.load(machines.project("bcd_display")).pcb()
    assert pcb_rules.problems(board) == []

    def broken(change) -> str:
        copy = json.loads(json.dumps(board))
        change(copy)
        return "\n".join(pcb_rules.problems(copy))

    # A piece of track gone: its net is in two.
    assert "is in 2 pieces, not 1" in broken(lambda b: b["tracks"].pop(3))

    # Tracks wider than the gaps they run through.
    def widen(b: dict) -> None:
        for track in b["tracks"]:
            track["width"] = 1.4

    assert "mm apart" in broken(widen)

    # A stray track from a pad of one net to a pad of another.
    def short(b: dict) -> None:
        a, z = b["parts"][0]["pads"][0], b["parts"][-1]["pads"][0]
        assert a["net"] != z["net"]
        b["tracks"].append({"net": a["net"], "layer": "top", "width": 0.3, "points": [[a["x"], a["y"]], [z["x"], z["y"]]]})

    assert "mm apart" in broken(short)

    # A via dropped next to somebody else's pad.
    def crowd(b: dict) -> None:
        pad = b["parts"][0]["pads"][0]
        other = next(net["name"] for net in b["nets"] if net["name"] != pad["net"])
        b["vias"].append({"net": other, "x": pad["x"] + 1.27, "y": pad["y"], "size": 0.8, "drill": 0.4})

    assert "via at" in broken(crowd)

    # The board cut too small for what is on it.
    def shrink(b: dict) -> None:
        b["width"] -= 6

    assert "too near the edge" in broken(shrink)

    # A connection the board owns up to is not a fault of the check's.
    def admit(b: dict) -> None:
        track = b["tracks"].pop(3)
        net = next(net for net in b["nets"] if net["name"] == track["net"])
        net["routed"] = False
        b["unrouted"].append({"net": track["net"], "from": {}, "to": {}})

    assert broken(admit) == ""


def test_time_moves_only_when_asked(demo):
    demo.settle()
    assert demo.time == "9ns"
    demo.press("SW1")
    demo.press("SW2")
    # The inputs changed at once; the output needs its 9 ns.
    assert demo.read("U1.1A") == "1" and demo.read("U1.1B") == "1"
    assert demo.lit("LED1")
    demo.step("8ns")
    assert demo.lit("LED1")
    demo.step(1)  # a bare number is nanoseconds
    assert not demo.lit("LED1")
    assert demo.time_ps == 18_000


def test_driving_signals_directly(demo):
    demo.drive("U1.1A", 1)
    demo.drive("U1.1B", True)
    demo.settle()
    assert demo.read("U1.1Y") == "0"
    assert demo.probe("U1.1A") == {
        "target": "U1.1A", "hole": "F10", "net": "N7",
        "level": "1", "strength": "strong", "code": "1",
    }
    demo.undrive("U1.1A")
    demo.drive("U1.1B", None)
    demo.settle()
    assert demo.read("U1.1Y") == "1"
    assert demo.probe("U1.1A")["strength"] == "weak"
    assert demo.state()["drivers"] == []


def test_a_flip_flop_holds_what_it_was_clocked_with():
    s = hb.Session()
    s.place("power", vcc="T+1", gnd="T-1")
    s.place("74HC74", at="F10")
    s.wire("A10", "T+8")  # VCC
    s.wire("J16", "T-13")  # GND

    def held() -> str:
        return s.part("U1")["state"]["registers"]["ff1"]

    for pin, value in (("1CLR_n", 1), ("1PRE_n", 1), ("1D", 1), ("1CLK", 0)):
        s.drive(f"U1.{pin}", value)
    s.settle()
    assert (held(), s.read("U1.1Q")) == ("X", "X"), "nothing has been clocked in yet"

    s.drive("U1.1CLK", 1)
    assert held() == "1", "the flip-flop has it at the edge,"
    assert s.read("U1.1Q") == "X", "and the pin shows it a propagation delay later"
    s.settle()
    assert (s.read("U1.1Q"), s.read("U1.1Q_n")) == ("1", "0")

    s.drive("U1.1D", 0)  # D changes while the clock is high, then the clock falls:
    s.drive("U1.1CLK", 0)
    s.settle()
    assert (held(), s.read("U1.1Q")) == ("1", "1"), "neither of those is a rising edge"

    s.drive("U1.1CLK", 1)
    s.settle()
    assert (held(), s.read("U1.1Q")) == ("0", "0")

    s.drive("U1.1PRE_n", 0)  # preset needs no clock
    s.settle()
    assert (held(), s.read("U1.1Q")) == ("1", "1")

    # The other flip-flop of the package was never touched.
    assert s.part("U1")["state"]["registers"] == {"ff1": "1", "ff2": "X"}
    s.reset()
    assert held() == "X", "a reset is a power cycle"


def test_rejected_commands_raise_with_a_code_and_change_nothing(demo):
    before = demo.state()
    with pytest.raises(hb.HighballError) as rejected:
        demo.place("resistor", a="J10", b="A1")
    assert rejected.value.code == "hole_occupied"
    assert "SW1.b is already there" in rejected.value.message
    assert "[hole_occupied]" in str(rejected.value)
    for call, code in [
        (lambda: demo.place("74HC00", at="A20"), "bad_placement"),
        (lambda: demo.place("resistor", a="A1", b="A2", ohm=5), "bad_part"),
        (lambda: demo.read("U1.99"), "unknown_pin"),
        (lambda: demo.remove("R99"), "unknown_part"),
        (lambda: demo.lit("R1"), "bad_target"),
        (lambda: demo.part("R99"), "unknown_part"),
        (lambda: demo.step("soon"), "bad_request"),
        (lambda: demo.command("frobnicate"), "unknown_command"),
    ]:
        with pytest.raises(hb.HighballError) as rejected:
            call()
        assert rejected.value.code == code
    assert demo.state() == before


def test_save_and_load_files(demo, tmp_path):
    path = tmp_path / "board.json"
    project = demo.save(path)
    on_disk = json.loads(path.read_text())
    assert on_disk == project
    assert on_disk["schema_version"] == 1
    assert on_disk["parts"][0] == {"id": "PWR1", "kind": "power", "vcc": "T+1", "gnd": "T-1", "volts": 5}

    reopened = hb.load(path)
    assert reopened.save() == project
    assert example["truth_table"](reopened)[-1] == (1, 1, "0", False)

    other = hb.Session()
    other.load(project)
    assert other.netlist() == demo.netlist()


def test_a_saved_file_has_a_line_for_every_part(demo, tmp_path):
    path = tmp_path / "board.json"
    parts = demo.save(path)["parts"]
    lines = [line.strip(" ,") for line in path.read_text().splitlines()]
    assert [json.loads(line) for line in lines if line.startswith('{"id"')] == parts


def test_the_checked_in_example_project_is_current(demo):
    saved = json.loads(machines.project("nand_led").read_text())
    assert saved == demo.save(), "re-run: nand_led.py --save examples/nand_led/nand_led.json"


def test_editing(demo):
    assert demo.wire("A1", "A5") == "W6"
    assert demo.place("wire", from_="B1", to="B9", color="blue") == "W7"
    assert demo.part("W7")["color"] == "blue"
    assert demo.connect("U1.14", "B+") is None  # already on VCC
    demo.update("R3", ohms=220)
    assert demo.part("R3")["ohms"] == 220
    demo.remove("W6", "W7")
    demo.undo()
    assert demo.part("W7")["from"] == "B1"
    demo.redo()
    with pytest.raises(hb.HighballError):
        demo.part("W7")
    assert demo.place("led", anode="A1", cathode="A2", id="POWER_LED") == "POWER_LED"


def test_either_end_of_a_wire_can_be_moved():
    s = hb.Session()
    s.wire("A1", "A9", "blue")
    s.update("W1", from_="B1")  # without the underscore it is a word of Python's own
    s.update("W1", to="B9")
    assert s.save()["parts"] == [{"id": "W1", "kind": "wire", "from": "B1", "to": "B9", "color": "blue"}]


def test_a_part_is_found_however_its_id_is_written():
    s = hb.Session()
    s.place("led", id="Status", anode="A1", cathode="A2")
    for id in ("Status", "status", "STATUS"):
        s.update(id, color="green")  # the commands do not mind, so looking at the part should not either
        assert s.part(id)["id"] == "Status" and not s.lit(id)


def test_dry_runs_check_without_changing_anything(demo):
    before = demo.save()
    assert demo.place("74HC04", at="F20", dry_run=True) == "U2"
    with pytest.raises(hb.HighballError) as rejected:
        demo.place("74HC04", at="F14", dry_run=True)
    assert rejected.value.code == "hole_occupied"
    demo.update("U1", at="F11", dry_run=True)
    with pytest.raises(hb.HighballError):
        demo.update("U1", at="F25", dry_run=True)
    assert demo.connect("U1.2Y", "U1.3A", dry_run=True) == "W6"
    # The raw command also says where the pins would land.
    planned = demo.command("place", kind="74HC04", at="F20", dry_run=True)
    assert planned["holes"][0] == "F20" and planned["pins"]["VCC"] == "E20"
    assert demo.save() == before


def test_custom_chip_from_a_toml_file(tmp_path):
    spec = tmp_path / "myand.toml"
    spec.write_text(AND_SPEC)
    s = hb.Session()
    assert s.define_chip(spec) == {"name": "MYAND", "pins": 8, "tests_passed": 4}
    s.place("power", vcc="T+1", gnd="T-1")
    assert s.place("MYAND", at="F5") == "U1"
    s.connect("U1.VCC", "T+")
    s.connect("U1.GND", "T-")
    s.drive("U1.A", 1)
    s.drive("U1.B", 1)
    s.settle()
    assert s.read("U1.Y") == "1"
    assert s.save()["chips"]["MYAND"]["package"] == "DIP-8"

    # The same spec as text, and one that contradicts its own test vectors.
    assert hb.Session().define_chip(AND_SPEC)["name"] == "MYAND"
    with pytest.raises(hb.HighballError) as rejected:
        hb.Session().define_chip(AND_SPEC.replace("A & B", "A | B"))
    assert rejected.value.code == "spec_test_failed"
    assert 'vector 2 ("01 0"): Y is 1, expected 0' in rejected.value.message


def test_a_spec_that_leaves_things_out_is_refused_whatever_its_length():
    # A single line could be the name of a file, but there is none of that name.
    for text in ('name = "MYAND"', 'name = "MYAND"\npackage = "DIP-8"\n'):
        with pytest.raises(hb.HighballError) as rejected:
            hb.Session().define_chip(text)
        assert rejected.value.code == "bad_spec"


def test_waveforms(demo, tmp_path):
    assert demo.watch("U1.1Y", "y") == "y"
    demo.drive("U1.1B", 1)
    demo.clock("U1.1A", freq="10MHz")
    demo.step("300ns")
    trace = demo.trace()
    assert trace["y"] == [
        (0, "Z"), (9_000, "1"), (59_000, "0"), (109_000, "1"),
        (159_000, "0"), (209_000, "1"), (259_000, "0"),
    ]
    path = tmp_path / "trace.vcd"
    text = demo.vcd(path)
    assert path.read_text() == text
    assert "$var wire 1 ! y $end" in text and text.endswith("#300000\n")
    demo.unwatch("y")
    assert demo.trace() == {}

    demo.clock("U1.1A", "40ns", duty=0.25)
    driver = demo.state()["drivers"][0]
    assert (driver["kind"], driver["period"], driver["high"]) == ("clock", "40ns", "10ns")
    demo.reset()
    assert demo.time == "0s" and demo.state()["drivers"] == []


def test_a_waveform_file_holds_the_last_recording_and_no_more(demo, tmp_path):
    path = tmp_path / "trace.vcd"
    demo.watch("U1.1Y")
    demo.step("10ns")
    demo.vcd(path)
    demo.reset()  # what is written next is shorter
    text = demo.vcd(path)
    assert path.read_text() == text


def test_oscillation_raises():
    s = hb.Session()
    s.place("power", vcc="T+1", gnd="T-1")
    s.place("74HC00", at="F10")
    s.connect("U1.VCC", "T+")
    s.connect("U1.GND", "T-")
    s.connect("U1.1Y", "U1.1B")  # output back into an input: a ring oscillator
    # Start it from a known state by gating it off with the other input.
    # (Forcing the loop node instead would only make the output fight the
    # driver, and an unknown level never leaves a loop once it is in.)
    s.drive("U1.1A", 0)
    s.settle()
    assert s.read("U1.1Y") == "1"
    s.drive("U1.1A", 1)
    with pytest.raises(hb.HighballError) as rejected:
        s.settle("1us")
    assert rejected.value.code == "not_settled"
    with pytest.raises(hb.HighballError) as rejected:
        s.step("1s", max_events=500)
    assert rejected.value.code == "event_budget"


def test_boards_and_discovery():
    s = hb.Session("full")
    assert s.state()["board"] == "full"
    assert len(s.layout()["holes"]) == 830
    assert s.place("74HC138", at="F50") == "U1"
    names = [chip["name"] for chip in s.library()["chips"]]
    assert "74HC00" in names and "74HC138" in names
    assert "place" in s.help()["commands"]
    assert len(s.netlist(all=True)) == 2 * 63 + 4
    assert repr(s) == "<highball.Session in-process>"


def test_clock_controls_need_a_server(demo):
    for call in (demo.pause, demo.run):
        with pytest.raises(hb.HighballError) as rejected:
            call()
        assert rejected.value.code == "not_attached"


def test_attach_takes_the_address_as_the_browser_does(serve):
    s = hb.attach(serve() + "/")  # `highball serve` prints it like this for the browser
    assert s.place("led", anode="A1", cathode="A2") == "LED1"


def test_attach_fails_at_once_if_no_server_is_running():
    with socket.socket() as held:  # a port that is ours, so that nothing else can listen there
        held.bind(("127.0.0.1", 0))
        url = f"http://127.0.0.1:{held.getsockname()[1]}"
        with pytest.raises(ConnectionError) as failed:
            hb.attach(url)
    assert url in str(failed.value)


def test_attach_gives_up_on_a_server_that_never_answers():
    # It lets anyone connect and says nothing. (Closing it at the end lets go
    # of a caller that is still waiting.)
    with concurrent.futures.ThreadPoolExecutor() as pool, socket.create_server(("127.0.0.1", 0)) as mute:
        attaching = pool.submit(hb.attach, f"http://127.0.0.1:{mute.getsockname()[1]}", timeout=0.1)
        done, _ = concurrent.futures.wait([attaching], timeout=10)
        assert done, "attach() should have given up long ago"
    assert isinstance(attaching.exception(), (ConnectionError, TimeoutError))


def test_docstring_examples():
    results = doctest.testmod(highball._session)
    assert results.attempted >= 6 and results.failed == 0


def test_the_docstring_of_diagnostics_says_what_is_in_one_and_where_the_codes_are(demo):
    said = hb.Session.diagnostics.__doc__
    # The pages of the documentation that have a list of codes, all of them
    # and no other.
    lists = {page.name for page in (ROOT / "docs").glob("*.md") if "\n## Diagnostics\n" in page.read_text()}
    assert "simulation.md" in lists and set(re.findall(r"``docs/([\w-]+\.md)``", said)) == lists

    # The spare gates of the example's chip; then a chip without power as
    # well, and the supply shorted.
    found = demo.diagnostics()
    demo.place("74HC00", at="F20")
    demo.wire("A30", "T+20")
    demo.wire("B30", "T-20")
    found += demo.diagnostics()
    assert {entry["severity"] for entry in found} == {"info", "warning", "error"}
    for entry in found:
        assert {"severity", "code", "message"} <= entry.keys() <= {"severity", "code", "message", "parts", "nets"}
        assert all(f"``{word}``" in said for word in (*entry, entry["severity"])), entry
        assert entry.get("parts") != [] and entry.get("nets") != []
    assert [("parts" in entry, "nets" in entry) for entry in found[1:]] == [(True, True), (True, False), (True, False)]


# ------------------------------------------------------------ computers


def computer(firmware: str | None = None) -> hb.Session:
    """A powered computer with an LED on GP0, and a screen wired to it."""
    s = hb.Session()
    s.place("power", vcc="T+1", gnd="T-1")
    s.place("computer", at="G3")
    s.place("screen", at="A20")
    for a, b in [("CPU1.VCC", "T+"), ("CPU1.GND", "T-"), ("SCR1.VCC", "T+"), ("SCR1.GND", "T-")]:
        s.connect(a, b)
    s.connect("CPU1.VIDEO", "SCR1.IN")
    s.place("resistor", a="J3", b="J16", ohms=330)
    s.place("led", anode="I16", cathode="T-16")
    if firmware:
        s.flash("CPU1", machines.FIRMWARE / firmware)
    return s


def test_flashing_names_the_firmware_and_wipes_it():
    s = computer()
    assert s.part("CPU1")["state"] == {"powered": True, "reset": False, "on": True, "status": "blank"}
    assert [d["code"] for d in s.diagnostics()] == ["no_signal", "no_firmware"]

    s.flash("CPU1", "boot.elf", kernel=pathlib.Path("linux") / "Image", initrd="rootfs.cpio", bootargs="quiet")
    assert s.part("CPU1")["firmware"] == {
        "elf": "boot.elf",
        "kernel": "linux/Image",
        "initrd": "rootfs.cpio",
        "bootargs": "quiet",
    }
    assert s.part("CPU1")["state"]["status"] == "ready"
    assert s.save()["parts"][1]["firmware"]["kernel"] == "linux/Image"
    s.flash("CPU1")
    assert "firmware" not in s.part("CPU1")
    with pytest.raises(hb.HighballError) as refused:
        s.flash("LED1", "boot.elf")
    assert refused.value.code == "bad_target"
    # Without anything to run, nothing does; the rest of the board carries on.
    s.step("1ms")
    assert s.console("CPU1") == "" and s.screen("SCR1") is None and s.time == "1ms"


def test_firmware_that_is_not_there_is_a_diagnostic_not_a_crash(tmp_path):
    s = computer()
    s.flash("CPU1", "nowhere/prog.elf")
    s.step("1ms")
    state = s.part("CPU1")["state"]
    assert state["status"] == "failed"
    assert '"nowhere/prog.elf" was not found' in state["message"]
    assert [d["code"] for d in s.diagnostics()] == ["emulator_failed", "no_signal"]
    # Where a project lives is where its firmware is looked for first.
    (tmp_path / "nowhere").mkdir()
    s.set_dir(tmp_path)
    s.flash("CPU1", "nowhere/prog.elf")
    s.step("1ms")
    assert str(tmp_path / "nowhere" / "prog.elf") in s.part("CPU1")["state"]["message"]
    with pytest.raises(hb.HighballError) as refused:
        s.set_dir(tmp_path / "not-a-directory")
    assert refused.value.code == "bad_value"
    s.set_dir(None)


@machines.needs_spike
def test_a_computer_runs_what_was_flashed_into_it():
    s = computer("blink.elf")
    assert s.part("CPU1")["state"]["status"] == "ready" and not s.lit("LED1")
    s.step("2ms")
    assert s.part("CPU1")["state"]["status"] == "running" and s.lit("LED1")
    assert s.console("CPU1") == "blink: LED on GP0, switch to ground on GP1\nslow\n"
    assert s.command("console", id="CPU1", **{"from": 43}) == {
        "id": "CPU1",
        "status": "running",
        "message": None,
        "boot": 1,
        "from": 43,
        "next": 48,
        "text": "slow\n",
    }
    # It has a picture, though this program draws nothing: all black.
    picture = s.screen("SCR1")
    assert (picture.width, picture.height, picture.source) == (640, 480, "CPU1")
    assert set(picture.rgba[0::4]) == {0} and set(picture.rgba[3::4]) == {255}

    # Time passes until something is printed, or it gives up and says what was.
    before = s.time_ps
    assert s.expect("CPU1", "slow", within="1ms").endswith("slow\n")
    assert s.time_ps == before, "it was there already: no time went by"
    with pytest.raises(hb.HighballError) as gave_up:
        s.expect("CPU1", "never printed", within="20ms", every="5ms")
    assert gave_up.value.code == "timeout" and "slow" in gave_up.value.message
    assert "it did before" not in gave_up.value.message
    assert s.time_ps == before + 20_000_000_000
    # It reads on from what it last found: the same word is not found twice.
    with pytest.raises(hb.HighballError) as gave_up:
        s.expect("CPU1", "slow", within="1ms")
    assert "did not print 'slow' within 1ms (it did before that: each expect() reads on" in gave_up.value.message

    # A program that ends leaves the computer halted, with what it said.
    s.flash("CPU1", machines.FIRMWARE / "hello.elf")
    s.step("1ms")
    state = s.part("CPU1")["state"]
    assert (state["status"], state["exit_code"]) == ("halted", 0)
    assert s.console("CPU1") == "hello from the breadboard\n"
    assert s.screen("SCR1") is None and not s.lit("LED1")


@machines.needs_spike
def test_the_picture_on_a_screen_can_be_saved(tmp_path):
    s = computer("paint.elf")
    s.step("5ms")
    picture = s.screen("SCR1")
    assert picture.pixel(40, 100) == (255, 255, 255) and picture.pixel(120, 100) == (255, 255, 0)
    assert repr(picture) == f"<highball.Picture 640x480 from CPU1, frame {picture.frame}>"
    with pytest.raises(IndexError):
        picture.pixel(640, 0)
    assert s.screen("CPU1").frame == picture.frame

    picture.save(tmp_path / "screen.png")
    data = (tmp_path / "screen.png").read_bytes()
    assert data[:8] == b"\x89PNG\r\n\x1a\n" and data[12:16] == b"IHDR"
    assert int.from_bytes(data[16:20], "big") == 640 and int.from_bytes(data[20:24], "big") == 480
    # Decoded again, it is the picture: one filter byte, then 640 RGB pixels a row.
    import zlib

    length = int.from_bytes(data[33:37], "big")
    assert data[37:41] == b"IDAT"
    rows = zlib.decompress(data[41 : 41 + length])
    assert len(rows) == 480 * (1 + 640 * 3)
    assert rows[1:4] == bytes([255, 255, 255]) and rows[1 + 120 * 3 : 4 + 120 * 3] == bytes([255, 255, 0])


def test_a_picture_is_a_png_file_down_to_its_checksums():
    red, green, blue, white, gray, black = "ff0000", "00ff00", "0000ff", "ffffff", "808080", "000000"
    rgba = bytes.fromhex("ff".join([red, green, blue, white, gray, black]) + "ff")
    data = hb.Picture(3, 2, rgba, "CPU1", "0").png()
    # A signature, and then chunks: a length, a type, that much data, and a
    # checksum of the type and the data. A viewer refuses a file in which
    # one of them is wrong.
    assert data[:8] == b"\x89PNG\r\n\x1a\n"
    rest, chunks = data[8:], []
    while rest:
        end = 8 + int.from_bytes(rest[:4], "big")
        assert int.from_bytes(rest[end : end + 4], "big") == zlib.crc32(rest[4:end]), rest[4:8]
        chunks.append((rest[4:8], rest[8:end]))
        rest = rest[end + 4 :]
    assert [kind for kind, _ in chunks] == [b"IHDR", b"IDAT", b"IEND"]
    # Three by two pixels, eight bits each of red, green and blue; every row behind a 0, for "not filtered".
    assert chunks[0][1] == bytes.fromhex("00000003 00000002 08 02 00 00 00")
    assert zlib.decompress(chunks[1][1]) == bytes.fromhex("00" + red + green + blue + "00" + white + gray + black)


@machines.needs_spike
def test_typing_at_a_computer():
    s = computer("shell.elf")
    # There has to be something running to type at.
    with pytest.raises(hb.HighballError) as refused:
        s.type("CPU1", "on 0\r")
    assert refused.value.code == "not_running" and "CPU1 is not running (ready)" in refused.value.message
    s.step("2ms")
    assert s.console("CPU1").endswith("> ")

    # What is typed goes in as time moves, and comes back as the program's echo.
    s.type("CPU1", "on 0\r")
    assert not s.lit("LED1") and s.console("CPU1").endswith("> ")
    assert s.expect("CPU1", "GP0 drives 1", within="5ms", every="100us").endswith("> on 0\nGP0 drives 1\n> ")
    assert s.lit("LED1")
    # Enter is a carriage return or a line feed; the raw text shows which came back.
    s.type("CPU1", "off 0\n")
    s.step("1ms")
    assert not s.lit("LED1")
    assert s.console("CPU1", raw=True).endswith("> off 0\r\nGP0 drives 0\r\n> ")
    assert s.command("type", id="cpu1", text="") == {"id": "CPU1", "bytes": 0}

    # A conversation goes prompt by prompt: each expect reads on from what
    # the one before it found, so this waits for every command to be done.
    s = computer("shell.elf")
    assert s.expect("CPU1", "> ", within="5ms", every="100us").endswith("lists them)\n> ")
    for pin in (0, 3, 5):
        s.type("CPU1", f"on {pin}\r")
        assert s.expect("CPU1", "> ", within="5ms", every="100us").endswith(f"> on {pin}\nGP{pin} drives 1\n> ")
    assert s.lit("LED1")
    # What was printed before is behind it; what is printed twice is found twice.
    with pytest.raises(hb.HighballError) as gave_up:
        s.expect("CPU1", "shell:", within="1ms")
    assert "it did before that" in gave_up.value.message
    s.type("CPU1", "off 0\ron 0\r")
    for level in (0, 1):
        s.expect("CPU1", f"GP0 drives {level}", within="5ms", every="100us")
    assert s.lit("LED1")
    # A computer that starts again has a console that starts again.
    s.flash("CPU1", machines.FIRMWARE / "shell.elf")
    assert s.expect("CPU1", "shell:", within="5ms", every="100us").startswith("shell: type a command")
    assert s.expect("cpu1", "> ", within="5ms", every="100us").endswith("lists them)\n> ")

    # A computer that has stopped is not listening either.
    s.flash("CPU1", machines.FIRMWARE / "hello.elf")
    s.step("1ms")
    with pytest.raises(hb.HighballError) as refused:
        s.type("CPU1", "anyone?\r")
    assert refused.value.code == "not_running" and "(halted)" in refused.value.message
    with pytest.raises(hb.HighballError) as refused:
        s.type("LED1", "on\r")
    assert refused.value.code == "bad_target"


@machines.needs_spike
def test_expect_reads_on_however_the_id_is_written():
    s = computer("shell.elf")
    s.expect("cpu1", "> ", within="5ms", every="100us")
    for id, command, answer in (("CPU1", "on 0", "GP0 drives 1"), ("cpu1", "off 0", "GP0 drives 0")):
        s.type(id, f"{command}\r")
        # The prompt after the command, not the one before it: the command is done.
        assert s.expect(id, "> ", within="5ms", every="100us").endswith(f"> {command}\n{answer}\n> ")


@machines.needs_spike
def test_firmware_cannot_reach_the_files_of_this_machine(tmp_path, monkeypatch):
    # Spike, left to itself, passes a program's system calls on to the host:
    # tests/firmware/escape.c asks for a file to be made, one to be removed,
    # a directory to be made, and a file to be opened for reading and to be
    # told about, which plain Spike does. Here it must not.
    monkeypatch.chdir(tmp_path)
    (tmp_path / "highball-victim").write_text("still here")
    s = computer()
    s.flash("CPU1", ROOT / "tests" / "firmware" / "escape.elf")
    s.step("5ms")
    assert s.console("CPU1") == (
        "open: refused\nunlink: refused\nmkdir: refused\nread: refused\nstat: refused\n"
    )
    state = s.part("CPU1")["state"]
    assert (state["status"], state["exit_code"]) == ("halted", 0)
    assert [path.name for path in tmp_path.iterdir()] == ["highball-victim"]
    assert (tmp_path / "highball-victim").read_text() == "still here"


@machines.needs_spike
@pytest.mark.parametrize("request_made", ["unlink", "open"])
def test_firmware_cannot_reach_files_before_it_runs_either(tmp_path, monkeypatch, request_made):
    # Spike does what a program asks of the host as soon as the program is
    # loaded, if the request is in the image: before one instruction of it
    # has run. tests/firmware/early.S comes with such a request, to remove a
    # file or to open it for reading, and prints what the host answered.
    monkeypatch.chdir(tmp_path)
    (tmp_path / "highball-victim").write_text("still here")
    s = computer()
    s.flash("CPU1", ROOT / "tests" / "firmware" / f"early-{request_made}.elf")
    s.step("5ms")
    # The request was heard (it would still read as the number of the call
    # otherwise), and the answer was no.
    assert s.console("CPU1") == "ffffffffffffffff\n"
    state = s.part("CPU1")["state"]
    assert (state["status"], state["exit_code"]) == ("halted", 0)
    assert [path.name for path in tmp_path.iterdir()] == ["highball-victim"]
    assert (tmp_path / "highball-victim").read_text() == "still here"


@machines.needs_spike
def test_a_screen_has_a_picture_from_the_moment_its_computer_has_started():
    # Started, and not yet run: a settle on a quiet board moves no time.
    s = computer("paint.elf")
    s.settle()
    assert (s.part("CPU1")["state"]["status"], s.time_ps) == ("running", 0)
    picture = s.screen("SCR1")
    assert picture is not None and (picture.width, picture.height, picture.source) == (640, 480, "CPU1")
    assert set(picture.rgba[0::4]) == {0}, "black: nothing has been drawn"
    assert s.diagnostics() == []


def test_firmware_is_looked_for_again_when_the_project_finds_its_place(tmp_path, monkeypatch):
    monkeypatch.chdir(tmp_path)
    monkeypatch.delenv("HIGHBALL_FIRMWARE", raising=False)
    s = computer()
    s.flash("CPU1", "firmware/hello.elf")
    s.step("1ms")
    state = s.part("CPU1")["state"]
    assert state["status"] == "failed" and 'the firmware file "firmware/hello.elf" was not found' in state["message"]
    # Told where the project lives, the computer tries again by itself.
    s.set_dir(ROOT / "examples")
    assert s.part("CPU1")["state"]["status"] == "ready"
    assert [d["code"] for d in s.diagnostics()] == ["no_signal"]
    if machines.missing() is None:
        s.step("1ms")
        assert s.console("CPU1") == "hello from the breadboard\n"


def test_firmware_that_does_not_fit_in_the_computer_is_refused(tmp_path):
    # A file of that length with nothing in it takes no room on the disk.
    for name, megabytes in (("big.img", 300), ("huge.img", 3072)):
        with open(tmp_path / name, "wb") as file:
            file.truncate(megabytes << 20)
    hello = machines.FIRMWARE / "hello.elf"
    s = computer()
    for kernel, initrd, said in (
        (hello, tmp_path / "big.img", "the initial file system is 300.0 MiB, more than fits in the computer's 256 MiB"),
        (hello, tmp_path / "huge.img", "the initial file system is 3072.0 MiB, more than fits"),
        (tmp_path / "big.img", None, "the kernel is 300.0 MiB, more than fits"),
    ):
        s.flash("CPU1", hello, kernel=kernel, initrd=initrd)
        s.step("1ms")
        state = s.part("CPU1")["state"]
        assert state["status"] == "failed" and state["message"].startswith(said), state
        assert [d["code"] for d in s.diagnostics()] == ["emulator_failed", "no_signal"]


@pytest.mark.parametrize("name", [name for name in COMPUTERS if name not in SLOW])
def test_a_computer_example_saved_somewhere_else_runs_all_the_same(name, tmp_path):
    reason = COMPUTERS[name]()
    if reason:
        pytest.skip(reason)
    example = [sys.executable, str(machines.script(name))]
    elsewhere = tmp_path / "somewhere" / "else"
    elsewhere.mkdir(parents=True)
    saved = elsewhere / "board.json"
    run = lambda *arguments: subprocess.run([*example, *arguments], capture_output=True, text=True, cwd=tmp_path, timeout=300)
    plain, saving = run(), run("--save", str(saved))
    assert plain.returncode == 0 and saving.returncode == 0, saving.stdout + saving.stderr
    # It does what it does without --save, and says so in the same words.
    assert saving.stdout.replace(f"saved {saved}\n", "", 1) == plain.stdout
    assert "cannot run" not in saving.stdout and "was not found" not in saving.stdout

    # The file names the firmware from where the file is: the same files.
    here = json.loads(machines.project(name).read_text())
    there = json.loads(saved.read_text())
    computer = next(part for part in here["parts"] if part["kind"] in ("computer", "raspberry_pi", "esp32"))
    firmware = lambda project: next(part["firmware"] for part in project["parts"] if part["id"] == computer["id"])
    for which, named in firmware(here).items():
        if which == "bootargs":
            assert firmware(there)[which] == named
            continue
        # (Named from the example's own directory here, and from the copy's there.)
        assert not os.path.isabs(firmware(there)[which]) and "/examples/" in firmware(there)[which]
        assert (elsewhere / firmware(there)[which]).resolve() == (machines.project(name).parent / named).resolve()
    for part in there["parts"]:
        part.pop("firmware", None)
    for part in here["parts"]:
        part.pop("firmware", None)
    assert there == here
    # And so it starts from there.
    s = hb.load(saved)
    s.step("1ms")
    state = s.part(computer["id"])["state"]
    assert state["status"] in ("running", "halted"), state


@pytest.mark.parametrize(
    ("name", "firmware", "said"),
    [
        ("esp32_micropython", "image/micropython.bin", "not fetched yet: {} (run python3 {}/fetch.py)"),
        ("esp32_idf", "firmware/flash.bin", "not built yet: {} (run {}/firmware/build.sh)"),
    ],
)
def test_an_esp32_example_without_its_firmware_says_how_to_come_by_it(name, firmware, said, tmp_path, monkeypatch):
    monkeypatch.delenv("HIGHBALL_FIRMWARE", raising=False)
    # The example as it is in the repository, where that file is not kept.
    there = tmp_path / name
    shutil.copytree(machines.EXAMPLES / name, there, ignore=shutil.ignore_patterns("image", "build", "flash.bin"))
    run = subprocess.run([sys.executable, str(there / f"{name}.py")], capture_output=True, text=True, timeout=60)
    assert (run.returncode, run.stdout, run.stderr) == (1, "", said.format(firmware, there) + "\n")
    # What it says to run is there, and the saved project opens all the same.
    assert (there / said.rpartition("{}/")[2].rstrip(")")).is_file()
    s = hb.load(there / f"{name}.json")
    s.step("1ms")
    assert s.part("ESP1")["state"]["status"] == "failed"
    if machines.esp32_missing() is None:
        [problem] = s.diagnostics()
        assert problem["code"] == "emulator_failed" and f'the firmware file "{firmware}" was not found' in problem["message"]


def test_the_micropython_example_is_for_the_release_that_its_script_fetches():
    """The release is named in three places, and so is the file it is left in:
    here it is made sure that they agree."""
    fetch = runpy.run_path(str(machines.EXAMPLES / "esp32_micropython" / "fetch.py"))
    example = runpy.run_path(str(machines.script("esp32_micropython")))
    assert example["BANNER"] == fetch["BANNER"]
    assert example["FIRMWARE"] == {"image": f"image/{fetch['IMAGE']}"}
    assert machines.ESP32_MICROPYTHON.name == fetch["IMAGE"]
    page = (machines.EXAMPLES / "esp32_micropython" / "README.md").read_text()
    assert f"release {fetch['RELEASE']} " in page and "(`ESP32_GENERIC`," in page and "ESP32_GENERIC-" in fetch["NAME"]


@machines.needs_esp32_micropython
def test_what_the_page_of_the_micropython_example_says_to_type_does_what_it_says():
    page = (machines.EXAMPLES / "esp32_micropython" / "README.md").read_text()
    example = runpy.run_path(str(machines.script("esp32_micropython")))
    s = hb.Session()
    example["build"](s)
    s.expect("ESP1", ">>> ", within="1s")
    [typed] = re.findall(r"^```python\n(.*?)^```", page, re.MULTILINE | re.DOTALL)
    lit = {}
    for line in typed.splitlines():
        assert "Error" not in example["enter"](s, line), line
        lit[line.partition("#")[0].strip()] = s.lit("LED1")
    assert lit["led.on()"] and not lit["led.off()"]
    # The last line has the LED lit for as long as the button is held.
    for held in (True, False, True, False):
        s.set_switch("SW1", held)
        s.step("10ms")
        assert s.lit("LED1") is held
    # The page has main.py written to the flash as the script does it.
    before, after = example["KEEP"].split(example["PROGRAM"])
    assert f"`{before}`" in page and f"`{after}`" in page


def test_a_project_is_saved_where_it_lives_or_as_a_copy_for_elsewhere(tmp_path, monkeypatch):
    monkeypatch.chdir(tmp_path)
    monkeypatch.delenv("HIGHBALL_FIRMWARE", raising=False)
    (tmp_path / "home" / "firmware").mkdir(parents=True)
    (tmp_path / "copies").mkdir()
    (tmp_path / "home" / "firmware" / "hello.elf").write_bytes((machines.FIRMWARE / "hello.elf").read_bytes())
    elf = lambda project: next(part["firmware"]["elf"] for part in project["parts"] if part["kind"] == "computer")

    # A project that lives nowhere lives where it is first saved.
    s = computer()
    s.flash("CPU1", "firmware/hello.elf")
    assert elf(s.save(tmp_path / "home" / "board.json")) == "firmware/hello.elf"
    s.step("1ms")
    assert s.part("CPU1")["state"]["status"] != "failed"

    # A copy for somewhere else names the firmware from there, and leaves
    # the project where it is and as it is.
    assert elf(s.save(tmp_path / "copies" / "board.json")) == "../home/firmware/hello.elf"
    assert elf(json.loads((tmp_path / "copies" / "board.json").read_text())) == "../home/firmware/hello.elf"
    assert elf(s.save()) == "firmware/hello.elf"
    assert elf(s.save(tmp_path / "home" / "again.json")) == "firmware/hello.elf"
    s.reset()
    s.step("1ms")
    assert s.part("CPU1")["state"]["status"] != "failed"
    # Either file, loaded, finds it.
    for where in ("home", "copies"):
        loaded = hb.load(tmp_path / where / "board.json")
        loaded.step("1ms")
        state = loaded.part("CPU1")["state"]
        assert "was not found" not in (state.get("message") or ""), state
        assert state["status"] != "failed" or machines.missing() is not None


def test_a_copy_saved_under_a_bare_name_names_the_firmware_from_there(tmp_path, monkeypatch):
    monkeypatch.chdir(tmp_path)
    (tmp_path / "examples" / "firmware").mkdir(parents=True)
    (tmp_path / "examples" / "firmware" / "blink.elf").touch()  # it has to be there, but is never run
    s = computer()
    s.flash("CPU1", "firmware/blink.elf")
    s.save("examples/board.json")  # here it lives from now on,
    s.save("copy.json")  # and this is a copy one directory up
    copy = json.loads((tmp_path / "copy.json").read_text())
    computers = [part for part in copy["parts"] if part["kind"] == "computer"]
    assert [part["firmware"] for part in computers] == [{"elf": "examples/firmware/blink.elf"}]


@pytest.fixture
def started_from(workshop, tmp_path, monkeypatch):
    """Tells which of several files of the same name a computer is started with.

    There is a firmware/prog.elf in each of three directories: "home", "here"
    and "extra". `started_from(s)` starts the computer of a session, and says
    from which of them. The Spike here only tells what it was called with,
    and that gets into the message of a computer that does not start.
    """
    program(workshop.spike, 'echo "called with $*" >&2', "exit 1")
    monkeypatch.delenv("HIGHBALL_FIRMWARE", raising=False)
    files = {name: tmp_path / name / "firmware" / "prog.elf" for name in ("home", "here", "extra")}
    for file in files.values():
        file.parent.mkdir(parents=True)
        file.touch()

    def started_from(s: hb.Session) -> list[str]:
        s.reset()
        s.step("1us")
        _, _, arguments = s.part("CPU1")["state"]["message"].partition("called with ")
        return [name for name, file in files.items() if str(file) in arguments]

    return started_from


def test_a_project_lives_beside_its_file_wherever_the_script_goes(started_from, serve, tmp_path, monkeypatch):
    home, here = tmp_path / "home", tmp_path / "here"

    def flashed() -> hb.Session:
        s = computer()
        s.flash("CPU1", "firmware/prog.elf")
        return s

    (home / "board.json").write_text(json.dumps(flashed().save()))
    for start, file in [
        (tmp_path, "home/board.json"),
        (home, "board.json"),
        (here, pathlib.Path("..", "home", "board.json")),
        (here, home / "board.json"),
    ]:
        monkeypatch.chdir(start)
        loaded, saved, told = hb.load(file), flashed(), flashed()
        saved.save(file)
        told.set_dir(pathlib.Path(file).parent)
        served = hb.attach(serve(file, "--paused"))
        # The script goes on somewhere else, and leaves a copy there. The
        # project stays where it is.
        monkeypatch.chdir(here)
        for how, s in {"loaded": loaded, "saved": saved, "told": told, "served": served}.items():
            s.save("copy.json")
            assert started_from(s) == ["home"], (how, file)

    # It does not move to the place of a project that is refused either. Once
    # its place is forgotten, that is wherever the script is.
    s = hb.load(home / "board.json")
    (here / "refused.json").write_text('{"schema_version": 1, "board": "round", "parts": []}')
    with pytest.raises(hb.HighballError):
        s.load("refused.json")
    assert started_from(s) == ["home"]
    s.set_dir(None)
    monkeypatch.chdir(tmp_path / "extra")
    assert started_from(s) == ["extra"]


def test_firmware_is_looked_for_beside_the_project_then_here_then_where_the_variable_says(
    started_from, tmp_path, monkeypatch
):
    s = computer()
    s.flash("CPU1", "firmware/prog.elf")
    s.set_dir(tmp_path / "home")
    monkeypatch.chdir(tmp_path / "here")
    monkeypatch.setenv("HIGHBALL_FIRMWARE", str(tmp_path / "extra"))
    for name in ("home", "here", "extra"):
        assert started_from(s) == [name]
        (tmp_path / name / "firmware" / "prog.elf").unlink()


def raspberry_pi(firmware: dict | None = None) -> hb.Session:
    """A Raspberry Pi with an LED on GPIO17 and a button from GPIO27 to ground."""
    s = hb.Session()
    s.set_dir(ROOT / "examples")
    s.place("raspberry_pi", at="G5", **({"firmware": firmware} if firmware else {}))
    s.place("resistor", a="J10", b="J27", ohms=330)
    s.place("led", anode="I27", cathode="I29")
    s.wire("J29", "J9", "black")
    s.wire("I11", "A27", "green")
    s.place("button", id="SW1", a="B27", b="B29")
    s.wire("A29", "A11", "black")
    return s


def test_a_raspberry_pi_is_placed_by_its_header_and_powers_the_board():
    s = raspberry_pi()
    pi = s.part("PI1")
    assert pi["kind"] == "raspberry_pi" and len(pi["pins"]) == 40
    # Numbered as the Pi numbers them: 1 and 2 face each other.
    named = {pin["n"]: (pin["name"], pin["hole"]) for pin in pi["pins"]}
    assert named[1] == ("3V3", "G5") and named[2] == ("5V", "C5")
    assert named[11] == ("GPIO17", "G10") and named[40] == ("GPIO21", "C24")
    assert pi["state"] == {"powered": True, "reset": False, "on": True, "status": "blank"}
    # By name and by number; its own supply is on its pins.
    assert [s.read(pin) for pin in ("PI1.5V", "PI1.1", "PI1.GND", "PI1.GND_39", "PI1.GPIO17", "PI1.11")] == [
        "1", "1", "0", "0", "Z", "Z",
    ]
    assert [d["code"] for d in s.diagnostics()] == ["no_firmware"]
    assert "PI1 (Raspberry Pi) has nothing to run" in s.diagnostics()[0]["message"]
    # What it starts in: a kernel with its device tree, or a program.
    s.flash("PI1", kernel="pi_linux/linux/Image", dtb="pi_linux/linux/pi4.dtb", initrd="pi_linux/linux/rootfs.cpio", sd="card.img")
    assert s.part("PI1")["firmware"] == {
        "kernel": "pi_linux/linux/Image", "dtb": "pi_linux/linux/pi4.dtb", "initrd": "pi_linux/linux/rootfs.cpio", "sd": "card.img",
    }
    for wrong in ({"kernel": "Image"}, {"elf": "a.elf", "kernel": "Image", "dtb": "pi4.dtb"}):
        with pytest.raises(hb.HighballError) as refused:
            s.flash("PI1", **wrong)
        assert refused.value.code == "bad_part"
    s.flash("PI1")
    assert "firmware" not in s.part("PI1")


def test_a_raspberry_pi_without_its_qemu_says_what_is_missing(monkeypatch, tmp_path):
    monkeypatch.setenv("HIGHBALL_QEMU", str(tmp_path / "no-such-qemu"))
    s = raspberry_pi({"elf": "firmware/pi/blink.elf"})
    s.step("1ms")
    state = s.part("PI1")["state"]
    assert state["status"] == "failed"
    assert state["message"] == f"HIGHBALL_QEMU is set to {tmp_path / 'no-such-qemu'}, which is not a file"
    assert [d["code"] for d in s.diagnostics()] == ["emulator_failed"]
    # And a file that is not there is said before any QEMU is looked for.
    s.flash("PI1", "firmware/pi/no-such.elf")
    s.step("1ms")
    assert 'the firmware file "firmware/pi/no-such.elf" was not found' in s.part("PI1")["state"]["message"]


@machines.needs_pi
def test_a_raspberry_pi_runs_the_same_way_however_time_is_cut():
    def trace(steps: list[str]) -> tuple:
        s = raspberry_pi({"elf": "firmware/pi/blink.elf"})
        s.watch("PI1.GPIO17", "led")
        s.watch("PI1.GPIO27", "button")
        for n, step in enumerate(steps):
            if n == len(steps) // 2:
                s.press("SW1")
            s.step(step)
        return s.trace(), s.console("PI1"), s.time_ps

    once = trace(["300ms", "300ms"])
    assert trace(["300ms", "300ms"]) == once
    assert trace(["1ms"] * 300 + ["1ms"] * 300) == once
    assert trace(["7ms", "293ms", "123456ns", "299876544ns"]) == once
    # To the nanosecond, by the Pi's own clock: on at 1 ms, and then every
    # quarter of a second, until the button makes it every twentieth.
    led = [(time, level) for time, level in once[0]["led"] if level in "01"]
    assert led[1][1] == "1" and 1_000_000_000 < led[1][0] < 1_001_000_000
    gaps = [b - a for (a, _), (b, _) in zip(led[1:], led[2:])]
    assert len(gaps) == 3, gaps
    assert all(abs(gap - 250_000_000_000) < 200_000 for gap in gaps[:2]), gaps
    assert abs(gaps[2] - 50_000_000_000) < 200_000, gaps
    # The button's pin: pulled up by the Pi, pulled down hard by the press.
    assert [level for _, level in once[0]["button"]][-2:] == ["H", "0"]
    assert once[1] == "blink: LED on GPIO17, button to ground on GPIO27\nslow\nfast\n"


@machines.needs_pi_linux
def test_linux_on_a_raspberry_pi_is_the_same_however_time_is_cut():
    linux = {"kernel": "pi_linux/linux/Image", "dtb": "pi_linux/linux/pi4.dtb", "initrd": "pi_linux/linux/rootfs.cpio"}
    command = "gp 17 1; echo the quick brown fox jumps over the lazy dog"  # more than its serial port takes at once

    def session(booting: list[str], after: list[str]) -> tuple:
        s = raspberry_pi(linux)
        s.watch("PI1.GPIO17", "led")
        for step in booting:
            s.step(step)
        s.type("PI1", command + "\n")
        for step in after:
            s.step(step)
        return s.trace(), s.console("PI1", raw=True), s.time_ps

    once = session(["200ms"], ["100ms"])
    assert "# " + command + "\r\nthe quick brown fox jumps over the lazy dog\r\n~ # " in once[1]
    assert [level for _, level in once[0]["led"]] == ["L", "1"]
    # Every character of the console, and the LED to the picosecond.
    assert session(["200ms"], ["100ms"]) == once
    assert session(["1ms"] * 200, ["250us"] * 400) == once
    assert session(["199999999999ps", "1ps"], ["7ms", "13ms", "123456789ps", "79876543211ps"]) == once


@machines.needs_pi_linux
def test_a_raspberry_pi_starts_again_when_linux_says_reboot():
    linux = {"kernel": "pi_linux/linux/Image", "dtb": "pi_linux/linux/pi4.dtb", "initrd": "pi_linux/linux/rootfs.cpio"}
    s = raspberry_pi(linux)
    s.expect("PI1", "# ", within="2s")
    assert s.part("PI1")["state"]["boot"] == 1
    s.type("PI1", "gp 17 1\n")
    s.expect("PI1", "# ", within="1s")
    assert s.lit("LED1")
    # It lets go of its pins, and comes back up as on the first day.
    s.type("PI1", "reboot -f\n")
    s.expect("PI1", "Linux is up", within="2s")
    state = s.part("PI1")["state"]
    assert (state["status"], state["boot"]) == ("running", 2)
    assert not s.lit("LED1")
    assert s.console("PI1").count("Linux is up") == 1, "the console is that of this start"
    s.expect("PI1", "# ", within="2s")
    s.type("PI1", "gp 17 1\n")
    s.expect("PI1", "# ", within="1s")
    assert s.lit("LED1")
    # What is typed while the clock stands still waits for it.
    s.type("PI1", "gp 17 0\n")
    assert s.lit("LED1")
    s.expect("PI1", "# ", within="1s")
    assert not s.lit("LED1")


def esp32(firmware: dict | None = None) -> hb.Session:
    """An ESP32 with an LED on GPIO2 and a button from GPIO0 to ground. Both
    pins are in the row whose strips lie wholly under its board, so the
    wires from them start there."""
    s = hb.Session()
    s.set_dir(ROOT / "examples")
    s.place("esp32", at="I3", **({"firmware": firmware} if firmware else {}))
    s.wire("D17", "A24", "yellow")
    s.place("resistor", a="B24", b="B28", ohms=330)
    s.place("led", anode="C28", cathode="C30")
    s.wire("A30", "E3", "black")
    s.place("button", id="SW1", a="G25", b="G28")
    s.wire("C16", "H25", "blue")
    s.wire("J28", "J16", "black")
    return s


def test_an_esp32_is_placed_by_its_two_rows_of_pins_and_powers_the_board():
    s = esp32()
    esp = s.part("ESP1")
    assert esp["kind"] == "esp32" and len(esp["pins"]) == 38
    # Numbered round, as a chip's are: along one row from the antenna's end
    # and back along the other. The rows are an inch apart: I and A.
    named = {pin["n"]: (pin["name"], pin["hole"]) for pin in esp["pins"]}
    assert named[1] == ("3V3", "I3") and named[2] == ("EN", "I4") and named[19] == ("5V", "I21")
    assert named[20] == ("CLK", "A21") and named[24] == ("GPIO2", "A17") and named[38] == ("GND_38", "A3")
    assert esp["state"] == {
        "powered": True, "reset": False, "on": True, "status": "blank",
        "buttons": {"en": False, "boot": False},
    }
    # By name and by number; its own supply is on its pins, and it pulls
    # its EN up by itself.
    pins = ("ESP1.3V3", "ESP1.1", "ESP1.5V", "ESP1.GND", "ESP1.GND_38", "ESP1.EN", "ESP1.GPIO2", "ESP1.24")
    assert [s.read(pin) for pin in pins] == ["1", "1", "1", "0", "0", "1", "Z", "Z"]
    assert s.probe("ESP1.EN")["strength"] == "weak"
    assert [d["code"] for d in s.diagnostics()] == ["no_firmware"]
    assert "ESP1 (ESP32) has nothing to run" in s.diagnostics()[0]["message"]
    # What is wired to it is wired with nothing flashed: the LED lights when
    # its pin is driven, and the button pulls its pin to the board's ground.
    s.drive("ESP1.GPIO2", 1)
    s.press("SW1")
    s.settle()
    assert s.lit("LED1") and s.read("ESP1.GPIO0") == "0"
    # The library has what is printed beside each pin on the real board.
    shape = s.library()["esp32"]
    assert (shape["title"], shape["width"], len(shape["pins"])) == ("ESP32-DevKitC V4", 10, 38)
    assert [pin["label"] for pin in shape["pins"][:5]] == ["3V3", "EN", "VP", "VN", "34"]

    # It reaches across the board from four rows only, and says which. Turned
    # round, in row A, it stands in the holes it stood in, with its antenna
    # over those at the other end.
    with pytest.raises(hb.HighballError) as refused:
        s.update("ESP1", at="G3")
    assert refused.value.code == "bad_placement"
    assert "put pin 1 in row I or J, or in row A or B to turn it around" in refused.value.message
    s.update("ESP1", at="A21")
    turned = {pin["n"]: (pin["name"], pin["hole"]) for pin in s.part("ESP1")["pins"]}
    assert turned[1] == ("3V3", "A21") and turned[19] == ("5V", "A3") and turned[20] == ("CLK", "I3")
    under, turned_under = set(esp["wire_only"]), set(s.part("ESP1")["wire_only"])
    assert under - turned_under == {row + column for row in "CDEFG" for column in ("1", "2")}
    assert turned_under - under == {row + column for row in "CDEFG" for column in ("22", "23", "24")}


def test_an_esp32_is_flashed_with_an_image_or_with_a_program_of_its_own():
    s = esp32()
    # The image of its flash, as the tools for it make one. A path will do.
    s.flash("ESP1", image=pathlib.Path("esp32_micropython") / "firmware.bin")
    assert s.part("ESP1")["firmware"] == {"image": "esp32_micropython/firmware.bin"}
    assert s.part("ESP1")["state"]["status"] == "ready"
    # Or a program with nothing under it: the first argument, as it is for
    # the other computers.
    s.flash("ESP1", "firmware/esp32/blink.elf")
    assert s.part("ESP1")["firmware"] == {"elf": "firmware/esp32/blink.elf"}
    # One of the two, and nothing of what a computer with a kernel takes.
    for wrong, why in (
        ({"image": "a.bin", "elf": "b.elf"}, 'an ESP32 starts in an "image" or in an "elf", not in both'),
        ({"kernel": "Image"}, 'has no use for "kernel"'),
        ({"elf": "b.elf", "sd": "card.img"}, 'has no use for "sd"'),
    ):
        with pytest.raises(hb.HighballError) as refused:
            s.flash("ESP1", **wrong)
        assert refused.value.code == "bad_part" and why in refused.value.message, refused.value.message
    assert s.part("ESP1")["firmware"] == {"elf": "firmware/esp32/blink.elf"}, "a refusal changes nothing"
    s.flash("ESP1")
    assert "firmware" not in s.part("ESP1") and s.part("ESP1")["state"]["status"] == "blank"
    # An image is an ESP32's alone.
    for board, id in ((raspberry_pi, "PI1"), (computer, "CPU1")):
        with pytest.raises(hb.HighballError) as refused:
            board().flash(id, image="a.bin")
        assert refused.value.code == "bad_part" and '"image" is for an ESP32' in refused.value.message
    # It is placed with what it runs, as any computer is.
    placed = esp32({"image": "esp32_micropython/firmware.bin"})
    assert placed.part("ESP1")["firmware"] == {"image": "esp32_micropython/firmware.bin"}
    assert placed.part("ESP1")["state"]["status"] == "ready"


@machines.needs_esp32
def test_an_esp32_is_run_and_typed_at_and_started_again():
    # The program says "echo" and sends back what is typed at it. For every
    # byte of that it turns GPIO2 over, and at a full stop it counts them.
    s = esp32()
    s.watch("ESP1.GPIO2", "led")
    s.flash("ESP1", ROOT / "tests" / "firmware" / "esp32" / "echo.elf")
    assert s.part("ESP1")["state"]["status"] == "ready" and s.console("ESP1") == ""
    with pytest.raises(hb.HighballError) as refused:
        s.type("ESP1", "h")
    assert refused.value.code == "not_running" and "ESP1 is not running (ready)" in refused.value.message

    # It runs as soon as time moves. What its ROM has to say comes first.
    s.step("1ms")
    state = s.part("ESP1")["state"]
    assert (state["status"], state["boot"]) == ("running", 1) and s.console("ESP1") == ""
    first = s.expect("ESP1", "echo\n", within="1s")
    assert first.startswith("ets ") and "rst:0x1 (POWERON_RESET)" in first and first.endswith("\necho\n")
    assert s.read("ESP1.GPIO2") == "0" and not s.lit("LED1")

    # Nothing is typed in no time. Then a byte is on the board as it comes.
    s.type("ESP1", "h")
    assert s.console("ESP1") == first and not s.lit("LED1")
    assert s.expect("ESP1", "h", within="5ms", every="100us") == first + "h" and s.lit("LED1")
    s.type("ESP1", "i")
    assert s.expect("ESP1", "i", within="5ms", every="100us") == first + "hi" and not s.lit("LED1")
    s.type("ESP1", ".")
    assert s.expect("ESP1", "done\n", within="5ms") == first + "hi.\ngot 3 bytes\ndone\n"
    assert [level for _, level in s.trace()["led"]] == ["L", "0", "1", "0", "1"]
    # It has no picture, and nothing is wrong with the board.
    assert s.screen("ESP1") is None and s.diagnostics() == []

    # Held in reset by EN it is off: it lets go of its pins, its console is
    # over, and nobody is there to type at.
    s.press("ESP1", "en")
    s.step("1ms")
    assert s.part("ESP1")["state"]["status"] == "off" and s.console("ESP1") == ""
    assert s.read("ESP1.GPIO2") == "Z" and not s.lit("LED1")
    with pytest.raises(hb.HighballError) as refused:
        s.type("ESP1", "h")
    assert refused.value.code == "not_running" and "ESP1 is not running (off)" in refused.value.message
    # Let go, it starts from the beginning, with a console of its own.
    s.release("ESP1", "en")
    assert s.expect("ESP1", "echo\n", within="1s") == first
    state = s.part("ESP1")["state"]
    assert (state["status"], state["boot"]) == ("running", 2)
    s.type("ESP1", "h")
    assert s.expect("ESP1", "h", within="5ms", every="100us") == first + "h" and s.lit("LED1")


def test_the_two_buttons_on_the_board_of_an_esp32_are_pressed_by_name():
    s = esp32()

    def held() -> tuple[bool, bool]:
        buttons = s.part("ESP1")["state"]["buttons"]
        assert list(buttons) == ["en", "boot"]
        return buttons["en"], buttons["boot"]

    # EN holds the ESP32 in reset, and Boot puts GPIO0 at the board's ground.
    s.press("ESP1", "en")
    assert held() == (True, False) and s.read("ESP1.EN") == "0"
    assert s.probe("ESP1.EN")["strength"] == "supply"
    state = s.part("ESP1")["state"]
    assert (state["reset"], state["on"], state["status"]) == (True, False, "off")
    assert [d["code"] for d in s.diagnostics()] == ["in_reset"]
    s.press("ESP1", button="boot")
    assert held() == (True, True) and s.read("ESP1.GPIO0") == "0"
    s.release("ESP1", button="en")
    s.step("1ms")
    assert held() == (False, True) and s.part("ESP1")["state"]["on"]
    s.release("ESP1", "boot")
    assert held() == (False, False) and s.read("ESP1.GPIO0") == "Z"
    # The third way of saying it, as for any button.
    s.set_switch("ESP1", True, "boot")
    assert held() == (False, True)
    s.set_switch("ESP1", closed=False, button="boot")
    assert held() == (False, False)

    # To hold a button is not to change the project, and a reset lets go.
    before = s.save()
    s.press("ESP1", "en")
    s.press("SW1")
    assert s.save() == before
    s.reset()
    assert held() == (False, False) and not s.part("SW1")["state"]["closed"]

    # Which of the two has to be said, and nothing else has a button to name.
    for call, code, why in (
        (lambda: s.press("ESP1"), "bad_request", 'say which one with "button", "en" or "boot"'),
        (lambda: s.release("ESP1"), "bad_request", 'say which one with "button", "en" or "boot"'),
        (lambda: s.set_switch("ESP1", True), "bad_request", 'say which one with "button", "en" or "boot"'),
        (lambda: s.press("ESP1", "rst"), "unknown_button", 'ESP1 has no button "rst" (its buttons: en, boot)'),
        (lambda: s.press("SW1", "en"), "unknown_button", 'SW1 has no button "en": only an ESP32 has buttons'),
        (lambda: s.release("LED1", "boot"), "unknown_button", 'LED1 has no button "boot": only an ESP32'),
    ):
        with pytest.raises(hb.HighballError) as refused:
            call()
        assert refused.value.code == code and why in refused.value.message, refused.value.message
    assert held() == (False, False) and not s.part("SW1")["state"]["closed"]


def test_wires_go_under_the_board_of_an_esp32_and_no_other_lead_does():
    s = esp32()
    # Seven rows of nineteen holes between its two rows of pins, B to H, and
    # under its antenna five rows of the two columns beside pin 1, C to G.
    under = s.part("ESP1")["wire_only"]
    assert len(under) == 143 and (under[0], under[-1]) == ("B3", "H21")
    # A wire goes there by the name of the hole, as the three above did.
    assert [s.part(wire)["from"] for wire in ("W1", "W3")] == ["D17", "C16"]
    assert "D17" in under and "C16" in under and "E3" in under
    # `connect` takes a hole in the open where the pin's strip has one. The
    # strips of the row in A have none: there it takes one under the board.
    assert s.command("connect", a="ESP1.EN", b="T+", dry_run=True)["from"] == "J4"
    assert s.command("connect", a="ESP1.GPIO23", b="T-", dry_run=True)["from"] == "B4"
    wire = s.connect("ESP1.GPIO23", "T-")
    assert s.part(wire)["from"] == "B4" and "B4" in under
    # The end of a wire is moved there as it is moved anywhere.
    s.update(wire, from_="D4")
    assert s.part(wire)["from"] == "D4"
    s.settle()
    assert s.read("ESP1.GPIO23") == "Z"  # T- is a rail with nothing on it: the wire joins, and drives nothing
    assert s.probe("T-")["net"] == s.probe("ESP1.GPIO23")["net"]

    # One lead to a hole, there as everywhere. And no lead but a wire's:
    # not a part's when it is placed, nor when it is moved, nor a chip's.
    before = s.save()
    for call, code, why in (
        (lambda: s.wire("D17", "A27"), "hole_occupied", "W1.from is already there"),
        (
            lambda: s.place("resistor", a="C6", b="A26"),
            "hole_blocked",
            "R2.a cannot go in C6: that hole is under the board of ESP1, where only the end of a wire fits",
        ),
        (lambda: s.update("R1", b="E20"), "hole_blocked", "R1.b cannot go in E20: that hole is under the board of ESP1"),
        (lambda: s.place("74HC00", at="F10"), "hole_blocked", "that hole is under the board of ESP1"),
        (lambda: s.update("R1", b="D2"), "hole_blocked", "R1.b cannot go in D2: that hole is under the antenna of ESP1"),
    ):
        with pytest.raises(hb.HighballError) as refused:
            call()
        assert refused.value.code == code and why in refused.value.message, refused.value.message
    assert s.save() == before


def test_an_esp32_and_the_wires_under_it_are_saved_and_loaded(tmp_path):
    (tmp_path / "home" / "firmware").mkdir(parents=True)
    (tmp_path / "home" / "firmware" / "app.bin").touch()  # it has to be there, but is never run
    (tmp_path / "copies").mkdir()
    s = esp32({"image": "firmware/app.bin"})
    s.set_dir(tmp_path / "home")
    path = tmp_path / "home" / "board.json"
    project = s.save(path)
    # A line of its own, like every part.
    saved = next(json.loads(line.strip(" ,")) for line in path.read_text().splitlines() if '"ESP1"' in line)
    assert saved == {"id": "ESP1", "kind": "esp32", "at": "I3", "firmware": {"image": "firmware/app.bin"}}
    # In a copy for somewhere else the image is named from there, as the
    # other firmware files are.
    copy = s.save(tmp_path / "copies" / "board.json")
    assert copy["parts"][0]["firmware"] == {"image": "../home/firmware/app.bin"}

    # Loaded, it is the same board: the wires are under it where they were,
    # and still join what they joined.
    reopened = hb.load(path)
    assert reopened.save() == project
    assert [reopened.part(wire)["from"] for wire in ("W1", "W3")] == ["D17", "C16"]
    assert reopened.netlist() == s.netlist()
    # (Wiped before any time passes, so that this is a matter of the wires
    # and not of what would run the image.)
    reopened.flash("ESP1")
    reopened.drive("ESP1.GPIO2", 1)
    reopened.settle()
    assert reopened.lit("LED1")

    # A file that has another lead under the board is refused, wherever in
    # the file that part comes.
    resistor = {"id": "R9", "kind": "resistor", "a": "C6", "b": "A26", "ohms": 1000}
    for parts in ([*project["parts"], resistor], [resistor, *project["parts"]]):
        with pytest.raises(hb.HighballError) as refused:
            hb.Session().load({**project, "parts": parts})
        assert refused.value.code == "hole_blocked" and "only the end of a wire fits" in refused.value.message


def test_a_spike_named_wrongly_is_an_error_not_a_reason_to_look_further(monkeypatch, tmp_path):
    # Whatever other Spike there is: what the user says, goes.
    monkeypatch.setenv("HIGHBALL_SPIKE", str(tmp_path / "no-such-spike"))
    s = computer("hello.elf")
    s.step("1ms")
    state = s.part("CPU1")["state"]
    assert state["status"] == "failed"
    assert state["message"] == f"HIGHBALL_SPIKE is set to {tmp_path / 'no-such-spike'}, which is not a file"
    assert [d["code"] for d in s.diagnostics()] == ["emulator_failed", "no_signal"]


@machines.needs_spike
def test_a_spike_of_the_users_own_is_used_in_preference(tmp_path):
    # A Spike of "the user's own": a script that says it was called and
    # then is the real one. Named by HIGHBALL_SPIKE, it is what runs, though
    # the Spike that was built with highball is there as well.
    real = pathlib.Path(machines.spike()).resolve()
    called = tmp_path / "called"
    own = tmp_path / "own" / "bin" / "spike"
    own.parent.mkdir(parents=True)
    own.write_text(f'#!/bin/sh\necho called >> "{called}"\nexec "{real}" "$@"\n')
    own.chmod(0o755)
    script = (
        "import highball as hb\n"
        "s = hb.Session()\n"
        "s.place('power', vcc='T+1', gnd='T-1')\n"
        f"s.place('computer', at='G3', firmware={{'elf': {str(machines.FIRMWARE / 'hello.elf')!r}}})\n"
        "s.connect('CPU1.VCC', 'T+'); s.connect('CPU1.GND', 'T-')\n"
        "s.step('1ms')\n"
        "state = s.part('CPU1')['state']\n"
        "print(state['status'], state.get('message'), repr(s.console('CPU1')))\n"
    )
    environment = dict(
        os.environ,
        HIGHBALL_SPIKE=str(own),
        # Its headers are where the real one's are, not next to the script.
        HIGHBALL_SPIKE_INCLUDE=str(real.parent.parent / "include"),
        HIGHBALL_CACHE=str(tmp_path / "cache"),
    )
    ran = subprocess.run([sys.executable, "-c", script], env=environment, capture_output=True, text=True, timeout=120)
    assert ran.stdout.strip() == "halted its program has ended 'hello from the breadboard\\n'", ran.stdout + ran.stderr
    assert called.read_text() == "called\n"
    # The piece that joins Spike to the board was built for that Spike, where it was told to keep it.
    assert [path.suffix for path in sorted((tmp_path / "cache").iterdir())] == [".cc", ".so"]


@pytest.mark.parametrize(
    "variable, part, board",
    [
        ("HIGHBALL_SPIKE", "CPU1", lambda: computer("hello.elf")),
        ("HIGHBALL_QEMU", "PI1", lambda: raspberry_pi({"elf": "firmware/pi/blink.elf"})),
    ],
    ids=["spike", "qemu"],
)
def test_a_variable_set_to_nothing_names_no_simulator(monkeypatch, variable, part, board):
    # `HIGHBALL_SPIKE= highball serve` is how to do without one's own for once.
    def state() -> dict:
        s = board()
        s.step("1ms")
        return s.part(part)["state"]

    monkeypatch.delenv(variable, raising=False)
    not_set = state()
    monkeypatch.setenv(variable, "")
    assert state() == not_set


@machines.needs_spike
def test_a_computer_runs_where_there_is_no_runtime_directory(tmp_path, monkeypatch):
    # The directory goes when its user logs out, and a server that was left
    # running has the variable still. The one for temporary files will do.
    monkeypatch.setenv("XDG_RUNTIME_DIR", str(tmp_path / "gone"))
    s = computer("hello.elf")
    s.step("1ms")
    assert s.part("CPU1")["state"]["message"] == "its program has ended"
    assert s.console("CPU1") == "hello from the breadboard\n"


def program(path: pathlib.Path, *lines: str) -> pathlib.Path:
    """A shell script, in the place of a real program."""
    path.parent.mkdir(parents=True, exist_ok=True)
    if os.statvfs(path.parent).f_flag & os.ST_NOEXEC:
        pytest.skip(f"no program can be run from {path.parent}")
    path.write_text("\n".join(["#!/bin/sh", *lines, ""]))
    path.chmod(0o755)
    return path


class Workshop:
    """A Spike and a C++ compiler that only look like it, to see what is done around them.

    Before a computer first runs, the piece that joins Spike to the board is
    compiled: the plugin. This compiler makes an empty file of it, which its
    group may write to, and keeps what it was called with. The Spike ends as
    soon as it is started, so no computer gets any further than that.
    """

    def __init__(self, directory: pathlib.Path):
        self.spike = program(directory / "prefix" / "bin" / "spike", "exit 1")
        self.include = directory / "prefix" / "include"
        (self.include / "riscv").mkdir(parents=True)
        (self.include / "riscv" / "abstract_device.h").touch()
        self.cache = directory / "cache"
        self.calls = directory / "calls"
        self.calls.touch()
        self.compiler = program(
            directory / "c++",
            f'echo "$*" >> "{self.calls}"',
            'while [ "$1" != -o ]; do shift || exit; done',
            ': > "$2" && chmod 775 "$2"',
        )

    def compiled(self) -> list[str]:
        """What the compiler was called with, a line for every time."""
        return self.calls.read_text().splitlines()

    def start(self, elf: str | pathlib.Path = "hello.elf") -> dict:
        """The state of a computer that was to start in this Spike."""
        s = computer(elf)
        s.step("1us")
        return s.part("CPU1")["state"]


@pytest.fixture
def workshop(tmp_path, monkeypatch) -> Workshop:
    workshop = Workshop(tmp_path)
    monkeypatch.setenv("HIGHBALL_SPIKE", str(workshop.spike))
    monkeypatch.delenv("HIGHBALL_SPIKE_INCLUDE", raising=False)
    monkeypatch.setenv("HIGHBALL_CACHE", str(workshop.cache))
    monkeypatch.setenv("CXX", str(workshop.compiler))
    return workshop


@pytest.mark.parametrize(
    "environment, place",
    [
        ({"HIGHBALL_CACHE": "own", "XDG_CACHE_HOME": "xdg", "HOME": "home"}, "own"),
        ({"XDG_CACHE_HOME": "xdg", "HOME": "home"}, "xdg/highball"),
        ({"HOME": "home"}, "home/.cache/highball"),
        # Set to nothing is as good as not set.
        ({"HIGHBALL_CACHE": "", "XDG_CACHE_HOME": "", "HOME": "home"}, "home/.cache/highball"),
        # A service or a container may have no home. What one process keeps
        # is still there for the next one of the same user.
        ({"HOME": "", "TMPDIR": "tmp"}, f"tmp/highball-cache-{os.geteuid()}"),
    ],
    ids=["said", "xdg", "home", "empty", "homeless"],
)
def test_the_plugin_is_kept_where_the_environment_says(workshop, tmp_path, monkeypatch, environment, place):
    monkeypatch.chdir(tmp_path)
    (tmp_path / "tmp").mkdir()
    for variable in ("HIGHBALL_CACHE", "XDG_CACHE_HOME", "HOME"):
        monkeypatch.delenv(variable, raising=False)
    for variable, value in environment.items():
        monkeypatch.setenv(variable, str(tmp_path / value) if value else "")
    workshop.start()
    assert [plugin.parent for plugin in tmp_path.rglob("*.so")] == [tmp_path / place]


def test_the_plugin_is_compiled_once_for_each_spike(workshop):
    workshop.start()
    workshop.start()
    assert len(workshop.compiled()) == 1
    # Another Spike, built since and put where the first one was.
    program(workshop.spike, "# This one is newer.", "exit 1")
    workshop.start()
    workshop.start()
    assert len(workshop.compiled()) == 2


def test_a_plugin_that_others_can_have_changed_is_compiled_again(workshop):
    # It is code, and run as the user: so it has to be the user's own.
    workshop.start()
    [plugin] = workshop.cache.glob("*.so")
    plugin.write_text("somebody else's")
    plugin.chmod(0o775)
    workshop.start()
    assert len(workshop.compiled()) == 2 and plugin.read_text() == ""


@pytest.mark.skipif(os.stat("/").st_uid == os.geteuid(), reason="/ is the user's own (root's, or in a container)")
def test_no_plugin_is_kept_in_a_directory_of_somebody_elses(workshop, monkeypatch):
    monkeypatch.setenv("HIGHBALL_CACHE", "/")
    state = workshop.start()
    assert state["status"] == "failed" and "belongs to another user" in state["message"]
    assert workshop.compiled() == []


def test_the_headers_are_next_to_the_spike_that_a_link_leads_to(workshop, tmp_path, monkeypatch):
    # As package managers do it: a directory for all of Spike, and a link to
    # the program from where programs are.
    link = tmp_path / "bin" / "spike"
    link.parent.mkdir()
    link.symlink_to("../prefix/bin/spike")
    monkeypatch.setenv("HIGHBALL_SPIKE", str(link))
    state = workshop.start()
    assert "headers were not found" not in state["message"]
    assert str(workshop.include.resolve()) in workshop.compiled()[0]


@pytest.fixture
def runtime(tmp_path_factory, monkeypatch) -> pathlib.Path:
    """An empty directory for what computers keep in files while they run.

    Not in tmp_path, whose own name is long: one of those files is a socket,
    and the path to a socket has to be shorter than 108 characters.
    """
    directory = tmp_path_factory.mktemp("run")
    if "," in str(directory):
        pytest.skip(f"a simulator takes its options apart at commas, and there is one in {directory}")
    monkeypatch.setenv("XDG_RUNTIME_DIR", str(directory))
    return directory


@pytest.mark.parametrize(
    "spike, elf, why",
    [
        # Spike takes its options apart at commas.
        ("exit 1", "a,b.elf", "a,b.elf: its name has a comma in it"),
        # With what it said itself, if it said anything.
        ("exit 1", "hello.elf", "Spike would not start (exit status: 1)"),
        ("echo 'no such option' >&2; exit 1", "hello.elf", "Spike would not start (exit status: 1):\nno such option"),
        # However it ends, no computer runs in it.
        ("exit 0", "hello.elf", "Spike would not start (exit status: 0)"),
        ("kill -KILL $$", "hello.elf", "Spike would not start (signal: 9"),
    ],
    ids=["comma", "silent", "outspoken", "satisfied", "killed"],
)
def test_a_computer_that_does_not_start_says_why_and_leaves_no_files(workshop, runtime, tmp_path, spike, elf, why):
    program(workshop.spike, spike)
    (tmp_path / elf).write_bytes((machines.FIRMWARE / "hello.elf").read_bytes())
    state = workshop.start(tmp_path / elf)
    assert state["status"] == "failed" and why in state["message"]
    assert list(runtime.iterdir()) == []


@pytest.mark.parametrize(
    "qemu, firmware, why",
    [
        ("exit 1", {"kernel": "blink.elf", "dtb": "blink.c"}, "blink.c is not a device tree to start a Pi with"),
        ("exit 1", {"elf": "blink.elf"}, "QEMU would not start (exit status: 1)"),
        ("exit 0", {"elf": "blink.elf"}, "QEMU would not start (exit status: 0)"),
        # What a QEMU as it is released says to highball's bridge.
        (
            "echo \"'highball-bridge' is not a valid device model name\" >&2; exit 1",
            {"elf": "blink.elf"},
            "third-party/build-qemu.sh",
        ),
    ],
    ids=["tree", "silent", "satisfied", "released"],
)
def test_a_raspberry_pi_that_does_not_start_says_why_and_leaves_no_files(
    runtime, tmp_path, monkeypatch, qemu, firmware, why
):
    monkeypatch.setenv("HIGHBALL_QEMU", str(program(tmp_path / "qemu", qemu)))
    s = raspberry_pi({field: f"firmware/pi/{name}" for field, name in firmware.items()})
    s.step("1us")
    state = s.part("PI1")["state"]
    assert state["status"] == "failed" and why in state["message"]
    assert list(runtime.iterdir()) == []


# As much of a QEMU as it takes: it makes a file for the console, finds the
# board, and says that it has run as far as it was told to. But its bridge is
# of version 1, which is older than this highball.
OLDER_QEMU = r"""
import re, socket, sys

options = "\n".join(sys.argv)
open(re.search("path=([^\n,]+)", options)[1], "w").close()
board = socket.socket(socket.AF_UNIX)
board.connect(re.search("socket=([^\n,]+)", options)[1])
board.sendall(b"hello 1 5000\nt 0 16\n")
for line in board.makefile():
    board.sendall(f"t {line.split()[1]} 16\n".encode())
"""


def test_a_qemu_with_the_bridge_of_an_older_highball_is_refused(runtime, tmp_path, monkeypatch):
    (tmp_path / "qemu.py").write_text(OLDER_QEMU)
    qemu = program(tmp_path / "qemu", f'exec "{sys.executable}" "{tmp_path}/qemu.py" "$@"')
    monkeypatch.setenv("HIGHBALL_QEMU", str(qemu))
    s = raspberry_pi({"elf": "firmware/pi/blink.elf"})
    s.step("1us")
    state = s.part("PI1")["state"]
    assert state["status"] == "failed" and "build it again with third-party/build-qemu.sh" in state["message"]


# Either simulator, up to where it has found the board. There it gives up, as
# the plugin in Spike does where it may not confine the program: it says why
# and hangs up. A greeting may have come before that.
QUITTER = r"""
import re, socket, sys

greeting, options = sys.argv[1], "\n".join(sys.argv[2:])
for console in re.findall("path=([^\n,]+)", options):  # QEMU makes this file, and Spike is given one
    open(console, "w").close()
print("starting", "cannot confine the simulator", sep="\n", file=sys.stderr, flush=True)
board = socket.socket(socket.AF_UNIX)
board.connect(re.search("(?:highball_gpio,|socket=)([^\n,]+)", options)[1])
board.sendall(greeting.encode())
board.shutdown(socket.SHUT_WR)
board.recv(1)  # until the board has hung up as well
"""


@pytest.mark.parametrize(
    "part, board, greeting",
    [
        ("CPU1", lambda: computer("hello.elf"), ""),
        ("PI1", lambda: raspberry_pi({"elf": "firmware/pi/blink.elf"}), ""),
        ("PI1", lambda: raspberry_pi({"elf": "firmware/pi/blink.elf"}), "hello 2 5000\n"),
    ],
    ids=["spike", "qemu", "qemu-after-its-greeting"],
)
def test_a_simulator_that_gives_up_as_it_starts_is_quoted_and_leaves_no_files(
    workshop, runtime, tmp_path, monkeypatch, part, board, greeting
):
    (tmp_path / "quitter.py").write_text(QUITTER)
    program(workshop.spike, f'exec "{sys.executable}" "{tmp_path}/quitter.py" "{greeting}" "$@"')
    monkeypatch.setenv("HIGHBALL_QEMU", str(workshop.spike))  # it will do for either
    s = board()
    s.step("1us")
    state = s.part(part)["state"]
    assert state["status"] == "failed" and "cannot confine the simulator" in state["message"]
    assert list(runtime.iterdir()) == []


@pytest.mark.parametrize("printed, shown", console_text.CASES)
def test_console_text_is_what_a_terminal_would_show(printed, shown):
    assert highball._session._plain(printed) == shown


def test_cleaning_a_long_console_does_not_take_long():
    # A line of backspaces used to be gone over once for every one of them.
    # (They go back to the start of the last row of eighty and rub nothing
    # out: "done" is written over the first four characters of that row.)
    long = "x" * 200_000 + "\b" * 200_000 + "done\n" + "\x1b[0m" * 50_000
    began = time.monotonic()
    assert highball._session._plain(long) == "x" * 199_920 + "done" + "x" * 76 + "\n"
    assert time.monotonic() - began < 2.0


def test_times_are_read_the_way_the_protocol_writes_them():
    ps = highball._session._picoseconds
    assert [ps("20ns"), ps("1.5us"), ps("3ms"), ps("2s"), ps(7), ps("7")] == [20_000, 1_500_000, 3 * 10**9, 2 * 10**12, 7_000, 7_000]
    with pytest.raises(hb.HighballError):
        ps("soon")
