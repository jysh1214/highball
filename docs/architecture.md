# Architecture

| Path | What |
|---|---|
| `crates/highball-core` | The simulator: board, chip specs, netlist, engine, circuit board layout, command protocol. Pure library; no I/O, threads or wall clock |
| `crates/highball` | The `highball` binary: `serve`, `check`, `chip` |
| `crates/highball-py` | The Python extension: one function, JSON in and out |
| `python/highball` | The Python API, a thin wrapper over the protocol |
| `web` | The browser UI: plain ES modules and SVG, no build step |
| `examples`, `tests` | The reference circuit; Python, server and browser tests |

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

## Time

Simulated time has no connection to real time inside the core. It advances
only inside `step` and `settle`. "Playing" is something the server does:
while its clock runs, a timer advances the simulation in step with the wall
clock, and pushes the new state to every connected client when something
changed.

## The UI

The page keeps almost no state of its own. It turns clicks into protocol
commands and redraws whatever state the server pushes back; while something
is being dragged it asks the server, with a dry run, whether the spot is
allowed. So the placement rules exist once, in the core. The PCB view works
the same way: the page draws the board that `pcb` returns and the live
state on top of it, and lays out nothing itself.
