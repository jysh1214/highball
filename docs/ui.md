# The browser UI

```sh
highball serve [PROJECT] [--new] [--port 7878] [--host 127.0.0.1] [--paused] [--web-dir DIR]
```

`PROJECT` is the file to open, and **Save** writes back to it. The path is
relative to the directory you run the command from; if there is no such file
the server refuses to start, unless `--new` says to begin an empty board
that the first save will create. Without a project file, Save downloads the
board instead. `--paused` starts with the clock stopped, and
`--web-dir` serves the UI from a directory instead of the copy built into
the binary, which is what you want while changing the UI.

The server holds one board. Every browser tab and every script attached to
it sees the same board, live.

## Views

**Breadboard** and **PCB**, at the left of the toolbar, are two views of the
one circuit. The breadboard is where it is built, and everything below
about modes is about that view. The PCB view shows the circuit as a
[circuit board](pcb.md), laid out automatically: nothing can be moved
there, but buttons and switches work and LEDs light.

## Layouts

**Board**, **Split** and **Console**, next to the views, say what the page
shows: the board with its palette and panels, a
[computer's console](computers.md#the-console) alone, or the two side by
side with the board on the left. The console is a computer's screen at full
size (for a [Raspberry Pi](raspberry-pi.md), its own display) and what it
prints on its serial port; an [ESP32](esp32.md) has no picture, and its
console is the serial port alone. Double-clicking a screen or a computer (two
clicks in one place) opens it, in any mode and on the circuit board as well,
and it can be typed at: while it has the keyboard, the keys below are the
computer's, not the page's.

## Modes

Three modes, so that a click never has two meanings:

| Mode | Key | What reacts | What steps back |
|---|---|---|---|
| **Component** | `C` | Parts | Wires fade and let clicks through |
| **Wire** | `W` | Holes and wires | Parts fade |
| **Interact** | `I` | The circuit | Nothing can be moved |

**Component.** Pick a part in the palette, then click the board. A chip
drops with its middle under the pointer and pin 1 in row F; a two-lead part
takes one click per lead (for an LED the first click is the anode). A
computer drops like a wide chip, a Raspberry Pi like a very wide one
(twenty columns), and an ESP32 across the whole board, with pin 1 in row I
or J; the holes under it are ringed, and are left to wires. A screen's three
pins go in any row: its panel hangs off the nearer edge of the board, and the
drawing grows to take it in, as it does for an ESP32's antenna.
Shift-click keeps the tool for another part of the same kind. Drag a part to
move it; grab a two-lead part near one end to move just that lead. `R` turns
the selected chip or ESP32 around, `Delete` removes the selected part. While
you move something, the outline is green where it fits and red where it does
not, and the status bar says why. A lead that is let go more than two holes'
distance from any hole stays where it was.

**Wire.** Click a hole, then another. Free holes are outlined; hovering a
hole marks every hole on the same net. If both holes are free the wire goes
exactly there. If one already holds a lead (a chip pin, say), the wire lands
on the nearest free hole of the same strip. While you run it, it is red where
there is none, and the status bar says why. Click a wire to select it, then
recolor it in the panel or press `Delete`; drag one of its ends to move that
end to another hole. (A click on the end itself selects its wire; one beside
it, still at that hole, begins another wire there.) The holes under the board
of an [ESP32](esp32.md#the-part) and under its antenna show through it, and a
wire begins or ends in one of them as in any other.

**Interact.** Hold a push button, click a toggle switch (it looks like a
push button, and its cap stays down while it is closed). Click a hole to
clip a signal onto it: `1`, then `0`, then released. Shift-click clips on a
1 Hz clock. (A click on a computer or on a screen's panel is not a click on
a hole under it: to work one of a computer's pins, click another hole of
its strip.) The board of an ESP32 is see-through: a click on a hole under it
is a click on that hole, and anywhere else on it a click on the board. Its
two buttons, **EN** and **Boot**, are held with the pointer as any push button
is: [what they do](esp32.md#the-part). Holes are tinted with their live
level: red for 1, blue for 0, orange for unknown, paler when the level is
only weakly held.

## Keys

| Key | Does |
|---|---|
| `B` `P` | Breadboard view, PCB view |
| `1` `2` `3` | Board, Split, Console layout |
| `C` `W` `I` | Component, Wire, Interact mode |
| `Space` | Run or pause the clock |
| `Ctrl+Z`, `Ctrl+Shift+Z` | Undo, redo |
| `Ctrl+S` | Save |
| `R` | Turn the selected chip around |
| `Delete` | Remove the selected part or wire |
| `Esc` | Cancel what you are doing and clear the selection; in the Console layout, back to the board |

None of these apply while a [console is being typed at](computers.md#the-console):
every key then goes to the computer. Click outside the console to have
them back. (If the computer stops meanwhile, the keys go nowhere rather
than back to the page, and `Esc` is what gives them back.)

Nor do they while something is typed into a field of the panel on the
right. There `Esc` gives up what was typed, and a resistor's value is set by
`Enter` or by a press on the board. (If the part goes meanwhile, by itself
or because another project was opened, the rest of what is typed goes
nowhere, and `Esc` gives the keys back here too.)

## Toolbar and panels

The speed menu next to **Run / Pause** sets how much simulated time passes
per real second, from real time down to 10 ns per second, slow enough to
watch a gate delay. **New** starts an empty board of the size chosen next to
it. **Import chip spec…** at the bottom of the palette adds a chip from a
[spec file](chip-specs.md).

**Export…** saves a picture of the view that is showing, the breadboard or
the circuit board, as SVG, PNG or JPEG, named after the project file
(`board.png`, and `board-pcb.png` for the circuit board). The picture is the
board as it is right now (a lit LED is lit) but without anything that
belongs to the editor: no dimming for the current mode, no level tints, no
selection. The SVG is self-contained, and its parts and holes keep their ids
(`data-part`, `data-hole`). PNG and JPEG are drawn at twice the on-screen
size; JPEG gets a white background.
Exporting is done by the page, so it is the one thing here that a script
cannot do through the [protocol](protocol.md).

The right-hand panel shows:

- **Selection**: the selected part and its parameters (a resistor's value,
  an LED's or wire's color). For a chip, every pin with its hole and live
  level. For a computer, what it is doing, and its
  [firmware](computers.md#firmware): the files it boots from (for an ESP32
  the image of its flash, or a program), with a button that flashes them and
  starts it afresh. What is typed there stays until it is flashed, another
  part is selected or another project is opened, whatever the board does
  meanwhile. In the PCB view its place is taken by **Circuit board**: the
  board's size, how much track and how many vias it took, and whether
  everything could be routed.
- **Diagnostics**: what is wrong with the circuit right now
  ([the list](simulation.md#diagnostics)). Click one to select the part it
  is about.
- **Signals**: every signal driver and probe on the board, including the
  ones a script attached. `×` removes one.
