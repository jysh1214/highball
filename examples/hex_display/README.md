# hex_display: 0 to F, with a chip of your own

The 74LS48 in [`bcd_display`](../bcd_display/) only knows the digits 0 to
9. This is the same board with another chip in the socket: `HEX7SEG`, a
decoder that goes on to A, b, C, d, E and F.

`HEX7SEG` is not a part you can buy, and not one of the chips built into
highball. It is described in [`hex7seg.toml`](hex7seg.toml), a
[chip spec](../../docs/chip-specs.md) like the ones highball's own chips
are written in, and imported into this project. Importing a spec runs the
test vectors that it carries; the saved project carries the chip with it,
so the `.json` opens anywhere.

## What it takes

Nothing but highball itself.

## Running it

```sh
uv run python examples/hex_display/hex_display.py                      # count 0 to F
uv run python examples/hex_display/hex_display.py --save board.json    # also save the project
highball serve examples/hex_display/hex_display.json                   # see it in the browser
highball chip examples/hex_display/hex7seg.toml                        # check the spec by itself
```

(From the top of the repository; `highball` is the built program: see
[Running an example](../README.md#running-an-example).)

In the browser, switch to **Interact** and click the switches (`SW8`,
`SW4`, `SW2`, `SW1`). `HEX7SEG` is in the palette, under the chips, because
the project has it.

## What is here

| File | |
|---|---|
| [`hex_display.py`](hex_display.py) | Imports the spec, builds the board of `bcd_display` with the new chip in it, and counts from 0 to F |
| [`hex_display.json`](hex_display.json) | The same circuit, as a saved project, the chip's spec included |
| [`hex7seg.toml`](hex7seg.toml) | The chip: its pins, an expression for each output, and its own test vectors |
