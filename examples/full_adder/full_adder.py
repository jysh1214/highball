"""A full adder from three chips: A + B + carry in.

    sum       = A xor B xor Cin               (74HC86)
    carry out = (A and B) or (Cin and (A xor B))   (74HC08, 74HC32)

Three switches set the inputs; two LEDs show the two-bit result. On a
full-size board, with the inputs running along the top to reach the second
chip, so that no wire lies on top of another.

    uv run python examples/full_adder/full_adder.py                      # check all eight cases
    uv run python examples/full_adder/full_adder.py --save board.json    # also save the project
    highball serve examples/full_adder/full_adder.json                   # see it in the browser
"""

import argparse
import itertools

import highball as hb


def build(s: hb.Session) -> None:
    """Build the circuit on an empty full-size board."""
    s.new("full")
    s.place("power", vcc="T+50", gnd="T-50")
    s.wire("T+48", "B+48")  # bridge the top rails to the bottom ones
    s.wire("T-49", "B-49")

    chips = (("74HC86", "F12", "A12", "T+9", "J18", "B-14"),  # U1: xor
             ("74HC08", "F24", "A24", "T+19", "J30", "B-24"),  # U2: and
             ("74HC32", "F36", "A36", "T+29", "J42", "B-34"))  # U3: or
    for chip, at, vcc, vcc_rail, gnd, gnd_rail in chips:
        s.place(chip, at=at)
        s.wire(vcc, vcc_rail)
        s.wire(gnd, gnd_rail)

    # Inputs, in columns 3, 5 and 7: a switch down to the + rail, a pull-down
    # up to the - rail, and a jumper across the channel so that the signal
    # is on both halves of the board.
    for name, column, plus, minus in (("A", 3, 1, 1), ("B", 5, 3, 3), ("CIN", 7, 5, 5)):
        s.place("switch", id=name, a=f"B+{plus}", b=f"J{column}")
        s.place("resistor", a=f"A{column}", b=f"T-{minus}", ohms=10_000)
        s.wire(f"E{column}", f"F{column}", "gray")

    # To U1 along the bottom: A and B into the first xor, Cin into the second.
    s.wire("G3", "G12", "yellow")  # A   -> U1.1A
    s.wire("H5", "H13", "green")  # B   -> U1.1B
    s.wire("I7", "I16", "blue")  # Cin -> U1.2B
    s.wire("G14", "G15", "orange")  # A xor B -> U1.2A

    # To U2 along the top, coming down between the two chips.
    for start, top, down, bottom, pin, color in (
        ("B3", "B20", "E20", "G20", "G24", "yellow"),  # A   -> U2.1A
        ("C5", "C21", "E21", "H21", "H25", "green"),  # B   -> U2.1B
        ("D7", "D22", "E22", "I22", "I28", "blue"),  # Cin -> U2.2B
    ):
        s.wire(start, top, color)
        s.wire(down, "F" + down[1:], color)
        s.wire(bottom, pin, color)
    s.wire("J15", "J27", "orange")  # A xor B -> U2.2A

    # The two and terms into the or gate.
    s.wire("G26", "G36", "purple")  # A and B            -> U3.1A
    s.wire("H29", "H37", "white")  # Cin and (A xor B)  -> U3.1B

    # Results: sum from U1, carry from U3.
    s.place("resistor", a="H17", b="H19", ohms=330)
    s.place("led", id="SUM", anode="J19", cathode="B-15", color="green")
    s.place("resistor", a="G38", b="G45", ohms=330)  # out past the chip's own pins
    s.place("led", id="COUT", anode="J45", cathode="B-36", color="red")


def add(s: hb.Session, a: int, b: int, carry_in: int) -> tuple[int, int]:
    """Set the three switches; return (carry out, sum) as the LEDs show them."""
    for name, bit in (("A", a), ("B", b), ("CIN", carry_in)):
        s.set_switch(name, closed=bool(bit))
    s.settle()
    return int(s.lit("COUT")), int(s.lit("SUM"))


def check(s: hb.Session) -> None:
    """All eight input combinations add up."""
    for a, b, carry_in in itertools.product([0, 1], repeat=3):
        carry_out, total = add(s, a, b, carry_in)
        assert 2 * carry_out + total == a + b + carry_in, (a, b, carry_in)
    add(s, 0, 0, 0)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--save", metavar="PATH", help="write the project to this JSON file")
    args = parser.parse_args()

    s = hb.Session()
    build(s)
    if args.save:
        s.save(args.save)
        print(f"saved {args.save}")
    print(" A  B Cin | Cout Sum")
    for a, b, carry_in in itertools.product([0, 1], repeat=3):
        carry_out, total = add(s, a, b, carry_in)
        print(f" {a}  {b}  {carry_in}  |   {carry_out}    {total}")
    for diagnostic in s.diagnostics():
        print(f"{diagnostic['severity']}: {diagnostic['message']}")


if __name__ == "__main__":
    main()
