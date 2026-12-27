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
(74HC138) and a BCD to seven-segment decoder (74LS48).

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

## Tests

Each vector is `"<inputs> <outputs>"`, with one character per listed pin:

| | Characters |
|---|---|
| Inputs | `0`, `1`, or `Z` to leave the pin undriven |
| Expected outputs | `0`, `1`, `Z` (high impedance), `X` (unknown), `-` (don't care) |

Each test starts from a fresh chip on an ideal supply, and its vectors are
applied in order. Input pins that the test does not list are left floating.

## Limits

Specs are combinational for now: there is no way yet to describe a flip-flop
or a counter. Only DIP packages exist.
