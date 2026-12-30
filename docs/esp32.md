# An ESP32

An **ESP32-DevKitC V4** goes on the board like any other part, by the
thirty-eight pins of its two headers and at its real width, with its wires
under it. What is inside it is not a model of highball's own: it is the
chip as [Espressif's QEMU](https://github.com/espressif/qemu) has it, an
ESP32 of revision 3 with both of its processors, the 4 MB of flash of the
ESP32-WROOM-32E module on that board, and the chip's own ROM to start it.
So it runs what an ESP32 runs: a program with nothing under it, MicroPython
as it is downloaded, a program built with ESP-IDF, an Arduino sketch. What
that software does with its GPIO pins is what the board sees, and what the
board does to those pins is what the software reads.

It has no radio, so no WiFi and no Bluetooth. PWM, the analog inputs, I2C
and SPI do not reach the board either:
[the last section](#what-is-not-there) says what firmware that uses them gets
instead.

![An ESP32 on the breadboard, with its console](../assets/esp32.png)

```sh
highball serve examples/esp32_blink/esp32_blink.json                 # a program that blinks an LED
highball serve examples/esp32_micropython/esp32_micropython.json     # MicroPython (fetch it first, see below)
highball serve examples/esp32_idf/esp32_idf.json                     # a program built with ESP-IDF (build it first, see below)
```

Each of these [examples](../examples/README.md) has a page of its own that
says what it takes and what to try.

highball has two other computers: the [computer module](computers.md), a
RISC-V module of its own invention, and a [Raspberry Pi](raspberry-pi.md).
What the module's page says of [the console](computers.md#the-console) and
of [diagnostics](computers.md#diagnostics) goes for an ESP32 too.

## What it takes

Espressif's QEMU, with a few things added to it. Its source comes with
highball, in [`third-party/qemu-esp32`](../third-party/README.md), and is
built along with it, as [the Pi's QEMU](raspberry-pi.md#what-it-takes) is:

```sh
cargo build     # the first time, this builds Espressif's QEMU too: a minute, or several
```

That is one commit of it (`093b0c34`: QEMU 9.2.2 with Espressif's chips),
built as its Xtensa system emulator and nothing else. highball adds
[`bridge.c`](../crates/highball-cosim/qemu/esp32/bridge.c), the device that
joins an ESP32's pins and its clock to the board, and
[some patches](../third-party/README.md#espressifs-qemu). As it is published
it will not do: nothing that firmware does to a pin gets out of it, no level
gets in, and its two processors take turns in a way that is not the same on
every run.

The building is done on a copy of the source, in `target/qemu-esp32-build`
(380 MB, which can be deleted afterwards), and nothing is downloaded. The
result is `target/qemu-esp32/bin/qemu-system-xtensa`, with the two files of
the chip's ROM in `target/qemu-esp32/share/qemu`. It is done once, and again
when `bridge.c`, a patch or the QEMU in `third-party/` has changed; the same
happens under `uv sync`, for the Python package. The one that was built
before is taken away first: where a new one cannot be built, an ESP32 has no
QEMU, rather than one that is out of date.

It takes a C compiler, ninja, python3 (3.8 or newer) with its venv module
(`python3-venv` on Debian and Ubuntu; before Python 3.11 `python3-tomli` as
well), pkg-config, patch and the headers of glib and libgcrypt, and nine
minutes of a processor's time: a minute on a machine with many cores,
several on one with few. **Where one of those is missing, `cargo build` says
which and goes on** (`uv sync` goes on too, and shows nothing of it):
everything else is built and works, and an ESP32 that should be running says
in the diagnostics that it has no QEMU, and the command that builds this
QEMU by hand, afterwards, or says what is still missing:
`sh third-party/build-qemu-esp32.sh`.

| Variable | When | Does |
|---|---|---|
| `HIGHBALL_BUILD_QEMU_ESP32=0` | building | Leaves out the QEMU in `third-party/qemu-esp32`: nothing of it is compiled, and one that was built before stays as it is, and in use |
| `HIGHBALL_QEMU_ESP32=/path/to/qemu-system-xtensa` | running | Uses that QEMU, in preference to the one that was built with highball. It has to have the bridge and the patches in it, and the ROM in `../share/qemu` from where it is: `third-party/build-qemu-esp32.sh WORK OUT` makes such a one in `OUT` |

A `HIGHBALL_QEMU_ESP32` that names no file is an error, not a reason to
look further. A QEMU without the bridge, with one that does not talk the way
this highball does, or without the ROM is refused when an ESP32 starts, with
a message that says which. One that is only older is not refused: it runs
without what has been repaired in the bridge and the patches since, so build
it again when highball changes. With no QEMU at all it says `an ESP32 runs in
Espressif's QEMU, with a device of highball's built into it, and there is
none`, and how to come by one. To leave the build out for good, say so once
in `.cargo/config.toml`: `HIGHBALL_BUILD_QEMU_ESP32 = "0"` under `[env]`.

This has been run with that one commit, on Linux, on x86-64.

**An ESP32 is not kept in a box**, any more than
[a Pi](raspberry-pi.md#what-it-takes) is. Its firmware can reach its flash,
which is a copy, and its serial port; there is no network, and no way to the
files of the machine it runs on. But QEMU is a large program that runs as
you: run on it what you would run on any emulator.

## The part

| | Printed | Pin | Pin | Printed | |
|---:|:---:|:---:|:---:|:---:|:---|
| `3V3` | 3V3 | 1 | 38 | GND | `GND_38` |
| `EN` | EN | 2 | 37 | 23 | `GPIO23` |
| `GPIO36` | VP | 3 | 36 | 22 | `GPIO22` |
| `GPIO39` | VN | 4 | 35 | TX | `GPIO1` |
| `GPIO34` | 34 | 5 | 34 | RX | `GPIO3` |
| `GPIO35` | 35 | 6 | 33 | 21 | `GPIO21` |
| `GPIO32` | 32 | 7 | 32 | GND | `GND_32` |
| `GPIO33` | 33 | 8 | 31 | 19 | `GPIO19` |
| `GPIO25` | 25 | 9 | 30 | 18 | `GPIO18` |
| `GPIO26` | 26 | 10 | 29 | 5 | `GPIO5` |
| `GPIO27` | 27 | 11 | 28 | 17 | `GPIO17` |
| `GPIO14` | 14 | 12 | 27 | 16 | `GPIO16` |
| `GPIO12` | 12 | 13 | 26 | 4 | `GPIO4` |
| `GND` | GND | 14 | 25 | 0 | `GPIO0` |
| `GPIO13` | 13 | 15 | 24 | 2 | `GPIO2` |
| `D2` | D2 | 16 | 23 | 15 | `GPIO15` |
| `D3` | D3 | 17 | 22 | D1 | `D1` |
| `CMD` | CMD | 18 | 21 | D0 | `D0` |
| `5V` | 5V | 19 | 20 | CLK | `CLK` |

These are the pins of its two headers where they are on the board, seen from
above with the antenna at the top; in the middle is what is printed beside
them. They are numbered round the board, as a chip's are. (Espressif numbers
each header by itself.) A pin is called by its GPIO number, as software calls
it: `ESP1.GPIO2`. The four that are printed as letters go by those too:
`ESP1.TX`, `ESP1.RX`, `ESP1.VP`, `ESP1.VN`. **A bare number is the number of
the pin**, as for every part, not the one printed beside it: `ESP1.2` is
`EN`, and `GPIO2` is `ESP1.24`. A ground after the first has its pin number
in its name.

**It goes across the whole breadboard**, nineteen columns long, with one row
of its pins in each half. Placed `at` `I3`, pin 1 is in `I3` and pin 19 in
`I21`, pin 20 in `A21` and pin 38 in `A3`, and the antenna is at the left.
Pin 1 may be in row I or J, or, with the board turned around, in row A or B
(pin 1 in `A21` has pin 19 in `A3` and pin 38 in `I21`). On a half-size
board that is columns 1 to 12 for pin 1, or 19 to 30 turned; on a full-size
one 1 to 45, or 19 to 63. On a [circuit board](pcb.md) it is two rows of
sockets that the board plugs into.

**Wires go under it.** Its rows are an inch apart, which leaves one row of
holes in the open: row J, with pin 1 in row I, beside pins 1 to 19. The pins
in row A have no free hole of their own, as on a real breadboard. So the
holes under the board (133 of them, rows B to H) take the end of a wire,
which runs out from under it, and nothing else: any other lead there is
refused (`hole_blocked`), and so is an ESP32 put down over one. `connect`
chooses a hole in the open where a pin's strip has one, and one under the
board where it has not; `wire` and the page put a wire in the very holes
they are given. The ESP32's entry in `state` lists the holes as `wire_only`.

**The antenna needs room too.** It hangs over the end of the board where pin
1 is, 18 mm wide and 6 mm out: over rows C to G of the next three columns
with pin 1 in row I or A, and over rows D to H with pin 1 in row J or B. Those
fifteen holes are as the ones under the board. Two ESP32s in a row therefore
need three free columns between them, as the real boards do: beside one at
`I3`, the next goes in at `I25`. A full-size board has room for three.

**It has a supply of its own.** A DevKitC is powered through its USB socket,
not from the board, and is on from the moment it is placed. Its `3V3` and
`5V` pins are a supply's 1 and its three ground pins a supply's 0: a board
with an ESP32 needs no power part for what hangs on it. Both are simply 1
here: nothing warns that an ESP32's pins do not survive 5 V.

**`EN` is its reset**, and the board pulls it high. While a button or
another part's output holds it low the ESP32 is `off`: it lets go of every
pin, and the diagnostics say `in_reset`. When it goes high the ESP32 starts
from the beginning, with an empty memory and a new console, and with its
flash as it was ([below](#firmware)). Every low pulse does that, however
short, at the moment it comes. (It is not started for a moment in passing,
though: chips have to let go of `EN` for a microsecond.)

**The two buttons on it work.** **EN** held is the `EN` pin at ground.
**Boot** held is `GPIO0` at ground: a button that firmware can read while it
runs, and download mode (see below) when it is held as EN is let go. The
page presses them with the pointer, in Interact mode: one at a time with a
mouse, both at once with two fingers on a touch screen. A script presses them
by name ([below](#from-a-script)). Which are held is in the ESP32's `state`:
`"buttons": {"en": false, "boot": false}`.

**The pins** are what the software makes them: an output that drives 0 or
1, or only ever 0 (open drain), or an input; with a pull-up, a pull-down,
both or neither. A pull shows on the board as a weak level. A change of an
input can interrupt a processor: at either edge or at both, or for as long
as a level lasts. As the chip comes out of reset nothing is driven, and its
own pulls hold `GPIO0`, `1`, `3`, `5`, `14` and `15` high and `GPIO2`, `4`,
`12` and `13` low. What the names do not tell:

- `GPIO34`, `GPIO35`, `GPIO36` (VP) and `GPIO39` (VN) only read. The chip
  has no driver and no pulls on them.
- `D2`, `D3`, `CMD`, `CLK`, `D0` and `D1` connect to nothing. The chip's
  pads behind them (`GPIO6` to `GPIO11`) go to the module's own flash.
- `GPIO1` (TX) and `GPIO3` (RX) carry the serial port on a real board. Here
  that port is the [console](#the-console), and nothing of it is on the
  pins.

**Six of them are read as it starts**: `GPIO0`, `2`, `4`, `5`, `12` and
`15`, the chip's strapping pins, once, as it comes out of reset. Each is at
what the board holds it at, strongly or through a resistor; where the board
holds it at nothing, the chip's own pull decides (`GPIO0`, `5` and `15` up,
the others down).

- `GPIO0` low is **download mode**: the chip waits for a program to be sent
  to it over its serial port, which cannot be done here, and prints nothing.
  The diagnostics say `download_mode`.
- `GPIO12` high tells a real module to give its flash 1.8 V, and it does not
  start. Here it does, and the diagnostics say `flash_voltage`.
- `GPIO15` low keeps the ROM from printing its lines, not the firmware.

What was read is `strap` in the ESP32's `state`, a bit for each in the order
`GPIO12`, `0`, `2`, `4`, `15`, `5`: 19 with nothing on them, which the ROM
prints as `boot:0x13`. Later on, a pin that the chip pulls one way and a
resistor on the board the other reads `X`, as everywhere on the board, and
the firmware reads 0: a limit of the model, which does not weigh one resistor
against another.

Its `status` is one of `blank` (nothing flashed), `ready` (flashed; it
starts when time moves), `running`, `off` (`EN` is low), `failed` (it could
not be started; `message` says why) and `halted` (the QEMU it ran in has
gone, see [below](#time)).

## Firmware

| Field | |
|---|---|
| `image` | The image of its flash, as the tools for a real board make it |
| `elf` | A program with nothing under it, and nothing of Espressif's in it. highball makes the image of it |

It is the one or the other, not both. Names are looked for as
[a computer module's are](computers.md#firmware), and flashing an ESP32
that is running starts it again.

**It starts from its flash, as a chip does.** The ROM looks for an image at
0x1000 of the flash, loads it into memory and starts it. That is a
bootloader, as a rule, which finds the application by the table of
partitions and starts that; or it is a program with nothing under it.

- An `image` file that begins as an image does (with the byte 0xE9) goes to
  0x1000 of a flash that is otherwise erased. MicroPython's releases are
  such files. Any other is the whole flash from its beginning: what
  `idf.py merge-bin` and `esptool merge-bin` write, and the `.merged.bin` of
  an Arduino build.
- Of an `elf`, highball makes the image that `esptool elf2image` would, and
  puts it at 0x1000. The program has to be linked for the ESP32's memory,
  not for its flash.

The flash is 4 MB, and 8 or 16 MB for a file that is longer than that or
says in its header that it was built for more.

**A file that will not do is refused for what it is**, when the ESP32 is to
start. (The ROM would try it again and again, without end.) The ESP32 is
then `failed`, and its `message` and the `emulator_failed` diagnostic say
what the file is and what to give instead:

| Given as | A file that is | Give |
|---|---|---|
| `elf` | No ELF file: an image, say | The image, as `image` |
| `elf` | A program for another processor (the message says which) | One built for the ESP32 |
| `elf` | The ELF file of an ESP-IDF or Arduino build: it has a segment for 0x3f400020, where an ESP32 sees its flash | The whole flash, as `image` |
| `elf` | A program that the ROM cannot load: over sixteen segments, or none; over 4,190,208 bytes of image; a segment at an address that is no multiple of 4, or from 0x80000000 up. Or a file cut short, or longer than 256 MiB | |
| `image` | An application alone (`build/NAME.bin`, `NAME.ino.bin`), which a bootloader starts from 0x10000 | The whole flash |
| `image` | An ELF file | It as `elf`, if it has nothing under it; else the whole flash |
| `image` | Firmware for another chip: an ESP32-C3, say | Firmware built for the ESP32 |
| `image` | No image, neither at its beginning nor at 0x1000 | The whole flash, or a file for 0x1000 |
| `image` | Empty, or cut short within the image's header, or with a header that names over 32 segments | |
| `image` | For more than 16 MB of flash, by its length or by its header | Firmware built for 16 MB or less |
| either | Not there, or a directory (the message says where it was looked for) | |

`flash` itself refuses (`bad_part`) what no file could mend: an `image` and
an `elf` together, and the fields of the other computers (`kernel`, `sd`).

**The flash is the ESP32's own, and it is kept.** What firmware writes to it
(settings in NVS, a file system, MicroPython's files) goes into a copy that
this ESP32 has to itself; the file that the project names is never written.
The copy is kept through `EN`, and through every reset that the firmware
makes itself. It is made afresh from the file, and what the firmware had
written is lost, by `flash` (with the same file too), by `reset`, by loading
a project or starting a new one, and by an edit that changes the ESP32's
firmware or takes the ESP32 off the board (also when `undo` puts it back).
So a run from time zero starts from the file, and is the same run every
time. Nothing of the copy outlasts the server or the script.

### Programs without an operating system

What a program finds:

| Address | Device | |
|---|---|---|
| `0x3ff4_0000` | Serial port (UART0) | What is written to it shows on the console; what is typed there is read from it |
| `0x3ff4_4000` | Pins | The GPIO registers of the ESP32 |
| `0x3ff4_8000` | RTC block | Resets and what caused the last one; at `0x3ff4_8400`, the pulls of twelve of the pins |
| `0x3ff4_9000` | Pads (IO_MUX) | What each pin is for, whether it reads, and the pulls of the other pins |
| `0x3ffb_0000` | Memory for data | 192 KiB, as the example programs are linked |
| `0x4008_0000` | Memory for instructions | 128 KiB |

The processors are two Xtensa LX6, and an instruction takes four
nanoseconds. The program starts on the first of them, with no interrupt
enabled; the second is off until the program starts it. Time is the
processor's own counter (`CCOUNT`), which the ROM leaves at 40 MHz.

[`examples/firmware/esp32`](../examples/firmware/esp32) has what a program
needs: `esp32.h` (the registers, and `pin_output`, `pin_pull_up`, `pin_read`,
`print`, `typed`, `sleep_ms`, `start_second` and the like), `start.S`,
`link.ld` and a `Makefile`, with
[`blink.c`](../examples/firmware/esp32/blink.c) to start from: it blinks an
LED on `GPIO2`, faster while a button holds `GPIO4` low.

```sh
cd examples/firmware/esp32 && make     # needs Espressif's xtensa-esp32-elf-gcc; CROSS=... for another prefix
```

The file to flash is the `.elf`, as `elf`. A program that returns from
`main` sleeps for good, and so does one that faults, after saying where. The
same file goes onto a real board with Espressif's esptool, which has not been
tried: [`examples/firmware/README.md`](../examples/firmware/README.md#on-a-real-board)
has the commands.

### MicroPython

```sh
python3 examples/esp32_micropython/fetch.py                          # once: 1.8 MB to download
highball serve examples/esp32_micropython/esp32_micropython.json
```

[`fetch.py`](../examples/esp32_micropython/fetch.py) downloads the release
that MicroPython's makers publish for a plain ESP32 board (`ESP32_GENERIC`,
v1.29.0 of 24 August 2026) and checks it. The file to flash is the one that
it leaves, `image/micropython.bin`, as `image`: a real board has it written
to 0x1000.

It is at its prompt half a second after the start. What is typed before that
is lost, so wait for `>>> `; Enter is `"\r"`. Its file system is in the
flash, 2 MB, made at the first start, and a `main.py` in it runs by itself at
every start. The [`esp32_micropython`](../examples/esp32_micropython/)
example types at the prompt, writes its
[`main.py`](../examples/esp32_micropython/main.py) to the flash and presses
EN, and `main.py` runs. Ctrl+D starts MicroPython again without a reset;
`machine.reset()` resets the chip.

`Pin` (out, in, pulls, open drain, `irq`), `Timer`, `time`, `RTC`, `WDT`,
`_thread` and `esp32.NVS` work; so do `SoftI2C` and `SoftSPI`, at 100 kHz or
less (`freq=100000`, `baudrate=100000`). With no speed given they go faster,
and read before the board's answer [has arrived](#time). What does not work
is [below](#what-is-not-there). This is the one release that was tried.

### ESP-IDF

```sh
examples/esp32_idf/firmware/build.sh
highball serve examples/esp32_idf/esp32_idf.json
```

builds the program of the [`esp32_idf`](../examples/esp32_idf/) example with
ESP-IDF v6.1.1, which has to be set up first (2 GB; the comment at the top
of [`build.sh`](../examples/esp32_idf/firmware/build.sh) says how), and
leaves the whole flash as `flash.bin` beside the script. The program counts
its starts in the flash, blinks an LED from the second processor, counts the
presses of a button by its interrupt, and gives back the lines that are
typed.

For a project of your own:

```sh
idf.py merge-bin     # builds, and writes build/merged-binary.bin
```

The file to flash is `build/merged-binary.bin`, as `image`: the whole flash,
with the bootloader and the table of partitions in it. (`build/NAME.bin`,
the application alone, and `build/NAME.elf` are refused.) FreeRTOS runs on
both processors, and ESP-IDF's drivers for the pins and their interrupts,
the console's serial port, the flash and NVS work. This was tried with
v6.1.1.

### Arduino

```sh
arduino-cli core install esp32:esp32
arduino-cli compile --fqbn esp32:esp32:esp32 --output-dir out Blink     # the sketch Blink/Blink.ino
```

The file to flash is `out/Blink.ino.merged.bin`, as `image`: the whole flash,
which every build writes. (In the Arduino IDE it is **Sketch, Export
Compiled Binary** that does.) `Blink.ino.bin`, the application alone, is
refused.

`esp32:esp32:esp32` is the board "ESP32 Dev Module", and its defaults are
right as they are: 4 MB of flash, read on four lines at 80 MHz. It declares
no `LED_BUILTIN`: a sketch names its LED's pin. The digital pins and their
interrupts, `delay`, `millis` and `micros`, `Serial` on the console, tasks on
both processors, `Preferences`, `EEPROM` and LittleFS work. This was tried
with versions 3.3.13 and 4.0.0 of the Arduino core for the ESP32.

## The console

An ESP32's console is its serial port: the one that a real board brings out
of its USB socket. Double-click the ESP32 to
[open the console](computers.md#the-console) on it, and type. There is no
picture above the text, and `screen("ESP1")` gives `None`.

At every start the ROM's lines come first: why it started (`rst:0x1
(POWERON_RESET)`), what the six pins read (`boot:0x13`), what it has loaded
and where it goes on. The firmware's come after them.

- **What is typed arrives as at 115200 baud**, whatever speed the firmware
  has set: a byte every 100 µs. A port that has taken nothing for ten
  milliseconds is offered the rest once a millisecond, until it takes
  something again.
- **What is typed in the first 300 ms of a start is lost**: the ROM sets the
  port up then, which empties it. Firmware with a driver of its own for the
  port empties it again when that is installed (a sketch's `Serial.begin`).
  Type after the firmware's first line.
- **What it prints is there at once.** Nothing holds up firmware that prints
  much, as its line does on a chip. (MicroPython waits by itself, 10 ms after
  every 128 characters.)
- Typing is refused (`not_running`) before time has moved and while `EN` is
  low.
- A reset that the firmware makes itself goes on in the same console, with
  the ROM's lines again. `EN` and flashing begin a new one, and `boot` in the
  ESP32's state counts those.

## From a script

```python
import highball as hb

s = hb.Session()
s.place("esp32", at="I3")                          # -> "ESP1": pin 1 in I3, pin 38 in A3
s.connect("ESP1.GND", "B-")                        # its ground, on the bottom rail
s.connect("ESP1.GPIO2", "F24")                     # a wire from under the board: GPIO2 -> resistor -> LED
s.place("resistor", a="G24", b="G27", ohms=330)
s.place("led", anode="H27", cathode="B-22")
s.connect("ESP1.GPIO4", "F29")                     # GPIO4 -> button -> ground
s.place("button", a="J29", b="B-24")               # -> "SW1"
s.watch("ESP1.GPIO2", "led")

s.flash("ESP1", "examples/firmware/esp32/blink.elf")   # named from the repository's top directory
assert s.part("ESP1")["state"]["status"] == "ready"
s.step("302ms")                                    # time moves; the ROM takes the first 300 ms of it
assert s.part("ESP1")["state"]["status"] == "running" and s.lit("LED1")
assert "blink: LED on GPIO2" in s.console("ESP1")

s.step("1s")
on = [time for time, level in s.trace()["led"] if level == "1"]
assert round((on[1] - on[0]) / 1e9) == 500         # twice a second, by the ESP32's own clock

s.press("SW1")                                     # the button on the breadboard
s.step("600ms")
assert s.console("ESP1").endswith("fast\n")

s.press("ESP1", button="en")                       # the EN button on its own board: off while it is held
assert s.part("ESP1")["state"]["status"] == "off"
s.release("ESP1", button="en")
s.step("302ms")                                    # let go, it starts from the beginning
assert s.part("ESP1")["state"]["boot"] == 2
```

`flash`, `console`, `type`, `expect` and `screen` are
[the computer module's](computers.md#from-a-script). What is different for
an ESP32:

| Method | |
|---|---|
| `flash(id, elf)` | A program with nothing under it |
| `flash(id, image=)` | The image of its flash |
| `press(id, button=)`, `release(id, button=)` | Hold and let go of a button on its own board, with nothing to wire: `"en"` or `"boot"` |

`type` and `expect` are a conversation, with MicroPython for one
([fetched first](#micropython)):

```python
import highball as hb

s = hb.Session()
s.place("esp32", at="I3")
s.flash("ESP1", image="examples/esp32_micropython/image/micropython.bin")
s.expect("ESP1", ">>> ", within="1s")              # its prompt
s.type("ESP1", "from machine import Pin; Pin(2, Pin.OUT).on()\r")
s.expect("ESP1", ">>> ", within="100ms", every="1ms")
assert s.read("ESP1.GPIO2") == "1"
```

[`esp32_blink.py`](../examples/esp32_blink/esp32_blink.py),
[`esp32_micropython.py`](../examples/esp32_micropython/esp32_micropython.py)
and [`esp32_idf.py`](../examples/esp32_idf/esp32_idf.py) are the three
examples as scripts.

The [protocol](protocol.md) commands are the same ones, with an ESP32's
fields:

```json
{"cmd": "place", "kind": "esp32", "at": "I3", "firmware": {"elf": "firmware/esp32/blink.elf"}}
{"cmd": "flash", "id": "ESP1", "image": "image/micropython.bin"}
{"cmd": "console", "id": "ESP1", "from": 0}
```

and for the buttons on it `{"cmd": "press", "id": "ESP1", "button": "en"}`,
and `release` in the same way.

## Time

The ESP32 keeps the board's time. QEMU counts four nanoseconds an
instruction, and that is the clock the software sees too: firmware that
sleeps for a second lets a second of board time pass, and an ESP32 that is
asleep costs next to nothing to simulate.

- Its time is cut into **slices** of 5 µs, counted from its start, and
  **its two processors have them in turn**: the first processor the even
  ones, the second the odd ones, whether or not the one whose turn it is has
  anything to do.
- Its pins are read where a slice ends: what the board does at 1.2346 ms,
  the second processor sees from 1.235 ms on, and the first from 1.240 ms on.
- What the ESP32 does to its pins appears on the board at the nanosecond it
  did it.

That the processors take turns by the clock, and by nothing else, is what
makes two of them repeatable. The same board and the same files give the
same waveforms and the same console every time, however the time is cut into
steps: with FreeRTOS on both processors as with a program of twenty lines.

What firmware sees of the slices:

- A busy processor runs 1250 instructions, and then 5 µs pass: 125 million
  instructions a second at the most. A pin that is turned over in a tight
  loop changes in bursts of 5 µs, an interrupt comes up to 5 µs late (one
  that a pin makes, up to 10 µs), and a `delayMicroseconds` can be some
  microseconds too long.
- **A level takes until the end of a slice to arrive.** Software that
  changes a pin and then reads what the board made of it has to let 10 µs
  pass in between (`blink.c` lets a millisecond, after switching on a
  pull-up). `Pin(4, Pin.IN, Pin.PULL_UP).value()` in one statement, or
  `digitalRead` straight after `pinMode(4, INPUT_PULLUP)`, can read the level
  from before.

**A start takes 300 ms** before the firmware's first instruction, at
power-on, after `EN` and after every reset that the firmware makes: that is
the ROM. A program with nothing under it prints its first line at 300.3 ms,
the ESP-IDF example at 329 ms; an Arduino sketch is in `setup()` at 343 ms,
and MicroPython at its prompt at 481 ms.

A reset that the firmware makes itself (`esp_restart()`, `machine.reset()`,
a panic, a watchdog) does not set the chip's clock back: the times in
ESP-IDF's log lines (`E (10233)`) are not times since the last start then. A
reset of the whole chip puts the pins back as they are at power-on, and one
of the processors alone leaves them until the new start changes them.

**A program that ends is still `running`.** Firmware for an ESP32 does not
end: it sleeps, or restarts. There is no exit code, and the pins stay as the
program left them. `halted` means that the QEMU it ran in has gone: that
somebody stopped it, or that it did nothing for half a minute and highball
gave it up. `EN` starts a new one, from the flash as it is.

In real time it depends on what the firmware does. On the machine this was
written on, the ROM's 300 ms take 1.7 seconds at every start, so that
MicroPython is at its prompt after two and a half; a minute at that prompt
then takes a second; and firmware that computes flat out, on one processor
or on both, runs at about twice real time.

**A second computer on the board makes it much slower**, whichever of the
three kinds it is: [each waits for the other](computers.md#time) at every
slice. Two ESP32s that blink run at under a third of real time, and the first
half second of their time takes twelve seconds, or twenty with MicroPython on
both. The page falls behind real time then, and does not say so.

## Diagnostics

Besides [the usual ones](simulation.md#diagnostics), with their words for an
ESP32 called `ESP1`:

| Code | Severity | Says |
|---|---|---|
| `emulator_failed` | warning | `ESP1 (ESP32) cannot run:` and why: there is no QEMU for it, or one that is no use; a firmware file was not found, or is not what an ESP32 starts from; QEMU would not start |
| `download_mode` | warning | `ESP1 (ESP32) started with GPIO0 low: in that mode it waits for a program to be sent to it over its serial port and starts none of its own, and nothing can be sent to it that way here. Have GPIO0 high when EN goes high, or when time starts` |
| `flash_voltage` | warning | `ESP1 (ESP32) started with GPIO12 high: on a real ESP32-WROOM-32E that sets the supply of the flash to 1.8 V, and the module does not start. Here it starts all the same` |
| `halted` | warning | `ESP1 (ESP32) has stopped: the simulator running it was stopped`, with what QEMU last said, if it said anything |
| `reset_loop` | warning | `ESP1 (ESP32) is started over and over: 101 times by now, each within 200us of the last.` Something has `EN` low again as soon as it runs: a pin of its own by way of a gate, say. (A reset that the firmware makes is none of these) |
| `in_reset` | info | `ESP1 (ESP32) is held in reset: EN (pin 2) reads 0` |
| `no_firmware` | info | `ESP1 (ESP32) has nothing to run: flash a program into it` |

An ESP32 is never `unpowered`: its supply is its own. What its pins do to the
rest of the board is found as for any part: `contention`, `led_overcurrent`.

## What is not there

**Anything on the pins but levels.** Firmware that asks for another of the
chip's functions is not told that it is missing. What happens instead is
silence, an error, a hang or a reset:

| | In a sketch | In MicroPython | What happens |
|---|---|---|---|
| PWM | `analogWrite`, `ledcWrite`, `tone` | `PWM(Pin(5), freq=1000)` | Silence: the call returns as if it had worked, and nothing drives the pin |
| Analog out | `dacWrite(25, 128)` | `DAC(Pin(25)).write(128)` | Silence |
| Analog in | `analogRead(34)` | `ADC(Pin(34)).read_u16()` | A hang, then a reset: the call never returns, and 0.6 to 0.9 s later a watchdog resets the chip (`rst:0x8 (TG1WDT_SYS_RESET)`) without a line that says why. A sketch does it again at every start |
| Touch | `touchRead(T0)` | `TouchPad(Pin(4)).read()` | A sketch gets 0, after 2 s. MicroPython hangs for good |
| I2C | `Wire` | `I2C(0, scl=Pin(22), sda=Pin(21))` | No pin moves, and every transfer fails. A scan finds one device, at address 0x48: a thermometer inside QEMU, not on the board |
| SPI | `SPI.transfer` | `SPI(1, ...).write(...)` | No pin moves. A sketch reads zeros. MicroPython hangs for good |
| Other serial ports | `Serial1`, `Serial2` | `UART(1, tx=17, rx=16)` | Silence: what is written goes nowhere, and nothing arrives |
| Timed pulses | `rgbLedWrite` | `neopixel`, `machine.bitstream` | A hang for good |
| WiFi | `WiFi.begin`, `WiFi.mode` | `network.WLAN(...).active(True)` | A crash and a restart: `assert failed: esp_phy_enable` in a sketch, at every start again, and `Guru Meditation Error` in MicroPython |
| Bluetooth, ESP-NOW | `BLEDevice::init` | `bluetooth.BLE().active(True)` | A crash and a restart: in a sketch `assert failed: btdm_low_power_mode_init`, at every start again |
| Sleep | `esp_deep_sleep_start()`, `esp_light_sleep_start()` | `machine.deepsleep()`, `machine.lightsleep()` | A crash and a restart, not a sleep |
| A network | | `socket.getaddrinfo(...)` | An error at once: `OSError: -202` |

A program built with ESP-IDF meets the same under the names of ESP-IDF's
drivers, on which the other two are built. Out of a hang for good it is EN
that helps, not Ctrl+C. Software that works the pins itself, as MicroPython's
`SoftI2C` and `SoftSPI` do, does reach the board; to read from it as well, it
has to be [slow enough](#micropython).

The rest of it:

- The chip's other signals on a pin: pulse counters, I2S, an SD card,
  Ethernet, CAN, clock outputs. Its Hall sensor, waking by a pin, the ULP
  processor, pins held through sleep, the brown-out detector, the watchdog
  of the RTC block.
- `GPIO6` to `GPIO11`, `GPIO37` and `GPIO38`, which this board does not
  bring out. (`GPIO20`, `24` and `28` to `31` are no pins at all.) Firmware
  that uses one is not told.
- Download mode, and the USB socket with what is behind it on a real board:
  firmware is flashed by naming a file.
- The chip's pulls while it has nothing flashed. Its pins are let go then; a
  real chip keeps its pulls on, with nothing to run. (`EN` low switches a real
  chip off, pulls and all.)
- Other ESP32s: memory beyond the chip's own (PSRAM), and the chips that
  came after this one.
- A MAC address: it reads as all zeros.
- What takes time on a chip: to send a character, and to erase or write the
  flash, takes no more here than the instructions that ask for it. And
  chance: the random numbers are the same ones on every run, and a button
  does not bounce.
- An interrupt of the pins for each processor. One line serves both, and a
  program with nothing under it that waits for pins on both can be woken on
  one for the other's pin. (ESP-IDF, Arduino and MicroPython wait on one.)
- Some of what a chip does at a reset. The interrupt watchdog, which panics
  with a message on a chip, here mostly resets it without one. After a reset
  of the whole chip by software, the watchdog that guards the start allows
  half the time that it does on a chip. The second processor reads 12 for the
  cause of its own reset, where a chip gives 14.
- A keyboard, a display and voltages, as for
  [the other computers](computers.md#what-is-not-there); and a box around
  QEMU ([above](#what-it-takes)).

**None of this has been tried on a real board: there was none to try it
on.** It rests on Espressif's manuals, on Espressif's own software and on
the chip's own ROM. Where the manuals leave a value open, one was chosen.
