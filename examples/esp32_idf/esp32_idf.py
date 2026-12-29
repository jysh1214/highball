"""A program built with ESP-IDF on the breadboard.

ESP-IDF is Espressif's own kit for writing firmware for its chips: the
FreeRTOS kernel, on both processors of an ESP32, and drivers for what is on
the chip. firmware/main/main.c is a program on top of it. A task on the
second processor blinks the LED on GPIO2, the presses of the button on
GPIO4 are counted by the pin's interrupt, a line typed at the console comes
back, and the number of times the program has started is kept in the flash.

What the ESP32 on the board is given is the whole of its flash in one file,
as it would be written to a real one: ESP-IDF's bootloader, the table of
partitions and the program. That file is not kept in the repository:
firmware/build.sh builds it once, and needs ESP-IDF set up for that (2 GB).
Running it takes Espressif's QEMU with highball's bridge (see
docs/esp32.md).

    examples/esp32_idf/firmware/build.sh                               # first: build the firmware
    uv run python examples/esp32_idf/esp32_idf.py                      # try it
    uv run python examples/esp32_idf/esp32_idf.py --save board.json    # also save the project
    highball serve examples/esp32_idf/esp32_idf.json                   # see it in the browser
"""

import argparse
import pathlib

import highball as hb

HERE = pathlib.Path(__file__).parent

# What firmware/build.sh leaves there. That file is not written to: the
# ESP32 has a copy of it for its flash.
FIRMWARE = {"image": "firmware/flash.bin"}

# What the program says last as it starts: from then on it takes what is
# typed, counts the presses, and blinks.
READY = "idf: processor 1 blinks the LED on GPIO2\n"


def build(s: hb.Session) -> None:
    """Build the circuit on an empty half-size board."""
    s.set_dir(HERE)  # the firmware is named from here
    # Pins 1 to 19 are in row I, with row J in the open beside them. Pins 20
    # to 38 come back along row A, and what is left of their columns is under
    # the ESP32's board: a wire starts there, and runs out from under it.
    s.place("esp32", at="I4", firmware=FIRMWARE)  # ESP1

    # Each of the - rails is at ground by a ground pin of the ESP32's.
    s.wire("J17", "B-14", "black")  # GND (pin 14)
    s.wire("B10", "T-8", "black")  # GND_32 (pin 32)

    # GPIO2 (pin 24, in A18) drives the LED, through a resistor.
    s.wire("E18", "E24", "yellow")
    s.place("resistor", a="B24", b="B28", ohms=330)
    s.place("led", anode="A28", cathode="T-23", color="green")

    # The button ties GPIO4 (pin 26, in A16) to ground. The program turns on
    # the pin's own pull-up, so no resistor is needed for it to read 1 while
    # nobody presses.
    s.wire("D16", "D26", "green")
    s.place("button", id="SW1", a="E26", b="F26")
    s.wire("J26", "B-21", "black")


def missing() -> list[str]:
    """The file it starts from, if that is not there: it is built, not kept."""
    return [name for name in FIRMWARE.values() if not (HERE / name).exists()]


def press(s: hb.Session) -> None:
    """Press the button for a twentieth of a second. The program lets its
    contacts come to rest for thirty milliseconds, and then looks whether it
    is down."""
    s.press("SW1")
    s.step("50ms")
    s.release("SW1")
    s.step("50ms")


def start_again(s: hb.Session) -> str:
    """Press the EN button on the ESP32's own board, let it go, and return
    what the console says once the program is ready."""
    s.press("ESP1", "en")
    s.step("100ms")
    s.release("ESP1", "en")
    return s.expect("ESP1", READY, within="1s")


def blinks(s: hb.Session) -> list[int]:
    """Watch the LED for a second or so: how long, in milliseconds, its pin
    stayed at each level."""
    start = s.time_ps
    s.step("1100ms")
    times = [time for time, _ in s.trace()["led"] if time >= start]
    return [round((b - a) / 1e9) for a, b in zip(times, times[1:])]


def check(s: hb.Session) -> None:
    """Watch both processors at work, press, type, and start it again."""
    s.watch("ESP1.GPIO2", "led")
    said = s.expect("ESP1", READY, within="1s")
    assert "\nidf: an ESP32 with 2 processors, revision v3.0, 4 MB of flash\nidf: start 1\n" in said
    assert blinks(s) == [250, 250, 250], "on for a quarter of a second, off for another"

    press(s)
    assert s.console("ESP1").endswith("\npress 1\n")
    s.type("ESP1", "hello\r")
    s.expect("ESP1", "echo: hello\n", within="50ms")
    press(s)
    assert s.console("ESP1").endswith("\necho: hello\npress 2\n")

    # The count of starts is in the flash, which is kept while the chip is
    # in reset. Flashed anew, the ESP32 has it as it came from the build.
    assert "\nidf: start 2\n" in start_again(s)
    s.flash("ESP1", image=FIRMWARE["image"])
    assert "\nidf: start 1\n" in s.expect("ESP1", READY, within="1s")


def show(text: str) -> None:
    """Print what the console said."""
    for line in text.splitlines():
        print(f"    {line}".rstrip())


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--save", metavar="PATH", help="write the project to this JSON file")
    args = parser.parse_args()

    s = hb.Session()
    build(s)
    if args.save:
        s.save(args.save)
        print(f"saved {args.save}")
    if missing():
        raise SystemExit(f"not built yet: {', '.join(missing())} (run {HERE / 'firmware' / 'build.sh'})")
    s.watch("ESP1.GPIO2", "led")
    print("the ESP32 starts:")
    show(s.expect("ESP1", READY, within="1s"))
    print("the LED changes after", ", ".join(map(str, blinks(s))), "ms")
    before = len(s.console("ESP1"))
    print("the button pressed twice, and hello typed:")
    press(s)
    press(s)
    s.type("ESP1", "hello\r")
    show(s.expect("ESP1", "echo: hello\n", within="50ms")[before:])
    print("EN pressed and let go:")
    said = start_again(s)
    show(said[said.index("idf: ") :])
    for diagnostic in s.diagnostics():
        print(f"{diagnostic['severity']}: {diagnostic['message']}")


if __name__ == "__main__":
    main()
