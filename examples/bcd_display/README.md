# bcd_display: four switches set a digit

Four switches in a row, most significant bit on the left (`SW8`, `SW4`,
`SW2`, `SW1`), set a number in binary. A 74LS48 decodes it for a
seven-segment display, which shows the digit: 0 to 9. Past 9 the decoder
shows symbols of its own, and at 15 nothing.

## What it takes

Nothing but highball itself.

## Running it

```sh
uv run python examples/bcd_display/bcd_display.py                      # count 0 to 9
uv run python examples/bcd_display/bcd_display.py --save board.json    # also save the project
highball serve examples/bcd_display/bcd_display.json                   # see it in the browser
```

(From the top of the repository; `highball` is the built program: see
[Running an example](../README.md#running-an-example).)

In the browser, switch to **Interact** and click the switches: the display
follows. Select the display to see which segments are lit.

[`hex_display`](../hex_display/) is this board with a decoder of its own
in the socket, which goes on to F.

## What is here

| File | |
|---|---|
| [`bcd_display.py`](bcd_display.py) | Builds the circuit and counts it from 0 to 9, printing what the display shows |
| [`bcd_display.json`](bcd_display.json) | The same circuit, as a saved project |
