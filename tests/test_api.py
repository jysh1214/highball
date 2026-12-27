"""The Python API, in-process: the same scenario the Rust tests run, but
driven the way a script or an agent would drive it."""

import doctest
import json
import os
import pathlib
import random
import runpy
import subprocess
import sys

import pytest

import highball as hb
import highball._session
import machines
import pcb_rules

ROOT = pathlib.Path(__file__).resolve().parent.parent
example = runpy.run_path(str(ROOT / "examples" / "nand_led.py"))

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
    display = runpy.run_path(str(ROOT / "examples" / "bcd_display.py"))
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
    saved = json.loads((ROOT / "examples" / "bcd_display.json").read_text())
    assert saved == s.save(), "re-run: python examples/bcd_display.py --save examples/bcd_display.json"


# What an example with a computer on it needs before it can check itself.
COMPUTERS = {
    "computer_blink": machines.missing,
    "pin_monitor": machines.missing,
    "computer_shell": machines.missing,
    "linux_board": machines.linux_missing,
}


@pytest.mark.parametrize(
    "name",
    ["sr_latch", "full_adder", "decoder_chaser", "shared_bus", "hex_display", *COMPUTERS],
)
def test_example_builds_checks_itself_and_matches_its_saved_project(name):
    module = runpy.run_path(str(ROOT / "examples" / f"{name}.py"))
    s = hb.Session()
    module["build"](s)
    saved = json.loads((ROOT / "examples" / f"{name}.json").read_text())
    assert saved == s.save(), f"re-run: python examples/{name}.py --save examples/{name}.json"
    # The saved file loads back as the same project.
    assert hb.load(ROOT / "examples" / f"{name}.json").save() == saved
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
]


@pytest.mark.parametrize("name", EXAMPLES)
def test_every_example_makes_a_sound_circuit_board(name):
    s = hb.load(ROOT / "examples" / f"{name}.json")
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
    assert hb.load(ROOT / "examples" / f"{name}.json").pcb() == board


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
    board = hb.load(ROOT / "examples" / "bcd_display.json").pcb()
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


def test_the_checked_in_example_project_is_current(demo):
    saved = json.loads((ROOT / "examples" / "nand_led.json").read_text())
    assert saved == demo.save(), "re-run: python examples/nand_led.py --save examples/nand_led.json"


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


def test_docstring_examples():
    results = doctest.testmod(highball._session)
    assert results.attempted >= 6 and results.failed == 0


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
        "from": 43,
        "next": 48,
        "text": "slow\n",
    }
    # It has a picture, though this program draws nothing: all black.
    picture = s.screen("SCR1")
    assert (picture.width, picture.height, picture.source) == (640, 480, "CPU1")
    assert set(picture.rgba[0::4]) == {0} and set(picture.rgba[3::4]) == {255}

    # Time passes until something is printed, or it gives up and says what was.
    assert s.expect("CPU1", "slow", within="1ms").endswith("slow\n")
    before = s.time_ps
    with pytest.raises(hb.HighballError) as gave_up:
        s.expect("CPU1", "never printed", within="20ms", every="5ms")
    assert gave_up.value.code == "timeout" and "slow" in gave_up.value.message
    assert s.time_ps == before + 20_000_000_000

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
def test_firmware_cannot_reach_the_files_of_this_machine(tmp_path, monkeypatch):
    # Spike, left to itself, passes a program's system calls on to the host:
    # tests/firmware/escape.c asks for a file to be made, one to be removed
    # and a directory to be made, which plain Spike does. Here it must not.
    monkeypatch.chdir(tmp_path)
    (tmp_path / "highball-victim").write_text("still here")
    s = computer()
    s.flash("CPU1", ROOT / "tests" / "firmware" / "escape.elf")
    s.step("5ms")
    assert s.console("CPU1") == "open: refused\nunlink: refused\nmkdir: refused\n"
    state = s.part("CPU1")["state"]
    assert (state["status"], state["exit_code"]) == ("halted", 0)
    assert [path.name for path in tmp_path.iterdir()] == ["highball-victim"]
    assert (tmp_path / "highball-victim").read_text() == "still here"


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


def test_console_text_is_what_a_terminal_would_show():
    plain = highball._session._plain
    assert plain("a\r\nb\n") == "a\nb\n"
    assert plain("\x1b[1;32mgreen\x1b[0m and \x1b[2Jcleared") == "green and cleared"
    assert plain("\x1b]0;title\x07prompt# ") == "prompt# "
    assert plain("progress 10%\rprogress 100%\n") == "progress 100%\n"
    assert plain("typo\b\b\bext\n") == "text\n"
    assert plain("bell\x07 and tab\there") == "bell and tab\there"


def test_times_are_read_the_way_the_protocol_writes_them():
    ps = highball._session._picoseconds
    assert [ps("20ns"), ps("1.5us"), ps("3ms"), ps("2s"), ps(7), ps("7")] == [20_000, 1_500_000, 3 * 10**9, 2 * 10**12, 7_000, 7_000]
    with pytest.raises(hb.HighballError):
        ps("soon")
