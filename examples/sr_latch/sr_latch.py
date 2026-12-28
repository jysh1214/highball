"""Two NAND gates that remember: an SR latch.

Each gate's output feeds the other's input. Pressing S turns Q on, and it
stays on after the button is let go; pressing R turns it off again. Until
one of them has been pressed, nothing has decided what Q is, and the
simulator says so: it reads X.

    uv run python examples/sr_latch/sr_latch.py                      # try it
    uv run python examples/sr_latch/sr_latch.py --save board.json    # also save the project
    highball serve examples/sr_latch/sr_latch.json                   # see it in the browser
"""

import argparse

import highball as hb


def build(s: hb.Session) -> None:
    """Build the circuit on an empty half-size board."""
    s.place("power", vcc="T+1", gnd="T-1")
    s.wire("T+24", "B+24")  # the bottom + rail is VCC too

    s.place("74HC00", at="F10")  # U1
    s.wire("A10", "T+8")  # VCC
    s.wire("J16", "J18", "black")  # GND, by way of column 18

    # The latch: Q = NAND(S_n, Q_n) and Q_n = NAND(R_n, Q).
    s.wire("G12", "G13", "yellow")  # Q   (1Y) -> 2A
    s.wire("H15", "H11", "blue")  # Q_n (2Y) -> 1B

    # S_n and R_n rest high through a pull-up; a button pulls one low.
    s.place("resistor", a="J10", b="B+9", ohms=10_000)
    s.place("resistor", a="J14", b="B+12", ohms=10_000)
    s.place("button", id="S", a="I10", b="I7")
    s.place("button", id="R", a="I14", b="I18")
    s.wire("F7", "T-6")  # columns 7 and 18 are ground
    s.wire("F18", "T-15")

    # One LED on each output. Their cathodes share the bottom - rail, which
    # reaches ground through a single resistor.
    s.place("led", id="LED_Q", anode="J12", cathode="B-10", color="red")
    s.place("led", id="LED_QN", anode="J15", cathode="B-13", color="green")
    s.place("resistor", a="J7", b="B-6", ohms=330)


def tap(s: hb.Session, button: str) -> None:
    """Press a button and let it go again."""
    s.press(button)
    s.settle()
    s.release(button)
    s.settle()


def check(s: hb.Session) -> None:
    """Walk the latch through its states."""
    s.settle()
    assert s.read("U1.1Y") == "X", "nothing has set the latch yet"
    assert not s.lit("LED_Q") and not s.lit("LED_QN")

    tap(s, "S")
    assert (s.read("U1.1Y"), s.read("U1.2Y")) == ("1", "0")
    assert s.lit("LED_Q") and not s.lit("LED_QN"), "Q stays on after S is released"

    tap(s, "R")
    assert (s.read("U1.1Y"), s.read("U1.2Y")) == ("0", "1")
    assert s.lit("LED_QN") and not s.lit("LED_Q")

    tap(s, "R")  # resetting twice changes nothing
    assert s.lit("LED_QN") and not s.lit("LED_Q")

    # Both at once is the state a latch is not meant to be in: both outputs high.
    s.press("S")
    s.press("R")
    s.settle()
    assert (s.read("U1.1Y"), s.read("U1.2Y")) == ("1", "1")
    s.release("R")  # S is let go last, so set wins
    s.settle()
    s.release("S")
    s.settle()
    assert s.lit("LED_Q") and not s.lit("LED_QN")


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
    print(f"at power-up   Q = {s.read('U1.1Y')}")
    for button in ("S", "R", "S"):
        tap(s, button)
        print(f"after {button}       Q = {s.read('U1.1Y')}  Q_n = {s.read('U1.2Y')}")
    for diagnostic in s.diagnostics():
        print(f"{diagnostic['severity']}: {diagnostic['message']}")


if __name__ == "__main__":
    main()
