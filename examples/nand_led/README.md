# nand_led: a gate, two switches, an LED

The reference circuit, and the place to start. Each input of one gate of a
74HC00 has a toggle switch up to the supply and a 10 kΩ resistor down to
ground; the gate's output drives an LED through a 330 Ω resistor. It is a
NAND gate: the LED is on unless both switches are closed.

## What it takes

Nothing but highball itself.

## Running it

```sh
uv run python examples/nand_led/nand_led.py                      # print the truth table
uv run python examples/nand_led/nand_led.py --save board.json    # also save the project
highball serve examples/nand_led/nand_led.json                   # see it in the browser
```

(From the top of the repository; `highball` is the built program: see
[Running an example](../README.md#running-an-example).)

In the browser, switch to **Interact** and click `SW1` and `SW2`. The note
in the diagnostics is about the chip's three other gates, whose inputs are
left floating: true, and harmless here.

## What is here

| File | |
|---|---|
| [`nand_led.py`](nand_led.py) | Builds the circuit through the Python API and prints its truth table |
| [`nand_led.json`](nand_led.json) | The same circuit, as a saved project |
