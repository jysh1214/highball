# Third-party source

Source that is not highball's own, kept here so that highball builds the
simulators it runs computers in by itself: nothing of them has to be
installed first, or downloaded.

| Directory | What it is | Where it is from | License |
|---|---|---|---|
| `spike/` | Spike, the RISC-V ISA simulator: the processor of highball's [computer modules](../docs/computers.md) | <https://github.com/riscv-software-src/riscv-isa-sim> | BSD 3-clause, `spike/LICENSE` |
| `spike/berkeley-softfloat-3/` | Berkeley SoftFloat, which Spike computes floating point with (a git submodule of Spike, upstream) | <https://github.com/ucb-bar/berkeley-softfloat-3> | BSD 3-clause, `spike/berkeley-softfloat-3/COPYING.txt` |
| `qemu/` | QEMU, the machine emulator: what a [Raspberry Pi](../docs/raspberry-pi.md) on the board runs in | <https://download.qemu.org/>, the release as a tarball | GNU GPL version 2, `qemu/COPYING` and `qemu/LICENSE`. Under `qemu/roms/`, firmware of other projects, each under a license of its own |
| `dtc/` | The device tree compiler and its library, which QEMU is built with and its release does not carry | <https://gitlab.com/qemu-project/dtc> | The compiler GNU GPL version 2 or later, the library that or BSD 2-clause: `dtc/README.license` |
| `python-wheels/` | setuptools and wheel, two Python packages that QEMU's configure wants at hand | <https://pypi.org/> | MIT |
| `qemu-esp32/` | Espressif's QEMU, which is QEMU 9.2.2 with Espressif's chips added to it: what an ESP32 on the board runs in | <https://github.com/espressif/qemu>, one commit of it | GNU GPL version 2, `qemu-esp32/COPYING` and `qemu-esp32/LICENSE`. Under `qemu-esp32/pc-bios/`, firmware of other projects, each under a license of its own; of the ESP32's ROM among it, see [below](#espressifs-qemu) |

All of them are what their makers publish, with nothing added, removed or
changed. [`SPIKE_VERSION`](SPIKE_VERSION), [`QEMU_VERSION`](QEMU_VERSION)
and [`QEMU_ESP32_VERSION`](QEMU_ESP32_VERSION) say which commits and which
releases, with the checksums of what was downloaded.

They are copies and not git submodules because this repository names its
objects with SHA-256 and those with SHA-1, and git does not let a
repository of the one kind hold a submodule of the other.

## Spike

`cargo build` (and so `uv sync`) builds Spike from here the first time, into
`target/spike`, which takes make, a C++ compiler and a minute or a few. It
is done by [`crates/highball-cosim/build.rs`](../crates/highball-cosim/build.rs),
and not done again until this source changes.

- `HIGHBALL_BUILD_SPIKE=0` at build time leaves Spike out. Put it in
  `.cargo/config.toml` to say it once:

  ```toml
  [env]
  HIGHBALL_BUILD_SPIKE = "0"
  ```

- `HIGHBALL_SPIKE=/path/to/spike` at run time uses a Spike of your own, in
  preference to this one. It has to have its headers installed next to it,
  as `make install` does.

More in [docs/computers.md](../docs/computers.md#what-it-takes).

## QEMU

`qemu/` is by far the most of what is here: close to a gigabyte in 63,000
files, most of it under `qemu/roms/`, the source of firmware for other
machines, which highball's build never looks at. It is all there because
it is the release as it is. (To the last file, though not to the last
directory: git keeps no empty ones, and eighteen of them, under
`qemu/roms/edk2`, are not here.) It makes a clone of this repository about
220 MB.

The same build script builds QEMU, the first time and when something of it
has changed, through [`build-qemu.sh`](build-qemu.sh): its 64-bit Arm
system emulator and nothing else, into
`target/qemu/bin/qemu-system-aarch64`. That takes a C compiler, ninja,
python3 (3.12 or newer) with its venv module, pkg-config and the headers of
glib and pixman, and several minutes. Where it cannot be done, `cargo build`
says so and builds the rest: only a Raspberry Pi needs QEMU.

What is built is QEMU with one file of highball's added to it, the device
that joins a Pi to the board
([`crates/highball-cosim/qemu/bridge.c`](../crates/highball-cosim/qemu/bridge.c),
as `hw/misc/highball.c`, and one line that names it in
`hw/misc/meson.build`). Not here, though: QEMU's build writes into its own
source tree as it is, so the script builds on a copy, in
`target/qemu-build`, and `qemu/` stays as it was released. The copy leaves
out `roms/`, and has `dtc/` and `python-wheels/` put where QEMU's build
would otherwise download them to: nothing is fetched while it is built.

- `HIGHBALL_BUILD_QEMU=0` at build time leaves QEMU out, in
  `.cargo/config.toml` to say it once, as above.
- `HIGHBALL_QEMU=/path/to/qemu-system-aarch64` at run time uses a QEMU
  built elsewhere, which has to have the bridge in it.
- `third-party/build-qemu.sh` builds it by hand: when the build could not,
  and what it lacked has been installed since.

QEMU is under the GNU General Public License, version 2. `bridge.c` is
built into it and only ever runs as part of it; highball itself starts
that QEMU as a program of its own and talks to it over a socket.

QEMU's release has in it files that tell AI coding agents how to go about
working on QEMU (`qemu/AGENTS.md`, `qemu/.claude/`, `qemu/.gemini/`, and
two more under `qemu/roms/`). They are part of the release, and they are
about QEMU's own development, not about highball.

More in [docs/raspberry-pi.md](../docs/raspberry-pi.md#what-it-takes).

## Espressif's QEMU

The QEMU above has no ESP32 in it. Espressif keep a QEMU of their own that
has: QEMU 9.2.2 with machines for their chips added, among them `esp32`.
`qemu-esp32/` is one commit of it, its tree as `git archive` gives it:
145 MB in 10,600 files. It makes a clone of this repository some 40 MB
bigger (two files in five are ones that the QEMU above has too, byte for
byte, and git keeps those once). To the last file here as well, and not
to the last directory: the tree has fifteen empty ones, the places of its
git submodules, which are the firmware of other machines under
`qemu-esp32/roms/` and one thing more under `qemu-esp32/tests/`.

The same build script builds it, the first time and when something of it
has changed, through [`build-qemu-esp32.sh`](build-qemu-esp32.sh): the
Xtensa system emulator and nothing else, into
`target/qemu-esp32/bin/qemu-system-xtensa`, with the ESP32's ROM beside
it in `target/qemu-esp32/share/qemu/`, where that program looks for it.
That takes a C compiler, ninja, python3 (3.8 or newer) with its venv
module, pkg-config, patch and the headers of glib and libgcrypt, and a few
minutes. Where it cannot be done, `cargo build` says so and builds the
rest: only an ESP32 needs it.

What is built is that QEMU with what is in
[`crates/highball-cosim/qemu/esp32/`](../crates/highball-cosim/qemu/esp32/)
added to it. One file, `bridge.c`, is the device that joins an ESP32 to
the board (as `hw/xtensa/highball.c`, and one line that names it in
`hw/xtensa/meson.build`). The patches beside it (`*.patch`, applied in
the order of their names) change QEMU itself where a device cannot. Each
says at its top what it does and why. In short, by their numbers:

1. Each slice of the machine's time belongs to one of its two processors,
   so that the two take turns the same way on every run.
2. What firmware has written to its flash is there when it reads the
   flash through its cache.
3. QEMU does not print a line for every mistake that firmware makes with
   the serial port, I2C, RSA and a few more devices.
4. A read of the flash on four lines (quad I/O) begins at the byte that
   was asked for at 80 MHz as well.
5. What an SPI controller sends and receives beyond the 64 bytes of its
   buffer goes round in the buffer, and not on into QEMU's memory. What
   comes back while something is sent is what the bus has.
6. A sector or a block of the flash is erased from where it begins, and
   not from the address that was given, which could be any within it.
7. Numbers that firmware writes to registers of I2C, RSA, AES, the
   encryption of the flash and the clocks lead no further than the tables
   and buffers that they are for.
8. Four writes that a chip gets over no longer end QEMU or keep it busy
   for ever: one to the random number generator, RSA with a modulus of 0,
   a watchdog whose clock or whose stages take no time, and a list
   without end for the controller of SD cards.
9. An alarm that is set for a moment already passed comes at once, as in
   the chip, and turns itself off; and the two old timers of the chip
   (FRC) count as fast as they are told to.

Not here, though: as above, the script builds on a copy, in
`target/qemu-esp32-build`, and `qemu-esp32/` stays as it was published.
The copy also has put into it three libraries that QEMU's build would
otherwise download, which a release of QEMU carries with it and a commit
does not. They are taken from `qemu/subprojects/`, where the release
above has them at the very revisions that this QEMU asks for; the script
looks, and stops if the two ever differ. Nothing is fetched while it is
built.

Beside the program the script leaves a file, `qemu-system-xtensa.made-from`,
that says which source, which patches and which bridge it was made from.
When those are not the ones that are here, the script takes the program
away before it does anything else. So where a new one cannot be built, an
ESP32 has no QEMU, and highball says so: it does not run in the old one.

- `HIGHBALL_BUILD_QEMU_ESP32=0` at build time leaves it out, in
  `.cargo/config.toml` to say it once, as above. One that was built before
  is then left where it is and goes on being used, whatever it lacks.
- `HIGHBALL_QEMU_ESP32=/path/to/qemu-system-xtensa` at run time uses one
  built elsewhere, which has to have the bridge and the patches in it.
- `third-party/build-qemu-esp32.sh` builds it by hand: when the build
  could not, and what it lacked has been installed since; and when a patch
  or `bridge.c` has been put here with the time that it had elsewhere (`cp
  -p`, `rsync -a`, an archive). cargo goes by the times of files and does
  not notice that; the script goes by what is in them.

Espressif's QEMU is under the GNU General Public License, version 2, as
QEMU is. `bridge.c` and the patches are built into it and only ever run
as part of it; highball itself starts that QEMU as a program of its own
and talks to it over a socket. The patches quote the lines of QEMU that they
change, and are under QEMU's license, though they are not in this directory.
That is why the package of `highball-cosim` leaves out all that is in its
`qemu/`.

Two files of the tree are the ROM that is in an ESP32, one for each of
its processors, which the machine loads to start from:
`qemu-esp32/pc-bios/esp32-v3-rom.bin` and `esp32-v3-rom-app.bin`. The
tree does not say where they are from or under what terms. This much can
be checked. Espressif publish the ROMs of their chips as ELF files in
<https://github.com/espressif/esp-rom-elfs>, and wherever
`esp32_rev300_rom.elf` there (release 20260528) puts bytes at the ROM's
addresses, the first of the two files has the same bytes: 445,061 of
them, and 10,661 more that the ELF file does not cover. The second is the
first with 102 bytes changed. That repository says of its ELF files that
they may be used under the Apache License 2.0, and of the ROM that its
source is not published. Whether that permission reaches these two files
as they are in this tree is said neither there nor in the tree. They are
kept unchanged, as part of it, and the build copies them next to the
program it makes.

## Updating

```sh
third-party/update-spike.sh COMMIT
```

replaces `spike/` with that commit of Spike and the soft-float commit it
names, and stages the result. The piece that joins Spike to the board
(`crates/highball-cosim/spike/bridge.cc`) is written against Spike's
plugin interface, which is not a stable one: build, and run the tests with
no `HIGHBALL_SPIKE` set, before committing.

```sh
third-party/update-qemu.sh VERSION SHA256
```

replaces `qemu/` with that release of QEMU (the tarball of that checksum
and no other), `dtc/` with the commit of it that the release names, and
`python-wheels/` with the two packages, and stages the result. `bridge.c`
is written against QEMU's insides, which change from one release to the
next: build, and run the tests with no `HIGHBALL_QEMU` set, before
committing. And build Espressif's QEMU again: three libraries that it is
built with are taken from `qemu/subprojects/`, and its build script stops
if a new release has them at other revisions than it asks for.

```sh
third-party/update-qemu-esp32.sh COMMIT
```

replaces `qemu-esp32/` with that commit of Espressif's QEMU, checked
against the commit file by file, and stages the result. Its `bridge.c` is
written against that QEMU's insides and the patches against its very
lines, and both change from one commit to the next. So run
`third-party/build-qemu-esp32.sh` by hand first. It stops at a patch that
does not apply, and names each that does, but at other lines than it says:
look at what became of those. Then build, and run the tests with no
`HIGHBALL_QEMU_ESP32` set, before committing.
