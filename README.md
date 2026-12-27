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

```sh
cargo run -p highball -- serve examples/nand_led.json
```

Open <http://127.0.0.1:7878>. That is one NAND gate with two toggle switches
and an LED; switch to **Interact** and click the switches. The LED goes out
while both are closed.

```sh
uv sync                              # builds the Python package into .venv
uv run python examples/nand_led.py   # the same circuit, built and checked by a script
```

A board can hold a computer too: a RISC-V module that runs what you flash
into it, a program of your own or Linux, with a screen and a console to
type at. Its processor is the
[Spike](https://github.com/riscv-software-src/riscv-isa-sim) simulator,
whose source is in [`third-party/`](third-party/README.md); see
[Computers](docs/computers.md).

```sh
cargo run -p highball -- serve examples/computer_blink.json
```

## Docs

[UI](docs/ui.md) · [Python API](docs/python.md) · [Computers](docs/computers.md) ·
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
files have been built.

To work on the UI without rebuilding, serve it from the working tree:
`cargo run -p highball -- serve --web-dir web`.
