//! highball-cosim: the processors of highball's computer modules.
//!
//! `highball-core` simulates the board, and knows a computer module only as
//! twenty pins that drive whatever they are told to. This crate does the
//! telling: for every computer that has power and firmware it runs a RISC-V
//! machine in [Spike](https://github.com/riscv-software-src/riscv-isa-sim),
//! in step with the board.
//!
//! [`Host`] wraps a [`Session`] and speaks the same command protocol, with
//! two commands of its own (`console`, `screen`). A front end that uses a
//! `Host` where it used a `Session` gets computers that run; with no
//! computer on the board, a `Host` is just the session.
//!
//! # Time
//!
//! Spike runs in time slices of 5000 instructions, which by its own
//! reckoning of one nanosecond an instruction are 5 µs. That is the grain
//! of everything a machine has to do with its board:
//!
//! * A machine's pins are read when a slice starts, and hold that reading
//!   for the whole slice.
//! * What a machine does to its pins during a slice appears on the board
//!   during that same slice, in the order it was done, spread evenly over
//!   the 5 µs.
//!
//! So a program that sets a pin and reads back what the board made of it
//! has to wait 5 µs in between, as it would for any pin with a synchroniser
//! behind it. Both rules are about simulated time only: the board and the
//! machines are deterministic, each alone and together.
//!
//! The crate lives outside the core because it does what the core must not:
//! it starts processes and reads files.

mod fdt;
mod host;
pub mod machine;
pub mod qemu;
pub mod spike;

pub use host::{Advance, Frame, Host};
