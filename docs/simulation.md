# How the simulation works

The engine is digital and event-driven. It knows nets, logic levels and
delays; it does not know volts or amps.

## Levels and strengths

Every net resolves to a level (`0`, `1`, `X` for unknown, `Z` for undriven)
and the strength it is held with:

| Strength | Comes from | Beats |
|---|---|---|
| `supply` | a power supply terminal | everything |
| `strong` | a chip output, a signal driver | weak |
| `weak` | anything reached only through a resistor | nothing |
| `high_z` | nobody is driving | |

Equal strengths that disagree give `X`. That is what makes the usual
breadboard idioms work without an analog solver:

- A **pull-up or pull-down** holds a net weakly, and anything strong
  overrides it.
- A **closed switch** joins two nets outright.
- A **resistor** passes a level on, but only weakly. A strongly driven net
  in the middle of a chain of resistors stops the level from passing
  through it.
- An **open-drain** output only ever pulls low, so several of them can share
  a net with a pull-up.
- An **LED** is lit when its anode reads 1 and its cathode reads 0. It only
  watches; it does not conduct.

A chip reacts to its inputs after its propagation delay. The delay is
inertial: a pulse shorter than the delay is swallowed. A chip whose power
pins are not at a solid 1 and 0 drives nothing at all.

A chip with memory (a flip-flop, a counter, a shift register) loads its
registers at a clock edge, from what its inputs were just before the edge.
The registers are unknown at power-up and whenever the chip loses power; see
[chip specs](chip-specs.md#registers).

A [computer](computers.md) is the one part whose behaviour is not in the
engine: its pins drive what its software says, strongly, or hold a weak 1
where the software has switched a pull-up on. The engine decides whether it
has power, and takes its pins away the moment it has not. A
[Raspberry Pi](raspberry-pi.md) is the same, with pull-downs too, and with
a supply of its own: it is always on, and its power pins are a supply to
the board. An [ESP32](esp32.md) is as a Pi in this, with a reset pin, `EN`,
which the board pulls up: held low, it takes the ESP32's pins away. Its
software can pull a pin both ways at once, which is a weak `X`.

## Time

Time is a count of picoseconds that moves only when a client asks:

- `step` advances by a given duration.
- `settle` advances until no chip output is still on its way to a new
  value, and stops there. It gives up (error `not_settled`) after 1 ms of
  simulated time unless told otherwise.

Everything else (driving a signal, pressing a button, editing the board)
happens at the current instant. Events are ordered by time and then by
creation, so the same commands always produce the same result.

One `step` or `settle` processes at most 5,000,000 events by default. A
circuit that needs more is almost always oscillating, so instead of hanging
the command stops with an error (`event_budget` from `step`, `not_settled`
from `settle`). Pass `max_events` to go further. It also says how often a
[computer](computers.md) may be started again within 200 µs of its last
start, since a start takes about as long as 50,000 events: once for every
50,000 of them, which is a hundred times by default, and ten times at least,
for all the computers on the board together.

A server adds a real-time clock on top: while it runs, simulated time
follows the wall clock at a chosen speed. See [the protocol](protocol.md#server-only-commands).

A computer keeps this time too, in slices of 5 µs: see
[Computers](computers.md#time), for a Raspberry Pi
[its own page](raspberry-pi.md#time), and for an ESP32
[its own](esp32.md#time).

## Diagnostics

`diagnostics` reports what is wrong with the circuit as it stands right now:

| Code | Severity | Meaning |
|---|---|---|
| `power_short` | error | a supply's + and − are connected |
| `contention` | error | two outputs drive one net to different levels |
| `overdriven` | error | an output drives against a supply rail |
| `divider` | warning | resistors pull a net both ways; that is analog, reported as `X` |
| `unpowered` | warning | a chip's power pins are not connected |
| `floating_input` | warning | an input that matters is not connected |
| `led_overcurrent` | warning | an LED is lit with no resistor in its path |
| `unused_input` | info | inputs of an unused gate are floating |

Computers and screens have [a few of their own](computers.md#diagnostics),
and an ESP32 [two more](esp32.md#diagnostics).

Each one also names the parts and nets involved.

## What is not modelled

Voltages and currents. There are no dividers, RC delays or LED brightness;
where a circuit depends on those, you get `X` and a diagnostic rather than a
wrong number.

Two consequences worth knowing:

- An unknown level never leaves a feedback loop by itself. A ring oscillator
  needs a gate input to start it from a known state: hold that input so the
  loop's output is defined, then release it.
- Two LEDs in series do not light, because an LED does not pass a level on.
