"""One NAND gate, two switches, one LED: the highball reference circuit.

Each input of gate 1 of a 74HC00 has a toggle switch to VCC and a pull-down
resistor to ground; the output drives an LED through a series resistor. The
LED is on unless both switches are closed.

    uv run python examples/nand_led/nand_led.py                      # print the truth table
    uv run python examples/nand_led/nand_led.py --save board.json    # also save the project
    highball serve examples/nand_led/nand_led.json                   # see it in the browser
"""

import argparse
import itertools

import highball as hb


def build(s: hb.Session) -> None:
    """Build the circuit on an empty half-size board."""
    s.place("power", vcc="T+1", gnd="T-1")
    s.wire("T+2", "B+2")  # bridge the top rails to the bottom ones,
    s.wire("T-3", "B-3")  # side by side

    s.place("74HC00", at="F10")  # U1; pin 1 in F10, straddling the channel
    s.connect("U1.VCC", "T+")
    s.connect("U1.GND", "B-")

    # Inputs: a toggle switch down to the + rail, and a 10k pull-down across
    # to column 6, which is wired to ground.
    s.place("switch", a="B+8", b="J10")  # SW1 -> U1.1A
    s.place("switch", a="B+10", b="J11")  # SW2 -> U1.1B
    s.place("resistor", a="G10", b="G6", ohms=10_000)
    s.place("resistor", a="H11", b="H6", ohms=10_000)
    s.connect("R1.b", "B-")

    # Output: 330 ohm in series with the LED, to ground.
    s.place("resistor", a="H12", b="H20", ohms=330)
    s.place("led", anode="I20", cathode="B-17")


def truth_table(s: hb.Session) -> list[tuple[int, int, str, bool]]:
    """Try every position of the two switches; return (sw1, sw2, 1Y, led)."""
    rows = []
    for sw1, sw2 in itertools.product([0, 1], repeat=2):
        s.set_switch("SW1", closed=bool(sw1))
        s.set_switch("SW2", closed=bool(sw2))
        s.settle()
        rows.append((sw1, sw2, s.read("U1.1Y"), s.lit("LED1")))
    s.set_switch("SW1", closed=False)
    s.set_switch("SW2", closed=False)
    s.settle()
    return rows


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--save", metavar="PATH", help="write the project to this JSON file")
    args = parser.parse_args()

    s = hb.Session()
    build(s)
    print("SW1 SW2 | 1Y  LED")
    for sw1, sw2, y, led in truth_table(s):
        print(f" {sw1}   {sw2}  |  {y}  {'on' if led else 'off'}")
    for diagnostic in s.diagnostics():
        print(f"{diagnostic['severity']}: {diagnostic['message']}")
    if args.save:
        s.save(args.save)
        print(f"saved {args.save}")


if __name__ == "__main__":
    main()
