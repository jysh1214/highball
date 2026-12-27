"""The Python API, in-process: the same scenario the Rust tests run, but
driven the way a script or an agent would drive it."""

import doctest
import json
import pathlib
import runpy

import pytest

import highball as hb
import highball._session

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


@pytest.mark.parametrize("name", ["sr_latch", "full_adder", "decoder_chaser", "shared_bus", "hex_display"])
def test_example_builds_checks_itself_and_matches_its_saved_project(name):
    module = runpy.run_path(str(ROOT / "examples" / f"{name}.py"))
    s = hb.Session()
    module["build"](s)
    saved = json.loads((ROOT / "examples" / f"{name}.json").read_text())
    assert saved == s.save(), f"re-run: python examples/{name}.py --save examples/{name}.json"
    module["check"](s)  # each example walks through its own behaviour
    # ...and leaves a board with nothing wrong on it.
    assert [d for d in s.diagnostics() if d["severity"] != "info"] == []
    # The saved file loads back as the same project.
    assert hb.load(ROOT / "examples" / f"{name}.json").save() == saved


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
