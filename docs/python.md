# Python API

```sh
uv sync    # builds the package into .venv
```

```python
import highball as hb

s = hb.Session()                          # an empty half-size board
s.place("power", vcc="T+1", gnd="T-1")    # -> "PWR1"
s.place("74HC00", at="F10")               # -> "U1"; pin 1 in hole F10
s.connect("U1.VCC", "T+")                 # a wire, on free holes it picks itself
s.connect("U1.GND", "T-")

s.drive("U1.1A", 1)                       # clip a signal onto a pin
s.drive("U1.1B", 1)
s.settle()                                # let the gate react (9 ns)
assert s.read("U1.1Y") == "0"

for d in s.diagnostics():                 # floating inputs, shorts, contention, ...
    print(d["severity"], d["message"])
s.save("board.json")
```

`help(hb.Session)` documents every method. Complete circuits are in
[`examples/`](../examples/README.md), each in a directory of its own: a
script that builds the circuit and checks it, the same circuit as a saved
project to open in the browser, and a page that says what it takes to run.

| Example | What it is | What it shows |
|---|---|---|
| [`nand_led`](../examples/nand_led/) | A gate, two switches, an LED | The basics |
| [`bcd_display`](../examples/bcd_display/) | Four switches set the digit on a seven-segment display | A decoder; the display part |
| [`sr_latch`](../examples/sr_latch/) | Two NAND gates that remember | Feedback; pull-ups; unknown until set |
| [`full_adder`](../examples/full_adder/) | A + B + carry, from three chips | A larger board; checking every input |
| [`decoder_chaser`](../examples/decoder_chaser/) | One of eight LEDs, selected or running | Clock drivers; active-low outputs |
| [`shared_bus`](../examples/shared_bus/) | Several outputs on one line | Open drain, tri-state, and contention |
| [`hex_display`](../examples/hex_display/) | 0 to F with a chip of your own | Importing a [chip spec](chip-specs.md) |
| [`computer_blink`](../examples/computer_blink/) | A program blinks an LED | A [computer](computers.md); flashing; its serial port |
| [`pin_monitor`](../examples/pin_monitor/) | A program draws its pins on a screen | The screen, and reading its picture |
| [`computer_shell`](../examples/computer_shell/) | A program takes typed commands | Typing at a computer's console |
| [`linux_board`](../examples/linux_board/) | Linux works LEDs and a switch, with a shell to type at | Booting a kernel; waiting for the console; typing at it |
| [`pi_blink`](../examples/pi_blink/) | A Raspberry Pi blinks an LED, faster while a button is held | A [Raspberry Pi](raspberry-pi.md); a program with nothing under it |
| [`pi_linux`](../examples/pi_linux/) | Linux on a Raspberry Pi works an LED and reads a switch | A Pi's kernel and its pins: pulls, interrupts, its display |
| [`pi_raspios`](../examples/pi_raspios/) | Raspberry Pi OS itself, with a Python program that waits for a switch | The system a real Pi runs; `pinctrl` and gpiozero on the board |
| [`esp32_blink`](../examples/esp32_blink/) | An ESP32 blinks an LED, faster while a button is held | An [ESP32](esp32.md); a program with nothing under it; wires under its board |
| [`esp32_micropython`](../examples/esp32_micropython/) | MicroPython on an ESP32: typed at, and then running a `main.py` of its own | The firmware a real board is given; its flash, kept through a press of EN |
| [`esp32_idf`](../examples/esp32_idf/) | A program built with ESP-IDF, on both processors of an ESP32 | Firmware of your own building; a count kept in flash, an interrupt, typed lines |

## Things worth knowing

- **Targets** name a net by anything on it: a hole (`"A5"`), a rail (`"T+"`)
  or a pin (`"U1.3"`, `"U1.1Y"`, `"LED1.anode"`).
- **Times** are strings with a unit (`"20ns"`, `"1.5us"`, `"3ms"`); a bare
  number means nanoseconds.
- **Time only moves when you say so**, with `step("20ns")` or `settle()`.
  Driving a signal takes effect at once; chip outputs follow after their
  propagation delay. So the same script always gives the same result.
- **A rejected command changes nothing** and raises `HighballError` with a
  stable `code` (`hole_occupied`, `not_settled`, ...) and a `message`.
- `dry_run=True` on `place`, `update` and `connect` only checks: the call
  raises if the move is not allowed, and changes nothing either way.
- `read()` returns `"0"`, `"1"`, `"X"` (unknown) or `"Z"` (nothing is
  driving the net). `probe()` adds the net name and the
  [strength](simulation.md#levels-and-strengths).
- **Under the board of an [ESP32](esp32.md#the-part)** and its antenna a hole
  takes the end of a wire and nothing else. `connect` goes there only where a
  pin's strip has no hole in the open; `wire("C5", "T-5")` goes where it is
  told.

## Methods

| | |
|---|---|
| Project | `new` `save` `load`; `hb.load(path)` opens a file in a new session |
| Edit | `place` `wire` `connect` `update` `remove` `undo` `redo` `define_chip` |
| Stimulus | `drive` `undrive` `clock` `press` `release` `set_switch` |
| Time | `step` `settle` `reset`; properties `time`, `time_ps` |
| Look | `read` `probe` `state` `part` `lit` `diagnostics` `netlist` `library` `layout` `pcb` |
| Waveforms | `watch` `unwatch` `trace` `vcd` |
| [Computers](computers.md#from-a-script), [a Raspberry Pi](raspberry-pi.md#from-a-script), [an ESP32](esp32.md#from-a-script) | `flash` `console` `type` `expect` `screen` `set_dir` |
| Anything else | `command(cmd, **args)` sends a raw [protocol command](protocol.md) |

`press()` and `release()` hold a push button and let it go; with
`button="en"` or `button="boot"` it is one of the two on the board of an
ESP32.

`watch()` records a net. `trace()` returns the changes as
`{name: [(time_ps, level), ...]}`, and `vcd()` writes them for GTKWave or
Surfer.

`pcb()` returns the circuit as a [circuit board](pcb.md), placed and routed:

```python
import highball as hb

s = hb.Session()
s.place("power", vcc="T+1", gnd="T-1")
s.place("resistor", a="T+5", b="A10", ohms=330)
s.place("led", anode="E10", cathode="T-10")
board = s.pcb()
print(board["width"], "x", board["height"], "mm,", board["stats"]["track_length"], "mm of track")
assert board["unrouted"] == []            # every connection found a way
for track in board["tracks"]:
    print(track["net"], track["layer"], track["points"])
```

## Working on the board in the browser

`attach` gives the same API on the session a running `highball serve` is
showing:

```python
s = hb.attach("http://127.0.0.1:7878")
s.pause()                # stop the real-time clock: exact, repeatable timing
s.place("led", anode="A1", cathode="A2")   # appears on screen as you run this
```

The server normally advances time on its own. `pause()` stops that, so that
time moves only with `step()` and `settle()`, as it does in-process;
`run(speed=...)` starts it again.
