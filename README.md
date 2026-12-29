# highball

A breadboard hardware simulator. You plug chips, resistors, LEDs and jumper
wires into a virtual breadboard, and the circuit runs. A person does that in
the browser; a script or an AI agent does it through a Python API or plain
JSON. Both work on the same board, at the same time, with the same commands.

![The example circuit in Interact mode](assets/board.png)

## Quick start

You need Rust 1.85 or newer, and make and a C++ compiler for the processor
simulator that is built along with it (a minute or a few, the first time;
`HIGHBALL_BUILD_SPIKE=0` leaves it out). The Python API also needs
[uv](https://docs.astral.sh/uv/).

A second simulator is built too, QEMU, for the Raspberry Pi: several
minutes more, the first time, where there is ninja, python3 (3.12 or newer,
with its venv module: `python3-venv` on Debian and Ubuntu), pkg-config and
the headers of glib and pixman. Where there is not, `cargo build` says so
and goes on without it; `HIGHBALL_BUILD_QEMU=0` leaves it out.

And a third on the same terms, Espressif's QEMU, for the ESP32: a minute
or several more, the first time, where there is patch and the headers of
libgcrypt as well, and python3 is 3.8 or newer: see
[what it takes](docs/esp32.md#what-it-takes).
`HIGHBALL_BUILD_QEMU_ESP32=0` leaves that one out.

```sh
cargo run -p highball -- serve examples/nand_led/nand_led.json
```

Open <http://127.0.0.1:7878>. That is one NAND gate with two toggle switches
and an LED; switch to **Interact** and click the switches. The LED goes out
while both are closed.

```sh
uv sync                                        # builds the Python package into .venv
uv run python examples/nand_led/nand_led.py    # the same circuit, built and checked by a script
```

That is the first of seventeen [examples](examples/README.md). Each is in a
directory of its own, with a page that says what it is, what has to be
done before it runs, and what to try.

A board can hold a computer too: a RISC-V module that runs what you flash
into it, a program of your own or Linux, with a screen and a console to
type at. Its processor is the
[Spike](https://github.com/riscv-software-src/riscv-isa-sim) simulator,
whose source is in [`third-party/`](third-party/README.md); see
[Computers](docs/computers.md).

```sh
cargo run -p highball -- serve examples/computer_blink/computer_blink.json
```

And a real one: a Raspberry Pi 4, by the forty pins of its header, that
runs a Pi's own software, up to Raspberry Pi OS. It runs in
[QEMU](https://www.qemu.org/), whose source is in `third-party/` as well,
with one file of highball's added to it when it is built; see
[A Raspberry Pi](docs/raspberry-pi.md).

```sh
cargo run -p highball -- serve examples/pi_blink/pi_blink.json
```

Raspberry Pi OS itself is one script away:
[`examples/pi_raspios`](examples/pi_raspios/) fetches it and boots it, with
a shell to type at and a Python program that waits for a switch on the
breadboard.

And another real one: an ESP32 on its development board, at its real
width, with its wires under it. It runs what an ESP32 runs, on both of its
processors: MicroPython as it is downloaded, programs built with ESP-IDF,
Arduino sketches. It runs in Espressif's QEMU, whose source is in
`third-party/` too, with a device and some patches of highball's added to
it when it is built; see [An ESP32](docs/esp32.md).

```sh
cargo run -p highball -- serve examples/esp32_blink/esp32_blink.json
```

MicroPython is one script away as well:
[`examples/esp32_micropython`](examples/esp32_micropython/) fetches it,
types at its prompt and leaves it a program to run by itself.

## Docs

[Examples](examples/README.md) ·
[UI](docs/ui.md) · [Python API](docs/python.md) · [Computers](docs/computers.md) ·
[Raspberry Pi](docs/raspberry-pi.md) · [ESP32](docs/esp32.md) ·
[Simulation](docs/simulation.md) · [Protocol](docs/protocol.md) ·
[Chip specs](docs/chip-specs.md) · [Project files](docs/project-files.md) ·
[Architecture](docs/architecture.md)

## Tests

```sh
cargo test          # the core: unit tests and protocol tests
uv run pytest       # Python API, the server, and the UI in a headless Firefox
```

The UI tests are skipped if Firefox is not installed. They start their own
browser with a throw-away profile. The tests that run a computer use the
Spike that was built with highball (or the one `HIGHBALL_SPIKE` names) and
are skipped if there is none; the one that boots Linux is skipped until its
files have been built. The same goes for the Raspberry Pi: its tests take
the QEMU that was built with highball (or the one `HIGHBALL_QEMU` names),
its Linux the files of `examples/pi_linux/linux/build.sh`, and Raspberry
Pi OS what `examples/pi_raspios/fetch.py` fetches. (Where that has been
fetched, booting it adds half a minute to the tests.) And for the ESP32:
its tests take the QEMU that was built with highball for it (or the one
`HIGHBALL_QEMU_ESP32` names), MicroPython what
`examples/esp32_micropython/fetch.py` fetches, and the ESP-IDF example
what `examples/esp32_idf/firmware/build.sh` builds.

To work on the UI without rebuilding, serve it from the working tree:
`cargo run -p highball -- serve --web-dir web`.
