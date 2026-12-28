# decoder_chaser: one light of eight, selected or running

A 74HC138 3-to-8 decoder and eight LEDs, `Y0` to `Y7`. Three inputs select
which LED is on: set them by hand with the switches `A2`, `A1` and `A0`, or
put a clock on each, counting in binary, and the light runs.

The decoder's outputs are active low: the selected one goes low and the
rest stay high. So each LED sits between a common supply (through one
resistor, which is enough because only one LED is ever on) and its output.

## What it takes

Nothing but highball itself.

## Running it

```sh
uv run python examples/decoder_chaser/decoder_chaser.py                      # step through it
uv run python examples/decoder_chaser/decoder_chaser.py --save board.json    # also save the project
highball serve examples/decoder_chaser/decoder_chaser.json                   # see it in the browser
uv run python examples/decoder_chaser/decoder_chaser.py --attach http://127.0.0.1:7878   # make it run
```

(From the top of the repository; `highball` is the built program: see
[Running an example](../README.md#running-an-example).)

In the browser, switch to **Interact** and set the switches. The last
command is for while the browser is showing the board: it attaches to the
server and puts three clocks on the inputs, and the light moves on twice a
second, in the browser, as it is watched.

## What is here

| File | |
|---|---|
| [`decoder_chaser.py`](decoder_chaser.py) | Builds the circuit, selects each LED in turn, and checks that with clocks on the inputs the light runs; `--attach` starts the clocks on a served board |
| [`decoder_chaser.json`](decoder_chaser.json) | The same circuit, as a saved project |
