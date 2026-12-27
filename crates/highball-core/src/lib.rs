//! highball-core: the breadboard model, the netlist compiler and the digital
//! simulation engine.
//!
//! This crate is a pure library: no I/O, no threads, no wall clock. Every
//! front end (the server and its browser UI, the Python package, tests)
//! drives it through one door, [`Session::execute`], which takes a JSON
//! command and returns a JSON result. That keeps them equals: anything the
//! UI can do, a script or an agent can do too.
//!
//! The layers, bottom up:
//!
//! * [`logic`], [`time`]: signal values with strength; picosecond time.
//! * [`board`]: breadboard geometry and which holes are joined.
//! * [`expr`], [`chip`]: declarative chip specs and the built-in library.
//! * [`project`]: the saved document (parts in holes) and its rules.
//! * [`netlist`]: project → nets and elements.
//! * [`sim`]: the event-driven engine, which only ever sees a netlist.
//! * [`pcb`]: a circuit board laid out from the same netlist.
//! * [`session`]: project + simulation + undo history behind the command
//!   protocol.

pub mod board;
pub mod chip;
pub mod error;
pub mod expr;
pub mod logic;
pub mod netlist;
pub mod pcb;
pub mod project;
pub mod session;
pub mod sim;
pub mod time;
mod util;
pub mod vcd;

pub use error::{Error, Result};
pub use session::Session;
