# esp32_micropython: MicroPython on the breadboard

MicroPython as its makers publish it for an ESP32: the file that goes into
the flash of a real board goes into the one here. Its prompt is on the
serial port, which is the console. The circuit is that of
[`esp32_blink`](../esp32_blink/), an LED on `GPIO2` and a button on `GPIO4`,
and Python works both with `machine.Pin`.

[`main.py`](main.py) is a program for it. It blinks the LED twice a second
by a timer and counts the presses of the button by an interrupt, and leaves
the prompt free to be typed at. The script types it at that prompt, and
then writes it to the ESP32's flash and presses the ESP32's EN button: a
`main.py` in the flash runs by itself at every start.

## What it takes

Two things, the second of which has to be done by hand, once.

1. Espressif's QEMU, which is built along with highball where it can be:
   see [An ESP32](../../docs/esp32.md#what-it-takes).

2. **MicroPython itself**, which is neither kept in the repository nor
   built here: it is fetched.

   ```sh
   python3 examples/esp32_micropython/fetch.py
   ```

   downloads release v1.29.0 for a plain ESP32 board (`ESP32_GENERIC`,
   1.8 MB) from micropython.org, checks it, and leaves it in
   `examples/esp32_micropython/image/`. It takes Python and nothing else,
   and a few seconds.

   `python3 examples/esp32_micropython/fetch.py FILE.bin` takes the release
   from a file that has been downloaded already.

Until that has been done, the project opens and the ESP32 says, in the
diagnostics, which file it did not find.

## Running it

```sh
python3 examples/esp32_micropython/fetch.py                                        # first, once: fetch MicroPython
uv run python examples/esp32_micropython/esp32_micropython.py                      # try it
uv run python examples/esp32_micropython/esp32_micropython.py --save board.json    # also save the project
highball serve examples/esp32_micropython/esp32_micropython.json                   # see it in the browser
```

(From the top of the repository; `highball` is the built program: see
[Running an example](../README.md#running-an-example).)

MicroPython is at its prompt half a second of the ESP32's time after a
start, which is two or three seconds of real time. What is typed before
that is lost. The script has it start twice, and is done in some six
seconds.

In the browser, open the console (double-click the ESP32, or press `2` to
have it beside the board), wait for `>>> `, click it and type:

```python
from machine import Pin
led = Pin(2, Pin.OUT)
led.on()                                              # the LED lights
led.off()
button = Pin(4, Pin.IN, Pin.PULL_UP)
button.irq(lambda pin: led.value(not pin.value()))    # from here on it is lit while the button is held
```

Then switch to **Interact** and hold the button. (`<IRQ>` is what the last
line gives back, which the prompt shows as Python's does.)

A program of several lines goes in as one piece, in MicroPython's paste
mode. `Ctrl+E` begins it; paste the text of `main.py`; `Ctrl+D` ends it, and
the program runs: the LED blinks, and every press of the button prints a
line. The prompt is there again, and `blink.deinit()` stops the blinking.

To keep the program, write it to the flash in the same way: `Ctrl+E`, type
`with open("main.py", "w") as f: f.write("""`, paste the text, type `""")`,
`Ctrl+D`. Then press **EN** on the ESP32's board, and the LED blinks with
nothing typed. What is in the flash lasts until the project is opened again,
which starts from the file that was fetched.

## What it cannot do here

Only the levels of the pins reach the board, and MicroPython is not told
that the rest is missing. `PWM`, `DAC` and `UART(1)` do nothing, without an
error. `ADC` hangs, and a watchdog resets the chip a second later. `I2C`
finds a device that is not on the board. `SPI`, `TouchPad` and `neopixel`
hang until EN is pressed. There is no radio:
`network.WLAN(network.STA_IF).active(True)` crashes MicroPython, which
starts again, and so does Bluetooth.
[What is not there](../../docs/esp32.md#what-is-not-there) has all of it.

`SoftI2C` and `SoftSPI` do reach the pins. They read right at 100 kHz or
less (`freq=100000`, `baudrate=100000`), which is less than they take by
themselves.

## What is here

| File | |
|---|---|
| [`esp32_micropython.py`](esp32_micropython.py) | Builds the circuit, waits for the prompt and types at it: some arithmetic, a pin, `main.py` in paste mode, and `main.py` into the flash. Then it presses EN and watches the program run by itself |
| [`esp32_micropython.json`](esp32_micropython.json) | The same circuit, as a saved project. It names what `fetch.py` leaves in `image/` |
| [`main.py`](main.py) | The program for MicroPython |
| [`fetch.py`](fetch.py) | Fetches MicroPython into `image/` |
