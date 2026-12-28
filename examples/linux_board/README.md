# linux_board: Linux on the breadboard

The same computer module, flashed with an operating system: OpenSBI starts
a Linux kernel, which starts a small BusyBox system with a shell at the
console. The kernel works the pins with its ordinary GPIO driver, and the
screen shows the shell's session.

A script runs in the background ([`linux/demo`](linux/demo)): the LED on
`GP0` beats once a second, and the LED on `GP8` follows the switch on
`GP1`. At the shell, `gp 8 1` drives pin `GP8` high, `gp 1` reads `GP1`,
and `killall demo` stops the script, so that the pins are yours.

## What it takes

Two things, the second of which has to be done by hand, once.

1. The Spike RISC-V simulator, which is built along with highball: see
   [Computers](../../docs/computers.md#what-it-takes).

2. **The three files Linux boots from**, which are built from source and
   not kept in the repository:

   ```sh
   examples/linux_board/linux/build.sh
   ```

   It needs a RISC-V Linux cross toolchain (`riscv64-unknown-linux-gnu-gcc`
   on the `PATH`, or `CROSS_COMPILE=` your toolchain's prefix), make, curl,
   and what a kernel build always needs: flex, bison, bc, perl. It
   downloads about 160 MB of sources (Linux, BusyBox, OpenSBI) and takes a
   few minutes.

   The result is `fw_jump.elf`, `Image` and `rootfs.cpio` in `linux/`,
   where the project names them. The sources are unpacked and built in
   `linux/build/` (2 GB), which can be deleted afterwards.

Until that has been done, the project opens and the computer says, in the
diagnostics, which file it did not find.

## Running it

```sh
examples/linux_board/linux/build.sh                                    # first, once: build what it boots from
uv run python examples/linux_board/linux_board.py                      # try it
uv run python examples/linux_board/linux_board.py --save board.json    # also save the project
uv run python examples/linux_board/linux_board.py --picture linux.png  # save what the screen shows
highball serve examples/linux_board/linux_board.json                   # see it in the browser
```

(From the top of the repository; `highball` is the built program: see
[Running an example](../README.md#running-an-example).)

In the browser, Linux is at its prompt a moment after the page opens.
Double-click the screen to open the console, click it and type: `gp 8 1`,
Enter. Switch to **Interact** and close `SW1`: the second LED follows it.

[Computers](../../docs/computers.md#linux) has more on the system that is
built.

## What is here

| File | |
|---|---|
| [`linux_board.py`](linux_board.py) | Builds the circuit, waits for the shell, and works the board from it: the beat, the switch, `gp` typed at the console |
| [`linux_board.json`](linux_board.json) | The same circuit, as a saved project. It names the three files as `linux/fw_jump.elf`, `linux/Image` and `linux/rootfs.cpio` |
| [`linux/build.sh`](linux/build.sh) | Builds those three files |
| [`linux/kernel.config`](linux/kernel.config) | What the kernel is built with: only what the module has |
| `linux/init`, `session`, `motd`, `gp`, `demo` | What goes into the root file system beside BusyBox: how it starts, the shell's session, the `gp` command, and the script that works the LEDs |
