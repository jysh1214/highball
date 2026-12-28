# computer_shell: a program takes typed commands

A computer to talk to. What is typed at a computer's console arrives on its
serial port; this program (`shell.elf`, no operating system) reads it there
and does as it is told:

| Command | |
|---|---|
| `on 0`, `off 0` | Drive pin `GP0` high, low |
| `in 1` | Make `GP1` an input, with its pull-up on |
| `read 1` | Say what `GP1` reads |
| `pins` | Read all sixteen |
| `help` | List the commands |

There is an LED on `GP0` and one on `GP8`, and a switch from `GP1` to
ground.

## What it takes

The Spike RISC-V simulator, which the computer's processor runs in. It is
built along with highball (`cargo build`, `uv sync`), so there is nothing
to do unless that was switched off: see
[Computers](../../docs/computers.md#what-it-takes).

The program itself is kept in the repository, built:
[`../firmware/shell.elf`](../firmware/), from `shell.c` beside it.

## Running it

```sh
uv run python examples/computer_shell/computer_shell.py                      # try it
uv run python examples/computer_shell/computer_shell.py "on 8" "read 1"      # with commands of your own
uv run python examples/computer_shell/computer_shell.py --save board.json    # also save the project
highball serve examples/computer_shell/computer_shell.json                   # see it in the browser
```

(From the top of the repository; `highball` is the built program: see
[Running an example](../README.md#running-an-example).)

In the browser, open the console (double-click the computer, or press `2` to
have it beside the board), click it and type: `on 0`, Enter. From a script
it is `s.type("CPU1", "on 0\r")`, as in the one here.

## What is here

| File | |
|---|---|
| [`computer_shell.py`](computer_shell.py) | Builds the circuit and works the pins by typing: the LEDs on and off, the switch read through `GP1` |
| [`computer_shell.json`](computer_shell.json) | The same circuit, as a saved project |
