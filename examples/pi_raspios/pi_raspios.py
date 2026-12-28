"""Raspberry Pi OS on the breadboard.

The system a real Raspberry Pi runs, as it is downloaded: its own kernel,
its own device tree, and the image of its SD card for the Pi to start
from. Nothing in it knows that the LED and the switch it works are on a
simulated board. `pinctrl`, the system's tool for the pins, lights the LED
on GPIO17 and reads the switch on GPIO27, and so does a Python program
with gpiozero, which waits for the switch as it would for a real one.

The system has no user yet when it is new, so this boots it with a root
shell on its serial port, which is the console: in the browser,
double-click the Pi and type; from a script, as below. Its own display
shows it starting up.

The system is not kept in the repository, nor built here: fetch.py, beside
this script, downloads and unpacks it once (530 MB to download, 3 GB on
the disk). Running it takes QEMU with highball's bridge, and patience: a
shell is there after half a minute.

    python3 examples/pi_raspios/fetch.py                                 # first: fetch the system
    uv run python examples/pi_raspios/pi_raspios.py                      # try it
    uv run python examples/pi_raspios/pi_raspios.py --save board.json    # also save the project
    uv run python examples/pi_raspios/pi_raspios.py --picture pi.png     # save what its display shows
    highball serve examples/pi_raspios/pi_raspios.json                   # see it in the browser
"""

import argparse
import pathlib
import time

import highball as hb

HERE = pathlib.Path(__file__).parent

# What fetch.py leaves in image/. The card is not written to: what the
# system writes lasts until the Pi stops, so every start is its first.
FIRMWARE = {
    "kernel": "image/kernel8.img",
    "dtb": "image/bcm2711-rpi-4-b.dtb",
    "initrd": "image/initramfs8",
    "sd": "image/raspios.img",
    # The card's own command line (image/cmdline.txt) names its second
    # partition as the system, and so does this one. Where that one has the
    # serial port for a console, this one has a root shell on it, since
    # there is nobody to log in as yet; and the two things that would wait
    # for what this Pi has not got are left out: the question a new Pi asks
    # at its keyboard (a name for its first user), and a network.
    "bootargs": (
        "console=tty1 root=PARTUUID=22d631a0-02 rootfstype=ext4 fsck.repair=yes rootwait"
        " systemd.debug_shell=ttyAMA0"
        " systemd.mask=userconfig.service systemd.mask=NetworkManager-wait-online.service"
    ),
}

# A program for the Pi, as one would write it there: it waits for the
# button, lights the LED while it is held, and says what it is doing.
PROGRAM = """
from gpiozero import LED, Button
led, button = LED(17), Button(27)
print('waiting for the button', flush=True)
button.wait_for_press(); led.on(); print('pressed: the LED is on', flush=True)
button.wait_for_release(); led.off(); print('released: the LED is off', flush=True)
"""


def build(s: hb.Session) -> None:
    """Build the circuit on an empty half-size board."""
    s.set_dir(HERE)  # the firmware is named from here
    s.place("raspberry_pi", at="G5", firmware=FIRMWARE)  # PI1

    # GPIO17 (pin 11): an LED, through a resistor, to ground on pin 9.
    s.place("resistor", a="J10", b="J27", ohms=330)
    s.place("led", anode="I27", cathode="I29", color="green")
    s.wire("J29", "J9", "black")

    # GPIO27 (pin 13): a switch to ground (pin 14). gpiozero's Button turns
    # on the pin's own pull-up, which holds it high while the switch is open.
    s.wire("I11", "A27", "green")
    s.place("switch", id="SW1", a="B27", b="B29")
    s.wire("A29", "A11", "black")


def missing() -> list[str]:
    """The files it boots from that are not there: they are fetched, not kept."""
    return [name for key, name in FIRMWARE.items() if key != "bootargs" and not (HERE / name).exists()]


def run(s: hb.Session, command: str, within: str = "5s") -> str:
    """Type a command at the shell, wait for the next prompt, and return
    what the command printed."""
    before = len(s.console("PI1"))
    s.type("PI1", command + "\n")
    s.expect("PI1", "# ", within=within)
    # What was typed comes back first, and the prompt last.
    return "\n".join(s.console("PI1")[before:].splitlines()[1:-1])


def boot(s: hb.Session) -> None:
    """Let it start, as far as its shell."""
    s.expect("PI1", "# ", within="30s")


def check(s: hb.Session) -> None:
    """Boot it, and work the board with the system's own tools."""
    boot(s)
    assert s.part("PI1")["state"]["status"] == "running", s.diagnostics()
    assert run(s, "head -1 /etc/rpi-issue").startswith("Raspberry Pi reference 20")
    # The board it believes it is on, by what a Pi's firmware would have said.
    assert run(s, "grep -a Model /proc/cpuinfo").endswith("Raspberry Pi 4 Model B")
    assert run(s, "grep -a Revision /proc/cpuinfo").endswith("b03115")

    # pinctrl, the system's tool for the pins: an output,
    assert not s.lit("LED1")
    run(s, "pinctrl set 17 op dh")
    assert s.lit("LED1"), "typed at a real Pi's shell, done on the board"
    run(s, "pinctrl set 17 op dl")
    assert not s.lit("LED1")
    # and an input, with the pin's own pull-up.
    run(s, "pinctrl set 27 ip pu")
    assert run(s, "pinctrl lev 27") == "1"
    s.set_switch("SW1", True)
    assert run(s, "pinctrl lev 27") == "0", "and the board is read from there"
    s.set_switch("SW1", False)

    # A Python program with gpiozero, which waits for the switch.
    s.type("PI1", f"python3 -W ignore -c \"{PROGRAM.strip()}\"\n")
    s.expect("PI1", "\nwaiting for the button", within="10s")
    s.step("50ms")
    assert not s.lit("LED1")
    s.set_switch("SW1", True)
    s.expect("PI1", "\npressed: the LED is on", within="1s")
    assert s.lit("LED1"), "the program saw the switch close, and lit the LED"
    s.set_switch("SW1", False)
    s.expect("PI1", "\nreleased: the LED is off", within="1s")
    assert not s.lit("LED1")
    s.expect("PI1", "# ", within="5s")

    # Its display: the kernel and the system, starting up.
    picture = s.screen("PI1")
    assert (picture.width, picture.height) == (800, 480)
    lit = sum(1 for at in range(0, len(picture.rgba), 4) if picture.rgba[at] > 96)
    assert 2_000 < lit < 150_000, f"{lit} bright pixels"

    # Switched off from its own shell, it is off, and its pins with it.
    run(s, "pinctrl set 17 op dh")
    assert s.lit("LED1")
    s.type("PI1", "poweroff -f\n")
    s.step("2s")
    state = s.part("PI1")["state"]
    assert state["status"] == "halted" and "switched itself off" in state["message"], state
    assert not s.lit("LED1")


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
        raise SystemExit(f"not fetched yet: {', '.join(missing())} (run python3 {HERE / 'fetch.py'})")
    began = time.monotonic()
    print("starting Raspberry Pi OS: this takes half a minute", flush=True)
    boot(s)
    print(f"a root shell, {s.time_ps / 1e12:.1f} s after power on ({time.monotonic() - began:.0f} s of real time)")
    print("the system:", run(s, "head -1 /etc/rpi-issue"))
    print("its kernel:", run(s, "uname -srm"))
    print("the board:", run(s, "grep -a Model /proc/cpuinfo").split(": ")[-1])
    run(s, "pinctrl set 17 op dh")
    print("pinctrl set 17 op dh -> the LED is", "lit" if s.lit("LED1") else "dark")
    run(s, "pinctrl set 17 op dl")
    run(s, "pinctrl set 27 ip pu")
    for closed in (False, True):
        s.set_switch("SW1", closed)
        print(f"switch {'closed' if closed else 'open':6} -> pinctrl lev 27 says", run(s, "pinctrl lev 27"))
    s.set_switch("SW1", False)
    if args.picture:
        s.screen("PI1").save(args.picture)
        print(f"saved {args.picture}")
    for diagnostic in s.diagnostics():
        print(f"{diagnostic['severity']}: {diagnostic['message']}")


if __name__ == "__main__":
    main()
