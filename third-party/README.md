# Third-party source

Source that is not highball's own, kept here so that highball builds what
it needs without anything being installed first.

| Directory | What it is | Where it is from | License |
|---|---|---|---|
| `spike/` | Spike, the RISC-V ISA simulator: the processor of highball's [computer modules](../docs/computers.md) | <https://github.com/riscv-software-src/riscv-isa-sim> | BSD 3-clause, `spike/LICENSE` |
| `spike/berkeley-softfloat-3/` | Berkeley SoftFloat, which Spike computes floating point with (a git submodule of Spike, upstream) | <https://github.com/ucb-bar/berkeley-softfloat-3> | BSD 3-clause, `spike/berkeley-softfloat-3/COPYING.txt` |

Both are the upstream trees as they are, nothing added, removed or
changed. [`SPIKE_VERSION`](SPIKE_VERSION) says which commits.

They are copies and not git submodules because this repository names its
objects with SHA-256 and those two with SHA-1, and git does not let a
repository of the one kind hold a submodule of the other.

## How it is used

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

## Updating

```sh
third-party/update-spike.sh COMMIT
```

replaces `spike/` with that commit of Spike and the soft-float commit it
names, and stages the result. The piece that joins Spike to the board
(`crates/highball-cosim/spike/bridge.cc`) is written against Spike's
plugin interface, which is not a stable one: build, and run the tests with
no `HIGHBALL_SPIKE` set, before committing.
