# pin_monitor: a program draws its pins on a screen

A computer with a screen wired to its `VIDEO` pin. The screen shows
whatever the program puts in its frame buffer, and this program
(`paint.elf`, no operating system) paints color bars and, under them, a
lamp for each of its sixteen pins: lit while the pin reads 1. Four pins
(`GP0`, `GP2`, `GP4`, `GP6`) have a switch to ground; close one and its
lamp goes out.

The picture can be had from a script too, as pixels or as a PNG file.

## What it takes

The Spike RISC-V simulator, which the computer's processor runs in. It is
built along with highball (`cargo build`, `uv sync`), so there is nothing
to do unless that was switched off: see
[Computers](../../docs/computers.md#what-it-takes).

The program itself is kept in the repository, built:
[`../firmware/paint.elf`](../firmware/), from `paint.c` beside it.

## Running it

```sh
uv run python examples/pin_monitor/pin_monitor.py                      # try it
uv run python examples/pin_monitor/pin_monitor.py --save board.json    # also save the project
uv run python examples/pin_monitor/pin_monitor.py --picture pins.png   # save what the screen shows
highball serve examples/pin_monitor/pin_monitor.json                   # see it in the browser
```

(From the top of the repository; `highball` is the built program: see
[Running an example](../README.md#running-an-example).)

In the browser, switch to **Interact** and close `SW0`, `SW2`, `SW4` or
`SW6`: its lamp on the screen goes out. Double-click the screen to see it at
full size, in the console.

## What is here

| File | |
|---|---|
| [`pin_monitor.py`](pin_monitor.py) | Builds the circuit and reads the picture back: the color bars, and each lamp against its switch |
| [`pin_monitor.json`](pin_monitor.json) | The same circuit, as a saved project |
