"""A Raspberry Pi on the breadboard: a program that blinks an LED.

The Pi is a Raspberry Pi 4, here by the forty pins of its header. What it
runs is ../firmware/pi/blink.elf, a program with no operating system under
it (its source is blink.c, beside it): it blinks the LED on GPIO17 twice a
second, and five times as fast while the button on GPIO27 is held. It says
what it is doing on its serial port, which can be read back.

The Pi has a supply of its own, and the board has no other: the LED and the
button go to ground on the Pi's own ground pins.

Running it takes QEMU with highball's bridge (see docs/raspberry-pi.md).

    uv run python examples/pi_blink/pi_blink.py                      # try it
    uv run python examples/pi_blink/pi_blink.py --save board.json    # also save the project
    highball serve examples/pi_blink/pi_blink.json                   # see it in the browser
"""

import argparse
import pathlib

import highball as hb

HERE = pathlib.Path(__file__).parent


def build(s: hb.Session) -> None:
    """Build the circuit on an empty half-size board."""
    s.set_dir(HERE)  # the firmware is named from here
    s.place("raspberry_pi", at="G5", firmware={"elf": "../firmware/pi/blink.elf"})  # PI1

    # GPIO17 is pin 11 of the header: it drives the LED, through a
    # resistor, to ground on pin 9.
    s.place("resistor", a="J10", b="J27", ohms=330)
    s.place("led", anode="I27", cathode="I29", color="red")
    s.wire("J29", "J9", "black")

    # The button ties GPIO27 (pin 13) to ground (pin 14). The program turns
    # on the pin's own pull-up, so no resistor is needed for it to read 1
    # while nobody presses.
    s.wire("I11", "A27", "green")
    s.place("button", id="SW1", a="B27", b="B29")
    s.wire("A29", "A11", "black")


def blinks(s: hb.Session, since_ps: int) -> list[int]:
    """How long, in milliseconds, the LED pin stayed at each level since then."""
    times = [time for time, _ in s.trace()["led"] if time >= since_ps]
    return [round((b - a) / 1e9) for a, b in zip(times, times[1:])]


def check(s: hb.Session) -> None:
    """Watch it blink, slowly and then fast."""
    s.watch("PI1.GPIO17", "led")
    s.step("1s")
    assert s.part("PI1")["state"]["status"] == "running", s.diagnostics()
    assert s.console("PI1") == "blink: LED on GPIO17, button to ground on GPIO27\nslow\n"
    assert blinks(s, 0)[2:] == [250, 250, 250], "on for a quarter of a second, off for another"

    s.press("SW1")
    pressed = s.time_ps
    s.step("650ms")
    assert s.console("PI1").endswith("fast\n")
    assert blinks(s, pressed)[-5:] == [50, 50, 50, 50, 50], "five times as fast"
    s.release("SW1")

    # Flashed again, it starts from the beginning.
    s.flash("PI1", "../firmware/pi/blink.elf")
    s.step("2ms")
    assert s.console("PI1").startswith("blink:") and s.lit("LED1")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--save", metavar="PATH", help="write the project to this JSON file")
    args = parser.parse_args()

    s = hb.Session()
    build(s)
    if args.save:
        s.save(args.save)
        print(f"saved {args.save}")
    s.watch("PI1.GPIO17", "led")
    for held in (False, True):
        if held:
            s.press("SW1")
        start = s.time_ps
        s.step("1s")
        lit = sum(1 for time, level in s.trace()["led"] if time >= start and level == "1")
        print(f"button {'held' if held else 'up':5}  the LED came on {lit} times in a second")
    s.release("SW1")
    print("its serial port said:")
    for line in s.console("PI1").splitlines():
        print(f"    {line}")
    for diagnostic in s.diagnostics():
        print(f"{diagnostic['severity']}: {diagnostic['message']}")


if __name__ == "__main__":
    main()
