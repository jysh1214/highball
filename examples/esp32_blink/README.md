# esp32_blink: an ESP32 blinks an LED

An [ESP32](../../docs/esp32.md) on the board: an ESP32-DevKitC V4,
Espressif's own development board for it. Its two rows of pins are nearly as
far apart as the breadboard is wide, so the wires to it run under it. What
it runs is `blink.elf`, a program with no operating system under it: it
blinks the LED on `GPIO2` twice a second, and five times as fast while the
button on `GPIO4` is held. It says what it is doing on its serial port.

The ESP32 has a supply of its own, and the board has no other: the LED and
the button go to ground on the ESP32's own ground pins. `GPIO2` and `GPIO4`
are among the six pins that tell the chip how to start, as it comes out of
reset. An LED and a button to ground leave them low, which is what it reads
with nothing there: it starts the same, with the button held or not.

## What it takes

Espressif's QEMU, which the ESP32 runs in. It is built along with highball
(`cargo build`, `uv sync`) where there is a C compiler, ninja, python3 with
its venv module, pkg-config, patch and the headers of glib and libgcrypt;
where it could not be built, `cargo build` said so. See
[An ESP32](../../docs/esp32.md#what-it-takes).

The program itself is kept in the repository, built:
[`../firmware/esp32/blink.elf`](../firmware/), from `blink.c` beside it.

## Running it

```sh
uv run python examples/esp32_blink/esp32_blink.py                      # try it
uv run python examples/esp32_blink/esp32_blink.py --save board.json    # also save the project
highball serve examples/esp32_blink/esp32_blink.json                   # see it in the browser
```

(From the top of the repository; `highball` is the built program: see
[Running an example](../README.md#running-an-example).)

At every start the chip's own ROM comes first. That takes 300 ms of the
ESP32's time, and nearly two seconds of real time. The script has it start
twice, and is done in some four seconds.

In the browser, wait for the LED to blink, switch to **Interact** and hold
the button to make it fast. The two buttons on the ESP32's own board work as
well:

- **EN** held keeps the chip in reset, with the LED dark. Let go, it has the
  program start from the beginning.
- **Boot** puts `GPIO0` at ground for as long as it is held. This program
  does not look at that pin. (The ROM does, once at every start: see
  [The part](../../docs/esp32.md#the-part).)

Double-click the ESP32 for its console. In Interact that has to be between
two holes, on its name, say: a click on a hole under it is a click on that
hole.

## What is here

| File | |
|---|---|
| [`esp32_blink.py`](esp32_blink.py) | Builds the circuit, lets the program run, and checks the LED's timing with the button up and held, what the console says, and that EN starts the program again |
| [`esp32_blink.json`](esp32_blink.json) | The same circuit, as a saved project |
