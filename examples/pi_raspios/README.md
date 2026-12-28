# pi_raspios: Raspberry Pi OS on the breadboard

The system a real Raspberry Pi runs, as it is downloaded: its own kernel,
its own device tree, and the image of its SD card for the Pi to start from.
Nothing in it knows that the LED and the switch it works are on a simulated
board. `pinctrl`, the system's tool for the pins, lights the LED on
`GPIO17` and reads the switch on `GPIO27`; so does a Python program with
gpiozero, which waits for the switch as it would for a real one.

A new Raspberry Pi OS has no user yet: on a real Pi it asks for one, at
the keyboard. This Pi has no keyboard of its own, so the project boots the
system with a root shell on its serial port, which is the console. The
Pi's own display shows the system starting up.

## What it takes

Two things, the second of which has to be done by hand, once.

1. QEMU, which is built along with highball where it can be: see
   [A Raspberry Pi](../../docs/raspberry-pi.md#what-it-takes).

2. **Raspberry Pi OS itself**, which is neither kept in the repository nor
   built here: it is fetched.

   ```sh
   python3 examples/pi_raspios/fetch.py
   ```

   downloads the 64-bit Lite release of 24 December 2026 from
   downloads.raspberrypi.com (530 MB), checks it against the checksum
   published with it, unpacks it, and copies the kernel, the device tree
   and the first file system off its boot partition. It takes Python and
   nothing else, a few minutes with the download, and 3 GB in
   `examples/pi_raspios/image/` when it is done (4 GB while it works).

   `python3 examples/pi_raspios/fetch.py FILE.img.xz` takes the release
   from a file that has been downloaded already.

Until that has been done, the project opens and the Pi says, in the
diagnostics, which file it did not find.

## Running it

```sh
python3 examples/pi_raspios/fetch.py                                 # first, once: fetch the system
uv run python examples/pi_raspios/pi_raspios.py                      # try it
uv run python examples/pi_raspios/pi_raspios.py --save board.json    # also save the project
uv run python examples/pi_raspios/pi_raspios.py --picture pi.png     # save what its display shows
highball serve examples/pi_raspios/pi_raspios.json                   # see it in the browser
```

(From the top of the repository; `highball` is the built program: see
[Running an example](../README.md#running-an-example).)

It takes its time. The shell is there six seconds of the Pi's time after
power on, which is half a minute of real time; the system has finished
starting after twenty-three, which is a minute and a half. The shell can be
used from the moment it is there.

In the browser, press `2` to have the console beside the board, wait for
`root@raspberrypi:/#`, click the console and type:

```sh
pinctrl set 17 op dh        # GPIO17 an output, driving high: the LED lights
pinctrl set 17 op dl
python3 -c "from gpiozero import LED, Button; from signal import pause; led = LED(17); b = Button(27); b.when_pressed = led.on; b.when_released = led.off; pause()"
```

and, with the last one running, switch to **Interact** and work the switch:
the LED follows it. `Ctrl+C` ends the program, and `poweroff` switches the
Pi off.

## What is different from a real Pi

- **Every start is the first.** The card is not written to: what the system
  writes lasts until the Pi stops. So it sets itself up again each time,
  and nothing that is installed or changed is kept.
- **One processor core** of the four, and about a quarter of real time
  while the system is busy.
- **No network**, no USB, no sound, and no desktop: this is the Lite
  release, and the one with a desktop wants a graphics processor that the
  Pi in QEMU has not got.
- **The command line is the project's**, not the card's: `cmdline.txt` and
  `config.txt` on the card are not read, because nothing here plays the
  part of a Pi's boot firmware. The project's command line is the card's
  own with three changes: the root shell on the serial port in place of a
  login there, and the two things left out that would wait for what this
  Pi has not got, the question about a first user and the network.

[A Raspberry Pi](../../docs/raspberry-pi.md#raspberry-pi-os) has more, and
how to use another release.

## What is here

| File | |
|---|---|
| [`pi_raspios.py`](pi_raspios.py) | Builds the circuit, waits for the shell, and works the board from it: `pinctrl`, a gpiozero program that waits for the switch, the display, and switching off |
| [`pi_raspios.json`](pi_raspios.json) | The same circuit, as a saved project. It names what `fetch.py` leaves in `image/`, and has the command line the system is booted with |
| [`fetch.py`](fetch.py) | Fetches Raspberry Pi OS into `image/` |
