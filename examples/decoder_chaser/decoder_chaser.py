"""A 3-to-8 decoder and eight LEDs: one light that runs.

Three inputs select which of the eight LEDs is on. Set them by hand with the
switches, or let three clocks count in binary and watch the light run.

The 74HC138's outputs are active low: the selected one goes low and the rest
stay high. So each LED sits between a common supply (through one resistor,
which is enough because only one LED is ever on) and its output.

    uv run python examples/decoder_chaser/decoder_chaser.py                      # step through it
    uv run python examples/decoder_chaser/decoder_chaser.py --save board.json    # also save the project
    highball serve examples/decoder_chaser/decoder_chaser.json                   # see it in the browser
    uv run python examples/decoder_chaser/decoder_chaser.py --attach http://127.0.0.1:7878   # make it run
"""

import argparse

import highball as hb

# Each LED: the hole on its output's strip, and its hole on the bottom - rail.
LEDS = {
    "Y7": ("J8", "B-6"), "Y6": ("J9", "B-7"), "Y5": ("J10", "B-8"), "Y4": ("J11", "B-9"),
    "Y3": ("J12", "B-10"), "Y2": ("J13", "B-11"), "Y1": ("J14", "B-12"), "Y0": ("J15", "B-13"),
}  # fmt: skip

# Each input, most significant first so that the switches read as a binary
# number: its column, the rail holes of its switch and its pull-down, and
# the hole next to its pin on the chip.
INPUTS = (
    ("A2", 18, "B+15", "T-15", "D14"),
    ("A1", 20, "B+16", "T-16", "C15"),
    ("A0", 22, "B+18", "T-18", "B16"),
)


def build(s: hb.Session) -> None:
    """Build the circuit on an empty half-size board."""
    s.place("power", vcc="T+1", gnd="T-1")
    s.wire("T+24", "B+24")  # the bottom + rail is VCC too

    # U1 is turned around (pin 1 in the upper half), which puts outputs
    # Y0..Y6 in the lower half next to the LEDs and the inputs in the upper.
    s.place("74HC138", at="E16")
    s.wire("J16", "B+14")  # VCC
    s.wire("A9", "T-7")  # GND
    s.wire("A11", "T+9")  # E3 high, and
    s.wire("A12", "T-10")  # E2_n and
    s.wire("A13", "T-11")  # E1_n low: always enabled
    # Y7 is the one output in the upper half: bring it round the end of
    # the chip to stand next to the others.
    s.wire("D10", "D8", "white")
    s.wire("E8", "F8", "white")

    # The bottom - rail is not ground here: it is the LEDs' common supply,
    # fed from VCC through the one resistor.
    s.place("resistor", a="B+2", b="B-5", ohms=330)
    for name, (strip, rail) in LEDS.items():
        s.place("led", id=name, anode=rail, cathode=strip, color="yellow")

    # Each input: a switch to VCC below, a pull-down above, a jumper
    # across the channel, and a wire back to the chip.
    for name, column, plus, minus, pin in INPUTS:
        s.place("switch", id=name, a=plus, b=f"J{column}")
        s.place("resistor", a=f"A{column}", b=minus, ohms=10_000)
        s.wire(f"E{column}", f"F{column}", "gray")
        s.wire(pin, f"{pin[0]}{column}", "blue")


def lit(s: hb.Session) -> list[int]:
    """Which LEDs are on right now."""
    return [n for n in range(8) if s.lit(f"Y{n}")]


def select(s: hb.Session, number: int) -> list[int]:
    """Set the switches to `number`; return the LEDs that are on."""
    for bit in range(3):
        s.set_switch(f"A{bit}", closed=bool(number >> bit & 1))
    s.settle()
    return lit(s)


def run(s: hb.Session, step_ns: int) -> None:
    """Clip a clock on each input, each half as fast as the one before:
    together they count 0 to 7, moving on every `step_ns` nanoseconds."""
    for bit in range(3):
        # A closed switch ties its input to VCC, and the clock would have
        # to fight the supply for it.
        s.set_switch(f"A{bit}", closed=False)
        s.clock(f"U1.A{bit}", f"{2 * step_ns * 2**bit}ns")


def check(s: hb.Session) -> None:
    """By hand, then by clock."""
    for number in range(8):
        assert select(s, number) == [number], number
    select(s, 0)

    # A clock on each input: A0 changes every 500 ns, A1 every 1 us, A2
    # every 2 us. Sampled in the middle of each 500 ns slot, the light has
    # moved on by one each time.
    run(s, 500)
    start = s.time_ps
    seen = []
    for slot in range(16):
        s.step(f"{start + slot * 500_000 + 250_000 - s.time_ps}ps")
        seen.append(lit(s))
    assert seen == [[n % 8] for n in range(16)], seen
    s.reset()
    select(s, 0)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--save", metavar="PATH", help="write the project to this JSON file")
    parser.add_argument("--attach", metavar="URL", help="start the clocks on a board a server is showing")
    args = parser.parse_args()

    if args.attach:
        run(hb.attach(args.attach), 500_000_000)
        print("three clocks are running; the light moves twice a second")
        return

    s = hb.Session()
    build(s)
    if args.save:
        s.save(args.save)
        print(f"saved {args.save}")
    for number in range(8):
        on = select(s, number)
        print(f"A2 A1 A0 = {number:03b}   LED on: {', '.join(f'Y{n}' for n in on)}")
    for diagnostic in s.diagnostics():
        print(f"{diagnostic['severity']}: {diagnostic['message']}")


if __name__ == "__main__":
    main()
