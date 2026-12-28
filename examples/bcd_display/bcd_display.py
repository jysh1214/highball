"""Four switches, a decoder and a seven-segment display: 0 to 9 in binary.

The four switches stand in a row, most significant bit on the left: SW8,
SW4, SW2, SW1. A 74LS48 decodes the number they set for a common-cathode
display, which shows the digit.

    uv run python examples/bcd_display/bcd_display.py                      # count 0 to 9
    uv run python examples/bcd_display/bcd_display.py --save board.json    # also save the project
    highball serve examples/bcd_display/bcd_display.json                   # see it in the browser
"""

import argparse

import highball as hb

# The row of switches, left to right. Each one: its hole on the + rail, its
# hole on a strip of its own, and the jumper from that strip to the decoder
# input for its bit (D, C, B and A are in columns 14, 10, 9 and 15).
SWITCHES = {
    "SW8": ("B+1", "J1", ("I1", "I14")),
    "SW4": ("B+3", "J3", ("G3", "G10")),
    "SW2": ("B+5", "J5", ("H5", "H9")),
    "SW1": ("B+6", "J7", ("F7", "I15")),
}


def build(s: hb.Session, decoder: str = "74LS48", tie_controls: bool = True) -> None:
    """Build the circuit on an empty half-size board.

    `decoder` is the chip in the socket; anything with a 74LS48's pinout
    fits. `tie_controls` wires its lamp-test and blanking inputs high.
    """
    s.place("power", vcc="T+1", gnd="T-1")
    s.wire("T+24", "B+24")  # bridge the top rails to the bottom ones,
    s.wire("T-25", "B-25")  # at the far end, clear of the parts

    # U1: BCD inputs on its lower row of pins, segment outputs on the upper.
    s.place(decoder, at="F9")
    s.wire("A9", "T+8")  # VCC
    s.wire("J16", "B-14")  # GND
    if tie_controls:
        # Lamp test and the two blanking inputs are not used: tie them high.
        s.wire("J11", "J12")
        s.wire("G12", "G13")
        s.wire("J13", "B+11")

    # The switches, each with a jumper to its input and, at the input, a 10k
    # pull-down to the - rail.
    for switch, (rail, strip, jumper) in SWITCHES.items():
        s.place("switch", id=switch, a=rail, b=strip)
        s.wire(*jumper)
    for strip, rail in (("J9", "B-8"), ("J10", "B-9"), ("J14", "B-12"), ("J15", "B-13")):
        s.place("resistor", a=strip, b=rail, ohms=10_000)

    # The display, with one resistor on its common cathode.
    s.place("seven_segment", at="H22")  # DS1
    s.place("resistor", a="J24", b="B-20", ohms=220)
    # One wire per segment, from the decoder's output strip to the display
    # pin's strip, spread over different rows so that none hides another.
    segment_wires = {
        "a": ("B12", "B25", "yellow"),
        "b": ("D13", "A26", "green"),
        "c": ("D14", "I25", "blue"),
        "d": ("D15", "I23", "orange"),
        "e": ("D16", "I22", "white"),
        "f": ("C10", "C23", "purple"),
        "g": ("A11", "A22", "brown"),
    }
    for start, end, color in segment_wires.values():
        s.wire(start, end, color)


def show(s: hb.Session, number: int) -> str | None:
    """Set the switches to `number` and return what the display shows."""
    for switch, weight in (("SW1", 1), ("SW2", 2), ("SW4", 4), ("SW8", 8)):
        s.set_switch(switch, closed=bool(number & weight))
    s.settle()
    return s.part("DS1")["state"]["shows"]


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--save", metavar="PATH", help="write the project to this JSON file")
    args = parser.parse_args()

    s = hb.Session()
    build(s)
    print("SW8 SW4 SW2 SW1 | shows  segments")
    for number in range(10):
        shown = show(s, number)
        bits = "   ".join(f"{number:04b}")
        print(f" {bits}  |   {shown}    {s.part('DS1')['state']['segments']}")
    show(s, 0)
    for diagnostic in s.diagnostics():
        print(f"{diagnostic['severity']}: {diagnostic['message']}")
    if args.save:
        s.save(args.save)
        print(f"saved {args.save}")


if __name__ == "__main__":
    main()
