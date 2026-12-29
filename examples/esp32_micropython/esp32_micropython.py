"""MicroPython on the breadboard.

The ESP32's flash holds MicroPython, as its makers publish it for a board
like this one. Its prompt is on the serial port, which is the console: in
the browser, double-click the ESP32 and type; from a script, as below.
There is an LED on GPIO2 and a button on GPIO4, and Python works them with
machine.Pin, as it would on a real board.

main.py, beside this script, blinks the LED by a timer and counts the
presses of the button by an interrupt. This script types it at the prompt,
and then writes it to the ESP32's flash: from then on it runs by itself
every time the ESP32 starts.

MicroPython is not kept in the repository, nor built here: fetch.py, beside
this script, downloads it once (1.8 MB). Running it takes Espressif's QEMU
with highball's bridge (see docs/esp32.md).

    python3 examples/esp32_micropython/fetch.py                                        # first: fetch MicroPython
    uv run python examples/esp32_micropython/esp32_micropython.py                      # try it
    uv run python examples/esp32_micropython/esp32_micropython.py --save board.json    # also save the project
    highball serve examples/esp32_micropython/esp32_micropython.json                   # see it in the browser
"""

import argparse
import pathlib

import highball as hb

HERE = pathlib.Path(__file__).parent

# What fetch.py leaves in image/. That file is not written to: the ESP32 has
# a copy of it for its flash, which lasts as long as the session does.
FIRMWARE = {"image": "image/micropython.bin"}
# What this release says when it starts, before its first prompt. (It is
# fetch.py that says which release it is.)
BANNER = "MicroPython v1.29.0 on 2026-08-24; Generic ESP32 module with ESP32"

# The program that MicroPython is given, and what that says once it runs.
PROGRAM = (HERE / "main.py").read_text(encoding="utf-8")
BLINKING = "blinking the LED on GPIO2, counting the button on GPIO4"
# How it gets into the flash: as a file with the name that MicroPython looks
# for when it starts.
KEEP = f'with open("main.py", "w") as f: f.write("""{PROGRAM}""")'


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

    # The button ties GPIO4 (pin 26, in A16) to ground. main.py turns on the
    # pin's own pull-up, so no resistor is needed for it to read 1 while
    # nobody presses.
    s.wire("D16", "D26", "green")
    s.place("button", id="SW1", a="E26", b="F26")
    s.wire("J26", "B-21", "black")


def missing() -> list[str]:
    """The file it starts from, if that is not there: it is fetched, not kept."""
    return [name for name in FIRMWARE.values() if not (HERE / name).exists()]


def enter(s: hb.Session, line: str) -> str:
    """Type a line at the prompt, wait for the next prompt, and return what
    MicroPython printed in between."""
    before = len(s.console("ESP1"))
    s.type("ESP1", line + "\r")
    said = s.expect("ESP1", "\n>>> ", within="1s")[before:]
    # What was typed comes back first, and the prompt last.
    return "\n".join(said.splitlines()[1:-1])


def paste(s: hb.Session, text: str) -> str:
    """The same for several lines at once, in MicroPython's paste mode, which
    Ctrl+E begins and Ctrl+D ends: they are run then, as one piece."""
    s.type("ESP1", "\x05" + text.replace("\n", "\r") + "\x04")
    lines = s.expect("ESP1", "\n>>> ", within="1s").splitlines()
    # Every line that is typed there comes back after a "=== ".
    last = max(n for n, line in enumerate(lines) if line.startswith("=== "))
    return "\n".join(lines[last + 1 : -1])


def press(s: hb.Session) -> None:
    """Press the button for a twentieth of a second."""
    s.press("SW1")
    s.step("50ms")
    s.release("SW1")
    s.step("50ms")


def start_again(s: hb.Session) -> str:
    """Press the EN button on the ESP32's own board, let it go, and return
    what the console says by the time of the prompt."""
    s.press("ESP1", "en")
    s.step("100ms")
    s.release("ESP1", "en")
    return s.expect("ESP1", ">>> ", within="1s")


def blinks(s: hb.Session) -> list[int]:
    """Watch the LED for a second or so: how long, in milliseconds, its pin
    stayed at each level."""
    start = s.time_ps
    s.step("1100ms")
    times = [time for time, _ in s.trace()["led"] if time >= start]
    return [round((b - a) / 1e9) for a, b in zip(times, times[1:])]


def check(s: hb.Session) -> None:
    """Type at MicroPython, run main.py, and have it run by itself."""
    s.watch("ESP1.GPIO2", "led")
    said = s.expect("ESP1", ">>> ", within="1s")
    assert f"\nPerforming initial setup\n{BANNER}\n" in said, "it makes itself a file system the first time"
    assert enter(s, "2**100") == str(2**100)
    enter(s, "from machine import Pin")
    enter(s, "Pin(2, Pin.OUT).on()")
    assert s.lit("LED1")

    assert paste(s, PROGRAM).endswith(BLINKING)
    assert blinks(s) == [250, 250, 250], "on for a quarter of a second, off for another"
    press(s)
    assert s.console("ESP1").endswith("\n>>> press 1\n")
    # It goes on by itself, and MicroPython still answers.
    assert enter(s, "presses") == "1"

    assert paste(s, KEEP) == str(len(PROGRAM)), "as many characters as were written"
    assert enter(s, "import os; os.listdir()") == "['boot.py', 'main.py']"
    said = start_again(s)
    assert "Performing initial setup" not in said, "the file system is the one it made"
    assert f"\n{BLINKING}\n{BANNER}\n" in said, "main.py ran before there was a prompt"
    assert blinks(s) == [250, 250, 250]
    press(s)
    assert s.console("ESP1").endswith("\n>>> press 1\n"), "counted from the beginning again"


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
        raise SystemExit(f"not fetched yet: {', '.join(missing())} (run python3 {HERE / 'fetch.py'})")
    s.watch("ESP1.GPIO2", "led")
    print("the ESP32 starts:")
    show(s.expect("ESP1", ">>> ", within="1s").removesuffix(">>> "))
    for line in ("2**100", "from machine import Pin", "Pin(2, Pin.OUT).on()"):
        show(f">>> {line}\n{enter(s, line)}")
    print("the LED is", "lit" if s.lit("LED1") else "dark")
    print("main.py, typed in paste mode:")
    show(paste(s, PROGRAM))
    print("the LED changes after", ", ".join(map(str, blinks(s))), "ms")
    print("the button, pressed twice:")
    before = len(s.console("ESP1"))
    press(s)
    press(s)
    show(s.console("ESP1")[before:])
    print("main.py, written to the flash:")
    show(paste(s, KEEP))
    show(f">>> import os; os.listdir()\n{enter(s, 'import os; os.listdir()')}")
    print("EN, pressed and let go, and nothing typed:")
    said = start_again(s)
    show(said[said.index(BLINKING) :])
    print("the LED changes after", ", ".join(map(str, blinks(s))), "ms")
    for diagnostic in s.diagnostics():
        print(f"{diagnostic['severity']}: {diagnostic['message']}")


if __name__ == "__main__":
    main()
