# Examples

Each example is a circuit in a directory of its own, there twice over: as
a script that builds it through the [Python API](../docs/python.md) and
checks that it does what it should, and as a saved project to open in the
browser. The `README.md` beside them says what the circuit is, what it
takes to run, and what to try.

| Example | What it is | To be done first |
|---|---|---|
| [`nand_led`](nand_led/) | A gate, two switches, an LED: the place to start | |
| [`bcd_display`](bcd_display/) | Four switches set the digit on a seven-segment display | |
| [`sr_latch`](sr_latch/) | Two NAND gates that remember | |
| [`full_adder`](full_adder/) | A + B + carry, from three chips, on a full-size board | |
| [`decoder_chaser`](decoder_chaser/) | One of eight LEDs, selected by hand or running by clocks | |
| [`shared_bus`](shared_bus/) | Several outputs on one line: open drain, tri-state, and a fight | |
| [`hex_display`](hex_display/) | 0 to F, with a chip described in a file of your own | |
| [`computer_blink`](computer_blink/) | A RISC-V computer; a program blinks an LED | |
| [`pin_monitor`](pin_monitor/) | A computer with a screen; a program draws its pins | |
| [`computer_shell`](computer_shell/) | A program that takes commands typed at its console | |
| [`linux_board`](linux_board/) | Linux on the computer, with a shell and a screen | Build Linux: `linux_board/linux/build.sh` |
| [`pi_blink`](pi_blink/) | A Raspberry Pi 4; a program blinks an LED | |
| [`pi_linux`](pi_linux/) | Linux on the Raspberry Pi, built small | Build Linux: `pi_linux/linux/build.sh` |
| [`pi_raspios`](pi_raspios/) | Raspberry Pi OS itself on the Raspberry Pi | Fetch it: `pi_raspios/fetch.py` |

The first seven are circuits of chips, switches and LEDs, and take nothing
but highball. The rest have a computer on the board, which runs in a
simulator of its own: Spike for the RISC-V computer module, QEMU for the
Raspberry Pi. Both are built along with highball. Three of them boot an
operating system, which is too big to keep in the repository: it is built
or fetched once, by the script the table names, and each of their READMEs
says what that takes.

## Running an example

From the top of the repository:

```sh
uv sync                                                           # once: builds the Python package into .venv
uv run python examples/nand_led/nand_led.py                       # the script: builds the circuit and tries it
cargo run -p highball -- serve examples/nand_led/nand_led.json    # the saved project, in the browser
```

The first prints what the circuit did. The second serves the board at
<http://127.0.0.1:7878>: switch to **Interact** there, and click the
switches. (`cargo build` leaves the program in `target/debug/highball`;
where a README here says `highball serve ...`, that is the program meant,
or `cargo run -p highball -- serve ...`, which builds it first.)

Every script takes `--save PATH`, and writes the circuit it has built as a
project file: that is how the `.json` beside it was made. The tests build
each example from its script, compare the result with the saved project,
and run the script's own check of what the circuit does (`uv run pytest`).

## What else is here

| Directory | |
|---|---|
| [`firmware/`](firmware/) | The programs that the computers in these examples run with no operating system under them, and what it takes to write another: for the RISC-V computer module, and in `firmware/pi/` for the Raspberry Pi |

The pages in [`docs/`](../docs/README.md) have the rest: the
[browser UI](../docs/ui.md), [computers](../docs/computers.md), the
[Raspberry Pi](../docs/raspberry-pi.md), and [chip specs](../docs/chip-specs.md)
like the one in `hex_display`.
