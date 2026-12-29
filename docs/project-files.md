# Project files

A project is plain JSON with one part per line, so it reads and diffs like a
parts list. Only what is plugged in where is stored; which pins are
connected is worked out from that.

```json
{
  "schema_version": 1,
  "board": "half",
  "parts": [
    {"id": "PWR1", "kind": "power", "vcc": "T+1", "gnd": "T-1", "volts": 5},
    {"id": "U1", "kind": "chip", "chip": "74HC00", "at": "F10"},
    {"id": "W1", "kind": "wire", "from": "A10", "to": "T+8", "color": "red"},
    {"id": "R1", "kind": "resistor", "a": "G10", "b": "G6", "ohms": 10000}
  ]
}
```

[`examples/nand_led/nand_led.json`](../examples/nand_led/nand_led.json) is a complete one.
Custom chips are embedded under a top-level `"chips"` key, as
[specs](chip-specs.md) keyed by name, so a project file stands alone;
[`examples/hex_display/hex_display.json`](../examples/hex_display/hex_display.json) carries one.

```sh
highball check board.json          # load, settle, print the diagnostics
highball check board.json --json   # the same as JSON
```

`check` exits non-zero if the project has an error. A computer on the board
is started for it, so that what it has to say is there too: nothing flashed
into it, a firmware file that is not found.

## Holes

`board` is `"half"` (400 tie points) or `"full"` (830).

| | half | full |
|---|---|---|
| Terminal holes | `A1` – `J30` | `A1` – `J63` |
| Rail holes | `T+1` – `T+25`, and likewise `T-`, `B+`, `B-` | `T+1` – `T+50`, ... |

Rows A–E of a column are one metal strip, rows F–J another; the centre
channel runs between E and F. Each rail (`T+` and `T-` along the top, `B+`
and `B-` along the bottom) is one strip from end to end.

The rules a project has to follow are the physical ones: a lead goes in a
hole that exists, a hole takes one lead, and nothing can be plugged in under
a chip body. (Under the board of an ESP32 and its antenna the end of a wire
can. No two ESP32s are over one hole.)

## Parts

| `kind` | Fields |
|---|---|
| `power` | `vcc`, `gnd` (holes), `volts` (default 5) |
| `chip` | `chip` (part number), `at` (the hole of pin 1) |
| `resistor` | `a`, `b`, `ohms` (default 1000) |
| `led` | `anode`, `cathode`, `color`: red, green, yellow, blue, white, orange |
| `seven_segment` | `at` (the hole of pin 1), `color` as for an LED. One digit, common cathode; sits like a 0.6" wide chip, e.g. with pin 1 in row H |
| `computer` | `at` (the hole of pin 1), `firmware`: `elf`, `kernel`, `initrd`, `bootargs`, the files it boots from. Sits like a 0.6" wide chip. See [Computers](computers.md) |
| `raspberry_pi` | `at` (the hole of pin 1), `firmware`: `elf`, or `kernel` with `dtb`, and `initrd`, `bootargs`, `sd`. Forty pins in two rows of twenty, 0.6" apart, numbered across the rows as a Pi numbers its header. See [A Raspberry Pi](raspberry-pi.md) |
| `esp32` | `at` (the hole of pin 1), `firmware`: `image`, or `elf`. An ESP32-DevKitC V4: thirty-eight pins in two rows of nineteen, 1.0" apart, numbered round the board as a chip's are. Pin 1 goes in row I or J, or in row A or B to turn it around; a hole under the board or its antenna takes the end of a wire, and nothing else. See [An ESP32](esp32.md) |
| `screen` | `at` (the hole of pin 1 of three in a row: `VCC`, `GND`, `IN`) |
| `button` | `a`, `b`. Momentary: closed only while held |
| `switch` | `a`, `b`, `closed`. A toggle; its position is saved |
| `wire` | `from`, `to`, `color`: red, black, yellow, green, blue, orange, white, purple, brown, gray |

A chip straddles the centre channel. With pin 1 in row F the notch points
left and the pins count rightwards along row F, then back along row E. With
pin 1 in row E the chip is turned around.

The display's pins are named `a` to `g` and `dp` for the segments, and `com`
and `com2` for the cathode; grounding either one is enough. Its live state
says which segments are lit and which digit that makes.

A computer's firmware is kept as file names, not contents: a name that is
not absolute is looked for next to the project file. (So a project file
that is moved takes its firmware along, or is saved to its new place by
the Python API's `save`, which names the firmware from there.)

```json
{
  "schema_version": 1,
  "board": "half",
  "parts": [
    {"id": "PWR1", "kind": "power", "vcc": "T+1", "gnd": "T-1", "volts": 5},
    {"id": "CPU1", "kind": "computer", "at": "G3", "firmware": {"elf": "firmware/blink.elf"}},
    {"id": "W1", "kind": "wire", "from": "A3", "to": "T+3", "color": "red"},
    {"id": "W2", "kind": "wire", "from": "J12", "to": "T-12", "color": "black"},
    {"id": "SCR1", "kind": "screen", "at": "A20"}
  ]
}
```

Ids are a letter followed by letters, digits or `_`. When a part is placed
without one it gets the next free `U1`, `R1`, `LED1`, `DS1`, `SW1`, `PWR1`,
`CPU1`, `PI1`, `ESP1`, `SCR1` or `W1`.

An unknown key anywhere in the file is an error.
