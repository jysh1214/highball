"""Two ways for several outputs to share one wire, and one way not to.

Left, open drain (74HC03): each output can only pull the line low, and a
resistor pulls it high when none does. Any number of them can share a line;
they cannot fight. PULL1 and PULL2 each pull the line low.

Right, tri-state (74HC125): each output drives the line both ways but can
be switched off. EN1 puts a 1 on the line, EN2 a 0. With neither, the line
floats. With both, two outputs drive it in opposite directions: the level
is unknown and highball reports the contention.

    uv run python examples/shared_bus/shared_bus.py                      # walk through it
    uv run python examples/shared_bus/shared_bus.py --save board.json    # also save the project
    highball serve examples/shared_bus/shared_bus.json                   # see it in the browser
"""

import argparse

import highball as hb

OPEN_DRAIN_LINE = "U1.1Y"
TRI_STATE_LINE = "U2.1Y"


def build(s: hb.Session) -> None:
    """Build the circuit on an empty half-size board."""
    s.place("power", vcc="T+1", gnd="T-1")
    s.wire("T+24", "B+24")  # bridge the top rails to the bottom ones
    s.wire("T-25", "B-25")

    # --- open drain: two gates of a 74HC03 on one line -------------------
    s.place("74HC03", at="F6")  # U1
    s.wire("A6", "T+5")  # VCC
    s.wire("J12", "B-10")  # GND
    s.wire("G6", "G7", "gray")  # each gate's two inputs together:
    s.wire("G9", "G10", "gray")  # it pulls low when its switch is on
    s.place("switch", id="PULL1", a="B+5", b="J6")
    s.place("resistor", a="I7", b="I4", ohms=10_000)  # pulled down to
    s.wire("J4", "B-4")  # column 4, which is ground
    s.place("switch", id="PULL2", a="B+8", b="J10")
    s.place("resistor", a="I9", b="I12", ohms=10_000)  # down to the chip's own ground pin
    s.wire("H8", "H11", "yellow")  # the shared line: 1Y and 2Y
    s.place("resistor", a="G11", b="G14", ohms=1_000)  # its pull-up, to
    s.wire("J14", "B+11", "red")  # column 14, which is VCC
    s.place("led", id="LINE1", anode="J8", cathode="B-6", color="yellow")

    # --- tri-state: two buffers of a 74HC125 on one line -----------------
    s.place("74HC125", at="F19")  # U2
    s.wire("A19", "T+16")  # VCC
    s.wire("J25", "B-21")  # GND
    s.wire("J20", "B+17", "red")  # buffer 1 has a 1 to send,
    s.wire("J23", "B-19", "black")  # buffer 2 a 0
    # The enables are active low: pulled up, and a switch grounds one.
    s.place("resistor", a="J19", b="B+16", ohms=10_000)
    s.place("resistor", a="J22", b="B+18", ohms=10_000)
    s.place("switch", id="EN1", a="I19", b="I16")  # to column 16, which is ground
    s.wire("J16", "B-14")
    s.place("switch", id="EN2", a="I22", b="I25")  # to the chip's own ground pin
    s.wire("G21", "G24", "green")  # the shared line: 1Y and 2Y
    s.place("resistor", a="H24", b="H27", ohms=330)
    s.place("led", id="LINE2", anode="J27", cathode="B-22", color="green")


def switches(s: hb.Session, **closed: bool) -> None:
    for name, state in closed.items():
        s.set_switch(name, closed=state)
    s.settle()


def errors(s: hb.Session) -> list[str]:
    return [d["code"] for d in s.diagnostics() if d["severity"] == "error"]


def check(s: hb.Session) -> None:
    s.settle()

    # Open drain: high until somebody pulls low, and no conflict ever.
    assert s.probe(OPEN_DRAIN_LINE)["code"] == "H", "held high only by the pull-up"
    assert s.lit("LINE1")
    for pull1, pull2 in ((True, False), (False, True), (True, True)):
        switches(s, PULL1=pull1, PULL2=pull2)
        assert s.read(OPEN_DRAIN_LINE) == "0" and not s.lit("LINE1")
        assert errors(s) == []
    switches(s, PULL1=False, PULL2=False)
    assert s.lit("LINE1")

    # Tri-state: one driver at a time is fine.
    assert s.read(TRI_STATE_LINE) == "Z", "nobody is driving the line"
    switches(s, EN1=True)
    assert s.read(TRI_STATE_LINE) == "1" and s.lit("LINE2")
    switches(s, EN1=False, EN2=True)
    assert s.read(TRI_STATE_LINE) == "0" and not s.lit("LINE2")
    assert errors(s) == []

    # Two at once is a fight, and it is reported as one.
    switches(s, EN1=True)
    assert s.read(TRI_STATE_LINE) == "X"
    assert errors(s) == ["contention"]
    switches(s, EN1=False, EN2=False)
    assert errors(s) == []


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--save", metavar="PATH", help="write the project to this JSON file")
    args = parser.parse_args()

    s = hb.Session()
    build(s)
    if args.save:
        s.save(args.save)
        print(f"saved {args.save}")
    s.settle()
    print("open drain:  PULL1 PULL2 -> line")
    for pull1, pull2 in ((False, False), (True, False), (False, True), (True, True)):
        switches(s, PULL1=pull1, PULL2=pull2)
        print(f"               {int(pull1)}     {int(pull2)}   ->  {s.read(OPEN_DRAIN_LINE)}")
    switches(s, PULL1=False, PULL2=False)
    print("tri-state:   EN1 EN2 -> line")
    for en1, en2 in ((False, False), (True, False), (False, True), (True, True)):
        switches(s, EN1=en1, EN2=en2)
        print(f"              {int(en1)}   {int(en2)}  ->  {s.read(TRI_STATE_LINE)}   {' '.join(errors(s))}")
    for diagnostic in s.diagnostics():
        if diagnostic["severity"] == "error":
            print(f"error: {diagnostic['message']}")


if __name__ == "__main__":
    main()
