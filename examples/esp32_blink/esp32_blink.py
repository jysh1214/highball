"""An ESP32 on the breadboard: a program that blinks an LED.

The ESP32 is an ESP32-DevKitC V4, Espressif's own development board for it.
Its two rows of pins are nearly as far apart as the breadboard is wide, so
the wires to it run under it. What it runs is ../firmware/esp32/blink.elf, a
program with no operating system under it (its source is blink.c, beside
it): it blinks the LED on GPIO2 twice a second, and five times as fast while
the button on GPIO4 is held. It says what it is doing on its serial port,
which can be read back.

The ESP32 has a supply of its own, and the board has no other: the LED and
the button go to ground on the ESP32's own ground pins.

Running it takes Espressif's QEMU with highball's bridge (see
docs/esp32.md).

    uv run python examples/esp32_blink/esp32_blink.py                      # try it
    uv run python examples/esp32_blink/esp32_blink.py --save board.json    # also save the project
    highball serve examples/esp32_blink/esp32_blink.json                   # see it in the browser
"""

import argparse
import pathlib

import highball as hb

HERE = pathlib.Path(__file__).parent


def build(s: hb.Session) -> None:
    """Build the circuit on an empty half-size board."""
    s.set_dir(HERE)  # the firmware is named from here
    # Pins 1 to 19 are in row I, with row J in the open beside them. Pins 20
    # to 38 come back along row A, and what is left of their columns is under
    # the ESP32's board: a wire starts there, and runs out from under it.
    s.place("esp32", at="I4", firmware={"elf": "../firmware/esp32/blink.elf"})  # ESP1

    # Each of the - rails is at ground by a ground pin of the ESP32's.
    s.wire("J17", "B-14", "black")  # GND (pin 14)
    s.wire("B10", "T-8", "black")  # GND_32 (pin 32)

    # GPIO2 (pin 24, in A18) drives the LED, through a resistor.
    s.wire("E18", "E24", "yellow")
    s.place("resistor", a="B24", b="B28", ohms=330)
    s.place("led", anode="A28", cathode="T-23", color="red")

    # The button ties GPIO4 (pin 26, in A16) to ground. The program turns on
    # the pin's own pull-up, so no resistor is needed for it to read 1 while
    # nobody presses.
    s.wire("D16", "D26", "green")
    s.place("button", id="SW1", a="E26", b="F26")
    s.wire("J26", "B-21", "black")


def blinks(s: hb.Session, since_ps: int) -> list[int]:
    """How long, in milliseconds, the LED pin stayed at each level since then."""
    times = [time for time, _ in s.trace()["led"] if time >= since_ps]
    return [round((b - a) / 1e9) for a, b in zip(times, times[1:])]


def check(s: hb.Session) -> None:
    """Watch it blink, slowly and then fast, and start it again."""
    s.watch("ESP1.GPIO2", "led")
    s.step("1200ms")
    assert s.part("ESP1")["state"]["status"] == "running", s.diagnostics()
    # The chip's own ROM speaks first. It says why the chip starts, and what
    # it has loaded from the flash; then the program says what it does.
    said = s.console("ESP1")
    assert "\nrst:0x1 (POWERON_RESET),boot:0x13 (SPI_FAST_FLASH_BOOT)\n" in said
    assert said.endswith("\nblink: LED on GPIO2, button to ground on GPIO4\nslow\n")
    # The ROM takes 300 ms. The program makes its pin an output, and a
    # millisecond later the LED is on, for a quarter of a second at a time.
    assert blinks(s, 0) == [300, 1, 250, 250, 250]

    s.press("SW1")
    pressed = s.time_ps
    s.step("650ms")
    assert s.console("ESP1").endswith("\nfast\n")
    assert blinks(s, pressed)[-5:] == [50, 50, 50, 50, 50], "five times as fast"
    s.release("SW1")

    # The EN button on the ESP32's own board. Held, it has the chip let go of
    # every pin; let go, it has the program start from the beginning.
    s.press("ESP1", "en")
    s.step("100ms")
    assert s.part("ESP1")["state"]["status"] == "off" and not s.lit("LED1")
    s.release("ESP1", "en")
    s.step("302ms")
    assert s.console("ESP1") == said and s.lit("LED1")
    assert s.part("ESP1")["state"]["boot"] == 2, "its second start"


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--save", metavar="PATH", help="write the project to this JSON file")
    args = parser.parse_args()

    s = hb.Session()
    build(s)
    if args.save:
        s.save(args.save)
        print(f"saved {args.save}")
    s.watch("ESP1.GPIO2", "led")
    s.step("300ms")  # the chip's own ROM, before the program begins
    for held in (False, True):
        if held:
            s.press("SW1")
        start = s.time_ps
        s.step("1s")
        lit = sum(1 for time, level in s.trace()["led"] if time >= start and level == "1")
        print(f"button {'held' if held else 'up':5}  the LED came on {lit} times in a second")
    s.release("SW1")
    print("its serial port said:")
    for line in s.console("ESP1").splitlines():
        print(f"    {line}".rstrip())
    s.press("ESP1", "en")  # the button on the ESP32's own board
    s.step("100ms")
    print("EN held: the ESP32 is", s.part("ESP1")["state"]["status"])
    s.release("ESP1", "en")
    s.step("302ms")
    print("EN let go: the ESP32 is", s.part("ESP1")["state"]["status"], "and the LED", "lit" if s.lit("LED1") else "dark")
    for diagnostic in s.diagnostics():
        print(f"{diagnostic['severity']}: {diagnostic['message']}")


if __name__ == "__main__":
    main()
