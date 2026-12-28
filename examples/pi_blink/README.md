# pi_blink: a Raspberry Pi blinks an LED

A [Raspberry Pi 4](../../docs/raspberry-pi.md) on the board, by the forty
pins of its header. What it runs is `blink.elf`, a program with no
operating system under it: it blinks the LED on `GPIO17` (pin 11) twice a
second, and five times as fast while the button on `GPIO27` (pin 13) is
held. It says what it is doing on its serial port.

The Pi has a supply of its own, and the board has no other: the LED and the
button go to ground on the Pi's own ground pins.

## What it takes

QEMU, which the Raspberry Pi runs in. It is built along with highball
(`cargo build`, `uv sync`) where there is ninja, python3, pkg-config and
the headers of glib and pixman; where it could not be built, the build said
so. See [A Raspberry Pi](../../docs/raspberry-pi.md#what-it-takes).

The program itself is kept in the repository, built:
[`../firmware/pi/blink.elf`](../firmware/), from `blink.c` beside it.

## Running it

```sh
uv run python examples/pi_blink/pi_blink.py                      # try it
uv run python examples/pi_blink/pi_blink.py --save board.json    # also save the project
highball serve examples/pi_blink/pi_blink.json                   # see it in the browser
```

(From the top of the repository; `highball` is the built program: see
[Running an example](../README.md#running-an-example).)

In the browser the LED blinks as soon as the page is open. Switch to
**Interact** and hold the button to make it fast. Double-click the Pi for
its console.

## What is here

| File | |
|---|---|
| [`pi_blink.py`](pi_blink.py) | Builds the circuit, lets the program run, and checks the LED's timing with the button up and held |
| [`pi_blink.json`](pi_blink.json) | The same circuit, as a saved project |
