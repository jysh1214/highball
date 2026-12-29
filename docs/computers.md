# Computers

(This page is about the computer module, which is highball's own. A
[Raspberry Pi](raspberry-pi.md) and an [ESP32](esp32.md) are the other
computers there are: real ones.)

A **computer** is placed and wired like any other part: a module that sits
across the centre channel, with sixteen pins to wire to LEDs, switches and
chips. What is different is inside it. A 64-bit RISC-V processor runs whatever has been
flashed into it, a program of your own or Linux, and what that software does
to the pins is what the board sees. A **screen** wired to its `VIDEO` pin
shows its picture, and the console shows the screen at full size next to
what the computer prints on its serial port. What you type at the console
goes to the computer.

![Linux on the breadboard, with its console](../assets/console.png)

```sh
highball serve examples/computer_blink/computer_blink.json   # a program that blinks an LED
highball serve examples/pin_monitor/pin_monitor.json         # a program that draws on a screen
highball serve examples/computer_shell/computer_shell.json   # a program that takes typed commands
highball serve examples/linux_board/linux_board.json         # Linux (build its files first, see below)
```

Each of these [examples](../examples/README.md) has a page of its own that
says what it takes and what to try.

## What it takes

The processor is not simulated by highball itself but by
[Spike](https://github.com/riscv-software-src/riscv-isa-sim), the RISC-V
project's own simulator. Its source comes with highball, in
[`third-party/spike`](../third-party/README.md), and is built along with it:

```sh
cargo build     # the first time, this builds Spike too: a minute or a few
```

That takes make and a C++ compiler, and is done once: the result is kept in
`target/spike` until the source in `third-party/` changes. The same happens
under `uv sync`, for the Python package.

You do not have to have it built, and you can use a Spike of your own:

| Variable | When | Does |
|---|---|---|
| `HIGHBALL_BUILD_SPIKE=0` | building | Leaves out the Spike in `third-party/`: nothing of it is compiled |
| `HIGHBALL_SPIKE=/path/to/spike` | running | Uses that Spike, in preference to the one that was built with highball |
| `HIGHBALL_SPIKE_INCLUDE=DIR` | running | Where that Spike's headers are, if not in `include` next to its `bin` (where `make install` puts them) |
| `HIGHBALL_CACHE=DIR` | running | Where the piece that joins Spike to the board is kept, instead of `~/.cache/highball` |

A computer runs on the first of these that there is: the Spike that
`HIGHBALL_SPIKE` names, the one built with highball, `spike` on the `PATH`.
A `HIGHBALL_SPIKE` that names no file is an error, not a reason to look
further. To leave the build out for good, say so once in
`.cargo/config.toml`: `HIGHBALL_BUILD_SPIKE = "0"` under `[env]`
([`third-party/README.md`](../third-party/README.md) has it written out).

Whichever Spike it is, the piece that joins it to the board is compiled the
first time a computer starts, once for each Spike, with `c++` (or whatever
`CXX` names). It is kept in `~/.cache/highball`, which has to be a
directory of your own: what is found there is run as you, so one that
belongs to somebody else is refused.

The Spike in `third-party/` is 1.1.1-dev, commit `2c300cd9`, and that is the
one highball is written against and tested with, on Linux. Without any
Spike everything else works as before, and a computer that should be
running says in the [diagnostics](#diagnostics) what is missing.

**Firmware is kept in its box.** Spike by itself lets the program it runs
open, write and delete files on the machine it runs on, which is not what
anyone expects of opening a project. Under highball the simulator is
confined before the program is so much as loaded (a seccomp filter): it
can compute, and use what highball opened for it, and nothing else. No
file can be opened, removed or asked about: not by running code, and not
by a request that is already in the program's file when it is loaded,
which Spike would carry out before the first instruction. The files a
project names as firmware are still read, so a project can make any file
you can read part of what its computer sees; the computer has nowhere to
send it but its own screen and console.

This is done with what Linux offers, on x86-64, 64-bit Arm and 64-bit
RISC-V (and has been run on the first of these only). Anywhere else the
piece that joins Spike to the board does not build, and a computer says
so instead of running unconfined.

The example programs are in the repository ready to run. Linux has to be
[built](#linux).

## The module

| Pins | |
|---|---|
| `GP0` – `GP15` | General-purpose pins. Each is an input, an output, or an input with a pull-up, as the software says |
| `VIDEO` | The picture, for a screen's `IN` |
| `RST` | Reset. Pulled high inside the module; held low, the processor stops |
| `VCC`, `GND` | Power |

Unlike the chips, **this module is not a part you can buy.** Its processor
is the generic RV64GC that Spike simulates, not a model of any one chip; its
timer, interrupt controller and serial port are the usual ones (CLINT, PLIC,
16550); its pins have the registers of SiFive's GPIO block, at the address
the FE310 has them, so that existing drivers fit; its screen is plain
memory. The package and the pinout are highball's own. So firmware written
for it is not firmware for a board on your desk, and the socket it gets on
a [circuit board](pcb.md) has nothing real to go in it.

It sits like a 0.6" wide chip: with pin 1 (`GP0`) in row G, the bottom row
is `GP0` – `GP7`, `VIDEO`, `GND` from the left, and the top row, in row C,
is `VCC`, `RST`, `GP15` – `GP8`. Every pin's name is printed on the module.

A computer is **on** while `VCC` is a solid 1, `GND` a solid 0 and `RST` is
not low. Switched on, it starts its firmware from the beginning as soon as
simulated time moves. Switched off or reset, it lets go of every pin at
once, and whatever it was doing is gone: there is nothing to resume. So a
switch in its supply is a power switch, and a button from `RST` to ground is
a reset button.

Its `status` is one of:

| Status | Meaning |
|---|---|
| `off` | No power, or held in reset |
| `blank` | On, with nothing flashed into it |
| `ready` | On and flashed; it starts when time moves |
| `running` | |
| `halted` | Its program ended (`exit_code` says how), or Linux was shut down |
| `failed` | It could not be started; `message` says why |

## The screen

Three pins in a row, `VCC`, `GND` and `IN`, anywhere but on a rail. The
panel itself hangs off the nearer long edge of the board on a short ribbon,
so it covers no holes. It is 640 × 480 pixels.

A powered screen shows the picture of the one running computer whose `VIDEO`
pin is connected to its `IN`: by a wire, or through a closed switch. Two
computers on one screen give no picture, and neither does a level from
anywhere else. The wire carries a level that says "there is a picture"; the
pixels themselves are not sent along it as a signal.

## Firmware

Flashing names the files a computer boots from; the project file keeps the
names, not the contents.

| Field | |
|---|---|
| `elf` | The program the processor starts in: a bare-metal program, or the boot firmware (OpenSBI) that starts a kernel |
| `kernel` | A kernel image for the boot firmware to start |
| `initrd` | The kernel's initial file system |
| `bootargs` | The kernel's command line. With a kernel and no command line: `console=tty0 console=ttyS0 earlycon` |

A name that is not absolute is looked for next to the project file, then in
the directory the server or script runs in, then in the directory
`HIGHBALL_FIRMWARE` names. Flashing a computer that is on restarts it. A
kernel or a file system that does not fit in the computer's 256 MiB of
memory is refused, and the computer says which.

Because the names are from where the project file is, a script that saves
a project somewhere else than it lives (`save("elsewhere/board.json")`)
gets a file in which they are from there: the `../firmware/blink.elf` of
`examples/computer_blink` is `../examples/firmware/blink.elf` in a copy
beside `examples`.

In the browser, select the computer: its panel has the four fields and a
**Flash and restart** button. From a script it is `flash`
([below](#from-a-script)).

### Programs without an operating system

The machine a program finds:

| Address | Device | |
|---|---|---|
| `0x0200_0000` | Timer (CLINT) | `mtime` at `+0xbff8` counts tenths of a microsecond |
| `0x0c00_0000` | Interrupt controller (PLIC) | Pin *n* is interrupt 8 + *n* |
| `0x1000_0000` | Serial port (16550) | What is written to it shows on the console; what is typed there is read from it (interrupt 1) |
| `0x1001_2000` | Pins | The register map of SiFive's GPIO block |
| `0x5000_0000` | Screen | 640 × 480 pixels of 32 bits, `0x00BBGGRR`, top row first |
| `0x8000_0000` | 256 MiB of memory | An ELF file is loaded where it says |

The processor is RV64GC and runs one instruction a nanosecond.

[`examples/firmware`](../examples/firmware) has what a program needs:
`board.h` (the registers, and `print`, `typed`, `sleep_ms`, `fill`),
`start.S`, `link.ld` and a `Makefile`, with five programs to start from:

| Program | Does |
|---|---|
| [`hello.c`](../examples/firmware/hello.c) | Prints a line and ends |
| [`blink.c`](../examples/firmware/blink.c) | Blinks an LED, faster while a switch is closed |
| [`paint.c`](../examples/firmware/paint.c) | Draws color bars and a lamp for each pin |
| [`button.c`](../examples/firmware/button.c) | Sleeps until a pin's interrupt wakes it, and counts the presses |
| [`shell.c`](../examples/firmware/shell.c) | Takes commands typed at the console: `on 3`, `off 3`, `in 3`, `read 3`, `pins` |

```sh
cd examples/firmware && make     # needs riscv64-unknown-elf-gcc; CROSS=... for another
```

A program that returns from `main` ends, and the computer is `halted` with
what it returned as its exit code.

What is typed at the console waits until the program asks for it: the serial
port takes characters in only once its receive buffer has been switched on
(`listen()` in `board.h`), and then `typed()` returns them one by one.
Nothing echoes them but the program itself.

To look at what a program prints without a board or a browser:

```sh
cargo run -p highball-cosim --example boot -- 10ms examples/firmware/hello.elf
```

### Linux

```sh
examples/linux_board/linux/build.sh
```

builds, from source, the three files that the
[`linux_board`](../examples/linux_board/) example boots from, into the
directory the script is in: OpenSBI (`fw_jump.elf`), a kernel (`Image`) and
a BusyBox root file system (`rootfs.cpio`). It needs a RISC-V Linux cross
toolchain (`riscv64-unknown-linux-gnu-`, or `CROSS_COMPILE`), downloads
about 160 MB of sources, and takes anything from under a minute to a few.

The kernel has only what the module has
([`kernel.config`](../examples/linux_board/linux/kernel.config)), which is why
it is up 50 ms after power on. It finds its devices through a device tree
that highball generates for the machine: the pins as `sifive,gpio0`, the
screen as a `simple-framebuffer`, the serial port as `ns16550a`.

On the running system:

- There is a shell at the console: on the serial port, which is where
  typing arrives. Everything its session prints is copied to the screen
  (`tty0`, 80 columns by 30 rows) as well, so the screen is its terminal
  too, and the one on which `vi` or `top` look right.
- `gp 3` reads pin `GP3`, `gp 3 1` and `gp 3 0` drive it, `gp 3 in` lets it
  go. (A script over `/sys/class/gpio`, in
  [`examples/linux_board/linux`](../examples/linux_board/linux) like the
  rest.)
- `hb.run=PROGRAM` on the kernel command line starts a program at boot, in
  the background of the session. The example runs `/bin/demo`, a shell
  script that beats an LED and follows a switch; `killall demo` stops it
  and leaves the pins to you.
- Linux's driver for these pins has no pull-ups to offer: an input needs a
  resistor on the board, as in the example.

## The console

The page has three layouts, chosen at the left of the toolbar or with the
keys `1`, `2` and `3`:

| Layout | Shows |
|---|---|
| **Board** | The breadboard or the circuit board, with the palette and the panels |
| **Split** | The board on the left, the console on the right |
| **Console** | The console alone |

The console is a computer's screen at full size and, under it, everything
the computer has printed on its serial port. **Double-click a screen** to
open the console on it; double-clicking a computer, or **Open the console**
in its panel, does the same. That works in every mode and on the circuit
board too: a press on a computer is a press on the computer, never on a
hole under it. (But for an [ESP32](esp32.md), which shows the holes under it:
in Interact mode a press on one of those is for the hole, and a double click
has to be between them.)

**The console can be typed at.** Click it (opened by a double click, or
alone on the page, it is ready at once) and the keys go to the computer's
serial port, as from a terminal: letters, Enter, Backspace, the arrow keys,
`Ctrl+C` and the other control keys; pasted text is typed too. A green
frame and a line at the top say that the console has the keyboard. While it
does, keys are not the page's shortcuts. A click on the board, or on
anything outside the console, gives them back; so do **Board** and
**Split** in the toolbar.

What is typed shows only when the computer sends it back, as a shell does
and as `shell.c` does. With the clock paused what is typed waits until it
runs again.

The keys belong to the computer that had the console when it took them. If
that computer stops, or the console turns to another one (a screen shows
whichever computer sends it a picture), what is typed goes nowhere, and the
line at the top says so: the rest of a command does not land in another
computer, nor turn into shortcuts of the page. `Esc` gives the keys back
then, and a click on the console gives them to the computer that is
showing.

## From a script

```python
import highball as hb

s = hb.Session()
s.place("power", vcc="T+1", gnd="T-1")
s.place("computer", at="G3")                     # -> "CPU1"
s.place("screen", at="A20")                      # -> "SCR1"
for a, b in [("CPU1.VCC", "T+"), ("CPU1.GND", "T-"), ("SCR1.VCC", "T+"), ("SCR1.GND", "T-")]:
    s.connect(a, b)
s.connect("CPU1.VIDEO", "SCR1.IN")
s.place("resistor", a="J3", b="J16", ohms=330)   # GP0 -> resistor -> LED -> ground
s.place("led", anode="I16", cathode="T-16")

s.flash("CPU1", "examples/firmware/blink.elf")   # named from the repository's top directory
assert s.part("CPU1")["state"]["status"] == "ready"
s.step("2ms")                                    # time moves, and the computer with it
assert s.part("CPU1")["state"]["status"] == "running" and s.lit("LED1")
print(s.console("CPU1"))                         # what it has printed on its serial port

s.flash("CPU1", "examples/firmware/paint.elf")   # something else: it starts afresh
s.step("5ms")
picture = s.screen("SCR1")                       # None while there is nothing to show
assert picture.pixel(40, 100) == (255, 255, 255)
picture.save("screen.png")
```

| Method | |
|---|---|
| `flash(id, elf, kernel=, initrd=, bootargs=)` | Name the firmware. With no file at all, wipe the computer |
| `console(id)` | What it has printed since it started, as the text a terminal would end up showing (`raw=True` gives it as it was sent, color codes and all) |
| `type(id, text)` | Type at its console: the text arrives on its serial port as time moves. `"\n"` or `"\r"` is Enter |
| `expect(id, text, within="10s")` | Let time pass until `text` is printed, reading on from what the last `expect` found; `HighballError("timeout")` if it never is |
| `screen(id)` | The picture on a screen, or straight out of a computer: a `Picture` with `width`, `height`, `rgba`, `pixel(x, y)`, `png()` and `save(path)` |
| `set_dir(path)` | Where the project lives: relative firmware names are looked for there first. `load` sets it to where the file is, and so does the first `save` of a project that has no place yet |

`type` and `expect` together are a conversation:

```python
import highball as hb

s = hb.Session()
s.place("power", vcc="T+1", gnd="T-1")
s.place("computer", at="G3")
s.connect("CPU1.VCC", "T+")
s.connect("CPU1.GND", "T-")
s.place("resistor", a="J3", b="J16", ohms=330)
s.place("led", anode="I16", cathode="T-16")

s.flash("CPU1", "examples/firmware/shell.elf")
s.expect("CPU1", "> ", within="10ms", every="1ms")    # its prompt
s.type("CPU1", "on 0\r")                              # nothing yet: typing takes time
s.expect("CPU1", "GP0 drives 1", within="10ms", every="1ms")
assert s.lit("LED1")
```

`expect` is also the way to wait for a boot, as
[`linux_board.py`](../examples/linux_board/linux_board.py) does before it
types at the shell:

```sh
uv run python examples/linux_board/linux_board.py --picture linux.png
```

The [protocol](protocol.md) commands behind these are `flash`, `console`,
`type`, `screen` and `dir`:

```json
{"cmd": "place", "kind": "computer", "at": "G3", "firmware": {"elf": "firmware/blink.elf"}}
{"cmd": "flash", "id": "CPU1", "elf": "fw_jump.elf", "kernel": "Image", "initrd": "rootfs.cpio"}
{"cmd": "console", "id": "CPU1", "from": 0}
{"cmd": "screen", "id": "CPU1", "data": false}
```

`type` takes an `id` and the `text`, and is refused (`not_running`) unless
the computer is running.

`console` returns `text` and `next`; pass `next` back as `from` to get only
what is new. Its `boot` (also in the computer's state) counts the
computer's starts: an offset into the console of one start means nothing in
that of another. `screen` returns the picture as base64 in `data` (640 × 480
pixels of four bytes: red, green, blue, 255) and a `frame` checksum that
changes when the picture does; `"data": false` asks for the checksum alone.
A server also gives the picture as plain bytes at `GET /api/screen/ID`
(`?seen=FRAME` answers 304 if it has not changed, and 204 means there is no
picture).

## Time

The computer keeps the board's time. Spike counts one nanosecond an
instruction, and that is the clock the software sees too: a program that
sleeps for a second lets a second of board time pass.

Board and processor meet every 5000 instructions, a **time slice** of 5 µs:

- The pins are read when a slice begins, and read the same for all of it.
- What the software does to its pins during a slice appears on the board
  within that slice: in the order it was done, spread evenly over the 5 µs.
- What is typed arrives a character a slice, from the slice after the one
  in which it was typed.

So software that changes a pin and then reads what the board made of it has
to let 5 µs pass in between (as `blink.c` does after switching on a
pull-up). Everything is exact and repeatable: the same board and firmware
give the same picture and the same waveforms every time, however the time
is cut into steps. A computer that the board itself switches on (a chip
lets go of `RST`) starts at that moment, unless the chips are going to switch
it off again within a microsecond. A program that ends lets go of its pins at
the end of the slice it ended in.

In real time it depends on what the software does. Asleep, waiting for its
timer or for a pin, a computer costs next to nothing; computing flat out, it
runs at a half to three quarters of real time. The board costs too: every
change of a pin is worked through the whole circuit, so a program that
flips a pin as fast as it can (a thousand times in a slice) is slow to
simulate, though no less exact. A server whose clock is running gives the
computer what time there is. A busy moment is made up for in the quiet ones
after it; when the computer cannot keep up at all, simulated time falls
behind real time, and the page stays responsive.

**Two computers on one board are much slower than one.** What either does to
its pins can reach the other, so neither may run further than the other has
got, and they go forward together, a slice at a time. One that is asleep has
to be asked at every slice too: two that do nothing but wait run at a third
of real time, where one alone runs many times faster than it. They are no
less exact for that.

## Diagnostics

Besides [the usual ones](simulation.md#diagnostics):

| Code | Severity | Meaning |
|---|---|---|
| `unpowered` | warning | A computer's or a screen's power pins are not connected |
| `emulator_failed` | warning | A computer cannot run: Spike or a firmware file was not found, a file does not fit in its memory, or Spike would not start |
| `halted` | warning, info | A computer's program has ended (info if it ended with 0) |
| `reset_loop` | warning | A computer is started over and over, more than ten times, each within 200 µs of the last: something puts it in reset, or takes its power, as soon as it runs (a pin of its own by way of a gate, say); or, on a Raspberry Pi, its own program restarts it |
| `in_reset` | info | A computer's `RST` is held low |
| `no_firmware` | info | A computer is on with nothing flashed into it |
| `no_signal` | info | A powered screen has no picture |

## What is not there

- A keyboard of the computer's own: what is typed arrives on the serial
  port. Under Linux the screen shows it all the same, because the session
  is copied there; a program without an operating system has to do its own
  drawing.
- A terminal in the serial port's box on the page. It shows the text a
  terminal eighty columns wide would end up showing: a typed line can be
  rubbed out and gone back over, and one longer than a row is still one
  line. But it has no colors and no screen to move about on: `vi` and
  `top` are for the screen.
- Anything on the pins but levels: no serial port on a pin, no SPI or I2C
  devices to talk to.
- More than one processor core, other processors than RV64 in this module
  (a [Raspberry Pi](raspberry-pi.md) has an Arm one, and an
  [ESP32](esp32.md) two Xtensa ones that both run), other systems than
  Linux to run it all on.
- A device tree of your own, for the kernel to drive an LED or a button on
  a pin itself.
