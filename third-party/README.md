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

All of them are what their makers publish, with nothing added, removed or
changed. [`SPIKE_VERSION`](SPIKE_VERSION) and [`QEMU_VERSION`](QEMU_VERSION)
say which commits and which releases, with the checksums of what was
downloaded.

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
python3, pkg-config and the headers of glib and pixman, and several
minutes. Where it cannot be done, `cargo build` says so and builds the
rest: only a Raspberry Pi needs QEMU.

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
committing.
