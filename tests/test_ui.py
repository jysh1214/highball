"""The browser UI, driven for real.

A headless Firefox loads the page from a running server and clicks, drags and
types on it; the checks then read back what the server's session ended up
with (through the same HTTP API an agent would use), or how the page restyled
itself. Skipped when Firefox is not installed.
"""

import json
import pathlib
import shutil
import struct
import time
import xml.etree.ElementTree as ET

import pytest

import console_text
import firefox
import highball as hb
import machines

pytestmark = pytest.mark.skipif(not firefox.available(), reason="needs firefox")

ROOT = pathlib.Path(__file__).resolve().parent.parent


@pytest.fixture(scope="module")
def browser():
    instance = firefox.Firefox(1500, 900)
    yield instance
    instance.close()


class Page:
    """The example board open in the browser, plus an API session on the same server."""

    def __init__(self, browser: firefox.Firefox, url: str, project: pathlib.Path, parts: int = 8) -> None:
        self.browser = browser
        self.session = hb.attach(url)
        self.project = project
        browser.goto(url + "/")
        self.wait(f"window.highball && highball.view && document.querySelectorAll('#board .part').length === {parts}")

    def wait(self, condition: str):
        return self.browser.wait_for(condition)

    def centre(self, selector: str) -> tuple[float, float]:
        x, y = self.browser.js(
            "const r = document.querySelector(arguments[0]).getBoundingClientRect();"
            "return [r.x + r.width / 2, r.y + r.height / 2];",
            selector,
        )
        return x, y

    def hole(self, hole: str) -> tuple[float, float]:
        return self.centre(f"[data-hole='{hole}']")

    def click(self, selector: str) -> None:
        self.browser.click(*self.centre(selector))

    def click_hole(self, hole: str, held: str | None = None) -> None:
        self.browser.click(*self.hole(hole), held=held)

    def mode(self, name: str) -> None:
        self.click(f".modes [data-mode='{name}']")
        self.wait(f"document.querySelector('#board').dataset.mode === '{name}'")

    def style(self, selector: str, prop: str) -> str:
        return self.browser.js(
            "return getComputedStyle(document.querySelector(arguments[0]))[arguments[1]];", selector, prop
        )

    def count(self, selector: str) -> int:
        return self.browser.js("return document.querySelectorAll(arguments[0]).length;", selector)

    def part(self, part_id: str) -> dict:
        return self.session.part(part_id)

    def wait_part(self, part_id: str) -> dict:
        self.wait(f"highball.state.parts.some((part) => part.id === '{part_id}')")
        return self.part(part_id)

    def wait_gone(self, part_id: str) -> None:
        self.wait(f"!highball.state.parts.some((part) => part.id === '{part_id}')")

    def toast(self) -> str:
        return self.wait("document.querySelector('#toasts .toast:last-child')?.textContent")

    def selected(self) -> str | None:
        return self.browser.js("return highball.ui.selected;")


def copy_of(name: str, project: pathlib.Path) -> pathlib.Path:
    """A copy of an example's project, to be served from a directory of the
    test's own. An example names its firmware from where it lives, one
    directory down from `examples/firmware`; the copy names it from where
    it is put, beside a `firmware` of its own."""
    project.write_text(machines.project(name).read_text().replace('"../firmware/', '"firmware/'))
    return project


@pytest.fixture
def page(browser, serve, tmp_path) -> Page:
    project = copy_of("nand_led", tmp_path / "board.json")
    return Page(browser, serve(project), project)


def test_the_board_is_drawn(page):
    assert page.count("#board .hole") == 400
    assert page.count("#board .part") == 8  # U1, PWR1, 2 switches, 3 resistors, LED
    assert page.count("#board .wire") == 5
    assert page.count("#palette .palette-item.chip") == 13
    assert page.browser.js("return document.title;") == "board.json · highball"
    # The clock is running, so the circuit has settled on its own: LED on.
    page.wait("document.querySelector('[data-part=LED1] .led-dome.lit')")
    assert page.count("#diagnostics li.sev-info") == 1
    assert page.count("#diagnostics li.sev-error") == 0


def test_each_mode_brings_its_own_things_forward(page):
    board = "#board"
    assert page.browser.js("return document.querySelector('#board').dataset.mode;") == "component"

    # Component mode: parts are live, wires fade and let clicks through.
    assert page.style(f"{board} .wire", "opacity") == "0.25"
    assert page.style(f"{board} .wire", "pointerEvents") == "none"
    assert page.style(f"{board} .part", "opacity") == "1"
    assert page.style(f"{board} .part", "cursor") == "grab"

    # Wire mode: holes are live and the free ones are outlined; parts fade.
    page.mode("wire")
    assert page.style(f"{board} .part", "opacity") == "0.4"
    assert page.style(f"{board} .part", "pointerEvents") == "none"
    assert page.style(f"{board} .wire", "opacity") == "1"
    assert page.style("[data-hole='A1']", "strokeWidth") == "1.6px"  # free
    assert page.style("[data-hole='F10']", "opacity") == "0.4"  # a chip pin is in it

    # Interact mode: holes show live levels; only buttons and switches react.
    page.mode("interact")
    assert page.style("[data-hole='T+5']", "fill") == "rgb(224, 49, 49)"  # VCC
    assert page.style("[data-hole='T-5']", "fill") == "rgb(28, 126, 214)"  # ground
    assert page.style("[data-part='U1']", "pointerEvents") == "none"
    assert page.style("[data-part='SW1']", "pointerEvents") == "auto"


def test_hovering_a_hole_shows_its_net(page):
    page.mode("wire")
    page.browser.move(*page.hole("C10"))
    # Column 10's upper strip is wired to the + rails, top and bottom.
    page.wait("document.querySelectorAll('#board .hole.same-net').length === 55")
    assert page.browser.js("return document.querySelector('#hover').textContent;") == "C10 · net VCC · 1 (supply)"
    page.browser.move(*page.hole("F12"))
    page.wait("document.querySelectorAll('#board .hole.same-net').length === 5")
    assert page.browser.js("return document.querySelector('#hover').textContent;") == "F12 · U1.1Y · net N9 · 1"


def test_placing_parts_from_the_palette(page):
    page.click("[data-kind='resistor']")
    assert page.count(".palette-item.active") == 1
    page.click_hole("A20")
    page.click_hole("A24")
    resistor = page.wait_part("R4")
    assert (resistor["a"], resistor["b"], resistor["ohms"]) == ("A20", "A24", 1000)
    # The tool is put away after one part, and the new part is selected.
    assert page.browser.js("return highball.ui.tool;") is None
    assert page.selected() == "R4"
    assert page.count("[data-part='R4'].selected") == 1

    # A chip lands with its middle under the pointer and pin 1 in row F.
    page.click("[data-chip='74HC04']")
    page.browser.move(*page.hole("G25"))
    page.wait("document.querySelector('.ghost.valid .ghost-body')")
    page.click_hole("G25")
    chip = page.wait_part("U2")
    assert (chip["chip"], chip["at"]) == ("74HC04", "F22")

    # Shift-click keeps the tool for another part of the same kind.
    page.click("[data-kind='led']")
    page.click_hole("A1")
    page.click_hole("A2", held=firefox.SHIFT)
    page.wait_part("LED2")
    assert page.browser.js("return highball.ui.tool.kind;") == "led"
    page.browser.keys(firefox.ESCAPE)
    assert page.browser.js("return highball.ui.tool;") is None


def test_taken_holes_are_refused_before_and_after_the_click(page):
    before = len(page.session.state()["parts"])
    page.click("[data-kind='led']")
    page.click_hole("J10")  # SW1 has a lead there
    assert "already taken" in page.toast()
    page.click_hole("A1")
    # Hovering the second lead over a taken hole turns the preview red...
    page.browser.move(*page.hole("J11"))
    page.wait("document.querySelector('.ghost.invalid')")
    assert "SW2.b is already there" in page.wait("document.querySelector('#hover.error')?.textContent")
    # ...and clicking anyway is refused by the server.
    page.click_hole("J11")
    page.wait("[...document.querySelectorAll('#toasts .toast.error')].some((t) => t.textContent.includes('SW2.b'))")
    assert len(page.session.state()["parts"]) == before


def test_dragging_moves_parts(page):
    (ax, _), (bx, _) = page.hole("A1"), page.hole("A2")
    pitch = bx - ax

    # The whole chip, two columns to the right. Its wires stay behind.
    x, y = page.centre("[data-part='U1'] .chip-body")
    page.browser.drag((x, y), (x + 2 * pitch, y))
    page.wait("highball.state.parts.find((part) => part.id === 'U1').at === 'F12'")
    assert page.selected() == "U1"

    # One lead of a resistor: grab it by the end.
    page.browser.drag(page.hole("H20"), page.hole("H23"))
    page.wait("highball.state.parts.find((part) => part.id === 'R3').b === 'H23'")
    assert page.part("R3")["a"] == "H12"

    # A two-lead part by its body: both leads move together.
    x, y = page.centre("[data-part='LED1'] .led-dome")
    page.browser.drag((x, y), (x + 3 * pitch, y))
    page.wait("highball.state.parts.find((part) => part.id === 'LED1').anode === 'I23'")
    # (Rail holes come in groups of five: three pitches on from B-17 is B-20.)
    assert page.part("LED1")["cathode"] == "B-20"

    # A drop on a taken spot is refused and the part stays where it was.
    page.session.place("resistor", a="F3", b="F5")
    page.wait("document.querySelector(\"[data-part='R4']\")")
    x, y = page.centre("[data-part='U1'] .chip-body")
    page.browser.drag((x, y), (x - 7 * pitch, y))  # pin 1 would land on R4's lead in F5
    assert page.toast() == "U1.1A cannot go in F5: R4.b is already there"
    assert page.part("U1")["at"] == "F12"

    for _ in range(4):
        page.click("#undo")
    page.wait("highball.state.parts.find((part) => part.id === 'U1').at === 'F10'")
    assert page.part("R3")["b"] == "H20" and page.part("LED1")["anode"] == "I20"


def test_wiring(page):
    page.mode("wire")
    # Two free holes: the wire goes exactly there.
    page.click_hole("C20")
    page.wait("document.querySelector('.ghost .ghost-pin')")
    page.click_hole("C25")
    wire = page.wait_part("W6")
    assert (wire["from"], wire["to"]) == ("C20", "C25")
    assert page.selected() == "W6"

    # From a hole a chip pin sits in: the wire lands on a free hole of the
    # same strip, the one nearest to where it is going.
    page.click_hole("E11")
    page.click_hole("T-10")
    wire = page.wait_part("W7")
    assert (wire["from"], wire["to"], wire["color"]) == ("A11", "T-10", "black")

    # Two nets that are already one: no wire, just a note.
    page.click_hole("E10")
    page.click_hole("B+20")
    assert "already connected (net VCC)" in page.toast()
    assert len([p for p in page.session.state()["parts"] if p["kind"] == "wire"]) == 7

    # Clicking the same hole twice cancels; Escape does too.
    page.click_hole("C1")
    page.click_hole("C1")
    page.click_hole("C2")
    page.browser.keys(firefox.ESCAPE)
    assert page.browser.js("return highball.ui.wireFrom;") is None

    # Select a wire by clicking it; recolor it; Delete removes it.
    (x0, y0), (x1, y1) = page.hole("C20"), page.hole("C25")
    page.browser.click((x0 + x1) / 2, (y0 + y1) / 2)
    page.wait("highball.ui.selected === 'W6'")
    page.click("#selection .swatch[title='purple']")
    page.wait("highball.state.parts.find((part) => part.id === 'W6').color === 'purple'")
    page.browser.keys(firefox.DELETE)
    page.wait_gone("W6")


def test_interacting_with_the_live_circuit(page):
    page.mode("interact")
    lit = "highball.state.parts.find((part) => part.id === 'LED1').state.lit"

    def closed(part_id: str) -> str:
        return f"highball.state.parts.find((part) => part.id === '{part_id}').state.closed"

    page.wait(lit)

    # The two toggle switches work the LED with nothing but clicks: each
    # click flips one and it stays; the LED is out while both are closed.
    page.click("[data-part='SW1'] .button-body")
    page.wait(closed("SW1"))
    assert page.session.lit("LED1")
    page.click("[data-part='SW2'] .button-body")
    page.wait(f"!{lit}")
    # A switch looks like a push button whose cap stays down while closed.
    assert page.count("#board .kind-switch .button-cap.down") == 2
    page.click("[data-part='SW1'] .button-body")
    page.wait(lit)
    assert page.part("SW1")["state"] == {"closed": False}
    assert page.part("SW2")["state"] == {"closed": True}
    page.click("[data-part='SW2'] .button-body")
    page.wait(f"!{closed('SW2')}")

    # Clicking a hole clips a signal onto its strip. With one input driven
    # to 1 that way and the other input's switch closed, the LED goes out.
    page.click_hole("G11")
    page.wait("highball.state.drivers.length === 1")
    assert page.session.state()["drivers"] == [{"hole": "G11", "net": "N8", "kind": "level", "value": "1"}]
    assert page.count("#board .mark.driver.lv-1") == 1
    page.click("[data-part='SW1'] .button-body")
    page.wait(f"!{lit}")
    page.click("[data-part='SW1'] .button-body")
    page.wait(lit)

    # Click again for 0, and once more to let go.
    page.click_hole("G11")
    page.wait("highball.state.drivers[0]?.value === '0'")
    page.click_hole("G11")
    page.wait("highball.state.drivers.length === 0")

    # Shift-click clips on a 1 Hz clock; the Signals panel can remove it.
    page.click_hole("A3", held=firefox.SHIFT)
    page.wait("highball.state.drivers[0]?.kind === 'clock'")
    assert page.session.state()["drivers"][0]["period"] == "1s"
    page.click("#signals button")
    page.wait("highball.state.drivers.length === 0")

    # A push button, unlike a switch, is closed only while the pointer is
    # down on it.
    page.session.place("button", a="A26", b="A29")
    page.wait("document.querySelector(\"[data-part='SW3']\")")
    page.browser.press(*page.centre("[data-part='SW3'] .button-body"))
    page.wait(closed("SW3"))
    page.browser.release()
    page.wait(f"!{closed('SW3')}")

    # Nothing can be moved in this mode.
    x, y = page.centre("[data-part='U1'] .chip-body")
    page.browser.drag((x, y), (x + 60, y))
    assert page.part("U1")["at"] == "F10"


def test_a_display_shows_what_its_segments_are_driven_with(page):
    # From the palette it drops like a wide chip, centred under the pointer.
    page.click("[data-kind='seven_segment']")
    page.browser.move(*page.hole("H26"))
    page.wait("document.querySelector('.ghost.valid .ghost-body')")
    page.click_hole("H26")
    assert page.wait_part("DS1")["at"] == "H24"
    assert page.count("[data-part='DS1'] .segment.on") == 0

    # Ground the common cathode through a resistor and light segments b and c.
    page.session.place("resistor", a="J26", b="B-22", ohms=220)
    page.session.drive("DS1.b", 1)
    page.session.drive("DS1.c", 1)
    page.wait("document.querySelectorAll(\"[data-part='DS1'] .segment.on\").length === 2")
    assert page.part("DS1")["state"]["shows"] == "1"
    panel = page.browser.js("return document.querySelector('#selection').textContent;")
    assert "DS1" in panel and "Shows1" in panel and "Litb c" in panel

    # R turns it around, like a chip; the digit turns with it.
    page.browser.keys("r")
    page.wait("highball.state.parts.find((part) => part.id === 'DS1').at === 'D28'")
    assert page.count("[data-part='DS1'] g[transform^='rotate(180']") == 1


def export_as(page: Page, fmt: str, stem: str = "board") -> bytes:
    """Choose an entry of the Export menu, as a person would, and return the
    file the browser saved: `stem` is the project file's name, board.json."""
    browser = page.browser
    downloads = pathlib.Path(browser.downloads)
    browser.js(
        "const menu = document.querySelector('#export');"
        "menu.value = arguments[0]; menu.dispatchEvent(new Event('change'));",
        fmt,
    )
    target = downloads / f"{stem}.{fmt}"
    deadline = time.monotonic() + 10
    while not target.exists() or target.stat().st_size == 0 or list(downloads.glob("*.part")):
        assert time.monotonic() < deadline, f"{target.name} was not downloaded"
        time.sleep(0.05)
    assert browser.js("return document.querySelector('#export').value;") == ""
    return target.read_bytes()


def test_exporting_a_picture_of_the_board(page):
    def export(fmt: str) -> bytes:
        return export_as(page, fmt)

    # Select a part and stay in Component mode, where wires are dimmed on
    # screen: none of that may end up in the picture.
    page.click("[data-part='U1'] .chip-body")
    page.wait("highball.ui.selected === 'U1'")

    svg = export("svg")
    assert svg.startswith(b'<?xml version="1.0" encoding="UTF-8"?>')
    root = ET.fromstring(svg)
    ns = {"svg": "http://www.w3.org/2000/svg"}
    assert root.tag == "{http://www.w3.org/2000/svg}svg"
    assert (root.get("width"), root.get("height"), root.get("viewBox")) == ("792", "513.6", "0 0 792 513.6")
    # It stands on its own: the drawing rules travel inside it...
    rules = root.find("svg:style", ns).text
    assert ".chip-body" in rules and "--high" in rules
    assert "data-mode" not in rules and "#board" not in rules
    # ...the whole board is there, and what belongs to the editor is not.
    classes = [node.get("class", "") for node in root.iter()]
    assert sum("hole" in c.split() for c in classes) == 400
    assert sum("part" in c.split() for c in classes) == 8
    assert sum("wire" in c.split() for c in classes) == 5
    assert not any("selected" in c.split() for c in classes)
    assert root.get("data-mode") is None and root.get("id") is None
    assert not [node for node in root.iter() if "layer-overlay" in node.get("class", "")]
    # The circuit's state is in the picture: the LED is lit.
    assert any("led-dome" in c and "lit" in c.split() for c in classes)

    png = export("png")
    assert png.startswith(b"\x89PNG\r\n\x1a\n")
    width, height = struct.unpack(">II", png[16:24])
    assert (width, height) == (1584, 1027)  # twice the drawing's size, to stay sharp

    jpeg = export("jpeg")
    assert jpeg.startswith(b"\xff\xd8\xff") and jpeg.endswith(b"\xff\xd9")
    assert "Exported board.jpeg." in page.toast()
    # Exporting changed nothing on the page.
    assert page.selected() == "U1"
    assert page.count("[data-part='U1'].selected") == 1


def test_keyboard_and_toolbar(page):
    browser = page.browser
    for key, mode in [("w", "wire"), ("i", "interact"), ("c", "component")]:
        browser.keys(key)
        page.wait(f"document.querySelector('#board').dataset.mode === '{mode}'")

    # Space pauses and resumes the clock.
    assert page.session.state()["running"] is True
    browser.keys(" ")
    page.wait("highball.state.running === false")
    assert browser.js("return document.querySelector('#run').textContent;") == "Run"
    browser.keys(" ")
    page.wait("highball.state.running === true")

    # Undo / redo, by button and by Ctrl+Z / Ctrl+Shift+Z.
    assert browser.js("return document.querySelector('#undo').disabled;") is True
    page.session.place("led", anode="A1", cathode="A2")
    page.wait("document.querySelector(\"[data-part='LED2']\")")
    browser.keys("z", held=firefox.CONTROL)
    page.wait_gone("LED2")
    page.click("#redo")
    page.wait_part("LED2")

    # R turns the selected chip half a turn, in place.
    page.click("[data-part='U1'] .chip-body")
    page.wait("highball.ui.selected === 'U1'")
    browser.keys("r")
    page.wait("highball.state.parts.find((part) => part.id === 'U1').at === 'E16'")
    pin1 = page.part("U1")["pins"][0]
    assert (pin1["n"], pin1["name"], pin1["hole"]) == (1, "1A", "E16")
    assert page.part("U1")["pins"][7]["hole"] == "F10"  # pin 8 took pin 1's old hole
    browser.keys("r")
    page.wait("highball.state.parts.find((part) => part.id === 'U1').at === 'F10'")

    # Delete removes the selected part; clicking empty board deselects.
    page.click("[data-part='LED2'] .led-dome")
    page.wait("highball.ui.selected === 'LED2'")
    assert "LED2" in browser.js("return document.querySelector('#selection h3').textContent;")
    browser.keys(firefox.DELETE)
    page.wait_gone("LED2")

    # Save writes the file the server was started with.
    page.session.place("resistor", a="A20", b="A24", id="RSAVE")
    page.wait("document.querySelector(\"[data-part='RSAVE']\")")
    page.click("#save")
    assert "Saved to" in page.toast()
    assert '{"id": "RSAVE", "kind": "resistor", "a": "A20", "b": "A24", "ohms": 1000}' in page.project.read_text()


def test_what_an_agent_does_appears_on_screen(page):
    agent = page.session
    agent.place("led", anode="A1", cathode="A2", color="green")
    page.wait("document.querySelector(\"[data-part='LED2']\")")
    agent.drive("A1", 1)
    page.wait("document.querySelector('#board .mark.driver.lv-1')")
    agent.watch("U1.1Y", "y")
    page.wait("document.querySelector('#board .mark.probe')")
    assert "y at F12" in page.browser.js("return document.querySelector('#signals').textContent;")

    # A mistake by the agent shows up as a diagnostic, with the part marked.
    agent.wire("T+20", "T-20")
    page.wait("document.querySelector('#diagnostics li.sev-error')")
    assert "power supply short circuit" in page.browser.js(
        "return document.querySelector('#diagnostics li.sev-error').textContent;"
    )
    assert page.count("[data-part='PWR1'].diag-error") == 1
    agent.undo()
    page.wait("!document.querySelector('#diagnostics li.sev-error')")


def test_the_circuit_board_view(page):
    browser = page.browser
    assert page.style("#pcb", "display") == "none"
    page.click(".views [data-view='pcb']")
    page.wait("highball.pcb && document.querySelectorAll('#pcb .pcb-part').length === 8")
    assert (page.style("#board", "display"), page.style("#pcb", "display")) == ("none", "block")
    assert browser.js("return document.querySelector(\".views [data-view='pcb']\").getAttribute('aria-pressed');") == "true"

    # What is drawn is the board the server laid out: the one a script gets.
    board = page.session.pcb()
    assert browser.js("return highball.pcb;") == board
    assert board["stats"]["unrouted"] == 0
    assert page.count("#pcb .pcb-part") == 8  # wires are not parts of a circuit board
    assert page.count("#pcb .pcb-pad:not(.pcb-via)") == sum(len(part["pads"]) for part in board["parts"]) == 28
    assert page.count("#pcb .pcb-via") == len(board["vias"])
    assert page.count("#pcb .pcb-track") == len({(track["net"], track["layer"]) for track in board["tracks"]})
    assert page.count("#pcb .pcb-rat") == 0
    info = browser.js("return document.querySelector('#pcb-info').textContent;")
    assert f"{board['width']} × {board['height']} mm" in info and "Every net is routed." in info

    # Building is done on the breadboard: its modes and the palette are out
    # of reach here.
    assert browser.js("return [...document.querySelectorAll('.modes button')].every((b) => b.disabled);") is True
    assert page.style("#palette", "pointerEvents") == "none"
    assert page.style("#selection", "display") == "none"
    assert "laid out from the circuit" in browser.js("return document.querySelector('#hint').textContent;")
    browser.keys("w")  # a mode key does nothing
    assert browser.js("return document.querySelector('#board').dataset.mode;") == "component"

    # The circuit is as live here as it is there: the LED is on, and the
    # two switches turn it off.
    page.wait("document.querySelector(\"#pcb [data-part='LED1'] .led-dome.lit\")")
    page.click("#pcb [data-part='SW1'] .button-cap")
    page.wait("document.querySelector(\"#pcb [data-part='SW1'] .button-cap.down\")")
    assert page.session.lit("LED1")
    page.click("#pcb [data-part='SW2'] .button-cap")
    page.wait("document.querySelector(\"#pcb [data-part='LED1'] .led-dome.off\")")
    assert not page.session.lit("LED1")
    # The hole of each pad shows the level on it: the gate's output is 0.
    assert browser.js("return document.querySelector(\"#pcb [data-pad='U1.3']\").nextElementSibling.getAttribute('class');") == "pcb-drill lv-0"
    assert browser.js("return document.querySelector(\"#pcb [data-pad='U1.14']\").nextElementSibling.getAttribute('class');") == "pcb-drill lv-1"
    # Flipping a switch is not a change to the circuit: same board.
    assert browser.js("return highball.pcb;") == board

    # Pointing at copper picks out its net.
    supply = next(net for net in board["nets"] if net["name"] == "VCC")
    browser.move(*page.centre("#pcb [data-pad='U1.14']"))
    page.wait(f"document.querySelectorAll('#pcb .pcb-pad.same-net').length === {len(supply['pads'])}")
    assert page.count("#pcb .pcb-track.same-net") >= 1
    assert browser.js("return document.querySelector('#hover').textContent;") == (
        f"U1.14 · net VCC · 1 (supply) · {len(supply['pads'])} pads · {supply['length']} mm of track"
    )
    browser.move(*page.centre("#status"))
    page.wait("document.querySelectorAll('#pcb .same-net').length === 0")

    # The board follows the circuit: when an agent adds a part it is laid
    # out again, and undoing that brings the very same board back.
    page.session.place("led", anode="A1", cathode="A2")
    page.wait("highball.pcb.stats.parts === 9 && document.querySelectorAll('#pcb .pcb-part').length === 9")
    browser.keys("z", held=firefox.CONTROL)
    page.wait("highball.pcb.stats.parts === 8 && document.querySelectorAll('#pcb .pcb-part').length === 8")
    assert browser.js("return highball.pcb;") == board

    # Back on the breadboard everything is as it was left, switches included.
    browser.keys("b")
    page.wait("document.body.dataset.view === 'breadboard'")
    assert (page.style("#board", "display"), page.style("#pcb", "display")) == ("block", "none")
    assert browser.js("return [...document.querySelectorAll('.modes button')].some((b) => b.disabled);") is False
    assert (page.count("#board .part"), page.count("#board .wire")) == (8, 5)
    assert page.count("#board .kind-switch .button-cap.down") == 2
    assert page.style("#selection", "display") == "block"
    browser.keys("w")
    page.wait("document.querySelector('#board').dataset.mode === 'wire'")
    browser.keys("p")
    page.wait("document.body.dataset.view === 'pcb'")
    assert page.count("#pcb .pcb-part") == 8


def test_exporting_a_picture_of_the_circuit_board(page):
    browser = page.browser
    browser.keys("p")
    page.wait("highball.pcb && document.querySelectorAll('#pcb .pcb-part').length === 8")
    board = page.session.pcb()
    # Point at a net first: the mark it leaves must not be in the picture.
    browser.move(*page.centre("#pcb [data-pad='U1.14']"))
    page.wait("document.querySelector('#pcb .pcb-pad.same-net')")

    svg = export_as(page, "svg", "board-pcb")
    root = ET.fromstring(svg)
    ns = {"svg": "http://www.w3.org/2000/svg"}
    assert root.get("class") == "board pcb" and root.get("id") is None
    width, height = float(root.get("width")), float(root.get("height"))
    scale = 24 / 2.54  # the breadboard's scale: 24 pixels to a tenth of an inch
    assert abs(width - (board["width"] * scale + 24)) < 0.02 and abs(height - (board["height"] * scale + 24)) < 0.02
    rules = root.find("svg:style", ns).text
    assert ".pcb-track" in rules and ".led-dome" in rules and "#pcb" not in rules
    classes = [node.get("class", "") for node in root.iter()]
    assert sum("pcb-part" in c.split() for c in classes) == 8
    assert sum("pcb-track" in c.split() for c in classes) == len({(t["net"], t["layer"]) for t in board["tracks"]})
    assert any("led-dome" in c and "lit" in c.split() for c in classes)
    # Nothing of the viewer: no hover mark, no pointer targets.
    assert not any("same-net" in c.split() or "pcb-hit" in c.split() for c in classes)

    png = export_as(page, "png", "board-pcb")
    assert png.startswith(b"\x89PNG\r\n\x1a\n")
    assert struct.unpack(">II", png[16:24]) == (round(width * 2), round(height * 2))
    assert "Exported board-pcb.png." in page.toast()


# ------------------------------------------------------------ computers


@pytest.fixture
def empty(browser, serve, tmp_path) -> Page:
    """An empty board, with a supply on its top rails."""
    project = tmp_path / "board.json"
    page = Page(browser, serve(project, "--new"), project, parts=0)
    page.session.place("power", vcc="T+1", gnd="T-1")
    page.wait_part("PWR1")
    return page


def layout_of(page: Page) -> str:
    return page.browser.js("return document.body.dataset.layout;")


def shown(page: Page, selector: str) -> bool:
    """Whether an element takes up room on the page."""
    return page.browser.js("return document.querySelector(arguments[0]).getClientRects().length > 0;", selector)


def test_placing_a_computer_and_a_screen(empty):
    page, browser = empty, empty.browser
    assert page.count(".palette-item[data-kind='computer']") == 1

    # A computer drops across the centre channel like a wide chip.
    page.click(".palette-item[data-kind='computer']")
    browser.move(*page.hole("G14"))
    page.wait("document.querySelector('.ghost.valid .ghost-body')")
    page.click_hole("G14")
    computer = page.wait_part("CPU1")
    assert computer["at"] == "G10" and len(computer["pins"]) == 20
    assert computer["state"]["status"] == "off"
    page.wait("document.querySelector(\"[data-part='CPU1'] .computer-body\")")
    assert page.count("[data-part='CPU1'] .computer-pin") == 20
    assert page.browser.js("return [...document.querySelectorAll(\"[data-part='CPU1'] .computer-pin-name\")].map((n) => n.textContent).join(' ');") == (
        "0 1 2 3 4 5 6 7 VID GND 8 9 10 11 12 13 14 15 RST VCC"
    )

    # A screen is three pins in a row, wherever it is dropped; its panel
    # hangs off the nearer edge, and the drawing makes room for it.
    assert browser.js("return document.querySelector('#board').getAttribute('viewBox');").startswith("0 0 ")
    page.click(".palette-item[data-kind='screen']")
    browser.move(*page.hole("B27"))
    page.wait("document.querySelector('.ghost.valid .ghost-body')")
    page.click_hole("B27")
    screen = page.wait_part("SCR1")
    assert [pin["hole"] for pin in screen["pins"]] == ["B26", "B27", "B28"]
    page.wait("document.querySelector(\"[data-part='SCR1'] .screen-panel\")")
    box = browser.js("return document.querySelector('#board').getAttribute('viewBox');")
    assert box.startswith("0 -") and float(box.split()[1]) < -200
    assert browser.js("return document.querySelector(\"[data-part='SCR1'] .screen-words\").textContent;") == "no power"
    panel_y = page.centre("[data-part='SCR1'] .screen-frame")[1]
    assert panel_y < page.hole("T+1")[1], "above the top rail"
    # Too near the right edge, the pins are kept on the board.
    page.session.remove("SCR1")
    page.wait_gone("SCR1")
    page.click(".palette-item[data-kind='screen']")
    page.click_hole("J30")
    assert [pin["hole"] for pin in page.wait_part("SCR1")["pins"]] == ["J28", "J29", "J30"]
    page.wait("document.querySelector('#board').getAttribute('viewBox').startsWith('0 0 ')")
    assert page.centre("[data-part='SCR1'] .screen-frame")[1] > page.hole("B-1")[1], "below the bottom rail"

    # Dragging its pins moves it, to another row too.
    browser.drag(page.hole("J29"), page.hole("B6"))
    page.wait("highball.state.parts.find((part) => part.id === 'SCR1').at === 'B5'")
    page.wait("document.querySelector('#board').getAttribute('viewBox').startsWith('0 -')")

    # R turns the computer round; a screen has no way round to be turned.
    page.click("[data-part='CPU1'] .computer-chip")
    page.wait("highball.ui.selected === 'CPU1'")
    browser.keys("r")
    page.wait("highball.state.parts.find((part) => part.id === 'CPU1').at === 'C19'")
    browser.keys("r")
    page.wait("highball.state.parts.find((part) => part.id === 'CPU1').at === 'G10'")

    # What it runs is typed into its panel and flashed.
    assert page.count("#selection input.firmware") == 4
    browser.js(
        "const field = document.querySelector(\"#selection input[data-field='elf']\");"
        "field.focus(); field.value = 'firmware/blink.elf';"
    )
    # The state is pushed while the field has the focus; the typing stays.
    page.session.place("led", anode="A1", cathode="A2")
    page.wait_part("LED1")
    assert browser.js("return document.querySelector(\"#selection input[data-field='elf']\").value;") == "firmware/blink.elf"
    page.click("#selection button.flash")
    assert "Flashed CPU1" in page.toast()
    assert page.part("CPU1")["firmware"] == {"elf": "firmware/blink.elf"}
    page.wait("document.querySelector(\"#selection input[data-field='elf']\").value === 'firmware/blink.elf'")

    # On the circuit board: a socket for the module, a header for the screen.
    browser.keys("p")
    page.wait("document.querySelector('#pcb .pcb-part.kind-computer') && document.querySelector('#pcb .pcb-part.kind-screen')")
    assert {part["footprint"] for part in browser.js("return highball.pcb.parts;") if part["kind"] in ("computer", "screen")} == {
        "DIP-20W",
        "header-1x3",
    }
    browser.keys("b")


def test_the_three_layouts(empty):
    page, browser = empty, empty.browser
    assert layout_of(page) == "board"
    assert shown(page, "#stage") and shown(page, "#inspector") and not shown(page, "#console")

    page.click(".layouts [data-layout='split']")
    page.wait("document.body.dataset.layout === 'split'")
    assert shown(page, "#stage") and shown(page, "#palette") and shown(page, "#console") and not shown(page, "#inspector")
    assert browser.js("return document.querySelector('.layouts [aria-pressed=\"true\"]').dataset.layout;") == "split"
    # The board is on the left, the console on the right, and the board is still the board.
    assert page.centre("#stage")[0] < page.centre("#console")[0]
    assert "no computer" in browser.js("return document.querySelector('#console-status').textContent;")
    page.click("[data-kind='led']")
    page.click_hole("A10")
    page.click_hole("A12")
    page.wait_part("LED1")

    browser.keys("3")
    page.wait("document.body.dataset.layout === 'console'")
    assert shown(page, "#console") and not shown(page, "#stage") and not shown(page, "#palette")
    assert "Put a computer and a screen on the board" in browser.js("return document.querySelector('#console-words').textContent;")
    # The keys that edit the board are for when the board is there.
    browser.keys("w")
    assert browser.js("return highball.ui.mode;") == "component"
    browser.keys(firefox.ESCAPE)
    page.wait("document.body.dataset.layout === 'board'")
    browser.keys("2")
    page.wait("document.body.dataset.layout === 'split'")
    browser.keys("1")
    page.wait("document.body.dataset.layout === 'board'")


@pytest.fixture
def monitor(browser, serve, tmp_path) -> Page:
    """The pin_monitor example: a computer that draws on a screen."""
    shutil.copytree(machines.FIRMWARE, tmp_path / "firmware")
    project = copy_of("pin_monitor", tmp_path / "monitor.json")
    return Page(browser, serve(project), project, parts=7)


def canvas_pixel(page: Page, x: int, y: int) -> list[int]:
    return page.browser.js(
        "const canvas = document.querySelector('#console-canvas');"
        "return [...canvas.getContext('2d').getImageData(arguments[0], arguments[1], 1, 1).data];",
        x,
        y,
    )


@machines.needs_spike
def test_a_double_click_on_the_screen_opens_the_console(monitor):
    page, browser = monitor, monitor.browser
    # The screen on the board shows what the program draws.
    page.wait("document.querySelector(\"#board [data-part='SCR1'] .screen-picture\")?.getAttribute('href')?.startsWith('data:image/png')")
    assert page.count("[data-part='CPU1'] .computer-lamp.running") == 1

    browser.double_click(*page.centre("[data-part='SCR1'] .screen-glass"))
    page.wait("document.body.dataset.layout === 'console'")
    page.wait("!document.querySelector('#console-canvas').hidden")
    assert canvas_pixel(page, 40, 100) == [255, 255, 255, 255]
    assert canvas_pixel(page, 440, 100) == [255, 0, 0, 255]
    assert browser.js("return document.querySelector('#console-status').textContent;") == "CPU1: running"
    assert browser.js("return document.querySelector('#console-screen-name').textContent;") == "SCR1, showing CPU1"
    page.wait("document.querySelector('#console-text').textContent.includes('paint: color bars')")
    # Opened like this, the console has the keyboard.
    assert browser.js("return highball.console;") == {
        "screen": "SCR1",
        "computer": "CPU1",
        "text": "paint: color bars, and a lamp for each pin\n",
        "typing": True,
        "typed": "CPU1",
    }

    # Side by side, the board is live and the console follows it: close the
    # switch on GP2, and the lamp for pin 2 goes out on the big screen too.
    lamp = (24 + 2 * 38 + 15, 315)
    assert canvas_pixel(page, *lamp) == [60, 220, 90, 255]
    browser.keys("2")  # a key for the computer now, not for the page
    assert layout_of(page) == "console"
    page.click(".layouts [data-layout='split']")
    page.wait("document.body.dataset.layout === 'split' && !highball.console.typing")
    page.mode("interact")
    page.click("[data-part='SW2'] .button-cap")
    page.wait("highball.state.parts.find((part) => part.id === 'SW2').state.closed")
    page.wait(
        "(() => { const d = document.querySelector('#console-canvas').getContext('2d')"
        f".getImageData({lamp[0]}, {lamp[1]}, 1, 1).data; return d[0] === 40 && d[1] === 44; }})()"
    )
    # In Interact mode too, the screen is there to be double-clicked.
    browser.keys("1")
    page.wait("document.body.dataset.layout === 'board'")
    browser.double_click(*page.centre("[data-part='SCR1'] .screen-glass"))
    page.wait("document.body.dataset.layout === 'console'")
    assert page.session.state()["drivers"] == [], "and that is not a click on a hole"

    # Without its video wire the screen says so, and the serial port stays.
    wire = next(part["id"] for part in page.session.state()["parts"] if part.get("to") == "C24")
    page.session.remove(wire)
    page.wait("document.querySelector('#console-canvas').hidden")
    assert browser.js("return document.querySelector('#console-words').textContent;") == "SCR1 has no signal."
    assert "paint: color bars" in browser.js("return document.querySelector('#console-text').textContent;")
    page.click(".layouts [data-layout='board']")
    page.wait("document.body.dataset.layout === 'board'")
    page.wait("document.querySelector(\"#board [data-part='SCR1'] .screen-words\")?.textContent === 'no signal'")

    # The console of a computer opens from its panel as well.
    page.session.undo()
    page.mode("component")
    page.click("[data-part='CPU1'] .computer-chip")
    page.wait("highball.ui.selected === 'CPU1'")
    assert "running" in browser.js("return document.querySelector('#selection .fields').textContent;")
    page.click("#selection button.open-console")
    page.wait("document.body.dataset.layout === 'console' && !document.querySelector('#console-canvas').hidden")


@machines.needs_spike
def test_an_exported_board_shows_what_is_on_its_screen(monitor):
    page = monitor
    page.wait("document.querySelector(\"#board [data-part='SCR1'] .screen-picture\")?.getAttribute('href')?.startsWith('data:image/png')")
    # Named after the project file, monitor.json.
    svg = export_as(page, "svg", "monitor").decode()
    root = ET.fromstring(svg)
    pictures = [node for node in root.iter("{http://www.w3.org/2000/svg}image")]
    assert len(pictures) == 1 and pictures[0].get("href").startswith("data:image/png;base64,")
    # The drawing reaches up to take the panel in.
    assert float(root.get("viewBox").split()[1]) < -200
    png = export_as(page, "png", "monitor")
    assert png[:8] == b"\x89PNG\r\n\x1a\n"
    width, height = struct.unpack(">II", png[16:24])
    assert height > 1200, f"{width}x{height}: board and screen, at twice the size"

    # A JPEG has a white page behind all of it: behind the part of the
    # drawing that is above the board, where the screen is, as well.
    corners = page.browser.js_async(
        "const blob = await highball.exportBoard('jpeg');"
        "const picture = await createImageBitmap(blob);"
        "const canvas = document.createElement('canvas');"
        "[canvas.width, canvas.height] = [picture.width, picture.height];"
        "const context = canvas.getContext('2d');"
        "context.drawImage(picture, 0, 0);"
        "const at = (x, y) => [...context.getImageData(x, y, 1, 1).data].slice(0, 3);"
        "const [right, bottom] = [picture.width - 4, picture.height - 4];"
        "return [[picture.width, picture.height], at(3, 3), at(right, 3), at(3, bottom), at(right, bottom)];"
    )
    assert corners[0] == [width, height]
    assert all(min(corner) > 245 for corner in corners[1:]), corners


@pytest.fixture
def shell(browser, serve, tmp_path) -> Page:
    """The computer_shell example: a computer that takes typed commands."""
    shutil.copytree(machines.FIRMWARE, tmp_path / "firmware")
    project = copy_of("computer_shell", tmp_path / "shell.json")
    return Page(browser, serve(project), project, parts=7)


def serial(page: Page) -> str:
    return page.browser.js("return document.querySelector('#console-text').textContent;")


def hint(page: Page) -> str:
    return page.browser.js("return document.querySelector('#console-hint').textContent;")


@machines.needs_spike
def test_typing_at_the_console(shell):
    page, browser = shell, shell.browser
    page.wait("highball.state.parts.find((part) => part.id === 'CPU1').state.status === 'running'")
    page.click(".layouts [data-layout='split']")
    page.wait("document.querySelector('#console-text').textContent.endsWith('> ')")
    # Beside the board, the console waits to be clicked.
    assert browser.js("return highball.console.typing;") is False
    assert hint(page) == "Click the console to type at CPU1."
    assert page.count("#console.typing") == 0

    page.click("#console-text")
    page.wait("highball.console.typing")
    assert page.count("#console.typing") == 1
    assert hint(page) == "Keys go to CPU1. Click outside the console to have them back."

    # What is typed goes to the computer, which echoes it and does it.
    browser.keys(*"on 0", firefox.ENTER)
    page.wait("document.querySelector('#console-text').textContent.endsWith('> on 0\\nGP0 drives 1\\n> ')")
    page.wait("highball.state.parts.find((part) => part.id === 'LED_0').state.lit")
    # Letters and digits that are shortcuts of the page are not, meanwhile:
    # no PCB view for the p, no Interact mode for the i, no layout for the 1.
    browser.keys(*"in 1", firefox.ENTER, *"pins", firefox.ENTER)
    page.wait("document.querySelector('#console-text').textContent.endsWith('GP0 to GP15: 1100000000000000\\n> ')")
    assert browser.js("return [highball.ui.view, highball.ui.mode, highball.ui.layout];") == ["breadboard", "component", "split"]
    assert page.session.state()["running"] is True, "and the space did not stop the clock"

    # Backspace rubs out, on the computer's side and on the page.
    browser.keys(*"ofx", firefox.BACKSPACE, *"f 0", firefox.ENTER)
    page.wait("document.querySelector('#console-text').textContent.endsWith('> off 0\\nGP0 drives 0\\n> ')")
    page.wait("!highball.state.parts.find((part) => part.id === 'LED_0').state.lit")
    # Escape is the computer's too (it has no use for it), not a way out.
    browser.keys(firefox.ESCAPE)
    assert layout_of(page) == "split" and browser.js("return highball.console.typing;") is True

    # Pasted text is typed, a line at a time.
    browser.js(
        "const field = document.querySelector('#console-keys');"
        "field.value = 'on 8\\nread 1\\n'; field.dispatchEvent(new InputEvent('input'));"
    )
    page.wait("document.querySelector('#console-text').textContent.endsWith('> on 8\\nGP8 drives 1\\n> read 1\\nGP1 reads 1\\n> ')")
    page.wait("highball.state.parts.find((part) => part.id === 'LED_8').state.lit")

    # A click on the board gives the keys back to the page.
    page.click_hole("A28")
    page.wait("!highball.console.typing")
    assert hint(page) == "Click the console to type at CPU1."
    before = serial(page)
    browser.keys("w")
    page.wait("document.querySelector('#board').dataset.mode === 'wire'")
    browser.keys("c")
    assert serial(page) == before

    # The console alone takes the keyboard at once, however it was reached.
    browser.keys("3")
    page.wait("document.body.dataset.layout === 'console' && highball.console.typing")
    browser.keys(*"off 8", firefox.ENTER)
    page.wait("!highball.state.parts.find((part) => part.id === 'LED_8').state.lit")
    assert "No screen is wired to the VIDEO pin of CPU1." in browser.js("return document.querySelector('#console-words').textContent;")

    # With the clock stopped, what is typed waits, and the hint says so.
    page.session.pause()
    page.wait("document.querySelector('#console-hint').textContent.startsWith('The clock is paused')")
    browser.keys(*"on 0", firefox.ENTER)
    assert not page.part("LED_0")["state"]["lit"]
    page.session.run()
    page.wait("highball.state.parts.find((part) => part.id === 'LED_0').state.lit")

    # A computer that stops is no longer listening. The keys stay where
    # they are all the same, and go nowhere: the rest of what was being
    # typed must not turn into shortcuts of the page, where a Backspace
    # removes the selected part and the space bar stops the clock.
    browser.js("highball.ui.selected = 'LED_0';")
    page.session.flash("CPU1", "firmware/hello.elf")
    page.wait("highball.state.parts.find((part) => part.id === 'CPU1').state.status === 'halted'")
    gone_deaf = "CPU1 is not running: what you type goes nowhere. Press Esc to have the keys back."
    page.wait(f"document.querySelector('#console-hint').textContent === '{gone_deaf}'")
    assert browser.js("return [highball.console.typing, highball.console.typed];") == [True, None]
    browser.keys(*"off 0", firefox.BACKSPACE, " ", "p", "1", firefox.DELETE)
    time.sleep(0.3)
    state = page.session.state()
    assert state["running"] is True and [part["id"] for part in state["parts"]].count("LED_0") == 1
    assert browser.js("return [highball.ui.view, highball.ui.layout, highball.console.typing];") == ["breadboard", "console", True]
    # With nobody listening, Escape is the way out; and then the way back.
    browser.keys(firefox.ESCAPE)
    page.wait("!highball.console.typing")
    assert layout_of(page) == "console"
    assert hint(page) == "CPU1 is not running: there is nothing to type at."
    page.click("#console-text")
    assert browser.js("return highball.console.typing;") is False
    browser.keys(firefox.ESCAPE)
    page.wait("document.body.dataset.layout === 'board'")

    # It starts again, and is typed at again: but only when asked.
    page.session.flash("CPU1", "firmware/shell.elf")
    page.wait("highball.state.parts.find((part) => part.id === 'CPU1').state.status === 'running'")
    browser.keys("3")
    page.wait("document.body.dataset.layout === 'console' && highball.console.typed === 'CPU1'")
    browser.keys(*"on 8", firefox.ENTER)
    page.wait("highball.state.parts.find((part) => part.id === 'LED_8').state.lit")


@machines.needs_spike
def test_the_console_starts_over_when_the_computer_does(shell):
    page, browser = shell, shell.browser
    page.wait("highball.state.parts.find((part) => part.id === 'CPU1').state.status === 'running'")
    page.click(".layouts [data-layout='split']")
    page.wait("document.querySelector('#console-text').textContent.endsWith('> ')")
    banner = serial(page)
    assert banner.startswith("shell: type a command") and banner.count("> ") == 1
    page.click("#console-text")
    page.wait("highball.console.typing")
    browser.keys(*"on 0", firefox.ENTER)
    page.wait("document.querySelector('#console-text').textContent.endsWith('GP0 drives 1\\n> ')")

    # A script starts the board over. Time is at zero again and the
    # computer starts at the very moment it did before: another start all
    # the same, with a console of its own, of which none is to be missing
    # and into which none of the old one is to be mixed.
    showing_only_the_banner = f"document.querySelector('#console-text').textContent === {json.dumps(banner)}"
    page.session.reset()
    page.wait("highball.state.parts.find((part) => part.id === 'CPU1').state.boot === 2")
    page.wait(showing_only_the_banner)
    assert not page.part("LED_0")["state"]["lit"]

    # And by reflashing: the same, without time going back.
    browser.keys(*"on 8", firefox.ENTER)
    page.wait("document.querySelector('#console-text').textContent.endsWith('GP8 drives 1\\n> ')")
    page.session.flash("CPU1", "firmware/shell.elf")
    page.wait("highball.state.parts.find((part) => part.id === 'CPU1').state.boot === 3")
    page.wait(showing_only_the_banner)
    assert not page.part("LED_8")["state"]["lit"]


@machines.needs_spike
def test_a_double_click_on_a_computer_opens_its_console_in_every_mode(shell):
    page, browser = shell, shell.browser
    page.wait("highball.state.parts.find((part) => part.id === 'CPU1').state.status === 'running'")
    untouched = page.session.save()

    def quiet() -> None:
        # Nothing was clipped onto a hole under the module, no wire was
        # begun, nothing moved, and the computer runs on.
        state = page.session.state()
        assert state["drivers"] == [], state["drivers"]
        assert page.session.save() == untouched
        assert page.part("CPU1")["state"]["status"] == "running"
        assert browser.js("return [highball.ui.wireFrom, highball.ui.drag, highball.ui.tool];") == [None, None, None]

    for mode in ("interact", "wire", "component"):
        page.mode(mode)
        # Over the column of its reset pin, of all places.
        x, y = page.centre("[data-part='CPU1'] .computer-chip")
        hx, hy = page.hole("E4")
        browser.double_click(hx, hy)
        page.wait("document.body.dataset.layout === 'console'")
        assert browser.js("return highball.console.computer;") == "CPU1"
        quiet()
        page.click(".layouts [data-layout='board']")
        page.wait("document.body.dataset.layout === 'board'")
        browser.double_click(x, y)
        page.wait("document.body.dataset.layout === 'console'")
        quiet()
        page.click(".layouts [data-layout='board']")
        page.wait("document.body.dataset.layout === 'board'")

    # One click on it, live, is a click on the module and on nothing below.
    page.mode("interact")
    browser.click(*page.hole("E4"))
    time.sleep(0.25)
    quiet()
    assert layout_of(page) == "board"
    # The holes beside it are the board's as ever.
    page.click_hole("A28")
    page.wait("highball.state.drivers.length === 1")
    page.click_hole("A28")
    page.wait("highball.state.drivers[0]?.value === '0'")
    page.click_hole("A28")
    page.wait("highball.state.drivers.length === 0")

    # On the circuit board, anywhere in its socket: not only on the line
    # around it.
    browser.keys("p")
    page.wait("document.body.dataset.view === 'pcb' && document.querySelector(\"#pcb [data-part='CPU1'] rect.silk\")")
    left, top, width, height = browser.js(
        "const box = document.querySelector(\"#pcb [data-part='CPU1'] rect.silk\").getBoundingClientRect();"
        "return [box.x, box.y, box.width, box.height];"
    )
    browser.double_click(left + width * 0.3, top + height * 0.3)
    page.wait("document.body.dataset.layout === 'console'")
    assert browser.js("return highball.console.computer;") == "CPU1"
    quiet()


@machines.needs_spike
def test_the_firmware_form_outlasts_what_happens_around_it(shell):
    page, browser = shell, shell.browser
    page.wait("highball.state.parts.find((part) => part.id === 'CPU1').state.status === 'running'")
    page.mode("component")
    page.click("[data-part='CPU1'] .computer-chip")
    page.wait("highball.ui.selected === 'CPU1' && document.querySelector('#selection input.firmware')")
    program = "#selection input.firmware[data-field='elf']"
    read = (
        "const field = document.querySelector(arguments[0]);"
        "const button = document.querySelector('#selection button.flash');"
        "return [field.value, field.dataset.mark ?? null, button.dataset.mark ?? null];"
    )
    assert browser.js(read, program) == ["firmware/shell.elf", None, None]

    # Another program is typed in...
    browser.js(
        "const field = document.querySelector(arguments[0]);"
        "field.focus(); field.value = 'firmware/hello.elf'; field.dataset.mark = 'same';"
        "document.querySelector('#selection button.flash').dataset.mark = 'same';",
        program,
    )
    # ...and the mouse goes down on the button, which takes the keyboard
    # from the field. Before it comes up again the board changes, as it
    # does several times a second while a computer runs. The form is the
    # very same form after that: with what was typed, and with the button
    # that is being pressed.
    browser.press(*page.centre("#selection button.flash"))
    for change in (page.session.pause, page.session.run):
        version = browser.js("return highball.state.version;")
        running = browser.js("return highball.state.running;")
        change()
        page.wait(f"highball.state.running !== {str(running).lower()}")
        assert browser.js("return highball.state.version;") == version
    page.session.set_switch("SW1", True)
    page.wait("highball.state.parts.find((part) => part.id === 'SW1').state.closed")
    assert browser.js(read, program) == ["firmware/hello.elf", "same", "same"]
    browser.release()

    # So the press lands, and the computer is flashed with what was typed.
    page.wait("highball.state.parts.find((part) => part.id === 'CPU1').firmware.elf === 'firmware/hello.elf'")
    assert "Flashed CPU1" in page.toast()
    page.wait("highball.state.parts.find((part) => part.id === 'CPU1').state.status === 'halted'")
    # The form now is one of what the computer has: a new one.
    page.wait("document.querySelector('#selection .fields').textContent.includes('stopped')")
    assert browser.js(read, program) == ["firmware/hello.elf", None, None]

    # What is typed and not flashed stays through a redraw too, without
    # the keyboard being anywhere near it...
    browser.js(
        "const field = document.querySelector(arguments[0]); field.value = 'firmware/blink.elf'; field.blur();",
        program,
    )
    page.session.set_switch("SW1", False)
    page.wait("!highball.state.parts.find((part) => part.id === 'SW1').state.closed")
    assert browser.js(read, program)[0] == "firmware/blink.elf"
    # ...and is forgotten when the selection moves on.
    page.click("[data-part='SW1']")
    page.wait("highball.ui.selected === 'SW1'")
    assert page.count("#selection .firmware-form") == 0
    page.click("[data-part='CPU1'] .computer-chip")
    page.wait("highball.ui.selected === 'CPU1' && document.querySelector('#selection input.firmware')")
    assert browser.js(read, program)[0] == "firmware/hello.elf"
    assert page.session.part("CPU1")["firmware"]["elf"] == "firmware/hello.elf"


@pytest.fixture
def pair(browser, serve, tmp_path) -> Page:
    """Two computers that take typed commands, and a screen on the second."""
    shutil.copytree(machines.FIRMWARE, tmp_path / "firmware")
    project = tmp_path / "pair.json"
    s = hb.Session("full")
    s.place("power", vcc="T+1", gnd="T-1")
    for at, first in (("G3", 3), ("G33", 33)):
        s.place("computer", at=at, firmware={"elf": "firmware/shell.elf"})
        s.wire(f"A{first}", f"T+{first}", "red")
        s.wire(f"J{first + 9}", f"T-{first + 9}", "black")
    # The screen between the two, where it is in sight on a board this long.
    s.place("screen", at="A17")
    s.wire("B17", "T+17", "red")
    s.wire("B18", "T-18", "black")
    s.wire("H41", "B19", "yellow")  # the second computer's VIDEO
    s.save(project)
    return Page(browser, serve(project), project, parts=4)


@machines.needs_spike
def test_keys_stay_with_the_computer_they_were_given_to(pair):
    page, browser = pair, pair.browser
    running = "highball.state.parts.filter((part) => part.state?.status === 'running').length"
    page.wait(f"{running} === 2")
    page.wait("highball.state.parts.find((part) => part.id === 'SCR1').state.source === 'CPU2'")

    # The console of the screen: that of the computer the screen shows.
    browser.double_click(*page.centre("[data-part='SCR1'] .screen-glass"))
    page.wait("document.body.dataset.layout === 'console' && highball.console.typed === 'CPU2'")
    browser.keys(*"on 0", firefox.ENTER)
    page.wait("document.querySelector('#console-text').textContent.endsWith('GP0 drives 1\\n> ')")
    assert page.session.console("CPU2").endswith("> on 0\nGP0 drives 1\n> ")
    first = page.session.console("CPU1")
    assert first.endswith("> ") and "on 0" not in first

    # That computer stops. The console turns to the one that still runs,
    # there being nothing else to show; the keyboard does not go with it.
    page.session.flash("CPU2", "firmware/hello.elf")
    page.wait("highball.console.computer === 'CPU1'")
    told = (
        "CPU2 is not running: what you type goes nowhere. "
        "Press Esc to have the keys back, or click the console to type at CPU1."
    )
    page.wait(f"document.querySelector('#console-hint').textContent === '{told}'")
    assert browser.js("return [highball.console.typing, highball.console.typed];") == [True, None]
    browser.keys(*"on 3", firefox.ENTER)
    browser.js(
        "const field = document.querySelector('#console-keys');"
        "field.value = 'on 5\\n'; field.dispatchEvent(new InputEvent('input'));"
    )
    time.sleep(0.4)
    assert page.session.console("CPU1") == first
    assert browser.js("return document.querySelector('#console-keys').value;") == ""

    # Asked for, it does: a click on the console is that.
    page.click("#console-text")
    page.wait("highball.console.typed === 'CPU1'")
    assert hint(page) == "Keys go to CPU1. Click outside the console to have them back."
    browser.keys(*"on 3", firefox.ENTER)
    page.wait("document.querySelector('#console-text').textContent.endsWith('> on 3\\nGP3 drives 1\\n> ')")
    assert page.session.console("CPU1").endswith("> on 3\nGP3 drives 1\n> ")


def test_the_page_cleans_console_text_as_the_python_api_does(page):
    # One list for the two of them: see tests/console_text.py.
    shown = page.browser.js("return arguments[0].map((printed) => highball.plainText(printed));", [printed for printed, _ in console_text.CASES])
    assert shown == [expected for _, expected in console_text.CASES]
    took = page.browser.js(
        "const long = 'x'.repeat(200000) + '\\b'.repeat(200000) + 'done\\n' + '\\x1b[0m'.repeat(50000);"
        "const began = performance.now();"
        "const shown = highball.plainText(long);"
        "return [shown, performance.now() - began];"
    )
    assert took[0] == "x" * 199_920 + "done" + "x" * 76 + "\n" and took[1] < 2000, took[1]


@pytest.fixture
def pi(browser, serve, tmp_path) -> Page:
    """The pi_blink example: a Raspberry Pi that blinks an LED."""
    (tmp_path / "firmware" / "pi").mkdir(parents=True)
    shutil.copy(machines.FIRMWARE / "pi" / "blink.elf", tmp_path / "firmware" / "pi" / "blink.elf")
    project = copy_of("pi_blink", tmp_path / "pi.json")
    return Page(browser, serve(project), project, parts=4)


@machines.needs_pi
def test_a_raspberry_pi_on_the_board_and_in_the_console(pi):
    page, browser = pi, pi.browser
    page.wait("highball.state.parts.find((part) => part.id === 'PI1').state.status === 'running'")
    # Forty pins, named as its header names them: pin 1 is 3.3 V, pin 2
    # across from it 5 V, and a general-purpose pin goes by its number.
    assert page.count("[data-part='PI1'] .computer-pin") == 40
    names = browser.js("return [...document.querySelectorAll(\"[data-part='PI1'] .pi-pin-name\")].map((text) => text.textContent);")
    assert names[:6] == ["3V3", "5V", "2", "5V", "3", "GND"] and names[10] == "17" and names[39] == "21"
    assert page.count("[data-part='PI1'] .computer-lamp.running") == 1
    assert "Raspberry Pi 4" in browser.js("return document.querySelector('#palette').textContent;")

    # Its panel: what it is, and the files it starts from.
    page.click("[data-part='PI1'] .pi-body")
    page.wait("highball.ui.selected === 'PI1' && document.querySelector('#selection input.firmware')")
    panel = browser.js("return document.querySelector('#selection').textContent;")
    assert "Raspberry Pi 4 Model B" in panel and "its own" in panel
    fields = browser.js("return [...document.querySelectorAll('#selection input.firmware')].map((field) => [field.dataset.field, field.value]);")
    assert fields == [["kernel", ""], ["dtb", ""], ["initrd", ""], ["bootargs", ""], ["sd", ""], ["elf", "firmware/pi/blink.elf"]]
    assert page.count("#selection .pins tr") == 41

    # Live, the button does what it does on the real thing.
    page.mode("interact")
    browser.press(*page.centre("[data-part='SW1']"))
    page.wait("highball.state.parts.find((part) => part.id === 'SW1').state.closed")
    page.session.expect("PI1", "fast", within="2s")
    browser.release()

    # A double click on it: the console, with the Pi's own display (which
    # this program leaves dark) and what it says on its serial port.
    browser.double_click(*page.centre("[data-part='PI1'] .pi-body"))
    page.wait("document.body.dataset.layout === 'console' && highball.console.typed === 'PI1'")
    page.wait("document.querySelector('#console-text').textContent.includes('blink: LED on GPIO17')")
    page.wait("!document.querySelector('#console-canvas').hidden")
    assert browser.js("return document.querySelector('#console-screen-name').textContent;") == "PI1's own display"
    assert browser.js("const canvas = document.querySelector('#console-canvas'); return [canvas.width, canvas.height];") == [640, 480]
    assert canvas_pixel(page, 320, 240) == [0, 0, 0, 255]

    # And on the circuit board, the header its ribbon plugs into.
    page.click(".layouts [data-layout='board']")
    browser.keys("p")
    page.wait("document.querySelector(\"#pcb [data-part='PI1'] rect.silk\")")
    assert "Raspberry Pi 4" in browser.js("return document.querySelector(\"#pcb [data-part='PI1']\").textContent;")
    assert page.session.pcb()["parts"][0]["footprint"] in ("header-2x20",) or any(
        part["footprint"] == "header-2x20" for part in page.session.pcb()["parts"]
    )
