"""A computer to talk to: a program that takes commands at its console.

What is typed at a computer's console arrives on its serial port. This
program (../firmware/shell.c, no operating system) reads it there and does as
it is told: `on 0` drives pin GP0 high and `off 0` low, `in 1` makes GP1 an
input with its pull-up on, `read 1` says what it reads, and `pins` reads
all sixteen. `help` lists them.

In the browser, open the console (double-click the computer, or press 2 to
have it beside the board), click it and type. From a script it is
`s.type("CPU1", "on 0\\r")`, as here.

Running it takes the Spike RISC-V simulator (see docs/computers.md).

    uv run python examples/computer_shell/computer_shell.py                      # try it
    uv run python examples/computer_shell/computer_shell.py "on 8" "read 1"      # with commands of your own
    uv run python examples/computer_shell/computer_shell.py --save board.json    # also save the project
    highball serve examples/computer_shell/computer_shell.json                   # see it in the browser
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

    s.place("computer", at="G3", firmware={"elf": "../firmware/shell.elf"})  # CPU1
    s.wire("A3", "T+3")  # VCC
    s.wire("J12", "B-10", "black")  # GND

    # An LED on GP0 ...
    s.wire("H3", "H16", "yellow")
    s.place("resistor", a="G16", b="G20", ohms=330)
    s.place("led", id="LED_0", anode="J20", cathode="B-17", color="red")

    # ... and one on GP8, the first pin of the top row.
    s.wire("A12", "A15", "blue")
    s.place("resistor", a="B15", b="B18", ohms=330)
    s.place("led", id="LED_8", anode="A18", cathode="T-15", color="green")

    # A switch that ties GP1 to ground, for `in 1` and `read 1`.
    s.wire("I4", "I24", "green")
    s.place("switch", id="SW1", a="J24", b="B-20")


def tell(s: hb.Session, command: str) -> str:
    """Type a command at the computer and return what it answered."""
    before = len(s.console("CPU1"))
    s.type("CPU1", command + "\r")
    s.step("2ms")  # a character every 5 us, then the answer
    # What was typed comes back first, and the next prompt last.
    return "\n".join(s.console("CPU1")[before:].splitlines()[1:-1])


def check(s: hb.Session) -> None:
    """Work the pins by typing."""
    s.step("2ms")
    assert s.part("CPU1")["state"]["status"] == "running", s.diagnostics()
    assert s.console("CPU1") == "shell: type a command and press Enter (help lists them)\n> "

    assert tell(s, "on 0") == "GP0 drives 1" and s.lit("LED_0")
    assert tell(s, "on 8") == "GP8 drives 1" and s.lit("LED_8")
    assert tell(s, "off 0") == "GP0 drives 0" and not s.lit("LED_0")

    # An input: 1 through its pull-up, until the switch grounds it.
    assert tell(s, "in 1") == "GP1 is an input"
    assert tell(s, "read 1") == "GP1 reads 1"
    s.set_switch("SW1", True)
    assert tell(s, "read 1") == "GP1 reads 0"
    assert tell(s, "pins") == "GP0 to GP15: 0000000010000000"

    assert tell(s, "blink") == "what? (help lists the commands)"
    assert tell(s, "on 16") == "which pin? 0 to 15"
    assert len(tell(s, "help").splitlines()) == 3
    assert tell(s, "") == ""

    # Rubbed out before Enter, a slip of the finger does no harm.
    assert tell(s, "ob\x7fff 8") == "GP8 drives 0" and not s.lit("LED_8")
    s.set_switch("SW1", False)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--save", metavar="PATH", help="write the project to this JSON file")
    parser.add_argument("commands", nargs="*", default=["on 0", "on 8", "in 1", "read 1", "pins", "off 0"])
    args = parser.parse_args()

    s = hb.Session()
    build(s)
    if args.save:
        s.save(args.save)
        print(f"saved {args.save}")
    s.step("2ms")
    for command in args.commands:
        if s.part("CPU1")["state"]["status"] != "running":
            break
        answer = tell(s, command)
        lit = ", ".join(name for name in ("LED_0", "LED_8") if s.lit(name)) or "none"
        print(f"> {command:8} {answer:32} lit: {lit}")
    for diagnostic in s.diagnostics():
        print(f"{diagnostic['severity']}: {diagnostic['message']}")


if __name__ == "__main__":
    main()
