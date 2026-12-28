# pi_linux: Linux on a Raspberry Pi

The Raspberry Pi starts a Linux kernel, which starts a small BusyBox system
with a shell at the console. The kernel is Linux's own for a Pi, cut down
to what is used; it works the pins with its ordinary driver
(pinctrl-bcm2835), pulls and interrupts included, and the Pi's own display
shows the shell's session.

At the shell, `gp 17 1` drives `GPIO17` high and lights the LED, `gp 27`
reads `GPIO27`, which has a switch to ground, `gp 27 up` turns on that
pin's pull-up, and `gp 27 irq` has its edges counted in `/proc/interrupts`.

This is a system built here, small, and at its prompt a tenth of a second
after power on. [`pi_raspios`](../pi_raspios/) is the system a real Pi
runs.

## What it takes

Two things, the second of which has to be done by hand, once.

1. QEMU, which is built along with highball where it can be: see
   [A Raspberry Pi](../../docs/raspberry-pi.md#what-it-takes).

2. **The three files Linux boots from**, which are built from source and
   not kept in the repository:

   ```sh
   examples/pi_linux/linux/build.sh
   ```

   It needs an AArch64 Linux cross toolchain (`aarch64-linux-gcc` on the
   `PATH`, or `CROSS_COMPILE=` your toolchain's prefix), make, curl, and
   what a kernel build always needs: flex, bison, bc, perl. It downloads
   about 160 MB of sources (Linux, BusyBox) and takes a few minutes.

   The result is `Image`, `pi4.dtb` and `rootfs.cpio` in `linux/`, where the
   project names them. The sources are unpacked and built in `linux/build/`
   (2 GB), which can be deleted afterwards.

Until that has been done, the project opens and the Pi says, in the
diagnostics, which file it did not find.

## Running it

```sh
examples/pi_linux/linux/build.sh                                 # first, once: build what it boots from
uv run python examples/pi_linux/pi_linux.py                      # try it
uv run python examples/pi_linux/pi_linux.py --save board.json    # also save the project
uv run python examples/pi_linux/pi_linux.py --picture pi.png     # save what its display shows
highball serve examples/pi_linux/pi_linux.json                   # see it in the browser
```

(From the top of the repository; `highball` is the built program: see
[Running an example](../README.md#running-an-example).)

In the browser, double-click the Pi to open the console, click it and type:
`gp 17 1`, Enter. The console shows the Pi's own display above what its
serial port prints.

[A Raspberry Pi](../../docs/raspberry-pi.md#linux) has more on the system
that is built.

## What is here

| File | |
|---|---|
| [`pi_linux.py`](pi_linux.py) | Builds the circuit, waits for the shell, and works the board from it: the LED, the switch with its pull-up, its interrupts, the display, and switching off |
| [`pi_linux.json`](pi_linux.json) | The same circuit, as a saved project. It names the three files as `linux/Image`, `linux/pi4.dtb` and `linux/rootfs.cpio` |
| [`linux/build.sh`](linux/build.sh) | Builds those three files |
| [`linux/kernel.config`](linux/kernel.config) | What the kernel is built with, on top of nothing at all |
| [`linux/highball-pi4.dts`](linux/highball-pi4.dts) | The device tree: the Pi 4's as Linux has it, with the display added |
| `linux/init`, `session`, `motd`, `gp` | What goes into the root file system beside BusyBox: how it starts, the shell's session, and the `gp` command |
