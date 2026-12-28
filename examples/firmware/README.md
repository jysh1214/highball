# Firmware

Programs for the computers in the examples that run with no operating
system under them, and what it takes to write another. The `.elf` files are
kept here built, so that the examples run without a cross compiler.

## For the computer module

The [computer module](../../docs/computers.md) is a 64-bit RISC-V processor
with sixteen pins, a serial port and a screen.

| File | |
|---|---|
| `board.h` | Where the module's devices are, and `print`, `typed`, `sleep_ms`, `fill` and the like |
| `start.S`, `link.ld` | Where a program starts and how it is laid out in memory |
| `Makefile` | Builds every program here |

| Program | Does | Run by |
|---|---|---|
| `hello.c` | Prints a line and ends | |
| `blink.c` | Blinks an LED, faster while a switch is closed | [`computer_blink`](../computer_blink/) |
| `paint.c` | Draws color bars and a lamp for each pin | [`pin_monitor`](../pin_monitor/) |
| `button.c` | Sleeps until a pin's interrupt wakes it, and counts the presses | |
| `shell.c` | Takes commands typed at the console | [`computer_shell`](../computer_shell/) |

```sh
make -C examples/firmware              # needs riscv64-unknown-elf-gcc
make -C examples/firmware CROSS=...    # with another toolchain's prefix
```

A program of your own goes beside these: add its name to `PROGRAMS` in the
`Makefile`, and flash the `.elf` into a computer.
[Computers](../../docs/computers.md#programs-without-an-operating-system)
says what the program finds there.

## For the Raspberry Pi

In [`pi/`](pi/), the same for a [Raspberry Pi 4](../../docs/raspberry-pi.md):

| File | |
|---|---|
| `pi/pi.h` | Where the Pi's pins, serial port, timer and watchdog are, and `pin_output`, `pin_read`, `print`, `sleep_ms`, `power_off` and the like |
| `pi/start.S`, `pi/link.ld` | Where a program starts and how it is laid out in memory |
| `pi/Makefile` | Builds the programs there |
| `pi/blink.c` | Blinks an LED on `GPIO17`, faster while a button holds `GPIO27` low: run by [`pi_blink`](../pi_blink/) |

```sh
make -C examples/firmware/pi              # needs an AArch64 gcc: aarch64-linux-gcc
make -C examples/firmware/pi CROSS=...    # with another toolchain's prefix
```

[A Raspberry Pi](../../docs/raspberry-pi.md#programs-without-an-operating-system)
says what a program finds there.

## What is not here

The operating systems that three of the examples boot. They are built or
fetched by a script in the example's own directory:
[`linux_board/linux/build.sh`](../linux_board/),
[`pi_linux/linux/build.sh`](../pi_linux/) and
[`pi_raspios/fetch.py`](../pi_raspios/).
