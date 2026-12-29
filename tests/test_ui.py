"""The browser UI, driven for real.

A headless Firefox loads the page from a running server and clicks, drags and
types on it; the checks then read back what the server's session ended up
with (through the same HTTP API an agent would use), or how the page restyled
itself. Skipped when Firefox is not installed.
"""

import itertools
import json
import pathlib
import re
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


def test_what_the_pointer_rests_on_is_marked_and_said_as_the_circuit_now_is(page):
    browser = page.browser
    said = "document.querySelector('#hover').textContent"
    marked = "document.querySelectorAll('{} .same-net').length"

    def flip(closed: bool) -> None:
        """Both switches, by a script: closed, they take the gate's output to 0."""
        page.session.set_switch("SW1", closed)
        page.session.set_switch("SW2", closed)

    # The strip of the gate's output. The pointer comes there once, and
    # rests while the circuit goes on.
    page.mode("wire")
    browser.move(*page.hole("G12"))
    page.wait(f"{said} === 'G12 · net N9 · 1'")
    assert page.count("#board .same-net") == 5
    flip(True)
    page.wait(f"{said} === 'G12 · net N9 · 0'")
    assert page.count("#board .same-net") == 5
    # The net gets another strip, and loses it again.
    page.session.wire("I12", "A3")
    page.wait(f"{marked.format('#board')} === 10")
    page.session.undo()
    page.wait(f"{marked.format('#board')} === 5")
    # The mode is another by a key: what is marked is what that mode marks.
    browser.keys("c")
    page.wait("document.querySelector('#board').dataset.mode === 'component'")
    assert [browser.js(f"return {said};"), page.count("#board .same-net")] == ["G12 · net N9 · 0", 0]
    browser.keys("i")
    page.wait(f"{marked.format('#board')} === 5")
    flip(False)
    page.wait(f"{said} === 'G12 · net N9 · 1'")
    assert page.count("#board .same-net") == 5
    # The board goes out of sight behind the console and comes back, by keys.
    # Meanwhile the pointer has moved on, and is where another hole will be.
    look = f"return [{said}, {marked.format('#board')}];"
    other = page.hole("C10")
    browser.keys("3")
    page.wait(f"document.body.dataset.layout === 'console' && {said} === ''")
    browser.move(*other)
    browser.keys("1")
    page.wait(f"{said} === 'C10 · net VCC · 1 (supply)' && {marked.format('#board')} === 55")
    # Out of the window, and off the board, it is on nothing, whatever
    # happens there.
    browser.js("document.documentElement.dispatchEvent(new PointerEvent('pointerleave'));")
    assert browser.js(look) == ["", 0]
    browser.move(*page.hole("G12"))
    page.wait(f"{marked.format('#board')} === 5")
    browser.move(*page.centre("#status"))
    page.wait(f"{said} === '' && {marked.format('#board')} === 0")
    flip(True)
    page.wait("document.querySelector(\"#board [data-part='LED1'] .led-dome.off\")")
    assert browser.js(look) == ["", 0]
    flip(False)
    page.wait("!document.querySelector(\"#board [data-part='LED1'] .led-dome.off\")")

    # The same on the circuit board, for a pad, and also if the view comes to
    # be under a pointer that rests.
    browser.keys("p")
    page.wait("document.querySelector(\"#pcb [data-pad='U1.3']\")")
    browser.move(*page.centre("#pcb [data-pad='U1.3']"))
    page.wait(f"{said}.startsWith('U1.3 · net N9 · 1 · ')")
    marks = page.count("#pcb .same-net")
    browser.keys("b")
    page.wait(f"!{said}.startsWith('U1.3')")
    browser.keys("p")
    page.wait(f"{said}.startsWith('U1.3 · net N9 · 1 · ') && {marked.format('#pcb')} === {marks}")
    flip(True)
    page.wait(f"{said}.startsWith('U1.3 · net N9 · 0 · ')")
    assert page.count("#pcb .same-net") == marks > 2
    # With another part the board is laid out afresh, and there is other
    # copper under the pointer. It is told as if the pointer had come there
    # just now, which it then does.
    look = f"return [{said}, {marked.format('#pcb')}];"
    spot = page.centre("#pcb [data-pad='U1.3']")
    page.session.place("led", anode="A1", cathode="A2")
    page.wait("highball.pcb.stats.parts === 9 && document.querySelectorAll('#pcb .pcb-part').length === 9")
    at_rest = browser.js(look)
    browser.move(*page.centre("#status"))
    page.wait(f"{said} === '' && {marked.format('#pcb')} === 0")
    # (Away from the board nothing is marked, whatever happens on it.)
    flip(False)
    time.sleep(0.3)
    assert browser.js(look) == ["", 0]
    flip(True)
    page.wait("document.querySelector(\"#pcb [data-part='LED1'] .led-dome.off\")")
    browser.move(*spot)
    assert browser.js(look) == at_rest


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


def test_a_lead_let_go_where_there_is_no_hole_leaves_its_part_as_it_was(page):
    browser = page.browser
    page.session.wire("A20", "A24", "blue")
    page.session.place("resistor", a="D20", b="D24")
    page.wait("document.querySelector(\"[data-part='R4']\")")
    pitch = page.hole("A2")[0] - page.hole("A1")[0]
    ghost = "document.querySelector('.ghost')"

    # All over the breadboard the nearest hole is taken, though it be a
    # little way off: in the middle of the channel, at the edges, and just
    # over them.
    page.mode("wire")
    for hole, dx, dy in (
        ("E26", 0, 1.4), ("F26", 0, -1.4), ("D30", 1.4, 0), ("J30", 1.8, 0), ("D1", -1.8, 0),
        ("J26", 0, 0.9), ("T+20", 0, -1.9), ("B-20", 0, 1.9), ("A24", 0, -0.9),
    ):
        x, y = page.hole(hole)
        browser.drag(page.hole(page.part("W6")["to"]), (x + dx * pitch, y + dy * pitch))
        page.wait(f"highball.state.parts.find((part) => part.id === 'W6').to === '{hole}'")

    # A screen hangs off the board, and the drawing grows to take it in: not
    # all of the drawing is the breadboard now.
    page.session.place("screen", at="A27")
    page.wait("document.querySelector(\"[data-part='SCR1']\")")
    before = page.session.save()
    x, y = page.hole("T+10")
    nowhere = {
        "the parts": page.centre("#palette h2"),
        "the panel": page.centre("#inspector h2"),
        "the toolbar": page.centre(".brand"),
        "the stage": browser.js("const box = document.querySelector('#stage').getBoundingClientRect(); return [box.x + 6, box.y + box.height / 2];"),
        "the drawing, away from the board": (x, y - 3 * pitch),
    }
    # An end of a wire, a lead of a part, and a part that is dragged whole.
    middle = page.centre("[data-part='R4'] .resistor-body")
    for mode, start in (("wire", page.hole("A24")), ("component", page.hole("D24")), ("component", middle)):
        page.mode(mode)
        for where, end in nowhere.items():
            # On its way it is over holes where it could go.
            browser.press(*start)
            browser.move(*page.hole("C22"))
            browser.move(*page.hole("C26"))
            page.wait(f"{ghost}?.classList.contains('valid')")
            browser.move(*end)
            page.wait(f"!{ghost}")
            browser.release()
            time.sleep(0.1)
            assert page.session.save() == before, (mode, where)
        # Brought back over a hole before it is let go, it goes there.
        version = page.session.state()["version"]
        browser.press(*start)
        browser.move(*nowhere["the panel"])
        browser.move(start[0] + pitch, start[1] + pitch)
        page.wait(f"{ghost}?.classList.contains('valid')")
        browser.release()
        page.wait(f"highball.state.version > {version}")
        assert page.session.save() != before
        page.session.undo()
        page.wait(f"highball.state.version === {page.session.state()['version']}")
        assert page.session.save() == before

    # In a narrow window a part of the board is out of sight, behind the
    # panel. The holes that are there are not what the pointer is over.
    page.mode("wire")
    size = browser.js("return [innerWidth, innerHeight];")
    try:
        browser.resize(1000, size[1])
        hidden = page.hole("C28")
        assert browser.js("return document.elementFromPoint(...arguments).closest('#stage, #inspector').id;", *hidden) == "inspector"
        browser.press(*page.hole("A24"))
        browser.move(*page.hole("C22"))
        page.wait(f"{ghost}?.classList.contains('valid')")
        browser.move(*hidden)
        page.wait(f"!{ghost}")
        browser.release()
        time.sleep(0.1)
        assert page.session.save() == before
    finally:
        browser.resize(*size)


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


def test_an_end_of_a_wire_is_dragged_to_another_hole(page):
    browser = page.browser
    page.mode("wire")
    page.session.wire("A20", "A25", "blue")
    page.wait("document.querySelector(\"[data-part='W6']\")")
    # Taken by one of its ends and dragged, the wire is left with that end
    # in the hole it is let go over. The other end stays.
    browser.drag(page.hole("A25"), page.hole("C27"))
    page.wait("highball.state.parts.find((part) => part.id === 'W6').to === 'C27'")
    assert page.part("W6")["from"] == "A20" and page.selected() == "W6"
    browser.drag(page.hole("A20"), page.hole("T+18"))
    page.wait("highball.state.parts.find((part) => part.id === 'W6').from === 'T+18'")
    # Let go over a hole that is taken, it is refused in the server's words
    # and stays where it was.
    browser.drag(page.hole("C27"), page.hole("J10"))  # SW1 has a lead there
    page.wait("[...document.querySelectorAll('#toasts .toast.error')].some((t) => t.textContent === 'W6.to cannot go in J10: SW1.b is already there')")
    assert (page.part("W6")["from"], page.part("W6")["to"]) == ("T+18", "C27")
    # A click on an end moves nothing, and neither does a drag by the
    # middle of the wire: a wire is moved by its ends.
    page.click_hole("C27")
    (x0, y0), (x1, y1) = page.hole("T+18"), page.hole("C27")
    browser.drag(((x0 + x1) / 2, (y0 + y1) / 2), page.hole("H25"))
    time.sleep(0.2)
    assert (page.part("W6")["from"], page.part("W6")["to"]) == ("T+18", "C27")
    assert browser.js("return [highball.ui.wireFrom, highball.ui.drag];") == [None, None]
    # It is one edit, undone like any other.
    page.click("#undo")
    page.wait("highball.state.parts.find((part) => part.id === 'W6').from === 'A20'")


def test_an_end_of_a_wire_is_taken_wherever_in_the_reach_of_its_hole_the_press_is(page):
    browser = page.browser
    page.mode("wire")
    page.session.wire("A20", "A24", "blue")
    page.session.wire("J20", "J24", "green")
    page.wait("document.querySelector(\"[data-part='W7']\")")
    pitch = page.hole("A2")[0] - page.hole("A1")[0]
    wires = page.count("#board .wire")
    gesture = "return [highball.ui.wireFrom, highball.ui.drag?.part.id ?? null, highball.ui.selected];"

    def beside(hole: str, dx: float, dy: float) -> tuple[float, float]:
        x, y = page.hole(hole)
        return x + dx * pitch, y + dy * pitch

    # The end is a dot of a fifth of a pitch, and the hole is found from much
    # farther off. Above row A there is no other hole for two pitches.
    for name, start, dx, dy, goal in (
        ("to", "A24", 0, 0, "C24"), ("to", "C24", 0, -0.3, "A25"), ("to", "A25", 0, -0.7, "C26"), ("to", "C26", 0.4, 0, "A24"),
        ("to", "A24", 0.3, 0.3, "D27"), ("from", "A20", -0.45, 0, "C19"), ("from", "C19", 0, 0.45, "A20"),
        # Along the wire as well, where the press is on the wire itself: near
        # its end, and across the channel, where the nearest hole is still
        # that of the end when the end is most of a pitch away.
        ("from", "A20", 0.45, 0.2, "F27"), ("to", "D27", 0, 0, "E27"), ("to", "E27", 0, 0.7, "D27"), ("from", "F27", 0, -0.7, "A18"),
    ):
        browser.drag(beside(start, dx, dy), page.hole(goal))
        page.wait(f"highball.state.parts.find((part) => part.id === 'W6').{name} === '{goal}'")
        assert browser.js(gesture) == [None, None, "W6"], (start, dx, dy)
    assert (page.part("W6")["from"], page.part("W6")["to"]) == ("A18", "D27")
    assert page.count("#board .wire") == wires

    # Dragged off and brought back, the end is where it was, and no other
    # wire has been begun.
    browser.press(*beside("D27", 0, 0.4))
    browser.move(*page.hole("C24"))
    page.wait("document.querySelector('.ghost.valid')")
    browser.move(*page.hole("D27"))
    page.wait("!document.querySelector('.ghost')")
    browser.release()
    assert browser.js(gesture) == [None, None, "W6"]
    assert page.part("W6")["to"] == "D27"

    # Without a drag it is a click, though the hand trembles, and begins
    # another wire at the hole. The next click ends that one, and where
    # there is an end of a wire already it does not take hold of it.
    x, y = beside("D27", 0, 0.4)
    browser.press(x, y)
    browser.move(x + 0.2 * pitch, y)
    browser.release()
    assert browser.js(gesture) == ["D27", None, None]
    assert page.count(".ghost.valid .ghost-pin") == 1
    browser.drag(beside("J24", 0, 0.4), page.hole("H22"))
    wire = page.wait_part("W8")
    assert (wire["from"][1:], wire["to"][1:]) == ("27", "24") and page.count("#board .wire") == wires + 1
    assert (page.part("W6")["to"], page.part("W7")["to"]) == ("D27", "J24")
    assert browser.js(gesture) == [None, None, "W8"]


def test_a_drag_ends_when_the_part_is_no_longer_there(page):
    browser, agent = page.browser, page.session
    browser.js("document.querySelector('#toasts').replaceChildren();")
    ghost = "document.querySelector('.ghost')"

    def wire_dragged() -> None:
        """A new wire W6, D20 to D24, by its second end over A26."""
        agent.wire("D20", "D24", "blue")
        page.wait("document.querySelector(\"[data-part='W6']\")")
        browser.press(*page.hole("D24"))
        browser.move(*page.hole("B25"))
        browser.move(*page.hole("A26"))
        page.wait(f"{ghost}?.classList.contains('valid')")

    def nothing_comes_of_it(parts: list[dict]) -> None:
        """The drag is over at once; what is left of the gesture does nothing."""
        page.wait(f"highball.ui.drag === null && !{ghost}")
        browser.move(*page.hole("A28"))
        browser.release()
        ids = " ".join(part["id"] for part in parts)
        page.wait(f"highball.state.parts.map((part) => part.id).join(' ') === '{ids}'")
        time.sleep(0.2)
        assert not browser.js(f"return Boolean({ghost});") and page.count("#toasts .toast") == 0
        assert agent.save()["parts"] == parts

    page.mode("wire")
    before = agent.save()["parts"]
    other = {"id": "W6", "kind": "wire", "from": "J1", "to": "J5", "color": "red"}
    away = {
        "Delete": lambda: browser.keys(firefox.DELETE),
        "undo": lambda: browser.keys("z", held=firefox.CONTROL),
        "another client": lambda: agent.remove("W6"),
        # Not gone, but no longer where it was taken hold of; and the part
        # that has its name now, on another board.
        "moved by another client": lambda: agent.update("W6", from_="C1"),
        "a file": lambda: agent.load({"schema_version": 1, "board": "half", "parts": [*before, other]}),
    }
    left = {
        "moved by another client": [*before, {"id": "W6", "kind": "wire", "from": "C1", "to": "D24", "color": "blue"}],
        "a file": [*before, other],
    }
    for how, take_away in away.items():
        wire_dragged()
        take_away()
        nothing_comes_of_it(left.get(how, before))
        if how in left:
            agent.remove("W6")
        page.wait_gone("W6")

    # Let go of right after the key, before the server has answered it, the
    # wire is not moved either: there would be none by then.
    wire_dragged()
    browser.js(
        "document.body.dispatchEvent(new KeyboardEvent('keydown', { key: 'Delete', bubbles: true }));"
        "document.body.dispatchEvent(new PointerEvent('pointerup', { bubbles: true }));"
    )
    nothing_comes_of_it(before)
    page.wait_gone("W6")

    # A part of any kind, in Component mode.
    page.mode("component")
    x, y = page.centre("[data-part='U1'] .chip-body")
    browser.press(x, y)
    browser.move(x + 60, y)
    page.wait(ghost)
    browser.keys(firefox.DELETE)
    nothing_comes_of_it([part for part in before if part["id"] != "U1"])
    agent.undo()
    page.wait("document.querySelector(\"[data-part='U1']\")")

    # A drag goes on while the circuit does, though the levels change on the
    # pins of the very chip that is dragged.
    browser.press(x, y)
    browser.move(x + 60, y)
    page.wait(ghost)
    level = "highball.state.parts.find((part) => part.id === 'U1').pins[0].level"
    was = browser.js(f"return {level};")
    agent.drive("U1.1A", 0 if was == "1" else 1)
    page.wait(f"{level} !== {json.dumps(was)}")
    assert browser.js(f"return highball.ui.drag !== null && Boolean({ghost});")
    browser.move(x, y)
    browser.release()
    agent.undrive("U1.1A")
    # And it goes on while others work elsewhere on the board.
    page.mode("wire")
    wire_dragged()
    agent.place("led", anode="J26", cathode="J28")
    agent.set_switch("SW1", True)
    page.wait("highball.state.parts.some((part) => part.id === 'LED2') && highball.state.parts.find((part) => part.id === 'SW1').state.closed")
    assert browser.js(f"return Boolean({ghost});")
    browser.release()
    page.wait("highball.state.parts.find((part) => part.id === 'W6').to === 'A26'")

    # And New clears the board from under it.
    browser.press(*page.hole("A26"))
    browser.move(*page.hole("B27"))
    page.wait(f"{ghost}?.classList.contains('valid')")
    agent.new()
    nothing_comes_of_it([])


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


# ------------------------------------------------------------ clicks in the panels


@pytest.fixture
def blinking(empty) -> Page:
    """A clock turns an LED on and off, once in a second of the circuit's
    time. That time stands still, but for what `blink` lets pass of it. What
    the page asks the server to do is kept in `window.sent`."""
    session, browser = empty.session, empty.browser
    session.pause()
    session.place("led", anode="A10", cathode="A12")
    session.place("resistor", a="B12", b="T-12")
    session.clock("E10", freq=1)
    session.watch("E10", "blinks")
    empty.wait("highball.state.probes.length === 1")
    browser.js(
        "const { api } = highball, { send } = api; window.sent = [];"
        "api.send = (cmd, args = {}) => { window.sent.push([cmd, args]); return send(cmd, args); };"
    )
    browser.errors()
    return empty


def blink(page: Page, times: int = 1) -> None:
    """The LED goes on, or out, and the page has shown it."""
    for _ in range(times):
        lit = page.part("LED1")["state"]["lit"]
        page.session.step("500ms")
        page.wait(f"document.querySelector(\"#board [data-part='LED1'] .led-dome.{'off' if lit else 'lit'}\")")


def sent(page: Page) -> list:
    """What the page has asked the server to do since this was last asked."""
    return page.browser.js("return window.sent.splice(0);")


def test_a_click_lands_whatever_is_redrawn_while_the_button_is_down(blinking):
    page, browser = blinking, blinking.browser
    page.session.place("led", anode="A22", cathode="A24")
    # Two screens without power, which the diagnostics say. What they say of
    # the first changes with the LED.
    page.session.place("screen", at="A17")
    page.session.wire("D10", "B17")
    page.session.place("screen", at="A2")
    page.session.drive("A28", 1)
    page.session.watch("A28", "still")
    page.wait("highball.state.probes.length === 2 && document.querySelectorAll('#diagnostics li').length === 2")

    def click(control: str, done: str) -> None:
        """A slow one: meanwhile the LED goes on and out."""
        assert not browser.js(f"return Boolean({done});")
        browser.press(*page.centre(control))
        blink(page, 2)
        browser.release()
        page.wait(done)

    for led, color in (("LED1", "blue"), ("LED2", "white")):
        page.click(f"[data-part='{led}'] .led-dome")
        page.wait(f"highball.ui.selected === '{led}' && document.querySelector('#selection .swatch.current')")
        click(f"#selection .swatch[title='{color}']", f"document.querySelector('#selection .swatch.current').title === '{color}'")
    for line, screen in ((1, "SCR1"), (2, "SCR2")):
        click(f"#diagnostics li:nth-child({line})", f"highball.ui.selected === '{screen}'")
        click("#selection button.open-console", f"document.body.dataset.layout === 'console' && highball.console.screen === '{screen}'")
        page.click(".layouts [data-layout='board']")
    click("#selection button.danger", "!highball.state.parts.some((part) => part.id === 'SCR2')")
    for left in (1, 0):
        click("#signals button[title='Stop watching']", f"highball.state.probes.length === {left}")
    for left in (1, 0):
        click("#signals button[title='Stop driving']", f"highball.state.drivers.length === {left}")
    # And each did once what it is there for.
    assert sent(page) == [
        ["update", {"id": "LED1", "color": "blue"}],
        ["update", {"id": "LED2", "color": "white"}],
        ["remove", {"id": "SCR2"}],
        ["unwatch", {"name": "blinks"}],
        ["unwatch", {"name": "still"}],
        ["drive", {"target": "A28", "value": None}],
        ["drive", {"target": "E10", "value": None}],
    ]
    assert browser.errors() == []


def test_a_click_is_for_what_was_pressed_wherever_that_is_by_then(blinking):
    # Three LEDs, and no resistor. While they are lit there is a warning
    # about each in the diagnostics, and all that is below is further down.
    page, browser = blinking, blinking.browser
    page.session.remove("R1")
    page.session.wire("E12", "T-12")
    for row in "BC":
        page.session.place("led", anode=f"{row}10", cathode=f"{row}12")
    page.session.place("screen", at="A17")
    page.session.drive("A28", 1)
    page.wait("highball.state.parts.length === 6 && highball.state.drivers.length === 2")
    stop, stopped = "#signals button[title='Stop driving']", ["drive", {"target": "A28", "value": None}]
    at = "return document.elementFromPoint(...arguments).closest('li')?.textContent ?? null;"

    def drive_again() -> None:
        page.wait("highball.state.drivers.length === 1")
        page.session.drive("A28", 1)
        page.wait("highball.state.drivers.length === 2")

    # The mouse is let go where it was put down, which is over a warning now.
    out = page.centre(stop)
    browser.press(*out)
    blink(page)
    lit = page.centre(stop)
    assert lit[1] > out[1] + 50 and "is lit with no resistor" in browser.js(at, *out)
    browser.release()
    assert sent(page) == [stopped]
    drive_again()
    # It is the other way round if the LEDs go out meanwhile. And so it is
    # with a finger: what the browser takes for clicked then is the warning.
    blink(page)
    browser.press(*out, kind="touch")
    blink(page)
    browser.release(kind="touch")
    drive_again()
    assert sent(page) == [stopped] and page.selected() is None
    browser.press(*lit)
    blink(page)
    browser.release()
    assert sent(page) == [stopped]
    drive_again()

    # The button is followed to where it is now, or left and come back to.
    browser.press(*out)
    blink(page)
    browser.move(*lit)
    browser.release()
    assert sent(page) == [stopped]
    drive_again()
    browser.press(*lit)
    browser.move(*page.hole("A1"))
    blink(page)
    browser.move(*lit)
    browser.release()
    assert sent(page) == [stopped]
    drive_again()

    # But there is no click if the pointer is let go beside it, on whatever
    # side, or outside the panel.
    x, y = page.centre(stop)
    for elsewhere in ((x - 20, y), (x + 20, y), (x, y - 20), (x, y + 20), page.hole("A1")):
        browser.press(x, y)
        blink(page, 2)
        browser.move(*elsewhere)
        browser.release()
    # Nor if the button has been scrolled away from under it, in a panel that
    # ends just below it.
    browser.js(
        "const panel = document.querySelector('#inspector'), button = document.querySelector(arguments[0]);"
        "panel.style.height = `${button.getBoundingClientRect().bottom - panel.getBoundingClientRect().top + 5}px`;",
        stop,
    )
    browser.press(x, y)
    browser.scroll(x, y, down=100)
    page.wait("document.querySelector('#inspector').scrollTop > 40")
    browser.release()
    assert sent(page) == [] and page.selected() is None
    browser.js("const panel = document.querySelector('#inspector'); panel.scrollTop = 0; panel.style.height = '';")

    # A line of the diagnostics is clicked on like a button.
    browser.press(*page.centre("#diagnostics li"))
    blink(page)
    assert "LED1" in browser.js("return document.querySelector('#diagnostics li').textContent;")
    browser.release()
    page.wait("highball.ui.selected === 'SCR1'")
    # Each stays the line that it is when one before it goes.
    browser.press(*page.centre("#diagnostics li:nth-child(3)"))
    page.session.remove("LED2")
    page.wait_gone("LED2")
    browser.release()
    page.wait("highball.ui.selected === 'LED3'")
    for line, part_id in ((3, "SCR1"), (2, "LED3"), (1, "LED1")):
        page.click(f"#diagnostics li:nth-child({line})")
        page.wait(f"highball.ui.selected === '{part_id}'")
    assert sent(page) == [] and browser.errors() == []


def shows_all(page: Page) -> None:
    """Wait until the page shows the board as it is now."""
    page.wait(f"highball.state.version === {page.session.state()['version']}")


def test_a_click_on_a_warning_lands_though_the_warning_is_over_by_then(blinking):
    # Without a resistor there is a warning about the LED while it is lit.
    page, browser, session = blinking, blinking.browser, blinking.session
    session.remove("R1")
    session.wire("E12", "T-12")
    shows_all(page)
    blink(page)
    spot = page.centre("#diagnostics li")
    # (A finger clicks a moment after it is lifted.)
    browser.js("window.clicks = 0; addEventListener('click', () => { window.clicks += 1; }, { capture: true });")

    def after(*steps, kind: str = "mouse", button: int = 0) -> str | None:
        """Press the warning with nothing selected, take the steps, and let
        go. Which part is selected then?"""
        if not page.part("LED1")["state"]["lit"]:
            blink(page)
        browser.js("highball.ui.selected = null; highball.setMode('component'); window.clicks = 0;")
        assert "LED1 is lit with no resistor" in browser.js("return document.elementFromPoint(...arguments).textContent;", *spot)
        browser.press(*spot, kind=kind, button=button)
        for step in steps:
            step()
        browser.release(kind=kind, button=button)
        if kind == "touch":
            page.wait("window.clicks")
        return page.selected()

    def remove() -> None:
        session.remove("LED1")
        page.wait_gone("LED1")

    over, back = lambda: blink(page), lambda: blink(page, 2)
    away, to_it = lambda: browser.move(*page.hole("A1")), lambda: browser.move(*spot)
    for steps in ((), (over,), (back,)):
        assert after(*steps) == "LED1"
        assert after(*steps, kind="touch") == "LED1"
    assert after(away, over, to_it) == "LED1"
    # Not if it is let go elsewhere, and not with another button of the mouse.
    assert after(over, away) is None
    assert after(over, button=1) is None
    # Nor is there anything to show of a part that is no longer there.
    assert after(remove) is None
    session.undo()
    page.wait_part("LED1")
    # What begins on the board and ends where a warning was is no click on it.
    assert after(over) == "LED1"
    browser.js("highball.ui.selected = null; highball.setMode('component');")
    browser.press(*page.hole("A1"))
    to_it()
    browser.release()
    assert page.selected() is None
    assert sent(page) == [] and browser.errors() == []


def test_a_press_is_never_for_another_part_than_the_button_was_about(blinking):
    page, browser, session = blinking, blinking.browser, blinking.session
    remove = "#selection button.danger"
    # (A finger clicks a moment after it is lifted.)
    browser.js("window.clicks = 0; addEventListener('click', () => { window.clicks += 1; }, { capture: true });")

    def slow_click(control: str, part_id: str, *others: str, kind: str = "mouse") -> list:
        """Press a button in the panel of a part, let another client give its
        commands, and let go. What does the page ask for then?"""
        browser.js("highball.ui.selected = arguments[0]; highball.setMode('component'); window.clicks = 0;", part_id)
        assert browser.js("return document.querySelector('#selection h3').textContent;").startswith(f"{part_id} ")
        browser.press(*page.centre(control), kind=kind)
        for other in others:
            other()
        shows_all(page)
        browser.release(kind=kind)
        if kind == "touch":
            page.wait("window.clicks")
        return sent(page)

    # A part that the other client moves is still the same part, and so it is
    # when that is undone, though this is all that there was to undo.
    session.load(session.save())
    shows_all(page)
    for other in (lambda: session.update("R1", b="T-14"), session.undo):
        assert slow_click(remove, "R1", other) == [["remove", {"id": "R1"}]]
        page.wait_gone("R1")
        session.undo()
        page.wait_part("R1")
    assert page.part("R1")["b"] == "T-12" and not session.state()["can_undo"]
    project = session.save()
    for kind in ("mouse", "touch"):
        # One that is put there after the first has been removed is another,
        # though it gets the same name. So is that of another project, which
        # the page goes on showing in the place of the first.
        remove_it, place_another = lambda: session.remove("R1"), lambda: session.place("resistor", a="B12", b="T-12")
        assert slow_click(remove, "R1", remove_it, kind=kind) == []
        assert place_another() == "R1"
        shows_all(page)
        assert slow_click(remove, "R1", remove_it, place_another, kind=kind) == []
        assert slow_click(remove, "R1", lambda: session.load(project), kind=kind) == []
        assert page.selected() == "R1" and page.part("R1")["b"] == "T-12"
        # What drives a hole now is told from what drove it before.
        session.drive("A25", 1)
        page.wait("highball.state.drivers.length === 1")
        let_go, drive_anew = lambda: session.undrive("A25"), lambda: session.drive("A25", 0)
        anew = lambda: page.wait("highball.state.drivers[0]?.value === '0'")
        assert slow_click("#signals button", "R1", let_go, drive_anew, anew, kind=kind) == []

    # What was being typed about the one does not go to the other, nor does
    # what is typed after that: one of these keys removes the part selected.
    browser.js("const field = document.querySelector('#selection input.ohms'); field.focus(); field.select();")
    browser.keys("4", "7")
    session.load(project)
    shows_all(page)
    sent(page)
    browser.keys("0", firefox.BACKSPACE, firefox.ENTER)
    assert page.selected() is None
    page.click("[data-part='R1'] .resistor-body")
    page.wait("document.querySelector('#selection input.ohms')?.value === '1000'")
    assert sent(page) == []

    # And a computer is flashed only if it is the one that the form is about.
    session.new()
    session.place("computer", at="G3")
    project = session.save()
    shows_all(page)
    flash = "#selection button.flash"
    assert slow_click(flash, "CPU1", lambda: session.load(project)) == []
    assert slow_click(flash, "CPU1") == [["flash", {"id": "CPU1"}]]
    assert browser.errors() == []


def test_a_panel_that_is_redrawn_keeps_the_keyboard_and_what_is_marked_or_typed(blinking):
    page, browser = blinking, blinking.browser
    page.click("[data-part='R1'] .resistor-body")
    page.wait("highball.ui.selected === 'R1' && document.querySelector('#selection input.ohms')")

    # Text is marked with the mouse while the LED goes on and out, and is
    # still marked after that.
    left, right, y = browser.js(
        "const range = document.createRange(); range.selectNodeContents(document.querySelector('#selection h3'));"
        "const box = range.getBoundingClientRect(); return [box.left, box.right, box.top + box.height / 2];"
    )
    browser.press(left + 1, y)
    blink(page)
    browser.move(right - 1, y)
    blink(page)
    browser.release()
    blink(page)
    assert browser.js("return getSelection().toString();") == "R1 resistor"

    # A value is typed, and is not the board's before it is finished.
    field = "document.querySelector('#selection input.ohms')"
    browser.js(f"{field}.focus(); {field}.select();")
    browser.keys("4", "7")
    blink(page, 2)
    browser.keys("0", firefox.ENTER)
    page.wait("highball.state.parts.find((part) => part.id === 'R1').ohms === 470")
    assert sent(page) == [["update", {"id": "R1", "ohms": 470}]]
    # What becomes of it elsewhere is in the field too.
    page.session.update("R1", ohms=220)
    page.wait(f"{field}.value === '220'")

    # From the field, Tab goes on to the button below, however often the
    # panel is redrawn. Space is there what it is anywhere on the page, the
    # key for the clock, and Enter presses the button. That the mouse was put
    # down on another button before, and let go over the board, is over.
    browser.press(*page.centre("#signals button"))
    browser.move(*page.hole("A1"))
    browser.release()
    browser.js(f"{field}.focus();")
    browser.keys(firefox.TAB)
    blink(page, 2)
    assert browser.js("return document.activeElement.textContent;") == "Remove (Delete)"
    browser.keys(" ")
    page.wait("highball.state.running")
    browser.keys(" ")
    page.wait("!highball.state.running")
    assert sent(page) == [["run", {}], ["pause", {}]]
    blink(page)
    browser.keys(firefox.ENTER)
    page.wait_gone("R1")
    assert sent(page) == [["remove", {"id": "R1"}]]

    # A press on the button is also what finishes typing in the field. The
    # board has the new value then, and the button is pressed all the same.
    page.session.undo()
    page.wait_part("R1")
    page.click("[data-part='R1'] .resistor-body")
    page.wait(f"highball.ui.selected === 'R1' && {field}")
    browser.js(f"{field}.focus(); {field}.select();")
    browser.keys("4", "7")
    browser.press(*page.centre("#selection button.danger"))
    page.wait("highball.state.parts.find((part) => part.id === 'R1').ohms === 47")
    browser.release()
    page.wait_gone("R1")
    assert sent(page) == [["update", {"id": "R1", "ohms": 47}], ["remove", {"id": "R1"}]]
    assert browser.errors() == []


def test_a_press_on_the_board_has_it_take_what_was_typed_in_the_panel(blinking):
    page, browser = blinking, blinking.browser
    field = "document.querySelector('#selection input.ohms')"
    places = ["[data-part='LED1'] .led-dome", "[data-hole='D25']", "[data-part='R1'] .resistor-body"]
    for ohms, place in enumerate(places, 471):
        page.click("[data-part='R1'] .resistor-body")
        page.wait(f"highball.ui.selected === 'R1' && {field}")
        browser.js(f"{field}.focus(); {field}.select();")
        browser.keys(*str(ohms))
        page.click(place)
        page.wait(f"highball.state.parts.find((part) => part.id === 'R1').ohms === {ohms}")
        assert sent(page) == [["update", {"id": "R1", "ohms": ohms}]], place
        # And the keys are the page's again: this one is for the clock.
        browser.keys(" ")
        page.wait("highball.state.running")
        browser.keys(" ")
        page.wait("!highball.state.running")
        assert sent(page) == [["run", {}], ["pause", {}]], place

    # So they are when it was the list of speeds that had them, on either board.
    for board, key, view in (("#board", "p", "pcb"), ("#pcb", "b", "breadboard")):
        browser.js("document.querySelector('#speed').focus();")
        page.click(board)
        browser.keys(key)
        page.wait(f"highball.ui.view === '{view}'")
    assert browser.errors() == []


def test_esc_gives_up_what_was_typed_in_the_panel(blinking):
    page, browser = blinking, blinking.browser
    page.session.place("computer", at="G16")
    shows_all(page)
    fields = (
        ("[data-part='R1'] .resistor-body", "input.ohms", "1000"),
        ("[data-part='CPU1'] .computer-chip", "input[data-field='elf']", ""),
    )
    for part, field, was in fields:
        page.click(part)
        page.wait(f"document.querySelector(\"#selection {field}\")")
        browser.js("const field = document.querySelector(arguments[0]); field.focus(); field.select();", f"#selection {field}")
        browser.keys("4", "7")
        # (Not every Esc: these are for an input method. Safari says so in the
        # second way.)
        for composing in ("isComposing: true", "keyCode: 229"):
            browser.js(
                "document.activeElement.dispatchEvent("
                f"new KeyboardEvent('keydown', {{ key: 'Escape', {composing}, bubbles: true }}));"
            )
        assert browser.js("return document.activeElement.value;") == "47"
        browser.keys(firefox.ESCAPE)
        assert browser.js("return document.querySelector(arguments[0]).value;", f"#selection {field}") == was
        assert browser.js("return document.activeElement === document.body;")
        # Nothing is taken of it then, and the keys are the page's again.
        page.click("[data-hole='D25']")
        browser.keys("i")
        assert browser.js("return highball.ui.mode;") == "interact"
        browser.keys("c")
        assert sent(page) == [], part
    assert browser.errors() == []


def test_the_rest_of_what_is_typed_about_a_part_that_goes_is_for_nobody(blinking, tmp_path):
    page, browser, session = blinking, blinking.browser, blinking.session
    project = tmp_path / "again.json"
    session.save(project)
    look = "const { layout, view, mode, selected } = highball.ui; return [layout, view, mode, selected];"
    says = "return document.querySelector('#selection p').textContent;"
    goes = (lambda: session.load(project), lambda: session.remove("R1"))
    ends = (
        lambda: browser.keys(firefox.ENTER),
        lambda: browser.keys(firefox.ESCAPE),
        lambda: page.click("[data-hole='D25']"),
        # (As a screen reader may do it, without a pointer.)
        lambda: browser.js("document.querySelector('[data-mode=component]').click();"),
    )
    for go, end in itertools.product(goes, ends):
        session.load(project)
        shows_all(page)
        page.click("[data-part='R1'] .resistor-body")
        page.wait("highball.ui.selected === 'R1' && document.querySelector('#selection input.ohms')")
        browser.js("const field = document.querySelector('#selection input.ohms'); field.focus(); field.select();")
        browser.keys("4")
        go()
        shows_all(page)
        page.wait("highball.ui.selected === null")
        assert browser.js(says).startswith("R1 went while you were typing about it: what you type goes nowhere.")
        # To the page, each of these would be for something else; and with a
        # slash the browser would look for something on it.
        browser.keys(*"7/ 3pi", firefox.BACKSPACE, firefox.TAB)
        # An undo would be of what was last done to the board. (The answer is
        # whether the key is left to the browser.)
        assert not any(browser.js(
            "return [...'zys'].map((key) => document.body.dispatchEvent("
            "new KeyboardEvent('keydown', { key, ctrlKey: true, bubbles: true, cancelable: true })));"
        ))
        assert browser.js(look) == ["board", "breadboard", "component", None]
        assert browser.js("return document.hasFocus() && document.activeElement === document.body;")
        end()
        assert browser.js(says) == "Nothing selected."
        browser.keys("3")
        assert browser.js(look)[0] == "console"
        browser.keys("1")
        assert sent(page) == []
    assert browser.errors() == []


def test_that_what_is_typed_goes_nowhere_is_said_where_it_is_seen(blinking):
    # With so many probes the panel is longer than the window is high. It is
    # scrolled down to the field: what it says when the part goes is above that.
    page, browser = blinking, blinking.browser
    for n in range(1, 21):
        page.session.watch(f"J{n}", f"probe{n}")
    shows_all(page)
    page.click("[data-part='R1'] .resistor-body")
    page.wait("document.querySelector('#selection input.ohms')")
    browser.js(
        "const field = document.querySelector('#selection input.ohms');"
        "field.scrollIntoView({ block: 'start' }); field.focus(); field.select();"
    )
    in_sight = (
        "const [line, panel] = ['#selection h2', '#inspector'].map((name) => document.querySelector(name).getBoundingClientRect());"
        "return line.top >= panel.top && line.bottom <= panel.bottom;"
    )
    assert not browser.js(in_sight)
    browser.keys("4")
    page.session.remove("R1")
    page.wait("document.querySelector('#selection p')?.textContent.startsWith('R1 went while')")
    assert browser.js(in_sight)
    assert browser.errors() == []


def test_a_chip_that_is_added_to_the_palette_takes_no_press_from_what_is_there(empty):
    page, browser = empty, empty.browser
    load = "#palette .palette-import"

    def press_on(button: str) -> tuple[float, float]:
        browser.js("document.querySelector(arguments[0]).scrollIntoView({ block: 'nearest' });", button)
        browser.press(*page.centre(button))
        return page.centre(button)

    def another_client_adds(name: str, at: str) -> None:
        pins = ["A", "B", "NC", "GND", "NC", "NC", "Y", "VCC"]
        power, output = {"vcc": "VCC", "gnd": "GND"}, [{"pin": "Y", "expr": "A & B"}]
        page.session.define_chip(dict(spec_version=1, name=name, package="DIP-8", pins=pins, delay_ns=9, power=power, output=output))
        page.session.place(name, at=at)
        page.wait(f"document.querySelector(\"#palette [data-chip='{name}']\")")

    press_on("#palette [data-chip='74LS48']")
    another_client_adds("MYAND", "F5")
    browser.release()
    page.wait("highball.ui.tool?.chip === '74LS48' && document.querySelector(\"#palette [data-chip='74LS48'].active\")")
    # The next one comes in between: the list is in the order of the names.
    press_on("#palette [data-chip='MYAND']")
    another_client_adds("AND2", "F10")
    browser.release()
    page.wait("highball.ui.tool.chip === 'MYAND'")
    page.click("#palette [data-chip='AND2']")
    page.wait("highball.ui.tool.chip === 'AND2'")
    # The button below the chips makes room for every one of them. What it
    # opens is a dialog of the browser's own, which is only noted here.
    browser.js("document.querySelector('#chip-file').addEventListener('click', (event) => { event.preventDefault(); window.opened = true; });")
    x, y = press_on(load)
    another_client_adds("AND3", "F15")
    assert page.centre(load)[1] > y + 20
    browser.release()
    assert browser.js("return [window.opened, highball.ui.tool.chip];") == [True, "AND2"]
    assert browser.errors() == []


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


def test_the_tooltip_of_the_time_has_the_moment_that_is_shown(empty):
    page = empty
    page.session.pause()
    page.session.reset()
    page.wait("highball.state.running === false && highball.state.time_ps === 0")
    page.browser.js("highball.state.first = true;")
    for step, short, exact in (("1.5ms", "1.500 ms", "1.5ms"), ("12345678ns", "13.85 ms", "13.845678ms")):
        page.session.step(step)
        page.wait(f"document.querySelector('#time').textContent === '{short}'")
        assert page.browser.js("return document.querySelector('#time').title;") == f"Simulated time: {exact}"
    # Nothing on the board has changed, so that this was told by the time
    # alone: the state is still the first one.
    assert page.browser.js("return highball.state.first;") is True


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

    # Somebody else flashes the computer while a name is being typed. The
    # rest of it goes where the first half went, and not to the page, which
    # would take it for shortcuts: R turns a part round, Backspace removes it.
    browser.js("const field = document.querySelector(arguments[0]); field.focus(); field.value = 'build/ke';", program)
    page.session.flash("CPU1", "firmware/blink.elf")
    page.wait("highball.state.parts.find((part) => part.id === 'CPU1').firmware.elf === 'firmware/blink.elf'")
    page.wait("document.querySelector('#selection .fields').textContent.includes('running')")
    browser.keys("x", firefox.BACKSPACE, "r")
    assert browser.js(read, program)[0] == "build/ker"
    assert page.part("CPU1")["at"] == "G3"
    # As soon as the keyboard has left it, the form is that of what is flashed:
    # also when nothing goes on that would draw the page anew.
    page.session.pause()
    page.wait("!highball.state.running")
    time.sleep(0.3)
    assert browser.js(read, program)[0] == "build/ker"
    browser.js("document.activeElement.blur();")
    page.wait(f"document.querySelector(\"{program}\").value === 'firmware/blink.elf'")

    # So it is with what is typed in any of the fields, and also while another
    # window has the keyboard: that may be where the computer is flashed from.
    kernel = "#selection input.firmware[data-field='kernel']"
    here = browser.command("WebDriver:GetWindowHandle")["value"]
    browser.js("const field = document.querySelector(arguments[0]); field.focus(); field.value = 'Ima';", kernel)
    another = browser.command("WebDriver:NewWindow", {"type": "window", "focus": True})["handle"]
    browser.command("WebDriver:SwitchToWindow", {"handle": another, "focus": True})
    page.session.flash("CPU1", "firmware/hello.elf")
    browser.command("WebDriver:CloseChromeWindow")
    browser.command("WebDriver:SwitchToWindow", {"handle": here, "focus": True})
    page.wait("highball.state.parts.find((part) => part.id === 'CPU1').firmware.elf === 'firmware/hello.elf'")
    time.sleep(0.3)
    assert browser.js(read, kernel)[0] == "Ima"
    browser.js("document.activeElement.blur();")
    page.wait(f"document.querySelector(\"{program}\").value === 'firmware/hello.elf'")
    assert browser.js(read, kernel)[0] == ""
    page.session.flash("CPU1", "firmware/blink.elf")
    page.wait(f"document.querySelector(\"{program}\").value === 'firmware/blink.elf'")

    # With the keyboard in a field and nothing typed, there is nothing to keep
    # but the keyboard's place: the form names what the computer runs now.
    browser.js("const field = document.querySelector(arguments[0]); field.focus(); field.dataset.mark = 'same';", program)
    page.session.flash("CPU1", "firmware/hello.elf")
    page.wait(f"document.querySelector(\"{program}\").value === 'firmware/hello.elf'")
    assert browser.js("return document.activeElement === document.querySelector(arguments[0]);", program)
    browser.keys(*"x")
    assert browser.js("return document.querySelector(arguments[0]).value.length;", program) == len("firmware/hello.elf") + 1
    # What is marked stays marked as well: what is typed next is instead of it,
    # and that is what is flashed.
    browser.keys(firefox.BACKSPACE)
    assert browser.js(read, program)[0] == "firmware/hello.elf"
    browser.js("document.querySelector(arguments[0]).select();", program)
    page.session.flash("CPU1", "firmware/blink.elf")
    page.wait(f"document.querySelector(\"{program}\").value === 'firmware/blink.elf'")
    browser.keys(*"firmware/shell.elf", firefox.ENTER)
    page.wait("highball.state.parts.find((part) => part.id === 'CPU1').firmware.elf === 'firmware/shell.elf'")
    assert browser.errors() == []


def test_what_is_typed_about_a_part_is_not_for_one_of_that_name_in_another_project(browser, serve, tmp_path):
    # Two of them have the same name, in two directories.
    projects = [tmp_path / "one" / "board.json", tmp_path / "two" / "other.json", tmp_path / "three" / "other.json"]
    for project in projects:
        project.parent.mkdir()
        s = hb.Session("half")
        s.place("esp32", at="I3")
        s.save(project)
    url = serve("board.json", "--paused", cwd=projects[0].parent)
    page = Page(browser, url, projects[0], parts=1)
    page.click("[data-part='ESP1'] .esp32-can")
    program = "#selection input.firmware[data-field='elf']"
    page.wait(f"document.querySelector(\"{program}\")")

    # The server ends, and another begins at the same address. It is version 0
    # of each project that is shown, as long as none has been edited; and one
    # has, by a script, before the page is back.
    for project, edited, expected in (
        (projects[0], False, "half typed.elf"),
        (projects[1], False, ""),
        (projects[2], False, ""),
        (projects[0], True, ""),
    ):
        browser.js("const field = document.querySelector(arguments[0]); field.focus(); field.value = 'half typed.elf';", program)
        serve.processes[-1].terminate()
        serve.processes[-1].wait(timeout=5)
        page.wait("document.querySelector('#status').className === 'disconnected'")
        assert serve(project.name, "--paused", port=int(url.rpartition(":")[2]), cwd=project.parent) == url
        if edited:
            hb.attach(url).place("resistor", a="A25", b="A28")
        browser.wait_for(f"document.querySelector('#status').className === 'connected' && highball.state.file === '{project}'", 20)
        page.wait(f"document.querySelectorAll('#board .part').length === {1 + edited}")
        assert browser.js("return highball.state.version;") == int(edited)
        time.sleep(0.2)
        # Nor is what is typed on: this key would remove the part.
        browser.keys("x", firefox.BACKSPACE)
        assert page.selected() == ("ESP1" if expected else None)
        page.click("[data-part='ESP1'] .esp32-can")
        page.wait(f"highball.ui.selected === 'ESP1' && document.querySelector(\"{program}\")")
        assert browser.js("return document.querySelector(arguments[0]).value;", program) == expected
    assert browser.errors() == []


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


# ------------------------------------------------------------ an ESP32


@pytest.fixture
def esp(empty) -> Page:
    """An ESP32 on the empty board, pin 1 in I3: its board is over rows B to H
    of columns 3 to 21, and its antenna over rows C to G of columns 1 and 2.
    What earlier tests left in the browser's console is forgotten."""
    empty.session.place("esp32", at="I3")
    empty.wait_part("ESP1")
    empty.wait("document.querySelector(\"[data-part='ESP1'] .esp32-body\")")
    empty.browser.errors()
    return empty


def at_of(part_id: str) -> str:
    return f"highball.state.parts.find((part) => part.id === '{part_id}')?.at"


def refused(page: Page, words: str) -> None:
    """Wait for a refusal to be shown, word for word."""
    page.wait(f"[...document.querySelectorAll('#toasts .toast.error')].some((toast) => toast.textContent === {json.dumps(words)})")


def hover(page: Page) -> str:
    return page.browser.js("return document.querySelector('#hover').textContent;")


def test_an_esp32_drops_across_the_board_and_turns_round(empty):
    page, browser = empty, empty.browser
    browser.errors()
    (ax, _), (bx, _) = page.hole("A1"), page.hole("A2")
    pitch = bx - ax
    # The palette has it under the name the library gives it.
    assert browser.js("return document.querySelector(\".palette-item[data-kind='esp32']\").textContent;") == "ESP32-DevKitC V4"
    page.click(".palette-item[data-kind='esp32']")
    assert "pin 1 in row I or J" in browser.js("return document.querySelector('#hint').textContent;")

    # Its two rows of pins are ten holes apart. From row F it would not
    # reach across: pin 1 goes in the nearest row from which it does, with
    # the middle of the board under the pointer.
    browser.move(*page.hole("F12"))
    page.wait("document.querySelector('.ghost.valid .ghost-body')")
    # The preview is of the board over its pins, with its antenna beyond
    # them, and of the holes under it that it leaves to wires.
    assert (page.count(".ghost .ghost-pin"), page.count(".ghost .ghost-open"), page.count(".ghost .ghost-overhang")) == (38, 143, 1)
    page.click_hole("F12")
    esp = page.wait_part("ESP1")
    assert esp["at"] == "I3" and len(esp["pins"]) == 38 and len(esp["wire_only"]) == 143
    assert page.selected() == "ESP1" and browser.js("return highball.ui.tool;") is None

    # Drawn as the board it is: a pad for every pin, and beside it what is
    # printed there on the real one. Pin 1 has the square pad.
    page.wait("document.querySelector(\"[data-part='ESP1'] .esp32-can\")")
    assert page.count("[data-part='ESP1'] .computer-pin") == 38
    printed = browser.js("return [...document.querySelectorAll(\"[data-part='ESP1'] .esp32-pin-name\")].map((text) => text.textContent);")
    assert printed[:6] == ["3V3", "EN", "VP", "VN", "34", "35"] and printed[18:21] == ["5V", "CLK", "D0"] and printed[37] == "GND"
    square = "[...document.querySelectorAll(\"[data-part='ESP1'] rect.computer-pin\")].map((pad) => pad.querySelector('title').textContent)"
    assert browser.js(f"return {square};") == ["ESP1.1 3V3 (I3): 1"]
    # The antenna is at the end where pin 1 is, beyond the pins; the USB
    # socket is at the other end, with the two buttons, EN on pin 1's side.
    assert page.centre("[data-part='ESP1'] .esp32-antenna")[0] < page.hole("I3")[0] - pitch
    assert page.centre("[data-part='ESP1'] .esp32-usb")[0] > page.hole("I20")[0]
    buttons = "[...document.querySelectorAll(\"[data-part='ESP1'] .esp32-button\")].map((button) => [button.dataset.button, button.querySelector('text').textContent])"
    assert browser.js(f"return {buttons};") == [["en", "EN"], ["boot", "Boot"]]
    assert page.centre("[data-button='en']")[1] > page.centre("[data-button='boot']")[1]
    # The board itself lies under the holes, which show through it; the
    # rest of it lies over the wires.
    assert page.count("#board .hole.under-board") == 143
    assert browser.js(
        "const following = (a, b) => Boolean("
        "  document.querySelector(a).compareDocumentPosition(document.querySelector(b)) & Node.DOCUMENT_POSITION_FOLLOWING);"
        "return [following('#board .esp32-board', '#board .layer-holes'), following('#board .layer-wires', \"#board [data-part='ESP1']\")];"
    ) == [True, True]

    # A picture of the board has it in, drawn by rules that travel with it.
    svg = browser.js_async("return await (await highball.exportBoard('svg')).text();")
    root = ET.fromstring(svg)
    classes = [node.get("class", "") for node in root.iter()]
    assert sum("esp32-board" in c.split() for c in classes) == 1 and sum("kind-esp32" in c.split() for c in classes) == 1
    assert ".esp32-board" in root.find("{http://www.w3.org/2000/svg}style").text
    assert not any("selected" in c.split() for c in classes)

    # With the pointer down in row J, that is the row pin 1 goes in; and at
    # the end of the board it is kept on the board.
    page.session.remove("ESP1")
    page.wait_gone("ESP1")
    page.click(".palette-item[data-kind='esp32']")
    browser.move(*page.hole("J29"))
    page.wait("document.querySelector('.ghost.valid .ghost-body')")
    page.click_hole("J29")
    assert page.wait_part("ESP1")["at"] == "J12"

    # R turns it round where it stands: what is on it turns with it. Its
    # antenna now hangs over the end of the breadboard, and the drawing
    # grows to take it in.
    box = "document.querySelector('#board').getAttribute('viewBox')"
    assert browser.js(f"return {box};") == "0 0 792 513.6"
    browser.keys("r")
    page.wait(f"{at_of('ESP1')} === 'B30'")
    page.wait(f"{box} === '0 0 820 513.6'")
    page.wait(f"{square}[0] === 'ESP1.1 3V3 (B30): 1'")
    assert page.centre("[data-part='ESP1'] .esp32-antenna")[0] > page.hole("B30")[0] + pitch
    assert page.centre("[data-part='ESP1'] .esp32-usb")[0] < page.hole("B13")[0]
    assert page.centre("[data-button='en']")[1] < page.centre("[data-button='boot']")[1]

    # Dragged, it moves along the board in the rows it is in, as it is
    # turned: pin 1 stays in row B, until R turns it back.
    x, y = page.centre("[data-part='ESP1'] .esp32-can")
    browser.drag((x, y), (x - 3 * pitch, y))
    page.wait(f"{at_of('ESP1')} === 'B27'")
    page.wait(f"{box} === '0 0 792 513.6'")
    browser.keys("r")
    page.wait(f"{at_of('ESP1')} === 'J9'")

    # The same at the other end, in the first columns.
    page.session.update("ESP1", at="J1")
    page.wait(f"{box} === '-28 0 820 513.6'")
    left = browser.js("return document.querySelector('#board').getBoundingClientRect().x;")
    assert page.centre("[data-part='ESP1'] .esp32-antenna")[0] - 1.2 * pitch > left
    page.session.update("ESP1", at="J9")
    page.wait(f"{box} === '0 0 792 513.6'")
    assert browser.errors() == []


def test_the_preview_of_an_esp32_has_the_holes_under_it_right_before_the_server_says(empty):
    page, browser = empty, empty.browser
    browser.errors()
    # The preview as it is drawn while there is no answer yet: without the
    # list of holes. Which of them does it mark?
    guess = (
        "highball.view.drawGhost({ kind: 'board', holes: arguments[0], valid: true });"
        "const middle = (mark, at, size) => Number(mark.getAttribute(at)) + Number(mark.getAttribute(size)) / 2;"
        "const marked = [...document.querySelectorAll('.ghost .ghost-open')].map((mark) => {"
        "  const [x, y] = [middle(mark, 'x', 'width'), middle(mark, 'y', 'height')];"
        "  return [...highball.view.holes.values()].find((hole) => Math.hypot(hole.x - x, hole.y - y) < 1)?.id;"
        "});"
        "highball.view.drawGhost(null);"
        "return marked;"
    )
    # Wherever it can go: in each of its four rows, with the antenna over
    # the breadboard, partly over it, and beyond its end.
    places = [f"{row}{column}" for row in "IJ" for column in range(1, 13)]
    places += [f"{row}{column}" for row in "AB" for column in range(19, 31)]
    counts = set()
    for at in places:
        would = page.session.command("place", kind="esp32", at=at, dry_run=True)
        marked = browser.js(guess, would["holes"])
        assert sorted(marked) == sorted(would["wire_only"]), at
        counts.add(len(marked))
    assert counts == {133, 138, 143, 148}
    assert browser.errors() == []


def test_wires_are_run_under_the_board_of_an_esp32(esp):
    page, browser = esp, esp.browser
    page.mode("wire")
    assert "under an ESP32's board" in browser.js("return document.querySelector('#hint').textContent;")

    # The board steps back as the other parts do, but for its pins and what
    # is printed beside them: a wire is run by those names.
    pieces = ("", " .esp32-can", " .esp32-pin-name", " .computer-pin")
    assert [page.style(f"[data-part='ESP1']{piece}", "opacity") for piece in pieces] == ["1", "0.4", "1", "1"]
    # A hole under the board is a hole like any other: outlined while it is
    # free, and pointing at it shows its strip, with the pin that is on it.
    assert page.style("[data-hole='C5']", "strokeWidth") == "1.6px"
    browser.move(*page.hole("C5"))
    page.wait("document.querySelectorAll('#board .hole.same-net').length === 5")
    assert re.fullmatch(r"C5 · under ESP1 · net N\d+ · Z", hover(page)), hover(page)
    browser.move(*page.hole("A5"))
    page.wait("document.querySelector('#hover').textContent.startsWith('A5')")
    assert re.fullmatch(r"A5 · ESP1\.GPIO22 · net N\d+ · Z", hover(page)), hover(page)

    # From such a hole to a rail: the wire goes exactly there.
    page.click_hole("C5")
    page.wait("highball.ui.wireFrom === 'C5'")
    page.click_hole("T-5")
    wire = page.wait_part("W1")
    assert (wire["from"], wire["to"]) == ("C5", "T-5")
    # The hole is taken now, as any hole with a lead in it is.
    page.wait("document.querySelector(\"[data-hole='C5']\").classList.contains('occupied')")
    assert page.style("[data-hole='C5']", "opacity") == "0.4"

    # Between two holes under the board, one click straight after the
    # other: the two ends of a wire, and no double click on the board.
    page.click_hole("D8")
    page.click_hole("G12")
    wire = page.wait_part("W2")
    assert (wire["from"], wire["to"]) == ("D8", "G12")
    assert layout_of(page) == "board"

    # A wire is picked up by a click where it runs under the board, as it
    # is anywhere, though all of it be there.
    (x0, y0), (x1, y1) = page.hole("C5"), page.hole("T-5")
    browser.click((x0 + x1) / 2, (y0 + y1) / 2)
    page.wait("highball.ui.selected === 'W1'")
    (x0, y0), (x1, y1) = page.hole("D8"), page.hole("G12")
    browser.click((x0 + x1) / 2, (y0 + y1) / 2)
    page.wait("highball.ui.selected === 'W2'")
    browser.keys(firefox.DELETE)
    page.wait_gone("W2")

    # From a pin of the row whose strips are all under the board, the wire
    # lands on one of those holes: the one nearest to where it is going.
    page.click_hole("A10")
    page.wait("highball.ui.wireFrom === 'A10'")
    page.click_hole("T+10")
    wire = page.wait_part("W2")
    assert (wire["from"], wire["to"]) == ("B10", "T+10")

    # An end of a wire is dragged to a hole under the board as it is to
    # any hole, and from there out again.
    browser.drag(page.hole("T+10"), page.hole("G10"))
    page.wait("highball.state.parts.find((part) => part.id === 'W2').to === 'G10'")
    browser.drag(page.hole("B10"), page.hole("A25"))
    page.wait("highball.state.parts.find((part) => part.id === 'W2').from === 'A25'")
    assert page.part("W2")["to"] == "G10"

    # Two presses in one place on the board are a double click here as
    # well: its console opens, and the wire that the first began is dropped.
    browser.double_click(*page.hole("E15"))
    page.wait("document.body.dataset.layout === 'console'")
    assert browser.js("return [highball.console.computer, highball.ui.wireFrom];") == ["ESP1", None]
    assert [part["id"] for part in page.session.state()["parts"] if part["kind"] == "wire"] == ["W1", "W2"]
    assert browser.errors() == []


def test_the_preview_of_a_wire_is_red_where_the_server_would_refuse_it(esp):
    page, browser = esp, esp.browser
    # GPIO22 has the four holes of its strip under the board, and here a wire
    # in each: there is no hole left for a fifth.
    for row, column in zip("BCDE", (25, 26, 27, 28)):
        page.session.wire(f"{row}5", f"A{column}")
    page.wait("document.querySelectorAll('#board .wire').length === 4")
    before, version = page.session.save(), page.session.state()["version"]
    words = "cannot connect A5: every hole on A5:E5 is taken"
    page.mode("wire")
    # Every preview that is drawn from here on, by its color.
    browser.js(
        "window.ghosts = [];"
        "new MutationObserver((changes) => { for (const change of changes) for (const node of change.addedNodes) window.ghosts.push(node.classList[1]); })"
        "  .observe(document.querySelector('#board .layer-overlay'), { childList: true });"
    )

    def refused_over(hole: str) -> None:
        browser.move(*page.hole(hole))
        page.wait("document.querySelector('.ghost.invalid .ghost-line')")
        assert page.wait("document.querySelector('#hover.error')?.textContent") == words

    # From that pin, wherever to; and to it, from anywhere.
    page.click_hole("A5")
    refused_over("T-5")
    refused_over("J25")
    browser.keys(firefox.ESCAPE)
    page.wait("!document.querySelector('.ghost') && !document.querySelector('#hover.error')")
    assert hover(page) == "J25 · empty strip · Z"

    # A wire that has only been begun is refused nothing, whatever the last
    # one was, and neither is one to a hole that takes it.
    browser.js("window.ghosts.length = 0;")
    page.click_hole("T+7")
    browser.move(*page.hole("J27"))
    page.wait("document.querySelector('.ghost.valid .ghost-line')")
    page.wait("document.querySelector('#hover').textContent === 'J27 · empty strip · Z'")
    time.sleep(0.2)
    assert set(browser.js("return window.ghosts;")) == {"valid"}
    refused_over("A5")
    # On to the next pin, whose strip has room, the words are about that hole
    # again; and over no hole at all nothing is said.
    browser.move(*page.hole("A6"))
    page.wait("document.querySelector('.ghost.valid .ghost-line') && !document.querySelector('#hover.error')")
    page.wait("document.querySelector('#hover').textContent.startsWith('A6 · ESP1.GPIO1 · ')")
    refused_over("A5")
    (_, above), (x, below) = page.hole("E24"), page.hole("F24")
    browser.move(x, (above + below) / 2)
    page.wait("document.querySelector('.ghost.valid .ghost-line') && !document.querySelector('#hover.error')")
    assert hover(page) == ""

    # So far it has only been asked. The click is refused in the same words.
    assert page.session.save() == before and page.session.state()["version"] == version
    page.click_hole("A5")
    refused(page, words)
    assert page.session.save() == before
    assert not browser.js("return Boolean(document.querySelector('.ghost') || document.querySelector('#hover.error'));")

    # Between two free holes a wire goes just there, also where the wires
    # that are there join them already.
    for wire, start, end in (("W5", "C25", "B26"), ("W6", "E28", "D27")):
        page.click_hole(start)
        browser.move(*page.hole(end))
        page.wait("document.querySelector('.ghost.valid .ghost-line')")
        page.click_hole(end)
        placed = page.wait_part(wire)
        assert (placed["from"], placed["to"]) == (start, end)
    assert browser.errors() == []


def test_no_lead_but_the_end_of_a_wire_goes_under_an_esp32(esp):
    page, browser = esp, esp.browser
    (ax, _), (bx, _) = page.hole("A1"), page.hole("A2")
    pitch = bx - ax
    before = page.session.save()

    # The first lead of a part: the preview is red over a hole under the
    # board, and a click there is refused with the reason.
    page.click("[data-kind='resistor']")
    browser.move(*page.hole("J25"))
    page.wait("document.querySelector('.ghost.valid')")
    browser.move(*page.hole("C8"))
    page.wait("document.querySelector('.ghost.invalid')")
    page.click_hole("C8")
    refused(page, "Hole C8 is under ESP1, where only the end of a wire fits.")
    assert browser.js("return highball.ui.tool.first;") is None

    # The second lead: the server is asked, and what it answers is shown,
    # before the click and after it.
    words = "R1.b cannot go in C8: that hole is under the board of ESP1, where only the end of a wire fits"
    page.click_hole("J25")
    browser.move(*page.hole("C8"))
    page.wait("document.querySelector('.ghost.invalid')")
    assert page.wait("document.querySelector('#hover.error')?.textContent") == words
    page.click_hole("C8")
    refused(page, words)
    browser.keys(firefox.ESCAPE)

    # A chip does not go over the board either.
    page.click("[data-chip='74HC00']")
    browser.move(*page.hole("F12"))
    page.wait("document.querySelector('.ghost.invalid .ghost-body')")
    assert "that hole is under the board of ESP1, where only the end of a wire fits" in page.wait("document.querySelector('#hover.error')?.textContent")
    browser.keys(firefox.ESCAPE)
    assert page.session.save() == before

    # Nor a lead that is dragged there: it stays where it was.
    page.session.place("resistor", a="J24", b="J28")
    page.wait("document.querySelector(\"[data-part='R1']\")")
    browser.drag(page.hole("J24"), page.hole("G20"))
    refused(page, "R1.a cannot go in G20: that hole is under the board of ESP1, where only the end of a wire fits")
    assert page.part("R1")["a"] == "J24"

    # And the board does not go over a lead that is no wire's: moved over
    # one, it is told about itself.
    page.session.place("led", anode="H24", cathode="H26")
    page.session.wire("G23", "A29")
    page.wait("document.querySelector(\"[data-part='LED1']\")")
    x, y = page.centre("[data-part='ESP1'] .esp32-can")
    browser.drag((x, y), (x + 4 * pitch, y))
    refused(page, "ESP1 would cover hole H24, where LED1.anode is plugged in: only the end of a wire fits under its board")
    assert page.part("ESP1")["at"] == "I3"
    # Over the end of a wire it goes. (Not so soon after the last press as
    # to make a double click of the two.)
    page.session.remove("LED1")
    page.wait_gone("LED1")
    time.sleep(0.5)
    x, y = page.centre("[data-part='ESP1'] .esp32-can")
    browser.drag((x, y), (x + 4 * pitch, y))
    page.wait(f"{at_of('ESP1')} === 'I7'")
    assert "G23" in page.part("ESP1")["wire_only"]
    assert browser.errors() == []


def test_a_hole_under_an_esp32_is_worked_like_any_other_while_the_circuit_is_live(esp):
    page, browser = esp, esp.browser
    page.mode("interact")
    assert "The holes under an ESP32's board work too" in browser.js("return document.querySelector('#hint').textContent;")

    def drivers() -> list[tuple[str, str]]:
        return sorted((driver["hole"], driver["value"]) for driver in page.session.state()["drivers"])

    # GPIO19 is in the row of pins that has no hole in the open: the other
    # four of its strip are under the board. A click on one drives the pin
    # to 1, the next to 0, and the third lets it go.
    page.click_hole("D10")
    page.wait("highball.state.drivers[0]?.value === '1'")
    assert drivers() == [("D10", "1")] and page.session.read("ESP1.GPIO19") == "1"
    page.click_hole("D10")
    page.wait("highball.state.drivers[0]?.value === '0'")
    assert page.session.read("ESP1.GPIO19") == "0"
    page.click_hole("D10")
    page.wait("highball.state.drivers.length === 0")
    page.click_hole("D10", held=firefox.SHIFT)
    page.wait("highball.state.drivers[0]?.kind === 'clock'")
    page.session.undrive("D10")
    page.wait("highball.state.drivers.length === 0")
    # However quick two of them are, they are two clicks on the hole. The
    # board is not selected, and its console stays shut.
    browser.double_click(*page.hole("G12"))
    page.wait("highball.state.drivers.length === 1")
    time.sleep(0.2)
    assert [hole for hole, _ in drivers()] == ["G12"]
    assert page.selected() is None and layout_of(page) == "board"
    page.session.undrive("G12")
    page.wait("highball.state.drivers.length === 0")
    # The hole that a pin stands in is a hole as well; so are those beside
    # the board, and those under the antenna, which hangs over them.
    for hole, pin in (("A11", "ESP1.GPIO18"), ("J10", "ESP1.GPIO33"), ("D2", "D2")):
        page.click_hole(hole)
        page.wait(f"highball.state.drivers.some((driver) => driver.hole === '{hole}')")
        assert drivers() == [(hole, "1")] and page.session.read(pin) == "1"
        page.session.undrive(hole)
        page.wait("highball.state.drivers.length === 0")

    # What is pointed at is what a click would be on: the hole, and its net,
    # or between the holes the board.
    pitch = page.hole("D12")[0] - page.hole("D11")[0]
    x, y = page.hole("D11")
    browser.move(x, y)
    page.wait("document.querySelector('#hover').textContent.startsWith('D11 · under ESP1')")
    assert page.count("#board .hole.same-net") == 5
    browser.move(x + 0.4 * pitch, y)
    page.wait("document.querySelector('#hover').textContent === 'ESP1 · double-click for the console'")
    assert page.count("#board .hole.same-net") == 0
    # A click there is on no hole. Two of them in one place open the console.
    browser.click(x + 0.4 * pitch, y)
    time.sleep(0.5)  # so that these two are no pair with the next
    browser.double_click(x + 0.5 * pitch, y + 0.5 * pitch)
    page.wait("document.body.dataset.layout === 'console'")
    assert browser.js("return highball.console.computer;") == "ESP1"
    assert drivers() == []
    assert browser.errors() == []


def test_the_board_does_not_move_whatever_the_status_bar_says(esp):
    page, browser = esp, esp.browser
    # The longest hints there are, and why the ESP32 cannot go where it is
    # dragged: the lead of an LED is in its way.
    page.session.place("led", anode="A25", cathode="A28")
    page.wait("document.querySelector(\"[data-part='LED1']\")")
    look = (
        "const [bar, board] = ['#statusbar', '#board'].map((selector) => {"
        "  const box = document.querySelector(selector).getBoundingClientRect(); return [box.x, box.y, box.width, box.height]; });"
        "return [bar, board, document.documentElement.scrollWidth];"
    )
    cut = "const node = document.querySelector(arguments[0]); return node.scrollWidth > node.clientWidth;"
    size = browser.js("return [innerWidth, innerHeight];")
    heights = set()
    try:
        for width in (1000, 1280, 1366, 1600):
            browser.resize(width, 768)
            for mode in ("wire", "interact", "component"):
                page.mode(mode)
                browser.move(*page.centre(".brand"))
                page.wait("document.querySelector('#hover').textContent === ''")
                bar, board, wide = browser.js(look)
                assert wide == width and bar[2] == width, "the page is as wide as the window"
                heights.add(bar[3])
                for hole in ("D11", "A5", "T+20"):
                    browser.move(*page.hole(hole))
                    page.wait(f"document.querySelector('#hover').textContent.startsWith('{hole}')")
                    assert browser.js(look) == [bar, board, wide], (width, mode, hole)
                    # What is said of the hole is said whole. The hint is cut
                    # short if there is no room for it, and whole in its tooltip.
                    assert not browser.js(cut, "#hover")
                    hint_text, tooltip = browser.js("const hint = document.querySelector('#hint'); return [hint.textContent, hint.title];")
                    assert tooltip == hint_text and (mode == "component" or "under an ESP32's board" in tooltip)
                    if width == 1000 and mode == "wire":
                        assert browser.js(cut, "#hint")
            pitch = page.hole("A2")[0] - page.hole("A1")[0]
            x, y = page.centre("[data-part='ESP1'] .esp32-can")
            browser.press(x, y)
            browser.move(x + pitch, y)
            browser.move(x + 6 * pitch, y)
            assert "LED1.anode is already there" in page.wait("document.querySelector('#hover.error')?.textContent")
            assert browser.js(look) == [bar, board, wide], (width, "dragged")
            assert not browser.js(cut, "#hover")
            browser.move(x, y)
            page.wait("!document.querySelector('.ghost')")
            browser.release()
    finally:
        browser.resize(*size)
    assert len(heights) == 1
    assert page.part("ESP1")["at"] == "I3"
    assert browser.errors() == []


def live_on_a_full_size_board(page: Page) -> float:
    """The ESP32 on a full-size board instead, in Interact mode: there it is
    drawn smallest. Returns how far apart the holes are, in pixels."""
    page.session.new("full")
    page.session.place("esp32", at="I3")
    page.wait("document.querySelectorAll('#board .hole').length === 830 && document.querySelector(\"[data-part='ESP1'] .esp32-body\")")
    page.mode("interact")
    return page.hole("A2")[0] - page.hole("A1")[0]


def test_the_console_of_an_esp32_opens_from_between_the_holes_of_a_full_size_board(esp):
    page, browser = esp, esp.browser
    pitch = live_on_a_full_size_board(page)
    assert 17 < pitch < 19
    (x, y), (next_x, next_y) = page.hole("D11"), page.hole("E12")
    # On a hole, or on its edge, a double click is two clicks on the hole.
    for off in (0, 0.18 * pitch):
        browser.double_click(x + off, y - off)
        page.wait("highball.state.drivers.length === 1")
        time.sleep(0.5)
        assert [driver["hole"] for driver in page.session.state()["drivers"]] == ["D11"]
        assert layout_of(page) == "board"
        page.session.undrive("D11")
        page.wait("highball.state.drivers.length === 0")
    # In the middle of four holes, on the can, and on what is printed in the
    # middle of the board, it is a double click on the ESP32.
    for at in (
        ((x + next_x) / 2, (y + next_y) / 2),
        page.centre("[data-part='ESP1'] .esp32-can-name"),
        page.centre("[data-part='ESP1'] .computer-lamp"),
    ):
        browser.double_click(*at)
        page.wait("document.body.dataset.layout === 'console'")
        page.click(".layouts [data-layout='board']")
        page.wait("document.body.dataset.layout === 'board'")
        time.sleep(0.5)
    assert page.session.state()["drivers"] == []
    assert browser.errors() == []


def test_the_buttons_on_an_esp32_are_pressed_as_a_push_button_is(esp):
    page, browser = esp, esp.browser
    page.session.place("button", id="SW1", a="A24", b="A27")
    page.wait_part("SW1")
    cap = "[data-part='ESP1'] [data-button='{}'] .esp32-button-cap"
    # Each by where it is pressed, what its being held is in the state, and
    # what it does: the three take the same series of gestures.
    buttons = (
        ("[data-part='SW1'] .button-body", "[data-part='SW1'] .button-cap", "SW1", "closed", lambda state: state["closed"]),
        (cap.format("en"), cap.format("en"), "ESP1", "buttons.en", lambda state: state["buttons"]["en"] and state["reset"]),
        (cap.format("boot"), cap.format("boot"), "ESP1", "buttons.boot", lambda state: state["buttons"]["boot"]),
    )

    # Where parts are moved they are part of the board: a press takes it.
    page.click(cap.format("en"))
    page.wait("highball.ui.selected === 'ESP1'")
    assert page.part("ESP1")["state"]["buttons"] == {"en": False, "boot": False}
    page.mode("interact")
    away = page.centre("#inspector h2")
    colors = set()
    for press_at, drawn, part_id, field, down in buttons:
        held = f"highball.state.parts.find((part) => part.id === '{part_id}').state.{field}"

        def is_held() -> bool:
            return bool(down(page.part(part_id)["state"]))

        def let_go() -> None:
            page.wait(f"!{held} && document.querySelector(\"{drawn}\").classList.contains('up')")
            assert not is_held()
            assert page.part("ESP1")["state"]["buttons"] == {"en": False, "boot": False}

        let_go()
        color = page.style(drawn, "fill")
        size = float(browser.js("return document.querySelector(arguments[0]).getAttribute('r');", drawn))
        # Down is pressed, and up is let go. Meanwhile the cap is down.
        browser.press(*page.centre(press_at))
        page.wait(f"{held} && document.querySelector(\"{drawn}\").classList.contains('down')")
        assert is_held()
        colors.add((color, page.style(drawn, "fill")))
        assert float(browser.js("return document.querySelector(arguments[0]).getAttribute('r');", drawn)) < size
        browser.release()
        let_go()
        # Held, it stays held while the pointer goes elsewhere, and is let go
        # wherever that comes up.
        browser.press(*page.centre(press_at))
        page.wait(held)
        browser.move(*away)
        time.sleep(0.2)
        assert is_held()
        browser.release()
        let_go()
        # The window may lose the pointer, and a key may change the mode.
        for lose in (
            lambda: browser.js("window.dispatchEvent(new PointerEvent('pointercancel'));"),
            lambda: browser.keys("c"),
        ):
            browser.press(*page.centre(press_at))
            page.wait(held)
            lose()
            let_go()
            browser.release()
            page.mode("interact")
        # The page lets go of what it holds, and of nothing else: a button
        # that a script holds is not let go by a click.
        name = field.partition(".")[2] or None
        page.session.press(part_id, name)
        page.wait(held)
        browser.click(*away)
        time.sleep(0.2)
        assert is_held()
        page.session.release(part_id, name)
        let_go()
    # The three look the same, released and held.
    [(released, pressed)] = colors
    assert released != pressed
    assert layout_of(page) == "board" and page.session.state()["drivers"] == []

    # On the circuit board there is the push button alone to be pressed: the
    # ESP32's are on its own board, which only plugs in there.
    browser.keys("p")
    page.wait("document.querySelector(\"#pcb [data-part='SW1'] .button-cap.up\")")
    assert page.count("#pcb [data-button]") == 0
    browser.press(*page.centre("#pcb [data-part='SW1'] .button-cap"))
    page.wait("document.querySelector(\"#pcb [data-part='SW1'] .button-cap.down\")")
    assert page.part("SW1")["state"]["closed"]
    browser.release()
    page.wait("document.querySelector(\"#pcb [data-part='SW1'] .button-cap.up\")")
    assert not page.part("SW1")["state"]["closed"]
    assert browser.errors() == []


def test_each_finger_lets_go_of_the_button_that_it_has_pressed_itself(esp):
    page, browser = esp, esp.browser
    page.session.place("button", id="SW1", a="A24", b="A27")
    page.wait_part("SW1")
    page.mode("interact")
    boot, en, button = (
        page.centre(selector)
        for selector in (
            "[data-part='ESP1'] [data-button='boot'] .esp32-button-cap",
            "[data-part='ESP1'] [data-button='en'] .esp32-button-cap",
            "[data-part='SW1'] .button-cap",
        )
    )
    held = (
        "(({ parts }) => [parts.find((part) => part.id === 'ESP1').state.buttons.boot,"
        " parts.find((part) => part.id === 'ESP1').state.buttons.en,"
        " parts.find((part) => part.id === 'SW1').state.closed].map(Number).join(' '))(highball.state)"
    )

    def now(boot: int, en: int, button: int) -> None:
        page.wait(f"{held} === '{boot} {en} {button}'")

    # Into download mode by hand, as on the real board: Boot is held, EN is
    # pressed and let go, and then Boot. Whichever goes first, the other
    # stays.
    for first, left in ((2, (1, 0, 0)), (1, (0, 1, 0))):
        browser.press(*boot, kind="touch")
        now(1, 0, 0)
        browser.press(*en, kind="touch", finger=2)
        now(1, 1, 0)
        browser.release(kind="touch", finger=first)
        now(*left)
        browser.release(kind="touch", finger=3 - first)
        now(0, 0, 0)
    # A push button on the breadboard is no different, and nor is the mouse.
    browser.press(*button, kind="touch")
    now(0, 0, 1)
    browser.press(*boot)
    now(1, 0, 1)
    browser.release(kind="touch")
    now(1, 0, 0)
    browser.release()
    now(0, 0, 0)
    # Two on the same button hold it until the last of them is lifted.
    for first in (1, 2):
        browser.press(*boot, kind="touch")
        now(1, 0, 0)
        browser.press(boot[0] + 2, boot[1], kind="touch", finger=2)
        page.wait("highball.ui.pressed.size === 2")
        browser.release(kind="touch", finger=first)
        page.wait("highball.ui.pressed.size === 1")
        browser.press(*en)
        now(1, 1, 0)
        browser.release()
        now(1, 0, 0)
        browser.release(kind="touch", finger=3 - first)
        now(0, 0, 0)
    # The push button of the circuit board is one too.
    browser.keys("p")
    page.wait("document.querySelector(\"#pcb [data-part='SW1'] .button-cap\")")
    browser.press(*page.centre("#pcb [data-part='SW1'] .button-cap"), kind="touch")
    now(0, 0, 1)
    browser.release(kind="touch")
    now(0, 0, 0)
    browser.keys("b")
    page.mode("interact")
    # What ends all that is going on lets go of them all.
    browser.press(*boot, kind="touch")
    browser.press(*button, kind="touch", finger=2)
    now(1, 0, 1)
    browser.keys("c")
    now(0, 0, 0)
    browser.release(kind="touch")
    browser.release(kind="touch", finger=2)
    assert browser.js("return highball.ui.pressed.size;") == 0
    assert browser.errors() == []


def test_a_finger_holds_a_button_for_as_long_as_it_rests_on_it(esp):
    page, browser = esp, esp.browser
    page.session.place("button", id="SW1", a="A24", b="A27")
    page.wait_part("SW1")
    page.mode("interact")
    closed = "highball.state.parts.find((part) => part.id === 'SW1').state.closed"
    browser.js(
        "window.menus = [];"
        "window.addEventListener('contextmenu', (event) => menus.push([event.pointerType, event.defaultPrevented]));"
    )
    # To the browser a finger that stays is a long press, for which it opens a
    # menu; and then the finger is the menu's, and no longer the page's.
    for view, key in (("#board", "b"), ("#pcb", "p")):
        browser.keys(key)
        cap = f"{view} [data-part='SW1'] .button-cap"
        page.wait(f"document.querySelector(\"{cap}\")")
        at = page.centre(cap)
        browser.finger(*at, "CONTACT")
        page.wait(closed)
        page.wait("menus.length === 1")
        time.sleep(0.2)
        assert browser.js("return [menus.pop(), highball.ui.pressed.size];") == [["touch", True], 1]
        assert page.part("SW1")["state"]["closed"] is True
        browser.finger(*at, "REMOVE")
        page.wait(f"!{closed}")
        assert browser.js("return highball.ui.pressed.size;") == 0
        # One that is taken from the page all the same lets go as well.
        browser.finger(*at, "CONTACT")
        page.wait(closed)
        browser.finger(*at, "CANCEL")
        page.wait(f"!{closed}")
        assert browser.js("return highball.ui.pressed.size;") == 0
    # The menu is still there for the other button of a mouse.
    menu = "return window.dispatchEvent.call(document.querySelector('#board'), new PointerEvent('contextmenu', { pointerType: 'mouse', bubbles: true, cancelable: true }));"
    assert browser.js(menu) is True
    assert browser.errors() == []


def test_a_finger_finds_a_button_that_has_been_drawn_afresh_at_that_moment(esp):
    page, browser = esp, esp.browser
    page.session.place("button", id="SW1", a="A24", b="A27")
    page.wait_part("SW1")
    browser.js(
        "window.down = [];"
        "window.addEventListener('pointerdown', (event) => down.push(event.target.closest('[data-part]')?.dataset.part ?? null), true);"
    )
    # Every state that arrives draws all of the board. This one does nothing else.
    for view, key in (("#board", "b"), ("#pcb", "p")):
        browser.keys(key)
        cap = f"{view} [data-part='SW1'] .button-cap"
        page.wait(f"document.querySelector(\"{cap}\")")
        at = page.centre(cap)
        browser.js("window.drawing = setInterval(() => highball.setMode('interact'), 1);")
        for _ in range(12):
            browser.press(*at, kind="touch")
            browser.release(kind="touch")
        browser.js("clearInterval(window.drawing);")
        assert browser.js("return down.splice(0);") == ["SW1"] * 12
    assert browser.errors() == []


def test_the_buttons_on_an_esp32_say_what_they_are_and_leave_the_holes_beside_them_alone(esp):
    page, browser = esp, esp.browser
    pitch = live_on_a_full_size_board(page)
    held = "highball.state.parts.find((part) => part.id === 'ESP1').state.buttons"
    for name, says, title, corners in (
        ("en", "ESP1 · EN button: holds it in reset", "ESP1: EN button", ("G19", "G20", "H19", "H20")),
        ("boot", "ESP1 · Boot button: puts GPIO0 at ground", "ESP1: Boot button", ("B19", "B20", "C19", "C20")),
    ):
        button = f"[data-part='ESP1'] [data-button='{name}']"
        x, y = page.centre(f"{button} .esp32-button-body")
        assert browser.js("return document.querySelector(arguments[0]).textContent;", f"{button} title") == f"{title}, released"
        # It is 24 pixels wide to the pointer, a little more than is drawn,
        # and tells it what it is.
        for dx, dy in ((0, 0), (11, 0), (-11, 0), (0, 11), (0, -11), (3, 3), (-3, 3)):
            browser.press(x + dx, y + dy)
            page.wait(f"{held}.{name}")
            assert browser.js("return document.querySelector('#hover').textContent;") == says, (dx, dy)
            assert browser.js("return document.querySelector(arguments[0]).textContent;", f"{button} title") == f"{title}, held"
            browser.release()
            page.wait(f"!{held}.{name}")
        assert page.count("#board .hole.same-net") == 0
        # It lies between four holes, over a corner of each. They are holes
        # all the same, corner and all.
        for hole in corners:
            hx, hy = page.hole(hole)
            for part in (0, 0.18):
                towards = part * pitch
                browser.click(hx + (towards if x > hx else -towards), hy + (towards if y > hy else -towards))
                page.wait("highball.state.drivers.length === 1")
                assert page.session.state()["drivers"][0]["hole"] == hole
                page.session.undrive(hole)
                page.wait("highball.state.drivers.length === 0")
        # And a little further out it is the board.
        browser.move(x + 0.8 * pitch, y)
        page.wait("document.querySelector('#hover').textContent === 'ESP1 · double-click for the console'")

    # Neither two presses on a button nor one on it and one beside it, in
    # either order, are a double click on the board; nor are two beside it
    # with one on it in between.
    x, y = page.centre("[data-button='en'] .esp32-button-body")
    edge, beside = (x + 0.6 * pitch, y), (x + 0.75 * pitch, y)
    for presses in ((edge, edge), (edge, beside), (beside, edge), (beside, edge, beside)):
        for at in presses:
            browser.click(*at)
        time.sleep(0.5)
        assert layout_of(page) == "board"
        assert page.part("ESP1")["state"]["buttons"] == {"en": False, "boot": False}
    browser.double_click(*beside)
    page.wait("document.body.dataset.layout === 'console'")
    page.click(".layouts [data-layout='board']")
    page.wait("document.body.dataset.layout === 'board'")

    # Turned round, the board has its buttons at the other end. There they
    # are found, and no longer where they were.
    page.session.update("ESP1", at="A21")
    page.wait(f"{at_of('ESP1')} === 'A21'")
    browser.press(*page.centre("[data-button='boot'] .esp32-button-cap"))
    page.wait(f"{held}.boot && !{held}.en")
    browser.release()
    page.wait(f"!{held}.boot")
    for one, other in (("G19", "H20"), ("B19", "C20")):
        (x, y), (other_x, other_y) = page.hole(one), page.hole(other)
        browser.move((x + other_x) / 2, (y + other_y) / 2)
        page.wait("document.querySelector('#hover').textContent === 'ESP1 · double-click for the console'")
        browser.move(x, y)
        page.wait(f"document.querySelector('#hover').textContent.startsWith('{one} · under ESP1')")
    # A picture of the board shows a held button as it is.
    page.session.press("ESP1", "en")
    page.wait(f"{held}.en")
    svg = browser.js_async("return await (await highball.exportBoard('svg')).text();")
    root = ET.fromstring(svg)
    classes = [node.get("class", "").split() for node in root.iter()]
    assert [c[1] for c in classes if "esp32-button-cap" in c] == ["down", "up"]
    assert ".esp32-button-cap.down" in root.find("{http://www.w3.org/2000/svg}style").text
    assert browser.errors() == []


@machines.needs_esp32
def test_the_en_button_on_the_page_starts_the_firmware_of_an_esp32_again(esp):
    # The program keeps the number of its start in its flash, which EN does
    # not touch, and prints it. The clock is stepped by hand, a little at a
    # time, so that a machine with much to do takes longer and no more: a
    # start is 0.3 s of the ESP32's time, and many times that of ours.
    page, browser = esp, esp.browser
    page.session.pause()
    page.session.flash("ESP1", ROOT / "tests" / "firmware" / "esp32" / "flash.elf")
    page.click(".layouts [data-layout='split']")
    page.mode("interact")

    def starts(count: int) -> None:
        page.wait("document.querySelector('#console-status').textContent === 'ESP1: ready to start'")
        for _ in range(10):
            page.session.step("31ms")
        page.wait(f"document.querySelector('#console-text').textContent.endsWith('flash: start {count}\\nflash: wrote {count}\\ndone\\n')")
        assert page.part("ESP1")["state"]["boot"] == count

    starts(1)
    browser.press(*page.centre("[data-part='ESP1'] [data-button='en'] .esp32-button-cap"))
    page.wait("document.querySelector('#console-status').textContent === 'ESP1: off'")
    page.wait("!document.querySelector('#console-text').textContent.includes('flash:')")
    assert page.part("ESP1")["state"]["status"] == "off"
    browser.release()
    starts(2)
    assert "flash: start 1" not in serial(page)
    assert browser.errors() == []


@machines.needs_esp32
def test_an_esp32_that_runs_is_lit_and_heard_and_typed_at(esp):
    # The program says "echo" and sends back what is typed at it, and for
    # every byte of that it turns GPIO2 over. The clock is stepped by hand,
    # as it is in the test above.
    page, browser = esp, esp.browser
    page.session.pause()
    page.mode("interact")
    page.click(".layouts [data-layout='split']")
    on_the_board = (
        "const board = document.querySelector(\"#board [data-part='ESP1']\");"
        "const pad = [...board.querySelectorAll('.computer-pin')].find((one) => one.querySelector('title').textContent.startsWith('ESP1.24 '));"
        "return {"
        "  lamp: getComputedStyle(board.querySelector('.computer-lamp')).fill,"
        "  words: [...board.querySelectorAll('.esp32-legend')].map((text) => text.textContent),"
        "  title: board.querySelector(':scope > title').textContent,"
        "  pin: [pad.querySelector('title').textContent, getComputedStyle(pad).fill],"
        "};"
    )
    dark, green, red, blue = "rgb(15, 59, 42)", "rgb(81, 207, 102)", "rgb(224, 49, 49)", "rgb(28, 126, 214)"
    # What the page asks the server for besides its commands.
    browser.js("const fetch = window.fetch; window.asked = []; window.fetch = (...args) => { window.asked.push(String(args[0])); return fetch(...args); };")

    page.session.flash("ESP1", ROOT / "tests" / "firmware" / "esp32" / "echo.elf")
    page.wait("document.querySelector('#console-status').textContent === 'ESP1: ready to start'")
    seen = browser.js(on_the_board)
    assert (seen["lamp"], seen["words"]) == (dark, ["ESP32-DevKitC V4", "ready"])
    assert seen["title"] == "ESP1: ESP32-DevKitC V4, ready. Double-click for the console"
    assert seen["pin"][0] == "ESP1.24 GPIO2 (A17): Z" and seen["pin"][1] not in (red, blue)

    def time_passes_until(condition: str) -> None:
        """A little of it at a time, as much as it takes."""
        for _ in range(100):
            page.session.step("5ms")
            if browser.js(f"return Boolean({condition});"):
                return
            time.sleep(0.01)
        page.wait(condition)

    printed = "document.querySelector('#console-text').textContent"
    time_passes_until(f"{printed}.endsWith('echo\\n')")
    page.wait("document.querySelector('#console-status').textContent === 'ESP1: running'")
    seen = browser.js(on_the_board)
    assert (seen["lamp"], seen["words"]) == (green, ["ESP32-DevKitC V4", "running"])
    assert seen["title"] == "ESP1: ESP32-DevKitC V4, running. Double-click for the console"
    assert seen["pin"] == ["ESP1.24 GPIO2 (A17): 0", blue]

    # A click on the console, and the keys are the ESP32's. A byte that has
    # arrived is on the board as well: the pad of GPIO2 is red, then blue.
    assert hint(page) == "Click the console to type at ESP1."
    page.click("#console-text")
    page.wait("highball.console.typed === 'ESP1'")
    for typed, level, color in (("h", "1", red), ("i", "0", blue)):
        before = browser.js(f"return {printed};")
        browser.keys(typed)
        time_passes_until(f"{printed} !== {json.dumps(before)}")
        assert browser.js(f"return {printed};") == before + typed
        page.wait(f"[...document.querySelectorAll('#board .computer-pin title')].some((title) => title.textContent === 'ESP1.24 GPIO2 (A17): {level}')")
        assert browser.js(on_the_board)["pin"] == [f"ESP1.24 GPIO2 (A17): {level}", color]

    # Its console is its serial port all the while. An ESP32 has no picture,
    # and the page never asks for one.
    assert not shown(page, "#console-screen") and shown(page, "#console-text")
    assert [url for url in browser.js("return window.asked;") if "screen" in url] == []

    # The circuit board says that it is running, too, and that it is not
    # once EN holds it in reset.
    page.click(".views [data-view='pcb']")
    page.wait("document.querySelector(\"#pcb [data-part='ESP1']\")")
    titles = "[...document.querySelectorAll(\"#pcb [data-part='ESP1'] > title, #pcb [data-area='ESP1'] > title\")].map((title) => title.textContent)"
    drill = "document.querySelector(\"#pcb [data-pad='ESP1.24']\").nextElementSibling.getAttribute('class')"
    board = "ESP1: ESP32-DevKitC V4, {} (socket-2x19-25.4mm). Double-click for the console"
    assert browser.js(f"return [{titles}, {drill}];") == [[board.format("running")] * 2, "pcb-drill lv-0"]
    page.session.press("ESP1", "en")
    page.session.step("1ms")
    page.wait(f"{titles}[0].includes(', off ')")
    assert browser.js(f"return [{titles}, {drill}];") == [[board.format("off")] * 2, "pcb-drill lv-z"]
    assert browser.errors() == []


@machines.needs_esp32
def test_an_esp32_that_cannot_run_says_why(esp):
    page, browser = esp, esp.browser
    page.session.pause()
    page.click("[data-part='ESP1'] .esp32-can")
    page.wait("highball.ui.selected === 'ESP1' && document.querySelector('#selection input.firmware')")
    page.session.flash("ESP1", image="missing.bin")
    page.session.step("1ms")
    page.wait("highball.state.parts.find((part) => part.id === 'ESP1').state.status === 'failed'")
    message = page.part("ESP1")["state"]["message"]
    assert "missing.bin" in message

    # In the panel, among the diagnostics, and by the pointer on the board
    # and on the status of its console.
    rows = "return Object.fromEntries([...document.querySelectorAll('#selection .fields tr')].map((row) => [row.cells[0].textContent, row.cells[1].textContent]));"
    panel = browser.js(rows)
    assert (panel["Status"], panel[""]) == ("cannot run", message)
    assert message in browser.js("return document.querySelector('#diagnostics li.sev-warning').textContent;")
    title = "document.querySelector(\"[data-part='ESP1'] > title\").textContent"
    assert browser.js(f"return {title};") == f"ESP1: ESP32-DevKitC V4, failed ({message}). Double-click for the console"
    page.click(".layouts [data-layout='split']")
    status = browser.js("const status = document.querySelector('#console-status'); return [status.textContent, status.title];")
    assert status == ["ESP1: cannot run", message]
    assert hint(page) == "ESP1 is not running: there is nothing to type at."
    page.click(".layouts [data-layout='board']")

    # With a program that is there, all of that is over.
    page.session.flash("ESP1", ROOT / "tests" / "firmware" / "esp32" / "echo.elf")
    page.wait(f"{title} === 'ESP1: ESP32-DevKitC V4, ready. Double-click for the console'")
    panel = browser.js(rows)
    assert panel["Status"] == "ready to start" and "" not in panel
    assert browser.errors() == []


def test_the_panel_and_the_console_of_an_esp32(esp):
    page, browser = esp, esp.browser
    # Time stands still here, so that the board stays as it was flashed,
    # whatever would run it.
    page.session.pause()
    page.wait("highball.state.running === false")
    page.click("[data-part='ESP1'] .esp32-can")
    page.wait("highball.ui.selected === 'ESP1' && document.querySelector('#selection input.firmware')")
    panel = browser.js("return document.querySelector('#selection').textContent;")
    assert "ESP32-DevKitC V4" in panel and "nothing flashed" in panel
    # It has a supply of its own, whether or not EN lets it go.
    power = "[...document.querySelectorAll('#selection .fields tr')].find((row) => row.cells[0].textContent === 'Power').cells[1].textContent"
    on = "its own: 3.3 V, 5 V and ground are on its pins"
    assert browser.js(f"return {power};") == on
    page.session.press("ESP1", "en")
    page.wait(f"{power} === 'its own; held in reset while EN reads 0'")
    page.session.release("ESP1", "en")
    page.wait(f"{power} === {json.dumps(on)}")
    # Every pin, with what is printed beside it where that is not its name.
    assert page.count("#selection .pins tr") == 39 and "GPIO36 (VP)" in panel and "GPIO34 (" not in panel

    # What it starts in: the image of its flash, or a program. Not a kernel.
    fields = browser.js(
        "return [...document.querySelectorAll('#selection input.firmware')].map((field) => [field.dataset.field, field.value, field.title]);"
    )
    assert [field[:2] for field in fields] == [["image", ""], ["elf", ""]]
    assert "ESP-IDF, Arduino or MicroPython" in fields[0][2] and "nothing under it" in fields[1][2]
    type_in = "const field = document.querySelector(`#selection input[data-field='${arguments[0]}']`); field.focus(); field.value = arguments[1];"
    browser.js(type_in, "image", "firmware/app.bin")
    page.click("#selection button.flash")
    page.wait("highball.state.parts.find((part) => part.id === 'ESP1').firmware?.image === 'firmware/app.bin'")
    assert page.part("ESP1")["firmware"] == {"image": "firmware/app.bin"}
    page.wait("[...document.querySelectorAll('#toasts .toast')].some((toast) => toast.textContent.startsWith('Flashed ESP1'))")
    page.wait("document.querySelector('#selection .fields').textContent.includes('ready to start')")

    # One of the two: with both filled in, the server refuses, in its words.
    browser.js(type_in, "elf", "firmware/blink.elf")
    page.click("#selection button.flash")
    refused(page, 'ESP1: an ESP32 starts in an "image" or in an "elf", not in both')
    assert page.part("ESP1")["firmware"] == {"image": "firmware/app.bin"}
    browser.js(type_in, "image", "")
    page.click("#selection button.flash")
    page.wait("highball.state.parts.find((part) => part.id === 'ESP1').firmware?.elf === 'firmware/blink.elf'")
    assert page.part("ESP1")["firmware"] == {"elf": "firmware/blink.elf"}

    # A double click on it opens its console. That is its serial port and
    # nothing else: an ESP32 has no picture, and none is waited for.
    browser.double_click(*page.centre("[data-part='ESP1'] .esp32-can"))
    page.wait("document.body.dataset.layout === 'console'")
    assert browser.js("return highball.console;") == {"screen": None, "computer": "ESP1", "text": "", "typing": False, "typed": None}
    assert not shown(page, "#console-screen") and shown(page, "#console-text")
    assert browser.js("return document.querySelector('#console-status').textContent;") == "ESP1: ready to start"
    assert hint(page) == "ESP1 is not running: there is nothing to type at."
    assert "Nothing has been printed on the serial port yet." in serial(page)
    # Beside a screen that some other computer could use, it is still so.
    page.session.place("screen", at="A26")
    page.wait("highball.state.parts.some((part) => part.id === 'SCR1')")
    assert not shown(page, "#console-screen")
    assert browser.errors() == []


def test_the_words_about_the_console_speak_of_a_screen_where_there_can_be_one(empty):
    page, browser = empty, empty.browser
    words = "return [document.querySelector('#hint').textContent, document.querySelector(\".layouts [data-layout='console']\").title];"
    bring_back = "Click it to type. Board and Split, in the toolbar, bring the board back."
    with_screen = [
        f"The console of a computer on the board: its screen, and what it prints on its serial port. {bring_back}",
        "The console of a computer on the board: its screen and its serial port (3)",
    ]
    without = [
        f"The console of a computer on the board: what it prints on its serial port. {bring_back}",
        "The console of a computer on the board: its serial port (3)",
    ]
    page.session.pause()
    page.session.new("full")
    page.wait("highball.state.board === 'full'")
    page.click(".layouts [data-layout='console']")
    page.wait("document.body.dataset.layout === 'console'")
    # With no computer on the board, whichever comes may have one. An ESP32
    # has none; the other two kinds have.
    assert browser.js(words) == with_screen
    for kind, at, part_id, expected in (("esp32", "I3", "ESP1", without), ("computer", "G3", "CPU1", with_screen), ("raspberry_pi", "G3", "PI1", with_screen)):
        page.session.place(kind, at=at)
        page.wait(f"document.querySelector('#console-status').textContent.startsWith('{part_id}: ')")
        assert browser.js(words) == expected, kind
        page.session.remove(part_id)
        page.wait("document.querySelector('#console-status').textContent === 'There is no computer on the board.'")
    # With two of them there, it is the one whose console is showing.
    page.session.place("esp32", at="I3")
    page.session.place("computer", at="G30")
    page.wait("document.querySelectorAll('#console-computer option').length === 2")
    for part_id, expected in (("CPU1", with_screen), ("ESP1", without)):
        browser.js("const picker = document.querySelector('#console-computer'); picker.value = arguments[0]; picker.dispatchEvent(new Event('change'));", part_id)
        page.wait(f"highball.console.computer === '{part_id}'")
        assert browser.js(words) == expected, part_id


def test_every_pad_on_the_circuit_board_answers_the_pointer(empty):
    page, browser = empty, empty.browser
    page.session.pause()
    page.session.new("full")
    # One of every part whose outline goes round its own pads and can be
    # pressed, and some that have theirs in the open.
    page.session.place("esp32", at="I3")
    page.session.place("computer", at="G23")
    page.session.place("raspberry_pi", at="G34")
    page.session.place("screen", at="A58")
    page.session.place("button", id="SW1", a="J56", b="J59")
    page.session.place("switch", id="SW2", a="G56", b="G59")
    page.session.place("resistor", a="B55", b="B57")
    page.session.wire("D17", "A55")
    page.session.connect("PI1.GPIO17", "SW1.a")
    page.session.connect("SCR1.IN", "CPU1.VIDEO")
    page.session.connect("SW2.a", "CPU1.GP0")
    page.wait("document.querySelectorAll('#board .part').length === 7")
    browser.keys("p")
    page.wait("highball.pcb?.stats.parts === 7 && document.querySelectorAll('#pcb .pcb-part').length === 7")
    board = page.session.pcb()

    # What is found in the middle of a pad is that pad, on all of the board.
    pads = [f"{part['id']}.{pad['n']}" for part in board["parts"] for pad in part["pads"]]
    assert len(pads) == 38 + 20 + 40 + 3 + 2 + 2 + 2
    silent = browser.js(
        "return [...document.querySelectorAll('#pcb [data-pad]')].filter((pad) => {"
        "  pad.scrollIntoView({ block: 'center', inline: 'center' });"
        "  const box = pad.getBoundingClientRect();"
        "  return document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2) !== pad;"
        "}).map((pad) => pad.dataset.pad);"
    )
    assert silent == []

    def point_at(pad: str) -> tuple[float, float]:
        browser.js("document.querySelector(arguments[0]).scrollIntoView({ block: 'center', inline: 'center' });", f"[data-pad='{pad}']")
        at = page.centre(f"#pcb [data-pad='{pad}']")
        # (By way of a corner: where the mouse has not moved, nothing answers.)
        browser.move(0, 0)
        browser.move(*at)
        return at

    # It says which pad it is, and marks the copper of its net; the tooltip
    # has the name of the pin.
    nets = {net["name"]: net for net in board["nets"]}
    for pad, pin, other in (("ESP1.24", "GPIO2", "R1.1"), ("PI1.11", "GPIO17", "SW1.1"), ("SCR1.3", "IN", None), ("SW2.1", "a", None), ("SW1.1", "a", "PI1.11")):
        point_at(pad)
        page.wait(f"document.querySelector('#hover').textContent.startsWith('{pad} · net ')")
        name = re.match(r"\S+ · net (\S+) · ", hover(page))[1]
        assert hover(page).endswith(f"{len(nets[name]['pads'])} pads · {nets[name]['length']} mm of track")
        marked = browser.js("return [...document.querySelectorAll('#pcb [data-pad].same-net')].map((pad) => pad.dataset.pad);")
        on_the_net = [f"{one['part']}.{one['n']}" for one in nets[name]["pads"]]
        assert sorted(marked) == sorted(on_the_net) and pad in marked and (other is None or other in marked)
        title = browser.js("return document.querySelector(arguments[0]).textContent;", f"#pcb [data-pad='{pad}'] title")
        assert title == f"{pad} {pin} · net {name}"

    # One that no net goes to says so.
    point_at("ESP1.7")
    page.wait("document.querySelector('#hover').textContent === 'ESP1.7 · not connected'")

    # Every track answers as well, all along it, and most of them run under
    # the outline of some part.
    counted = browser.js(
        """
        const counted = { open: 0, under: 0, silent: [] };
        for (const line of document.querySelectorAll('#pcb .pcb-track')) {
          const length = line.getTotalLength(), net = line.dataset.net;
          line.scrollIntoView({ block: 'center', inline: 'center' });
          for (let at = length / 20; at < length; at += length / 10) {
            const on = line.getPointAtLength(at).matrixTransform(line.getScreenCTM());
            // (A long one has its ends out of sight.)
            const over = document.elementFromPoint(on.x, on.y);
            if (!over?.closest('#pcb')) continue;
            over.dispatchEvent(new PointerEvent('pointermove', { clientX: on.x, clientY: on.y, bubbles: true }));
            const said = document.querySelector('#hover').textContent;
            const marked = [...document.querySelectorAll('#pcb .same-net')].map((node) => node.dataset.net);
            counted[over.closest('[data-net]') ? 'open' : 'under'] += 1;
            // (Two nets may cross there, on the two sides of the board: it is the upper one that answers.)
            const [, named] = said.match(/net (\\S+) ·/) ?? [];
            if (!named || !marked.length || marked.some((one) => one !== named)) counted.silent.push([net, said]);
          }
        }
        return counted;
        """
    )
    assert counted["silent"] == [] and counted["open"] > 10 and counted["under"] > 10, counted

    # All over the outline of a part, what is not a pad of it is the part,
    # by the tooltip. (A tooltip is the title of the nearest thing with one.)
    # The outermost places are three pixels inside, however flat a part lies:
    # on the edge itself it may be the board beside it that answers.
    tooltips = (
        "const box = document.querySelector(arguments[0]).getBoundingClientRect(), found = new Set();"
        "const place = (from, size, step) => from + 3 + ((size - 6) * step) / 30;"
        "for (let across = 0; across <= 30; across++) for (let down = 0; down <= 30; down++) {"
        "  let node = document.elementFromPoint(place(box.x, box.width, across), place(box.y, box.height, down));"
        "  if (!node?.closest('#pcb')) continue;"
        "  while (node && !node.querySelector(':scope > title')) node = node.parentElement;"
        "  found.add(node ? node.querySelector(':scope > title').textContent : 'nothing with a tooltip');"
        "}"
        "return [...found];"
    )
    for part_id, pad in (("ESP1", "ESP1.10"), ("PI1", "PI1.20"), ("SCR1", "SCR1.2"), ("SW1", "SW1.1"), ("CPU1", "CPU1.5")):
        point_at(pad)
        found = browser.js(tooltips, f"#pcb [data-part='{part_id}'] .silk-body")
        title = browser.js("return document.querySelector(arguments[0]).textContent;", f"#pcb [data-part='{part_id}'] > title")
        assert title.startswith(f"{part_id}: ") and [text for text in found if not text.startswith(f"{part_id}.")] == [title]

    # A pad inside the outline of a part is still a place on that part: the
    # hand is over it, and a press there is a press on the part.
    for pad, part_id in (("ESP1.24", "ESP1"), ("ESP1.1", "ESP1"), ("PI1.11", "PI1"), ("SCR1.2", "SCR1")):
        at = point_at(pad)
        page.wait("getComputedStyle(document.querySelector('#pcb')).cursor === 'pointer'")
        browser.double_click(*at)
        page.wait("document.body.dataset.layout === 'console'")
        assert part_id in browser.js("return [highball.ui.consoleComputer, highball.ui.consoleScreen];")
        page.click(".layouts [data-layout='board']")
        page.wait("document.body.dataset.layout === 'board'")
    browser.press(*point_at("SW1.2"))
    page.wait("highball.state.parts.find((part) => part.id === 'SW1').state.closed")
    browser.release()
    page.wait("!highball.state.parts.find((part) => part.id === 'SW1').state.closed")
    browser.click(*point_at("SW2.1"))
    page.wait("highball.state.parts.find((part) => part.id === 'SW2').state.closed")
    # The pads of the module are beside its outline, and those of a resistor
    # are no more to be pressed than the rest of it.
    for pad in ("CPU1.1", "R1.1"):
        point_at(pad)
        page.wait("getComputedStyle(document.querySelector('#pcb')).cursor === 'auto'")
    # None of this is in a picture of the board.
    svg = browser.js_async("return await (await highball.exportBoard('svg')).text();")
    assert "pcb-area" not in svg and svg.count("<title>ESP1: ") == 1


def test_an_esp32_on_the_circuit_board(esp):
    page, browser = esp, esp.browser
    browser.keys("p")
    page.wait("document.querySelector(\"#pcb [data-part='ESP1'] rect.silk\")")
    board = page.session.pcb()
    socket = next(part for part in board["parts"] if part["id"] == "ESP1")
    assert socket["footprint"] == "socket-2x19-25.4mm" and len(socket["pads"]) == 38

    # Two rows of sockets inside the outline of the board that plugs into
    # them, which is 27.94 mm by 48.26 mm, with its name.
    scale = 24 / 2.54
    outline = browser.js(
        "const outline = document.querySelector(\"#pcb [data-part='ESP1'] rect.silk\");"
        "return [Number(outline.getAttribute('width')), Number(outline.getAttribute('height'))];"
    )
    assert sorted(round(side / scale, 1) for side in outline) == [27.9, 48.3]
    # Its antenna is outlined where the layout has it, over the end.
    drawn = browser.js(
        "const antenna = document.querySelector(\"#pcb [data-part='ESP1'] .pcb-antenna\");"
        "return ['x', 'y', 'width', 'height'].map((side) => Number(antenna.getAttribute(side)));"
    )
    expected = [socket["antenna"][side] * scale for side in ("x", "y", "width", "height")]
    margin = 12  # beside the board, in the drawing
    assert [round(side - margin * (index < 2), 1) for index, side in enumerate(drawn)] == [round(side, 1) for side in expected]
    words = browser.js("return [...document.querySelectorAll(\"#pcb [data-part='ESP1'] text\")].map((text) => text.textContent);")
    assert words == ["ESP32-DevKitC V4", "ESP1", "antenna", "USB"]
    # Pad 1 is the square one. It is at the antenna's end, and that is
    # where "antenna" is printed.
    pads = browser.js("return [...document.querySelectorAll(\"#pcb [data-pad^='ESP1.']\")].map((pad) => [pad.dataset.pad, pad.tagName]);")
    assert len(pads) == 38 and [name for name, tag in pads if tag == "rect"] == ["ESP1.1"]
    distance = (
        "const middle = (node) => { const box = node.getBoundingClientRect(); return [box.x + box.width / 2, box.y + box.height / 2]; };"
        "const [x, y] = middle(document.querySelector(\"#pcb [data-pad='ESP1.1']\"));"
        "const texts = [...document.querySelectorAll(\"#pcb [data-part='ESP1'] text\")];"
        "return ['antenna', 'USB'].map((word) => {"
        "  const [tx, ty] = middle(texts.find((text) => text.textContent === word));"
        "  return Math.hypot(tx - x, ty - y);"
        "});"
    )
    antenna, usb = browser.js(distance)
    assert antenna < usb / 3

    # A double click anywhere in the outline opens the console.
    left, top, width, height = browser.js(
        "const box = document.querySelector(\"#pcb [data-part='ESP1'] rect.silk\").getBoundingClientRect();"
        "return [box.x, box.y, box.width, box.height];"
    )
    places = [(left + width * across, top + height * 0.3) for across in (0.3, 0.7)]
    for place in places:
        browser.double_click(*place)
        page.wait("document.body.dataset.layout === 'console'")
        assert browser.js("return highball.console.computer;") == "ESP1"
        page.click(".layouts [data-layout='board']")
        page.wait("document.body.dataset.layout === 'board'")
    # Two quick clicks in two places of it are two clicks.
    time.sleep(0.5)  # (the first of them is no pair with the last one above)
    for place in places:
        browser.click(*place)
    time.sleep(0.2)
    assert layout_of(page) == "board"
    assert browser.errors() == []
