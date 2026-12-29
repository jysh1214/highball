# highball documentation

| Page | What is in it |
|---|---|
| [The browser UI](ui.md) | Starting the server, the three modes, keys, panels |
| [The circuit board](pcb.md) | The PCB view: a board laid out automatically from the circuit |
| [Computers](computers.md) | A RISC-V computer on the board: firmware, Linux, the screen and the console |
| [A Raspberry Pi](raspberry-pi.md) | A Raspberry Pi 4 on the board, in QEMU: programs, Linux, Raspberry Pi OS |
| [An ESP32](esp32.md) | An ESP32-DevKitC on the board, in Espressif's QEMU: programs, MicroPython, ESP-IDF, Arduino |
| [Python API](python.md) | Scripting a board, in-process or attached to a running server |
| [How the simulation works](simulation.md) | Levels and strengths, time, diagnostics, what is not modelled |
| [Command protocol](protocol.md) | The JSON commands that every client sends |
| [Chip specs](chip-specs.md) | Describing a chip in TOML, with its own test vectors |
| [Project files](project-files.md) | The saved format: hole addresses and part kinds |
| [Architecture](architecture.md) | How the repository is put together |

## What highball is

- **A real breadboard.** Parts go into holes (`A5`, `J30`, `T+3`). The five
  holes of a strip are joined, the rails run the length of the board, a hole
  takes one lead, and a DIP chip has to straddle the centre channel. What you
  build here is what you would build on the bench.
- **Digital simulation with drive strength.** Nets carry `0`, `1`, `X` or
  `Z`, driven at supply, strong or weak strength. That is enough for
  pull-ups, pull-downs, open-drain buses, tri-state outputs and LED series
  resistors, without an analog solver, and it keeps every result exact and
  repeatable.
- **One protocol for everyone.** The UI, the Python package and `curl` all
  send the same JSON commands to the same session. Anything the UI can do,
  an agent can do, and each sees what the other did.
- **Chips are data.** A chip is a small TOML spec: pins, a boolean expression
  per output, and its own test vectors, which are run on import.
- **A circuit board on demand.** The same circuit can be seen as a PCB,
  placed and routed automatically, and just as live.
- **Computers that boot.** A RISC-V module runs what is flashed into it, a
  bare-metal program or Linux, in step with the board: its pins drive your
  LEDs, its picture is on a screen, and its console, a double click away,
  can be typed at.
- **A real Raspberry Pi.** A Raspberry Pi 4 by its forty pins, with QEMU's
  model of the board inside: it runs a Pi's own software, Raspberry Pi OS
  included, and a Python program on it that waits for a button waits for
  the one on the breadboard.
- **A real ESP32.** An ESP32-DevKitC at its real width, with its wires
  under it and Espressif's QEMU inside: it runs MicroPython as it is
  downloaded, what ESP-IDF builds and Arduino sketches, on both of its
  processors, and every run is the same to the nanosecond.

## Not there yet

- Analog behaviour of any kind.
- Buses (a serial port, SPI, I2C) between a computer and other parts, on a
  Raspberry Pi and an ESP32 as well; and of an ESP32, its analog pins, PWM
  and its radio.
- Memories (RAM, ROM): a chip spec can hold a few dozen bits, not an array.
- LEDs and diodes that conduct: two LEDs in series, or diode logic.
- More than one board; a schematic view.
- Adjusting the circuit board by hand, and files a manufacturer could use.
