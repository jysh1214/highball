# esp32_idf: a program built with ESP-IDF

[ESP-IDF](https://github.com/espressif/esp-idf) is Espressif's own kit for
writing firmware for its chips: the FreeRTOS kernel, on both processors of
an ESP32, and drivers for what is on the chip. The program here,
[`firmware/main/main.c`](firmware/main/main.c), is written on top of that
and knows nothing of highball.

- A task on the second processor blinks the LED on `GPIO2`, twice a second.
- The presses of the button on `GPIO4` are counted by the pin's interrupt.
- A line that is typed at the console comes back.
- How many times the program has started is kept in the flash, so the EN
  button does not set it back.

The circuit is that of [`esp32_blink`](../esp32_blink/), on the same pins.

## What it takes

Two things, the second of which has to be done by hand, once.

1. Espressif's QEMU, which is built along with highball where it can be:
   see [An ESP32](../../docs/esp32.md#what-it-takes).

2. **The firmware**, which is built from source and not kept in the
   repository: 4 MB of flash, and most of what is in it is ESP-IDF.

   ```sh
   examples/esp32_idf/firmware/build.sh
   ```

   It needs ESP-IDF v6.1.1 set up for the ESP32, with cmake and ninja, and
   python3. The comment at the top of [`build.sh`](firmware/build.sh) has the
   commands that set it up (2 GB, a few minutes). It is taken from
   `~/modules/esp-idf/6.1.1`, or from where `IDF_PATH` says. With that in
   place the build takes ten seconds on a fast machine, and downloads
   nothing.

   The result is `flash.bin` in `firmware/`, where the project names it: the
   whole flash of the ESP32, with ESP-IDF's bootloader, the table of
   partitions and the program in it. What else a build makes is in
   `firmware/build/` (85 MB), which can be deleted afterwards.

Until that has been done, the project opens and the ESP32 says, in the
diagnostics, which file it did not find.

## Running it

```sh
examples/esp32_idf/firmware/build.sh                               # first, once: build the firmware
uv run python examples/esp32_idf/esp32_idf.py                      # try it
uv run python examples/esp32_idf/esp32_idf.py --save board.json    # also save the project
highball serve examples/esp32_idf/esp32_idf.json                   # see it in the browser
```

(From the top of the repository; `highball` is the built program: see
[Running an example](../README.md#running-an-example).)

The program is running a third of a second of the ESP32's time after a
start, which is some two seconds of real time. The script has it start
twice, and is done in some five seconds.

In the browser, open the console (double-click the ESP32, or press `2` to
have it beside the board). Then:

- Switch to **Interact** and press the button: `press 1`. A press has to
  last thirty milliseconds to count, which is what the program gives the
  contacts of a real button to come to rest.
- Click the console, type a line and press Enter: it comes back. Nothing
  shows before that, since the program sends nothing back until it has the
  whole line.
- Press **EN** on the ESP32's own board. The program starts from the
  beginning, and says `idf: start 2`. When the project is opened again it is
  1 again: the ESP32 has a copy of `flash.bin` for its flash, made anew then.

[ESP-IDF](../../docs/esp32.md#esp-idf) says how to have a project of your own
run here.

## What is here

| File | |
|---|---|
| [`esp32_idf.py`](esp32_idf.py) | Builds the circuit and watches the LED, presses the button, types a line, presses EN, and flashes the ESP32 anew |
| [`esp32_idf.json`](esp32_idf.json) | The same circuit, as a saved project. It names the firmware as `firmware/flash.bin` |
| [`firmware/main/main.c`](firmware/main/main.c) | The program |
| [`firmware/build.sh`](firmware/build.sh) | Builds it with ESP-IDF, and puts the whole flash into one file |
| [`firmware/sdkconfig.defaults`](firmware/sdkconfig.defaults) | The settings of ESP-IDF that differ from its own |
| `firmware/CMakeLists.txt`, `firmware/main/CMakeLists.txt` | What makes it a project of ESP-IDF's |
