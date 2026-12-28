"""A computer on the breadboard: a program that blinks an LED.

The computer module is a 64-bit RISC-V processor with sixteen pins. What it
runs is flashed into it: here blink.elf, a program with no operating system
under it (its source is ../firmware/blink.c). It blinks the LED on GP0 twice a
second, and five times as fast while the switch on GP1 is closed. It also
says what it is doing on its serial port, which can be read back.

Running it takes the Spike RISC-V simulator (see docs/computers.md).

    uv run python examples/computer_blink/computer_blink.py                      # try it
    uv run python examples/computer_blink/computer_blink.py --save board.json    # also save the project
    highball serve examples/computer_blink/computer_blink.json                   # see it in the browser
"""

import argparse
import pathlib

import highball as hb

HERE = pathlib.Path(__file__).parent


def build(s: hb.Session) -> None:
    """Build the circuit on an empty half-size board."""
    s.set_dir(HERE)  # the firmware is named from here
    s.place("power", vcc="T+1", gnd="T-1")
    s.wire("T-25", "B-25", "black")  # the bottom - rail is ground too

    s.place("computer", at="G3", firmware={"elf": "../firmware/blink.elf"})  # CPU1
    s.wire("A3", "T+3")  # VCC
    s.wire("J12", "B-10", "black")  # GND

    # GP0 drives the LED, through a resistor.
    s.wire("H3", "H16", "yellow")
    s.place("resistor", a="G16", b="G20", ohms=330)
    s.place("led", anode="J20", cathode="B-17", color="red")

    # The switch ties GP1 to ground. The program turns on the pin's own
    # pull-up, so no resistor is needed to make it read 1 when open.
    s.wire("I4", "I24", "green")
    s.place("switch", id="SW1", a="J24", b="B-20")


def blinks(s: hb.Session, since_ps: int) -> list[int]:
    """How long, in milliseconds, the LED pin stayed at each level since then."""
    times = [time for time, _ in s.trace()["led"] if time >= since_ps]
    return [round((b - a) / 1e9) for a, b in zip(times, times[1:])]


def check(s: hb.Session) -> None:
    """Watch it blink, slowly and then fast."""
    s.watch("CPU1.GP0", "led")
    s.step("1s")
    assert s.part("CPU1")["state"]["status"] == "running", s.diagnostics()
    assert s.console("CPU1") == "blink: LED on GP0, switch to ground on GP1\nslow\n"
    assert blinks(s, 0)[2:] == [250, 250, 250], "on for a quarter of a second, off for another"

    s.set_switch("SW1", True)
    closed = s.time_ps
    s.step("300ms")
    assert s.console("CPU1").endswith("fast\n")
    assert blinks(s, closed) == [50, 50, 50, 50, 50], "five times as fast"

    # Cut the power and the pins let go; back on, it starts from the beginning.
    s.remove("W2")
    assert not s.lit("LED1") and s.part("CPU1")["state"]["status"] == "off"
    s.undo()
    s.step("2ms")
    assert s.console("CPU1").startswith("blink:") and s.lit("LED1")
    s.set_switch("SW1", False)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--save", metavar="PATH", help="write the project to this JSON file")
    args = parser.parse_args()

    s = hb.Session()
    build(s)
    if args.save:
        s.save(args.save)
        print(f"saved {args.save}")
    s.watch("CPU1.GP0", "led")
    for closed in (False, True):
        s.set_switch("SW1", closed)
        start = s.time_ps
        s.step("1s")
        lit = sum(1 for time, level in s.trace()["led"] if time >= start and level == "1")
        print(f"switch {'closed' if closed else 'open':6}  the LED came on {lit} times in a second")
    print("its serial port said:")
    for line in s.console("CPU1").splitlines():
        print(f"    {line}")
    for diagnostic in s.diagnostics():
        print(f"{diagnostic['severity']}: {diagnostic['message']}")


if __name__ == "__main__":
    main()
