# Chip specs

A chip is described by a small TOML file: its package, its pins, a boolean
expression for each output, and its own test vectors.

```toml
name = "NAND1"
title = "One 2-input NAND gate with output enable"
package = "DIP-8"
pins = ["A", "B", "Y", "GND", "NC", "NC", "OE_n", "VCC"]
delay_ns = 9

[power]
vcc = "VCC"
gnd = "GND"

[[output]]
pin = "Y"
expr = "!(A & B)"
enable = "!OE_n"          # high impedance while OE_n is high

[[test]]
name = "function table"
inputs = ["OE_n", "A", "B"]
outputs = ["Y"]
vectors = ["000 1", "001 1", "010 1", "011 0", "111 Z"]
```

The test vectors are the point. They are run when the spec is imported, and
a spec that does not behave the way its own function table says is refused.
That is what makes it reasonable to write a spec from a datasheet, by hand
or with an AI, and trust the result.

Import a spec with **Import chip spec…** in the UI, `define_chip` in the
[protocol](protocol.md) or `Session.define_chip()` in [Python](python.md).
Check one from the command line:

```sh
highball chip nand1.toml
```

An imported chip is embedded in the [project file](project-files.md), so the
file stays self-contained. The built-in chips in
[`crates/highball-core/chips`](../crates/highball-core/chips) are written in
this same format and make good examples: gates (74HC00, 02, 04, 08, 32, 86),
open-drain outputs (74HC03), tri-state outputs (74HC125), a 3-to-8 decoder
(74HC138), a BCD to seven-segment decoder (74LS48), and three chips with
memory: a flip-flop (74HC74), a counter (74HC161) and a shift register
(74HC595).

For a spec that is not built in, see the
[`hex_display`](../examples/hex_display/) example: a hexadecimal display
decoder, [`hex7seg.toml`](../examples/hex_display/hex7seg.toml), and beside
it the script that imports it and builds a board around it. A spec of your
own lives with the project that uses it, as that one does.

## Fields

| Field | |
|---|---|
| `name` | Part number: letters, digits, `-` and `_`. A built-in name cannot be reused |
| `aliases` | Other part numbers that behave the same, e.g. `["7400", "74LS00"]` |
| `title`, `description` | For people |
| `package` | `"DIP-14"`; add `W` for a 0.6" wide body (`"DIP-28W"`) |
| `pins` | Pin names in pin-number order, pin 1 first. Letters, digits and `_`; use `"NC"` for unconnected pins |
| `delay_ns` | Propagation delay of every output (default 10) |
| `[power]` | `vcc` and `gnd`: the names of the two power pins |
| `[[register]]` | One per bit of memory, see below. A chip without any is purely combinational |
| `[[output]]` | One per driven pin, see below |
| `[[test]]` | Test vectors, see below |

A key that is not in this list is an error.

## Outputs

| Field | |
|---|---|
| `pin` | The pin this output drives |
| `expr` | Its logic level, as an expression over pin names |
| `enable` | Optional. While this is false the output is high impedance (tri-state) |
| `drive` | `"push_pull"` (default) or `"open_drain"`, which only ever pulls low |
| `delay_ns` | Overrides the chip's `delay_ns` for this output |

Expressions use `!` (not), `&` (and), `^` (xor), `|` (or), in that order of
precedence, with parentheses and the constants `0` and `1`. They are
evaluated in three-valued logic: an unknown input makes the output unknown
only if it can actually change the result, so `!(A & B)` is 1 whenever `A`
is 0, whatever `B` is.

A pin that is driven by one output and read by an expression is
bidirectional. A powered-down chip (see `[power]`) drives nothing.

## Registers

A `[[register]]` is one bit of memory inside the chip. This is a D flip-flop:

```toml
name = "DFF1"
package = "DIP-8"
pins = ["D", "CLK", "CLR_n", "GND", "NC", "Q_n", "Q", "VCC"]

[power]
vcc = "VCC"
gnd = "GND"

[[register]]
name = "ff"
clock = "CLK"
next = "D"
clear = "!CLR_n"

[[output]]
pin = "Q"
expr = "ff"

[[output]]
pin = "Q_n"
expr = "!ff"

[[test]]
inputs = ["CLR_n", "D", "CLK"]
outputs = ["Q", "Q_n"]
vectors = ["000 01", "110 01", "111 10", "100 10", "101 01"]
```

| Field | |
|---|---|
| `name` | How other expressions refer to the bit. Not the name of a pin |
| `clock` | The bit loads at each rising edge of this expression; write `"!CLK_n"` for a falling edge. Pins only |
| `next` | What it loads. May read pins and registers, so `"!ff"` toggles and `"other"` shifts |
| `enable` | Optional. The edge is ignored while this is false |
| `clear`, `preset` | Optional. Force the bit to 0 or 1 at once, without a clock, for as long as they are true. Pins only; `clear` wins if both are true |

Three things to know:

- A register loads what was there just *before* the clock edge, as a real
  flip-flop does. Data that changes in the same instant as the clock arrives
  too late. In a test, set the data in one vector and raise the clock in the
  next.
- Every register of a chip that sees the same edge loads together, each
  from the others' old values. That is what makes a shift register or a
  counter a few one-line `next` expressions.
- A register is unknown (`X`) from power-up until something sets it, and
  again whenever the chip loses power. A chip that can never be cleared or
  loaded stays unknown, so give it a way in.

The propagation delay applies to the outputs: a register changes at the
edge, and the pins that show it follow `delay_ns` later.

A chip's registers are part of its state, next to `powered`: in the `state`
command's result, or `s.part("U1")["state"]["registers"]` in Python, as
`{"ff": "1"}`. That is the place to look when the pins do not tell you what
a chip is holding.

## Tests

Each vector is `"<inputs> <outputs>"`, with one character per listed pin:

| | Characters |
|---|---|
| Inputs | `0`, `1`, or `Z` to leave the pin undriven |
| Expected outputs | `0`, `1`, `Z` (high impedance), `X` (unknown), `-` (don't care) |

Each test starts from a fresh chip on an ideal supply, and its vectors are
applied in order. Input pins that the test does not list are left floating.

## Limits

Only DIP packages exist. A register's clock comes from pins, not from
another register, so a ripple counter has to be written as a synchronous
one. Analog parts of a chip (an oscillator, a comparator) cannot be
described.
