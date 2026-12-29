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

## For the ESP32

In [`esp32/`](esp32/), the same for an [ESP32](../../docs/esp32.md) on its
development board:

| File | |
|---|---|
| `esp32/esp32.h` | Where the ESP32's pins, serial port and clock are, and `pin_output`, `pin_pull_up`, `pin_read`, `pin_interrupt`, `print`, `sleep_ms`, `restart`, `start_second` and the like |
| `esp32/start.S`, `esp32/link.ld` | Where a program starts, on each of the two processors, and how it is laid out in memory |
| `esp32/Makefile` | Builds the programs there |
| `esp32/blink.c` | Blinks an LED on `GPIO2`, faster while a button holds `GPIO4` low: run by [`esp32_blink`](../esp32_blink/) |

```sh
make -C examples/firmware/esp32              # needs Espressif's gcc for the ESP32: xtensa-esp32-elf-gcc
make -C examples/firmware/esp32 CROSS=...    # with another toolchain's prefix
make -C examples/firmware/esp32 mine.elf     # a program of your own, from mine.c beside blink.c
```

The compiler is in Espressif's
[`xtensa-esp-elf` toolchain](https://github.com/espressif/crosstool-NG/releases),
one archive to unpack. The kept `.elf` files are those of its release
16.2.0_20261109: the same compiler makes the same bytes of them again.

A program is one `.elf` with nothing of Espressif's in it, no ESP-IDF and
no bootloader. highball puts it into the ESP32's flash at 0x1000, where the
chip's own ROM looks for a bootloader, in the form that ROM loads; the ROM
copies it into memory and starts it.
[An ESP32](../../docs/esp32.md#programs-without-an-operating-system) says
what a program finds there.

### On a real board

The same `.elf` goes onto an ESP32-DevKitC with Espressif's
[esptool](https://docs.espressif.com/projects/esptool/), which makes the
image of it that highball makes, byte for byte, and writes it to the same
place:

```sh
esptool --chip esp32 elf2image --flash-mode dio --flash-freq 40m --flash-size 4MB -o blink.bin blink.elf
esptool --chip esp32 write-flash 0x1000 blink.bin
```

(That is esptool 5. Version 4 is `esptool.py`, and spells these
`--flash_mode`, `--flash_freq`, `--flash_size` and `write_flash`.) It goes
where the board's bootloader was: what the board ran before does not start
again until it is flashed again. What the program prints comes out of the
board's USB socket, at 115200 baud.

**This has not been tried on a board: there was none to try it on.** What
it rests on is that the image is loaded here by the ESP32's own ROM, the
very code a chip has, and that the registers the kit writes are those of
Espressif's manuals and of its own software. What only a board can show:
that the two watchdogs a chip starts with stay stopped, that the clock
after the ROM is the crystal's 40 MHz, on which `sleep_ms` and the serial
port's speed depend, and that a pin with its pull-up on reads high.

## What is not here

What five of the examples run instead: Linux, Raspberry Pi OS, MicroPython
and a program with ESP-IDF in it. Each is built or fetched by a script in the
example's own directory:
[`linux_board/linux/build.sh`](../linux_board/),
[`pi_linux/linux/build.sh`](../pi_linux/),
[`pi_raspios/fetch.py`](../pi_raspios/),
[`esp32_micropython/fetch.py`](../esp32_micropython/) and
[`esp32_idf/firmware/build.sh`](../esp32_idf/).
