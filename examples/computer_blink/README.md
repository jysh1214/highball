# computer_blink: a program blinks an LED

A [computer module](../../docs/computers.md) on the board: a 64-bit RISC-V
processor with sixteen pins, which runs what is flashed into it. Here that
is `blink.elf`, a program with no operating system under it. It blinks the
LED on `GP0` twice a second, and five times as fast while the switch on
`GP1` is closed. It says what it is doing on its serial port.

## What it takes

The Spike RISC-V simulator, which the computer's processor runs in. It is
built along with highball (`cargo build`, `uv sync`), so there is nothing
to do unless that was switched off: see
[Computers](../../docs/computers.md#what-it-takes).

The program itself is kept in the repository, built:
[`../firmware/blink.elf`](../firmware/), from `blink.c` beside it.

## Running it

```sh
uv run python examples/computer_blink/computer_blink.py                      # try it
uv run python examples/computer_blink/computer_blink.py --save board.json    # also save the project
highball serve examples/computer_blink/computer_blink.json                   # see it in the browser
```

(From the top of the repository; `highball` is the built program: see
[Running an example](../README.md#running-an-example).)

In the browser the LED blinks as soon as the page is open: the server's
clock runs in real time. Switch to **Interact** and close `SW1` to make it
fast. Double-click the computer for its console, which shows what it prints.

## What is here

| File | |
|---|---|
| [`computer_blink.py`](computer_blink.py) | Builds the circuit, lets the program run, and checks the LED's timing with the switch open and closed |
| [`computer_blink.json`](computer_blink.json) | The same circuit, as a saved project. It names the program as `../firmware/blink.elf`: from where the project file is |
