# Architecture

| Path | What |
|---|---|
| `crates/highball-core` | The simulator: board, chip specs, netlist, engine, circuit board layout, command protocol. Pure library; no I/O, threads or wall clock |
| `crates/highball-cosim` | The processors of computers: starts Spike for a computer module, QEMU for a Raspberry Pi and Espressif's QEMU for an ESP32, and keeps them in step with the board. The one place that runs other programs |
| `crates/highball` | The `highball` binary: `serve`, `check`, `chip` |
| `crates/highball-py` | The Python extension: one function, JSON in and out |
| `python/highball` | The Python API, a thin wrapper over the protocol |
| `web` | The browser UI: plain ES modules and SVG, no build step |
| `examples` | Circuits, each in a directory of its own: a script, a saved project, and a page that says how to run it. Beside them, the firmware some of them run |
| `tests` | Python, server and browser tests, and firmware that only they run |
| `third-party/spike` | The source of Spike, as it is upstream. Built by `highball-cosim`'s build script into `target/spike`, unless `HIGHBALL_BUILD_SPIKE=0` |
| `third-party/qemu` | The source of QEMU, as it is released, with what its build would otherwise download beside it (`dtc`, `python-wheels`). Built by `highball-cosim`'s build script, through `third-party/build-qemu.sh`, into `target/qemu`, with highball's bridge added; unless `HIGHBALL_BUILD_QEMU=0`, or it cannot be built |
| `third-party/qemu-esp32` | The source of Espressif's QEMU, one commit of it as it is published. Built by the same build script, through `third-party/build-qemu-esp32.sh`, into `target/qemu-esp32`, with highball's bridge and patches for it added (`crates/highball-cosim/qemu/esp32`); unless `HIGHBALL_BUILD_QEMU_ESP32=0`, or it cannot be built |

## One session, one protocol

A `Session` holds a project, its running simulation and the undo history.
The only way in is `Session::execute`, which takes a
[protocol command](protocol.md) and returns a result. The server, the Python
extension and the tests all call that one function, so no client can do
something the others cannot: the browser has no private API.

Edits are transactional. A command is applied to a copy of the project, the
copy is checked against the physical rules, and only then does it replace
the current project and become an undo step.

## Inside the core

```
project    parts in holes: the saved document
   │  compile
netlist    pins on nets, plus resistors and switches between nets
   │
sim        events, levels, strengths, diagnostics
```

Compiling a project joins the holes of each strip and then the strips that
wires connect; each group is a net. The engine only ever sees the netlist,
so it knows nothing about breadboards, and another kind of editor could feed
it the same structure.

Chips are data all the way down: the built-in ones are
[spec files](chip-specs.md) compiled into the binary, loaded the same way an
imported spec is.

The [circuit board](pcb.md) hangs off the same netlist. `pcb` takes the
parts and which of their pads are joined, and nothing else: it places
footprints and routes tracks as a pure function of that, which is why the
board does not change when a wire is merely moved, and why the session can
keep the last one it laid out.

## Computers

The core knows a [computer](computers.md) only as twenty pins that drive
what they are told to, and as a part that is on or off. Running its
processor is the job of `highball-cosim`, which the core knows nothing
about. A `Host` there wraps a `Session` and speaks the same protocol, so
the server and the Python extension hold a `Host` where they would hold a
`Session`, and a board without a computer goes straight through.

```
Host ── Session (the board)
  │
  └── one Spike process per running computer
        └── bridge.cc, a plugin of ours inside it: the pins and the
            frame buffer, and a Unix socket back to the Host
```

Which Spike: the one `HIGHBALL_SPIKE` names, else the one that was built
from `third-party/spike` along with highball, else `spike` on the `PATH`.

Spike runs only when the Host tells it to, one time slice (5 µs) or more at
a time, and stops to report what its pins did. The Host applies that to the
board at the right instants, advances the board, and tells Spike what its
inputs read. When the board is quiet the computer is given a longer run, up
to the next thing that could change its inputs; it comes back early if it
touches a pin. Nothing in this depends on real time, so a board with a
computer on it is as repeatable as one without.

What the machine prints goes to a file that is read back at each stop, and
what is typed at it comes from one that Spike reads as its terminal: so
both happen at a known point in the machine's time, not whenever a pipe
delivers. The frame buffer is a file that Spike maps as the machine's
memory: the picture costs nothing until someone asks for it.

Those files are in a directory of the machine's own, under
`$XDG_RUNTIME_DIR`, which goes when the machine does. A lock on a file in
it is held for as long: a process that is killed leaves the directory
behind, and the next one to start a machine tells by the lock that it is
nobody's and removes it. (The server clears up for itself when it is
stopped with `Ctrl+C`, `kill` or by its terminal closing.)

The plugin is also what confines Spike, which by itself passes the
machine's system calls on to the host. Before the program is loaded, a
seccomp filter takes away every system call but those that compute, use
memory and work with what is already open. The few that name a file are
answered by the plugin itself, which knows of one file: the program, opened
beforehand and handed to Spike when Spike asks for it by that name.

## A Raspberry Pi

A [Raspberry Pi](raspberry-pi.md) is the same arrangement with another
simulator in it. The core knows it as forty pins, some of which are a
supply; the `Host` runs a QEMU for it where it runs a Spike for a module.

```
Host ── Session (the board)
  │
  └── one QEMU process per running Pi: its raspi4b machine
        └── bridge.c, a device of ours built into it: the pins, the
            clock, the watchdog, and a Unix socket back to the Host
```

QEMU has no plugins that could do this, so the bridge is a source file
added to QEMU's own when it is built
([`third-party/build-qemu.sh`](../third-party/build-qemu.sh), on a copy of
the source in `third-party/qemu`, which stays as it is): one more device
among QEMU's, put into the machine with `-device`. None of QEMU's own
source is changed. What it does there:

- **The pins.** QEMU's model of the Pi's GPIO lets nothing in from outside
  and has no interrupts. The bridge lays its own model of those registers
  over QEMU's: direction, level, pulls, the detection of edges and levels,
  and the interrupts that go with it.
- **Time.** QEMU is run with `-icount`, which makes its clock count
  instructions: one a nanosecond. A timer of the bridge's on that clock
  stops the machine where the Host said to, and the bridge keeps QEMU's
  lock while it waits for the Host to say how far to go next. The Host only
  ever says to go to the end of a slice of the Pi's time (5 µs, counted
  from its start), so the Pi reads its pins at the same moments however
  the board's own time was cut into steps.
- **One processor.** QEMU runs a machine's processors in turn, and other
  threads of QEMU cut a turn short at moments that depend on the computer
  underneath. With one processor running there is no order to disturb; the
  bridge never starts the other three.
- **Random numbers.** The Pi's random number generator is given its numbers
  by the bridge on the spot. QEMU's own source for it delivers from QEMU's
  main loop, some time after it was asked: a different moment of the
  machine's time on every run, which was enough to make no two boots of a
  Linux the same.
- **Going off.** A Pi switches itself off or starts again by letting its
  watchdog run out. The bridge keeps the watchdog, so that this happens at
  an instant of the machine's time, and tells the Host which of the two it
  was. For a restart the Host starts a new QEMU.

The Host stands in for the Pi's boot firmware where the kernel would notice
the difference: it says in the device tree which board this is and gives
the serial port on the header to the console, and reads `console=serial0`
in the command line as the firmware would
([what exactly](raspberry-pi.md#firmware)).

What the Pi prints goes to a file that is read back at each stop, as with
Spike; what is typed is handed to its serial port by the bridge, on a fixed
beat of the Pi's clock; its display is written to a file when somebody
asks for the picture.

## An ESP32

An [ESP32](esp32.md) is that arrangement once more, with a third simulator
in it: Espressif's QEMU, which has the chip and the chip's own ROM. The
core knows it as thirty-eight pins, some of which are a supply and one a
reset, on a board whose covered holes take the ends of wires: the one rule
of placement that is its own. The `Host` runs a QEMU for it, and holds
with that the conversation it holds with a Pi's.

```
Host ── Session (the board)
  │
  ├── a flash for every ESP32: a file of its own, kept from one start
  │   of it to the next
  └── one QEMU process per running ESP32: its esp32 machine
        └── bridge.c, a device of ours built into it: the pins, the
            clock, and a Unix socket back to the Host
```

What is different from a Pi's:

- **QEMU's own source is changed.** A device cannot do all of it here.
  Beside the bridge
  ([`crates/highball-cosim/qemu/esp32`](../crates/highball-cosim/qemu/esp32))
  lie patches, each with its reason at its head, which
  [`third-party/build-qemu-esp32.sh`](../third-party/build-qemu-esp32.sh)
  applies, in the order of their names, to the copy of the source that it
  builds. The source in `third-party/qemu-esp32` stays as it is.
- **Two processors.** An ESP32's firmware starts the second and waits for
  it: there is no leaving one out. QEMU by itself gives each a share of
  the time to its next timer, whichever timer that is, the board's own
  among them, so the same firmware would run otherwise for a board that
  cut its time otherwise. The first patch makes QEMU give each slice of
  the machine's time (5 µs, which the bridge says) to one processor by the
  machine's clock alone: the first slice to the first, the next to the
  second, and so on, whether or not the one whose turn it is has anything
  to do.
- **The pins.** Espressif's machine has the registers of the chip's pins
  in name only. The bridge lays its own model over the three blocks of
  registers that an ESP32 keeps its pins in (the GPIO block, IO_MUX, and
  the pads' part of the RTC block): what a pin drives and reads, its
  pulls, its interrupts. A pin drives the board as a plain GPIO only.
- **Time.** `-icount` again, at four nanoseconds an instruction. The Host
  only ever says to go to the end of a slice, as for a Pi.
- **The start.** The Host makes the flash: from an image, or from a
  program with nothing under it, of which it makes the image itself. The
  file is in a directory of the ESP32's own, beside those of its machines:
  it outlasts each of them, and goes when the ESP32 is flashed anew or is
  no more. The Host reads the six strapping pins off the board, and tells
  QEMU on its command line what they read. The machine then starts by its
  ROM, as a chip does.
- **Resets.** One that the firmware makes stays inside QEMU, at an instant
  of the machine's time; the bridge knows which of them reach the pins.
  `EN` is the board's: the core stops at the very change of one
  (`Sim::run_until_enable`), so that no pulse is too short to count. The
  Host then tells that QEMU to go, which first writes out what it still
  holds of the flash, and starts another on the same file. (Before it starts
  any computer it asks the core whether the chips leave it on for a
  microsecond, `Sim::left_on`: when time begins, no chip has put out anything
  yet, and it may be a chip that holds the computer in reset.)
- **Chance.** The machine's random numbers come from QEMU's own source
  for them, seeded the same every time, and are given on the spot.

What an ESP32 prints goes to a file that is read back at each stop, and
what is typed is handed to its serial port by the bridge at stops, a byte
at a time on a fixed beat of the machine's clock: both as for a Pi.

## Time

Simulated time has no connection to real time inside the core. It advances
only inside `step` and `settle`. "Playing" is something the server does:
while its clock runs, a timer advances the simulation in step with the wall
clock, and pushes the new state to every connected client when something
changed. A computer may be slower than real time; each tick then gives it a
fixed share of real time, a short lapse is made up in later ticks, and a
long one is simulated time lost, rather than the server falling silent.

## The UI

The page keeps almost no state of its own. It turns clicks into protocol
commands and redraws whatever state the server pushes back; while something
is being dragged it asks the server, with a dry run, whether the spot is
allowed. So the placement rules exist once, in the core. The PCB view works
the same way: the page draws the board that `pcb` returns and the live
state on top of it, and lays out nothing itself.
