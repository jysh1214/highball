# A Raspberry Pi

A **Raspberry Pi 4 Model B** goes on the board like any other part, by the
forty pins of its header. What is inside it is not a model of highball's
own: it is the whole board as [QEMU](https://www.qemu.org/) has it, an Arm
processor with the Pi's own peripherals and 2 GiB of memory. So it runs
what a Pi runs: a program with nothing under it, a Linux kernel, Raspberry
Pi OS as it is downloaded. What that software does with `GPIO0` to `GPIO27`
is what the board sees, and what the board does to those pins is what the
software reads.

![Linux on a Raspberry Pi on the breadboard, with its console](../assets/pi.png)

```sh
highball serve examples/pi_blink/pi_blink.json         # a program that blinks an LED
highball serve examples/pi_linux/pi_linux.json         # Linux (build its files first, see below)
highball serve examples/pi_raspios/pi_raspios.json     # Raspberry Pi OS (fetch it first, see below)
```

Each of these [examples](../examples/README.md) has a page of its own that
says what it takes and what to try.

highball has another computer, the [computer module](computers.md): a
RISC-V module of its own invention, lighter, and with nothing to build
first. What that page says of [the console](computers.md#the-console) and
of [diagnostics](computers.md#diagnostics) goes for a Pi too. And it has
another real one, an [ESP32](esp32.md), in a QEMU of its own.

## What it takes

QEMU, with one thing added to it. Its source comes with highball, in
[`third-party/qemu`](../third-party/README.md), and is built along with it,
as [Spike](computers.md#what-it-takes) is:

```sh
cargo build     # the first time, this builds QEMU too: a minute, or several
```

That is QEMU 11.2.0, built as its 64-bit Arm system emulator and nothing
else, with one file of highball's among QEMU's own:
[`bridge.c`](../crates/highball-cosim/qemu/bridge.c), the device that joins
a Pi's pins and its clock to the board. The source in `third-party/` is
left as it is: the building is done on a copy of it, in
`target/qemu-build` (600 MB, which can be deleted afterwards), and nothing
is downloaded. The result is `target/qemu/bin/qemu-system-aarch64`. It is
done once, and again when `bridge.c` or the QEMU in `third-party/` has
changed; the same happens under `uv sync`, for the Python package.

It takes a C compiler, ninja, python3 (3.12 or newer, with its venv module:
`python3-venv` on Debian and Ubuntu), pkg-config and the headers of glib and
pixman, and a quarter of an hour of a processor's time: a minute on a
machine with many cores, several on one with few. **Where one of those is
missing, `cargo build` says so and goes on** (`uv sync` goes on too, and
shows nothing of it): everything else is built and works, and a Pi that
should be running says in the diagnostics that it has no QEMU.
`third-party/build-qemu.sh` builds QEMU by hand, afterwards.

QEMU as it is released will not do. Its Pi has pins that only go out: no
level gets in from outside, there are no interrupts and hardly any pulls;
and nothing outside it can say how far it may run. That is what the bridge
adds.

| Variable | When | Does |
|---|---|---|
| `HIGHBALL_BUILD_QEMU=0` | building | Leaves out the QEMU in `third-party/`: nothing of it is compiled |
| `HIGHBALL_QEMU=/path/to/qemu-system-aarch64` | running | Uses that QEMU, in preference to the one that was built with highball. It has to have the bridge in it |

A `HIGHBALL_QEMU` that names no file is an error, not a reason to look
further. A QEMU whose bridge does not talk the way this highball does is
refused when a Pi starts, with a message that says so. One that does, and is
only older, is not: it runs without what has been repaired in the bridge
since, so build it again when highball changes. To leave the build out for
good, say so once in `.cargo/config.toml`: `HIGHBALL_BUILD_QEMU = "0"` under
`[env]`.

This has been run with QEMU 11.2.0, on Linux, on x86-64.

**A Pi is not kept in a box.** The firmware of a
[computer module](computers.md#what-it-takes) is confined before it is
loaded; QEMU is not, by highball. What a Pi's software can reach is what
QEMU's Pi has: the files named as firmware (to read), the SD card image (to
read: what it writes goes to a copy that is thrown away), its display and
its serial port. There is no network and no way to the files of the machine
it runs on. But QEMU is a large program that runs as you, and software that
found a way out of it would be you. Run on it what you would run on any
emulator.

## The part

| | Pin | Pin | |
|---:|:---:|:---:|:---|
| `3V3` | 1 | 2 | `5V` |
| `GPIO2` | 3 | 4 | `5V_4` |
| `GPIO3` | 5 | 6 | `GND` |
| `GPIO4` | 7 | 8 | `GPIO14` |
| `GND_9` | 9 | 10 | `GPIO15` |
| `GPIO17` | 11 | 12 | `GPIO18` |
| `GPIO27` | 13 | 14 | `GND_14` |
| `GPIO22` | 15 | 16 | `GPIO23` |
| `3V3_17` | 17 | 18 | `GPIO24` |
| `GPIO10` | 19 | 20 | `GND_20` |
| `GPIO9` | 21 | 22 | `GPIO25` |
| `GPIO11` | 23 | 24 | `GPIO8` |
| `GND_25` | 25 | 26 | `GPIO7` |
| `GPIO0` | 27 | 28 | `GPIO1` |
| `GPIO5` | 29 | 30 | `GND_30` |
| `GPIO6` | 31 | 32 | `GPIO12` |
| `GPIO13` | 33 | 34 | `GND_34` |
| `GPIO19` | 35 | 36 | `GPIO16` |
| `GPIO26` | 37 | 38 | `GPIO20` |
| `GND_39` | 39 | 40 | `GPIO21` |

These are the pins of the Pi's header, with the Pi's own numbers. A pin
that is there more than once has its number in the name of all but the
first (`GND`, `GND_9`); `PI1.11` is the same pin as `PI1.GPIO17`.

On the board it sits as a Pi does at the end of a ribbon cable, on a
breakout that straddles the centre channel: twenty columns wide, the odd
pins in one row and the even pins in the row four up. Placed `at` `G5`, pin
1 is in `G5` and pin 2 in `C5`, pin 3 in `G6`, and so on to pin 40 in
`C24`. Pin 1 may be in row F, G or H. Each general-purpose pin has its
number printed on the part. On a [circuit board](pcb.md) it is the header
that the ribbon plugs into.

**It has a supply of its own.** A Pi is powered through its own connector,
not from the board, and is on from the moment it is placed. Its `3V3` and
`5V` pins are a supply's 1 and its ground pins a supply's 0: a board with a
Pi needs no power part for what hangs on the Pi. Both of them are simply 1
here, where levels have no voltage: nothing warns that a real Pi's pins do
not survive 5 V.

**The pins** are what the software makes them: an output that drives 0 or
1, or an input, with a pull-up, a pull-down or neither. A pull shows on the
board as a weak level. To begin with they are all inputs, `GPIO0` to
`GPIO8` pulled up and the rest pulled down, as on the real chip. A change
of an input can interrupt the processor (the edges and the levels that the
BCM2711 can detect). A pin that the software gives to one of the chip's
other functions (a serial port, I2C, SPI, PWM) is not driven: what such a
function would send does not reach the board.

Its `status` is one of `blank` (nothing flashed), `ready` (flashed; it
starts when time moves), `running`, `halted` (it has switched itself off, or
the QEMU it ran in has gone: somebody stopped it, or it did nothing for half
a minute and highball gave it up) and `failed` (it could not be started;
`message` says why).

## Firmware

| Field | |
|---|---|
| `elf` | A program with nothing under it: put in memory where the file says, and started where it says |
| `kernel` | A kernel image: a Linux `Image`, or `kernel8.img` from Raspberry Pi OS |
| `dtb` | The kernel's device tree. A kernel needs one |
| `initrd` | The kernel's initial file system |
| `bootargs` | The kernel's command line. Without one: `console=tty0 console=ttyAMA0,115200` |
| `sd` | An image of the SD card. It is not written to: what the Pi writes lasts until it stops |

It is either a program (`elf`) or a kernel with its device tree, not both.
Names are looked for as [a computer module's are](computers.md#firmware),
and flashing a Pi that is running starts it again.

**There is no boot firmware.** A real Pi starts with firmware from its SD
card, which reads `config.txt` and `cmdline.txt` there, picks a kernel and a
device tree, applies overlays, and starts the kernel. Here the kernel is put
in memory and started, the way QEMU starts Linux on any machine. So what
the firmware would have chosen is named in the fields above, and those
files on the card are not read.

Three things that firmware does are done in its place. Two of them to the
device tree, on a copy of the file:

- The tree is told which board this is (`/system/linux,revision`: a Pi 4
  Model B, revision 1.5, 2 GiB). `/proc/cpuinfo` shows it, and programs go
  by it to know the pins they are on.
- The serial port on the header is made the full one (the PL011, `ttyAMA0`),
  and `serial0`. As device trees for the Pi 4 come, that port belongs to
  the Bluetooth chip, which leaves Linux without a terminal on it, and
  `serial0` is the small port, which QEMU's Pi does not run. It is what
  `dtoverlay=disable-bt` does on a real Pi.

A tree that says these things already is used as it is. And one to the
command line: `console=serial0`, which is how the command line on a Pi's
card names the serial port, is read as `console=ttyAMA0`. (The kernel
itself knows no `serial0`.)

`maxcpus=1` is added to the command line as well: one of the Pi's four
processors runs ([below](#time)).

### Programs without an operating system

What a program finds:

| Address | Device | |
|---|---|---|
| `0x0008_0000` | Memory | Where the example programs are linked. An ELF file is loaded where it says |
| `0xfe10_0000` | Power management | The watchdog, which is how a Pi switches itself off or starts again |
| `0xfe20_0000` | Pins | The GPIO registers of the BCM2711 |
| `0xfe20_1000` | Serial port (PL011) | What is written to it shows on the console; what is typed there is read from it |
| `0xff84_0000` | Interrupt controller (GIC) | |

The processor is a Cortex-A72 and runs one instruction a nanosecond. The
program starts as the most privileged code there is, with interrupts off.
Time is the processor's own counter (`cntpct_el0`).

[`examples/firmware/pi`](../examples/firmware/pi) has what a program needs:
`pi.h` (the registers, and `pin_output`, `pin_input`, `pin_write`,
`pin_read`, `print`, `typed`, `sleep_ms`, `power_off`), `start.S`,
`link.ld` and a `Makefile`, with [`blink.c`](../examples/firmware/pi/blink.c)
to start from: it blinks an LED on `GPIO17`, faster while a button holds
`GPIO27` low.

```sh
cd examples/firmware/pi && make     # needs an AArch64 gcc: aarch64-linux-gcc, or CROSS=...
```

A program that returns from `main` switches the Pi off, and it is `halted`.

### Linux

```sh
examples/pi_linux/linux/build.sh
```

builds, from source, the three files that the
[`pi_linux`](../examples/pi_linux/) example boots from, into the directory
the script is in: a kernel (`Image`), the Pi 4's device tree as Linux has
it (`pi4.dtb`) and a BusyBox root file system (`rootfs.cpio`). It needs an
AArch64 Linux cross toolchain (`aarch64-linux-`, or `CROSS_COMPILE`),
downloads about 160 MB of sources, and takes a few minutes.

The kernel is Linux's own for the Pi, with only what is used
([`kernel.config`](../examples/pi_linux/linux/kernel.config)), which is why it
is at its prompt a tenth of a second after power on. It works the pins with
its ordinary driver for a Pi, pulls and interrupts included.

On the running system:

- There is a shell at the console: on the serial port, which is where
  typing arrives. Its session is copied to the Pi's display as well.
- `gp 17` reads `GPIO17`, `gp 17 1` and `gp 17 0` drive it, `gp 17 in` lets
  it go; `gp 27 up`, `down` and `off` set a pin's pull, and `gp 27 irq`
  asks for an interrupt at each of its edges (counted in
  `/proc/interrupts`).
- `poweroff -f` switches the Pi off, and `reboot -f` starts it again.

### Raspberry Pi OS

The system a real Pi runs, as it is downloaded. The
[`pi_raspios`](../examples/pi_raspios/) example fetches it and boots it:

```sh
python3 examples/pi_raspios/fetch.py                  # once: 530 MB to download, 3 GB on the disk
highball serve examples/pi_raspios/pi_raspios.json
```

![Raspberry Pi OS on the breadboard: its display, and a shell on its serial port](../assets/raspberry-pi-os.png)

[`fetch.py`](../examples/pi_raspios/fetch.py) downloads the 64-bit Lite
release of 24 December 2026 (Debian 13, kernel 6.18), checks it against
the checksum published with it, and unpacks it: that is the SD card
(`sd`). Three files are copied off the card's first partition, which is
where a Pi's firmware would find them: the kernel (`kernel8.img`), its
device tree (`bcm2711-rpi-4-b.dtb`) and its first file system
(`initramfs8`). The project names those four, and a command line.

Booted with the command line that the card itself has (`cmdline.txt`: a
console on `serial0` and on the display, and the card's second partition
for the system), it is at a login prompt on the serial port after 30
seconds of its own time, which take a minute and a half. But a new
Raspberry Pi OS has nobody to log in as. On its display, 800 × 480, it
asks for a name for its first user, and waits for a keyboard, which this
Pi has not got: what is typed goes to the serial port.

So the example boots it otherwise: `console=tty1` alone for a console, and
after the rest `systemd.debug_shell=ttyAMA0`, a root shell on the serial
port, and two things masked that would wait, the question and the
network. The shell is there 6 seconds after power on (half a minute of
real time), and the system has finished starting after 23.

At that shell, the system's own tools work the board. `pinctrl set 17 op
dh` lights an LED on `GPIO17`, and `pinctrl lev 27` reads a switch. A
Python program with gpiozero (`Button(27).wait_for_press()`,
`LED(17).on()`) waits for the switch, and lights the LED when it closes.
`poweroff` switches the Pi off, and it is `halted`.

It is a first boot every time, since the card keeps nothing. The image
with a desktop has not been tried: it wants the Pi's graphics processor,
which QEMU does not have.

For another release, change the lines at the top of `fetch.py` that name
it; the script says what the new card's identifier is, which the command
line has in it (`root=PARTUUID=...-02`). What the script does can
be done by hand as well, with `xz` and with `mcopy` from mtools:

```sh
xz -dk 2026-12-24-raspios-trixie-arm64-lite.img.xz
fdisk -l 2026-12-24-raspios-trixie-arm64-lite.img     # the first partition starts at sector 16384
mcopy -i 2026-12-24-raspios-trixie-arm64-lite.img@@8388608 \
    ::kernel8.img ::bcm2711-rpi-4-b.dtb ::initramfs8 ::cmdline.txt .
```

(8388608 is 16384 sectors of 512 bytes.)

## The console and the display

A Pi's console is its serial port: the one on `GPIO14` and `GPIO15` of a
real Pi, `ttyAMA0` under Linux. Double-click the Pi to
[open the console](computers.md#the-console) on it, and type.

It also has a display of its own, the one a real Pi sends out of its HDMI
socket. The console shows it above the serial port's text while the console
is open on the Pi, and a script gets it with `screen("PI1")`. Its size is
what the software asks for: 640 × 480 to begin with, and under the example
Linux; 800 × 480 under Raspberry Pi OS. A [screen](computers.md#the-screen)
on the board cannot be wired to a Pi, which has no pin for it.

## From a script

```python
import highball as hb

s = hb.Session()
s.place("raspberry_pi", at="G5")                 # -> "PI1": pin 1 in G5, pin 2 in C5
s.place("resistor", a="J10", b="J27", ohms=330)  # GPIO17 (pin 11) -> resistor -> LED
s.place("led", anode="I27", cathode="I29")
s.wire("J29", "J9")                              # ... -> ground, on the Pi's pin 9
s.watch("PI1.GPIO17", "led")

s.flash("PI1", "examples/firmware/pi/blink.elf")  # named from the repository's top directory
assert s.part("PI1")["state"]["status"] == "ready"
s.step("2ms")                                    # time moves, and the Pi with it
assert s.part("PI1")["state"]["status"] == "running" and s.lit("LED1")
assert s.console("PI1").startswith("blink: LED on GPIO17")

s.step("600ms")
on = [time for time, level in s.trace()["led"] if level == "1"]
assert round((on[1] - on[0]) / 1e9) == 500       # twice a second, by the Pi's own clock
```

`flash`, `console`, `type`, `expect` and `screen` are
[the computer module's](computers.md#from-a-script); `flash` takes two more
names for a Pi:

| Method | |
|---|---|
| `flash(id, elf)` | A program with nothing under it |
| `flash(id, kernel=, dtb=, initrd=, bootargs=, sd=)` | A kernel, with its device tree and what else it starts from |

[`pi_blink.py`](../examples/pi_blink/pi_blink.py),
[`pi_linux.py`](../examples/pi_linux/pi_linux.py) and
[`pi_raspios.py`](../examples/pi_raspios/pi_raspios.py) are the three
examples as scripts; the last two type at a shell and read the board back
from it.

The [protocol](protocol.md) commands are the same ones, with a Pi's fields:

```json
{"cmd": "place", "kind": "raspberry_pi", "at": "G5", "firmware": {"elf": "firmware/pi/blink.elf"}}
{"cmd": "flash", "id": "PI1", "kernel": "Image", "dtb": "pi4.dtb", "initrd": "rootfs.cpio", "sd": "card.img"}
{"cmd": "console", "id": "PI1", "from": 0}
{"cmd": "screen", "id": "PI1", "data": false}
```

## Time

The Pi keeps the board's time. QEMU counts one nanosecond an instruction,
and that is the clock the software sees too: a program that sleeps for a
second lets a second of board time pass, and a Pi that is asleep costs next
to nothing to simulate.

- The Pi's time is cut into **slices** of 5 µs, counted from its start. Its
  pins are read when a slice begins, and read the same for all of it: what
  the board does at 1.2346 ms, the Pi sees from 1.235 ms on.
- What the Pi does to its pins appears on the board at the nanosecond it
  did it.
- What is typed arrives on the tenth of a millisecond of the Pi's clock, as
  much at a time as its serial port has room for. A port that has taken
  nothing for ten milliseconds is offered the rest once a millisecond, until
  it takes something again.

So software that changes a pin and then reads what the board made of it has
to let 5 µs pass in between (as `blink.c` does after switching on a
pull-up). Everything is exact and repeatable: the same board and the same
files give the same waveforms and the same console every time, however the
time is cut into steps. That holds for Linux as well: two boots of
Raspberry Pi OS print the same console, to the last timestamp.

**One processor runs.** A Pi 4 has four, and QEMU runs them in turn, a share
of instructions each. But other parts of QEMU cut a turn short when it
suits them, so that which processor has got how far is different on every
run. With one there is no order to upset: the other three are never
started, and Linux is told not to wait for them.

A Pi that restarts (`reboot`, or its watchdog) lets go of its pins and
starts afresh at that moment, with an empty console; `boot` in its state
counts its starts. One that switches itself off (`poweroff`) lets go of its
pins and is `halted`.

In real time it depends on what the software does. On the machine this was
written on, Raspberry Pi OS booting runs at a third of real time (thirty
seconds of the Pi's time take ninety); the example Linux is at its prompt
in about half a second; and a program that sleeps between two blinks runs
many times faster than real time.

## What is not there

- More than one processor core, and any Pi but the 4 Model B. (QEMU has
  the older ones too; highball does not offer them.)
- Anything on the pins but levels: the serial port is the console and
  nothing on `GPIO14` and `GPIO15`; I2C, SPI and PWM do not reach the
  board.
- A network, USB devices, sound, a camera, Bluetooth and Wi-Fi, and the
  graphics processor.
- A keyboard of the Pi's own: what is typed arrives on its serial port.
- A card that keeps what is written to it.
- The Pi's boot firmware: `config.txt`, overlays, a choice of kernels.
- A [screen](computers.md#the-screen) on the board for its picture.
- Voltages: 3.3 V and 5 V are both 1.
- A box around QEMU ([above](#what-it-takes)).
