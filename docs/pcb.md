# The circuit board

The breadboard is where a circuit is built and tried out. The PCB view shows
the same circuit as a printed circuit board: the same parts, with copper
tracks where the jumper wires were. It is laid out automatically, and you
can go back and forth between the two views at any time.

![The bcd_display example as a circuit board](../assets/pcb.png)

## In the browser

**Breadboard** and **PCB** in the toolbar (keys `B` and `P`) switch between
the two views of the one circuit.

- The board is **generated**. Parts and tracks cannot be moved by hand, and
  the three editing modes and the palette are switched off. To change the
  circuit, go back to the breadboard; the board is laid out again to match.
- The board is **live**. LEDs light and displays show their digit; hold a
  push button or click a toggle switch and the circuit reacts, exactly as
  on the breadboard. The hole of each pad is tinted with the level on it:
  red for 1, blue for 0, orange for unknown.
- Point at a track or a pad to mark all the copper of its net; the status
  bar names the net and gives its level, its pads and its length.
- Tracks on the component side are drawn light, tracks on the far side
  dark. A via is a small pad where a track changes sides.
- The panel on the right gives the board's size, the length of track and
  the number of vias, and says if a connection could not be routed.
- **Export…** saves a picture of the board that is showing, so in this view
  it saves the circuit board (`board-pcb.svg`).

Clipping signals onto nets, and watching them, is done on the breadboard.

## What a board is made from

Only from what is connected to what. Nothing of the breadboard's arrangement
is carried over: the parts are placed afresh, where the wiring between them
is shortest. Two projects with the same parts joined the same way get the
same board, so moving a wire to another hole of the same strip, flipping a
switch or recoloring an LED changes nothing about it.

Jumper wires and the breadboard's own strips are what the tracks replace;
everything else becomes a through-hole footprint on a 0.1" lattice:

| Part | Footprint | |
|---|---|---|
| `chip` | `DIP-14`, `DIP-16`, … | Rows 0.3" apart (0.6" for a wide package); pin 1 has a square pad |
| `seven_segment` | `7SEG-0.56in` | Always upright, so that the digit can be read |
| `resistor` | `R-axial-10.16mm` | Lying flat, leads 0.4" apart |
| `led` | `LED-5mm` | Pad 1 is the anode; the flat of the outline is on the cathode side |
| `button`, `switch` | `SW-6mm` | Two legs 0.2" apart |
| `power` | `terminal-2x5.08mm` | A two-way screw terminal; pad 1 is + |
| `computer` | `DIP-20W` | A socket for the module, rows 0.6" apart |
| `raspberry_pi` | `header-2x20` | The forty-pin header that a Pi's ribbon cable plugs into: two rows 0.1" apart, pin 1 square. The Pi itself is not on the board |
| `esp32` | `socket-2x19-25.4mm` | Two rows of nineteen sockets 1.0" apart, which the ESP32's board plugs into: pin 1 square, at the antenna's end. The outline is that board's, 27.94 mm by 48.26 mm. Its antenna hangs over the end, 18 mm wide and 6 mm out, and no other part is put under it |
| `screen` | `header-1x3` | Three pins for the screen's ribbon: the screen itself is not on the board |

## How it is laid out

**Placement.** The parts are arranged by simulated annealing. An arrangement
is scored by the wire it would take to join every net (the length of a
spanning tree over the net's pads) plus the size of the box around
everything, so short connections and a small board pull the same way. Parts
may be turned in quarter turns and never overlap.

**Routing.** Tracks run on two layers along a 1.27 mm grid, between pads
that sit on its even points. Each net is grown as a tree, one cheapest path
(A*) at a time; a path pays for its length, its corners, running on the
component side and, dearly, for a via, while a through-hole pad joins both
layers for nothing. All nets are routed together by negotiation: at first
they may cross, at a price that rises every round, until each has found a
way nobody else wants. Corners are then cut at 45°.

**Choosing.** Eight arrangements are routed and the best is kept: all nets
connected first, then the least track, vias and board. If none of them
routes completely, the parts are given more room and it is tried again.

The result is a good board, not a provably best one: both steps are
heuristics. They are deterministic, so the same circuit always gives the
same board, and a board takes a fraction of a second.

## Rules the board keeps

| | |
|---|---|
| Tracks | 0.3 mm wide; 0.5 mm on a supply net |
| Clearance | At least 0.2 mm between the copper of different nets |
| Pads | 1.6 mm with a 0.8 mm hole; 2.4 mm with a 1.2 mm hole on the screw terminal |
| Vias | 0.8 mm with a 0.4 mm hole |
| Edge | Parts stay 2.54 mm inside the board's edge, the middle of a track 1.27 mm |

The tests measure these on the finished board of every example, as shapes,
rather than trusting the router's grid.

## The `pcb` command

```json
{"cmd": "pcb"}
```

or `Session.pcb()` in [Python](python.md). The result is the whole board, in
millimetres from its top left corner, with y pointing down. Shortened, it
looks like this:

```
{
  "units": "mm", "width": 54.61, "height": 33.02, "grid": 1.27,
  "layers": ["top", "bottom"],
  "rules": {"track": 0.3, "power_track": 0.5, "clearance": 0.2, "via": 0.8, "via_drill": 0.4},
  "parts": [
    {"id": "U1", "kind": "chip", "footprint": "DIP-16", "x": 27.94, "y": 7.62, "rotation": 0,
     "body": {"x": 29.21, "y": 6.35, "width": 5.08, "height": 20.32},
     "pads": [{"n": 1, "name": "B", "x": 27.94, "y": 7.62, "net": "N4",
               "shape": "square", "size": 1.6, "drill": 0.8}, ...]}, ...
  ],
  "nets": [{"name": "GND", "power": true, "pads": [{"part": "PWR1", "n": 2, "name": "gnd"}, ...],
            "length": 41.3, "vias": 0, "routed": true}, ...],
  "tracks": [{"net": "GND", "layer": "bottom", "width": 0.5,
              "points": [[8.89, 12.7], [15.24, 12.7], [15.875, 13.335]]}, ...],
  "vias": [{"net": "N7", "x": 21.59, "y": 16.51, "size": 0.8, "drill": 0.4}],
  "unrouted": [],
  "stats": {"parts": 12, "nets": 14, "track_length": 255.6, "vias": 0, "unrouted": 0, "area": 1803.2}
}
```

| Field | |
|---|---|
| `parts` | Every part of the project except the wires. `x`, `y` is the footprint's origin and `rotation` its turn, clockwise, in degrees; `body` is the outline printed on the board; an ESP32 has an `antenna` too, the outline of what hangs over its end. A pad's `net` is `null` if it joins nothing |
| `nets` | The nets that join two pads or more, under the names the [netlist](protocol.md) gives them |
| `tracks` | Runs of track: a line through `points` on one `layer` |
| `vias` | Where a net changes layer |
| `unrouted` | Connections no way was found for, each with the pad at either end (`from`, `to`). Empty on a finished board |
| `stats` | Totals: `track_length` in mm, `area` in mm² |

## Limits

- Through-hole parts on two layers, with no ground plane.
- The board cannot be adjusted by hand, and it is not saved in the project
  file: it is worked out from the circuit each time.
- It is a picture and a description, not something to send to a
  manufacturer: there is no Gerber or KiCad output, and the footprints are
  simplified (a push button has two legs here).
- Signal drivers and probes are not shown on it.
