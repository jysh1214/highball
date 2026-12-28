# Architecture

| Path | What |
|---|---|
| `crates/highball-core` | The simulator: board, chip specs, netlist, engine, circuit board layout, command protocol. Pure library; no I/O, threads or wall clock |
| `crates/highball-cosim` | The processors of computer modules: starts Spike, keeps it in step with the board. The one place that runs other programs |
| `crates/highball` | The `highball` binary: `serve`, `check`, `chip` |
| `crates/highball-py` | The Python extension: one function, JSON in and out |
| `python/highball` | The Python API, a thin wrapper over the protocol |
| `web` | The browser UI: plain ES modules and SVG, no build step |
| `examples`, `tests` | Circuits, each as a script and a saved project, and the firmware some of them run; Python, server and browser tests |
| `third-party/spike` | The source of Spike, as it is upstream. Built by `highball-cosim`'s build script into `target/spike`, unless `HIGHBALL_BUILD_SPIKE=0` |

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
