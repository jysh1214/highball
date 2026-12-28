"""A computer with a screen: a program that draws what its pins read.

The screen is wired to the computer's VIDEO pin, and shows whatever the
program puts in its frame buffer. This one (../firmware/paint.c, no operating
system) paints color bars and, under them, a lamp for each of the sixteen
pins: lit while the pin reads 1. Four pins have a switch to ground; close
one and its lamp goes out.

The picture can be had from a script too, as pixels or as a PNG file.
Running it takes the Spike RISC-V simulator (see docs/computers.md).

    uv run python examples/pin_monitor/pin_monitor.py                      # try it
    uv run python examples/pin_monitor/pin_monitor.py --save board.json    # also save the project
    uv run python examples/pin_monitor/pin_monitor.py --picture pins.png   # save what the screen shows
    highball serve examples/pin_monitor/pin_monitor.json                   # see it in the browser
"""

import argparse
import pathlib

import highball as hb

HERE = pathlib.Path(__file__).parent

# The pins that have a switch, and the hole of the bottom - rail below each.
SWITCHES = {0: "B-3", 2: "B-5", 4: "B-6", 6: "B-8"}


def build(s: hb.Session) -> None:
    """Build the circuit on an empty half-size board."""
    s.set_dir(HERE)  # the firmware is named from here
    s.place("power", vcc="T+1", gnd="T-1")
    s.wire("T-25", "B-25", "black")  # the bottom - rail is ground too

    s.place("computer", at="G3", firmware={"elf": "../firmware/paint.elf"})  # CPU1
    s.wire("A3", "T+3")  # VCC
    s.wire("I12", "B-10", "black")  # GND

    # The screen's three pins: power, ground, and the picture.
    s.place("screen", at="A22")  # SCR1
    s.wire("B22", "T+18")
    s.wire("B23", "T-19", "black")
    s.wire("H11", "C24", "yellow")  # VIDEO -> IN

    # A switch to ground on every other pin of the bottom row.
    for pin, rail in SWITCHES.items():
        s.place("switch", id=f"SW{pin}", a=f"J{3 + pin}", b=rail)


def lamp(picture: hb.Picture, pin: int) -> bool:
    """Whether the lamp of a pin is lit in the picture."""
    return picture.pixel(24 + pin * 38 + 15, 315) == (60, 220, 90)


def check(s: hb.Session) -> None:
    """Close switches and see the lamps on the screen follow."""
    s.step("5ms")
    assert s.part("CPU1")["state"]["status"] == "running", s.diagnostics()
    assert s.part("SCR1")["state"]["source"] == "CPU1"
    picture = s.screen("SCR1")
    assert (picture.width, picture.height) == (640, 480)
    assert picture.pixel(40, 100) == (255, 255, 255) and picture.pixel(440, 100) == (255, 0, 0)
    assert all(lamp(picture, pin) for pin in range(16)), "every pin is pulled up"

    for pin in SWITCHES:
        s.set_switch(f"SW{pin}", True)
        s.step("3ms")
        after = s.screen("SCR1")
        assert after.frame != picture.frame
        assert not lamp(after, pin) and lamp(after, pin + 1)
        s.set_switch(f"SW{pin}", False)
    s.step("3ms")
    assert s.screen("SCR1").frame == picture.frame, "the same picture as before"


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--save", metavar="PATH", help="write the project to this JSON file")
    parser.add_argument("--picture", metavar="PATH", help="write what the screen shows to this PNG file")
    args = parser.parse_args()

    s = hb.Session()
    build(s)
    if args.save:
        s.save(args.save)
        print(f"saved {args.save}")
    s.set_switch("SW2", True)
    s.set_switch("SW6", True)
    s.step("5ms")
    picture = s.screen("SCR1")
    if picture is None:
        print("the screen shows nothing:")
    else:
        print("pin   " + " ".join(f"{pin:2}" for pin in range(16)))
        print("lamp  " + " ".join(" *" if lamp(picture, pin) else " ." for pin in range(16)))
        if args.picture:
            picture.save(args.picture)
            print(f"saved {args.picture}")
    for diagnostic in s.diagnostics():
        print(f"{diagnostic['severity']}: {diagnostic['message']}")


if __name__ == "__main__":
    main()
