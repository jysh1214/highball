"""Linux on a Raspberry Pi, on the breadboard.

The Pi starts a Linux kernel, which starts a small BusyBox system with a
shell at the console. The kernel works the pins with its ordinary driver
for a Pi (pinctrl-bcm2835), interrupts included, and the Pi's own display
shows the shell's session.

The console can be typed at: in the browser, double-click the Pi and type;
from a script, as below. `gp 17 1` drives GPIO17 high, `gp 27` reads
GPIO27, `gp 27 up` turns on that pin's pull-up.

The three files it boots from are not kept in the repository: build them
once with linux/build.sh, beside this script (a few minutes; README.md
says what it takes). Running it takes QEMU with highball's bridge.

    uv run python examples/pi_linux/pi_linux.py                      # try it
    uv run python examples/pi_linux/pi_linux.py --save board.json    # also save the project
    uv run python examples/pi_linux/pi_linux.py --picture pi.png     # save what its display shows
    highball serve examples/pi_linux/pi_linux.json                   # see it in the browser
"""

import argparse
import pathlib

import highball as hb

HERE = pathlib.Path(__file__).parent

FIRMWARE = {
    "kernel": "linux/Image",
    "dtb": "linux/pi4.dtb",
    "initrd": "linux/rootfs.cpio",
}


def build(s: hb.Session) -> None:
    """Build the circuit on an empty half-size board."""
    s.set_dir(HERE)  # the firmware is named from here
    s.place("raspberry_pi", at="G5", firmware=FIRMWARE)  # PI1

    # GPIO17 (pin 11): an LED, through a resistor, to ground on pin 9.
    s.place("resistor", a="J10", b="J27", ohms=330)
    s.place("led", anode="I27", cathode="I29", color="green")
    s.wire("J29", "J9", "black")

    # GPIO27 (pin 13): a switch to ground (pin 14). The pin's own pull-up,
    # which the Pi has on from the start for some pins and Linux can turn on
    # for any, holds it high while the switch is open.
    s.wire("I11", "A27", "green")
    s.place("switch", id="SW1", a="B27", b="B29")
    s.wire("A29", "A11", "black")


def missing() -> list[str]:
    """The files it boots from that are not there: they are built, not kept."""
    return [name for name in FIRMWARE.values() if not (HERE / name).exists()]


def run(s: hb.Session, command: str) -> str:
    """Type a command at the shell, wait for the next prompt, and return
    what the command printed."""
    s.type("PI1", command + "\n")
    said = s.expect("PI1", "# ", within="3s")
    # What was typed comes back first, and the prompt last.
    return "\n".join(said[said.rindex(command) :].splitlines()[1:-1])


def check(s: hb.Session) -> None:
    """Boot it, and see the kernel work the board."""
    s.expect("PI1", "Linux is up", within="2s")
    s.expect("PI1", "# ", within="2s")
    assert s.part("PI1")["state"]["status"] == "running", s.diagnostics()
    assert run(s, "uname -m") == "aarch64"
    assert "Raspberry Pi 4 Model B" in run(s, "cat /proc/device-tree/model; echo")

    # An output.
    assert not s.lit("LED1")
    run(s, "gp 17 1")
    assert s.lit("LED1"), "typed at the console, done on the board"
    run(s, "gp 17 0")
    assert not s.lit("LED1")

    # An input, with the pin's own pull-up.
    run(s, "gp 27 up")
    assert run(s, "gp 27") == "1"
    s.set_switch("SW1", True)
    assert run(s, "gp 27") == "0", "and the board is read from the console"

    # Its interrupt: the kernel counts the edges, with nobody asking.
    edges = lambda: int(run(s, "grep pinctrl /proc/interrupts").split()[1])
    run(s, "gp 27 irq")
    before = edges()
    for closed in (False, True, False):
        s.set_switch("SW1", closed)
        s.step("1ms")
    assert edges() == before + 3, "three edges, three interrupts"

    # The display shows the session: mostly black, with text on it.
    picture = s.screen("PI1")
    assert (picture.width, picture.height) == (640, 480)
    lit = sum(1 for at in range(0, len(picture.rgba), 4) if picture.rgba[at] > 96)
    assert 2_000 < lit < 80_000, f"{lit} bright pixels"

    # Switched off from its own shell, it is off.
    run(s, "gp 17 1")
    s.type("PI1", "poweroff -f\n")
    s.step("10ms")
    state = s.part("PI1")["state"]
    assert state["status"] == "halted" and "switched itself off" in state["message"], state
    assert not s.lit("LED1"), "and its pins with it"


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--save", metavar="PATH", help="write the project to this JSON file")
    parser.add_argument("--picture", metavar="PATH", help="write what the Pi's display shows to this PNG file")
    args = parser.parse_args()

    s = hb.Session()
    build(s)
    if args.save:
        s.save(args.save)
        print(f"saved {args.save}")
    if missing():
        raise SystemExit(f"not built yet: {', '.join(missing())} (run {HERE / 'linux' / 'build.sh'})")
    s.expect("PI1", "# ", within="3s")
    print(f"Linux is at its prompt, {s.time_ps / 1e12:.3f} s after power on")
    print("uname -a:", run(s, "uname -a"))
    run(s, "gp 17 1")
    print("gp 17 1 -> the LED is", "lit" if s.lit("LED1") else "dark")
    run(s, "gp 27 up")
    for closed in (False, True):
        s.set_switch("SW1", closed)
        print(f"switch {'closed' if closed else 'open':6} -> gp 27 says", run(s, "gp 27"))
    if args.picture:
        s.screen("PI1").save(args.picture)
        print(f"saved {args.picture}")
    for diagnostic in s.diagnostics():
        print(f"{diagnostic['severity']}: {diagnostic['message']}")


if __name__ == "__main__":
    main()
