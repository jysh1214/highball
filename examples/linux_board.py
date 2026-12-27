"""Linux on the breadboard.

The same computer module, flashed with an operating system: OpenSBI starts a
Linux kernel, which starts a small BusyBox system. The kernel works the pins
with its ordinary GPIO driver, puts its console on the screen, and talks on
the serial port. What runs on top is a shell script (firmware/linux/demo):
the LED on GP0 beats once a second, the LED on GP8 follows the switch on
GP1, and the screen says so.

The three files it boots from are not kept in the repository: build them
once with examples/firmware/linux/build.sh (a few minutes, see
docs/computers.md). Running it takes the Spike RISC-V simulator.

    uv run python examples/linux_board.py                      # try it
    uv run python examples/linux_board.py --save board.json    # also save the project
    uv run python examples/linux_board.py --picture linux.png  # save what the screen shows
    highball serve examples/linux_board.json                   # see it in the browser
"""

import argparse
import pathlib

import highball as hb

HERE = pathlib.Path(__file__).parent

FIRMWARE = {
    "elf": "firmware/linux/fw_jump.elf",
    "kernel": "firmware/linux/Image",
    "initrd": "firmware/linux/rootfs.cpio",
    # Kernel messages on the screen, a shell on the serial port, and the
    # demo started at boot.
    "bootargs": "console=tty0 console=ttyS0 earlycon hb.run=/bin/demo",
}


def build(s: hb.Session) -> None:
    """Build the circuit on an empty half-size board."""
    s.set_dir(HERE)  # the firmware is named from here
    s.place("power", vcc="T+1", gnd="T-1")
    s.wire("T-25", "B-25", "black")  # the bottom - rail is ground too

    s.place("computer", at="G3", firmware=FIRMWARE)  # CPU1
    s.wire("A3", "T+3")  # VCC
    s.wire("J12", "B-10", "black")  # GND

    # GP0: the LED that beats, in the corner next to the pin.
    s.place("resistor", a="I3", b="I1", ohms=330)
    s.place("led", id="LED_BEAT", anode="J1", cathode="B-1", color="red")

    # GP1: a switch to VCC, and a resistor that pulls the pin low when the
    # switch is open. (Linux's driver for these pins has no pull-ups to offer.)
    s.wire("I4", "I25", "green")
    s.place("resistor", a="J25", b="B-21", ohms=10_000)
    s.place("switch", id="SW1", a="F25", b="E25")
    s.wire("A25", "T+21")

    # GP8, the first pin of the top row: the LED that follows the switch.
    s.wire("A12", "A15", "blue")
    s.place("resistor", a="B15", b="B18", ohms=330)
    s.place("led", id="LED_SW", anode="A18", cathode="T-15", color="green")

    # The screen. Its picture comes along row H and across the channel.
    s.place("screen", at="C27")  # SCR1
    s.wire("A27", "T+22")
    s.wire("A28", "T-23", "black")
    s.wire("H11", "H29", "yellow")  # VIDEO ...
    s.wire("F29", "E29", "yellow")  # ... -> IN


def not_built() -> list[str]:
    """The files it boots from that are not there: they are built, not kept."""
    files = (FIRMWARE["elf"], FIRMWARE["kernel"], FIRMWARE["initrd"])
    return [name for name in files if not (HERE / name).exists()]


def check(s: hb.Session) -> None:
    """Boot it, and see the kernel work the board."""
    s.watch("CPU1.GP0", "beat")
    s.expect("CPU1", "Linux is up", within="2s")
    assert s.part("SCR1")["state"]["source"] == "CPU1"
    s.expect("CPU1", "demo: the switch is open", within="2s")
    assert not s.lit("LED_SW")

    s.set_switch("SW1", True)
    s.expect("CPU1", "demo: the switch is closed", within="2s")
    assert s.lit("LED_SW"), "the kernel read the switch and drove the LED"

    s.step("1.5s")
    beats = [time for time, _ in s.trace()["beat"]]
    assert len(beats) >= 6, "the LED on GP0 keeps beating"
    # The screen holds text: mostly black, with some of it lit.
    picture = s.screen("SCR1")
    lit = sum(1 for at in range(0, len(picture.rgba), 4) if picture.rgba[at] > 96)
    assert 500 < lit < 60_000, f"{lit} bright pixels"
    s.set_switch("SW1", False)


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
    if not_built():
        print(f"Linux has nothing to boot from yet: {', '.join(not_built())} not found in examples/.")
        print("Build them once with examples/firmware/linux/build.sh (see docs/computers.md).")
        return
    try:
        s.expect("CPU1", "demo: the switch is open", within="3s")
    except hb.HighballError as error:
        print(error.message)
    else:
        print(f"Linux was up and running its demo {s.time} after power on")
        s.set_switch("SW1", True)
        s.expect("CPU1", "demo: the switch is closed", within="2s")
        print(f"switch closed: the LED on GP8 is {'on' if s.lit('LED_SW') else 'off'}")
        print("the last lines on its serial port:")
        for line in s.console("CPU1").splitlines()[-4:]:
            print(f"    {line}")
        if args.picture:
            s.screen("SCR1").save(args.picture)
            print(f"saved {args.picture}")
    for diagnostic in s.diagnostics():
        print(f"{diagnostic['severity']}: {diagnostic['message']}")


if __name__ == "__main__":
    main()
