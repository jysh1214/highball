"""The browser UI, driven for real.

A headless Firefox loads the page from a running server and clicks, drags and
types on it; the checks then read back what the server's session ended up
with (through the same HTTP API an agent would use), or how the page restyled
itself. Skipped when Firefox is not installed.
"""

import pathlib
import shutil
import struct
import time
import xml.etree.ElementTree as ET

import pytest

import firefox
import highball as hb

pytestmark = pytest.mark.skipif(not firefox.available(), reason="needs firefox")

ROOT = pathlib.Path(__file__).resolve().parent.parent


@pytest.fixture(scope="module")
def browser():
    instance = firefox.Firefox(1500, 900)
    yield instance
    instance.close()


class Page:
    """The example board open in the browser, plus an API session on the same server."""

    def __init__(self, browser: firefox.Firefox, url: str, project: pathlib.Path) -> None:
        self.browser = browser
        self.session = hb.attach(url)
        self.project = project
        browser.goto(url + "/")
        self.wait("window.highball && highball.view && document.querySelectorAll('#board .part').length === 8")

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


@pytest.fixture
def page(browser, serve, tmp_path) -> Page:
    project = tmp_path / "board.json"
    shutil.copy(ROOT / "examples" / "nand_led.json", project)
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
