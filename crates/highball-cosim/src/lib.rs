//! highball-cosim: the processors of the computers on highball's board.
//!
//! `highball-core` simulates the board, and knows a computer only as pins
//! that drive whatever they are told to. This crate does the telling: for
//! every computer that has power and firmware it runs a machine in a
//! simulator, in step with the board. There are three kinds of computer,
//! and a simulator for each:
//!
//! * A computer module is a RISC-V machine in
//!   [Spike](https://github.com/riscv-software-src/riscv-isa-sim), with a
//!   plugin of ours loaded into it: [`spike`].
//! * A Raspberry Pi is the one that [QEMU](https://www.qemu.org) has, with
//!   a device of ours built into that QEMU: [`qemu`].
//! * An ESP32 is the one that Espressif's QEMU has, with a device of ours
//!   and a few changes built into that: [`esp32`], and [`qemu`] for the
//!   conversation with it, which is the Pi's.
//!
//! [`Host`] wraps a [`Session`](highball_core::Session) and speaks the same
//! command protocol, with commands of its own for what a computer prints,
//! what is typed at it and what it shows (`console`, `type`, `screen`). A
//! front end that uses a `Host` where it used a `Session` gets computers
//! that run; with no computer on the board, a `Host` is just the session.
//!
//! # Time
//!
//! A machine's time is cut into slices of 5 µs, counted from its start,
//! and a slice is the grain of everything that a machine has to do with
//! its board:
//!
//! * A machine's pins are read when a slice starts, and hold that reading
//!   for the whole slice.
//! * What a machine does to its pins during a slice appears on the board
//!   during that same slice.
//!
//! Spike takes 5000 instructions for a slice, a nanosecond each by its own
//! reckoning, and says in which order its pins changed and not when: the
//! changes are spread evenly over the 5 µs. A QEMU says of every change at
//! which nanosecond of the machine's time it happened, and the board has
//! it then: an instruction is a nanosecond of a Pi's time, and four of an
//! ESP32's, whose two processors have the slices in turn.
//!
//! So a program that sets a pin and reads back what the board made of it
//! has to wait 5 µs in between, as it would for any pin with a synchroniser
//! behind it. Both rules are about simulated time only: the board and the
//! machines are deterministic, each alone and together.
//!
//! The crate lives outside the core because it does what the core must not:
//! it starts processes and reads files.

pub mod esp32;
mod fdt;
mod host;
pub mod machine;
pub mod qemu;
pub mod spike;

pub use host::{Advance, Frame, Host};
