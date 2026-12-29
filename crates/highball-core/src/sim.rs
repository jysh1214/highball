//! The simulation engine: event-driven, digital, strength-resolved.
//!
//! # Model
//!
//! * A net carries a [`Signal`]: a logic value and the strength it is driven
//!   with. Supplies beat chip outputs and signal drivers, which beat anything
//!   that arrives through a resistor.
//! * A closed switch joins its two nets outright. A resistor passes a level
//!   from a strongly driven net to an undriven one, but only weakly: that is
//!   what makes pull-ups, pull-downs and LED series resistors work.
//! * Chips read their input nets and schedule output changes after their
//!   propagation delay (inertial: a pulse shorter than the delay is
//!   swallowed). A chip whose power pins are not at solid 1 and 0 drives
//!   nothing.
//! * LEDs only watch: lit when the anode reads 1 and the cathode reads 0.
//! * A computer's pins drive whatever they are told to, from outside: the
//!   engine does not run its processor. It does decide whether the module
//!   has power, and takes its pins away the moment it has not; likewise
//!   whether a reset pin holds a computer in reset. A button on a computer's
//!   own board puts one of its pins at that board's ground while it is held.
//!   A screen only watches which computer's video output reaches it.
//!
//! What this deliberately does not model: voltages and currents. Two
//! resistors pulling a net in opposite directions give `X` and a diagnostic,
//! not a divider voltage.
//!
//! # Time
//!
//! Time is a number that moves only inside [`Sim::run_until`] and
//! [`Sim::settle`]. Everything else (driving a signal, pressing a button)
//! takes effect at the current instant. Events are ordered by time and then
//! by creation order, and nothing iterates over an unordered container, so a
//! run is exactly reproducible.

use std::cmp::{Ordering, Reverse};
use std::collections::{BTreeMap, BinaryHeap};
use std::sync::Arc;

use serde::Serialize;

use crate::chip::PinRole;
use crate::logic::{Signal, Strength, Value};
use crate::netlist::{Element, NetId, Netlist};
use crate::project::{
    COMPUTER_GND, COMPUTER_RST, COMPUTER_VCC, COMPUTER_VIDEO, ComputerKind, ESP32_EN,
    ESP32_UNCONNECTED, OwnButton,
};
use crate::time::Time;
use crate::util::UnionFind;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriverKind {
    /// Holds a constant level.
    Level,
    /// Square wave: low first, then high for `high` out of every `period`.
    Clock { period: Time, high: Time },
}

/// An external signal source clipped onto a net, e.g. by an agent.
#[derive(Clone, Debug)]
pub struct Driver {
    pub net: NetId,
    pub kind: DriverKind,
    /// The level it is driving right now.
    pub level: Value,
    /// Clocks only: when the level flips next.
    pub next_toggle: Time,
    generation: u64,
}

/// A recorded net: every change of the net's signal, with its time.
#[derive(Clone, Debug)]
pub struct Probe {
    pub name: String,
    /// Caller's handle for where the probe is attached (a hole, for boards).
    pub key: String,
    pub net: NetId,
    pub changes: Vec<(Time, Signal)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Error,
    Warning,
    Info,
}

/// Something wrong (or suspicious) about the circuit as it stands right now.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Diagnostic {
    pub severity: Severity,
    /// Stable identifier, such as `contention` or `led_overcurrent`: they
    /// are listed in docs/simulation.md, and those about computers and
    /// screens in docs/computers.md.
    pub code: &'static str,
    pub message: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub nets: Vec<String>,
}

/// Whether a computer is in a state to run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ComputerState {
    /// The module's power pins are at solid 1 and 0. (A Raspberry Pi and
    /// an ESP32 have a supply of their own: they always are.)
    pub powered: bool,
    /// Its reset pin is held low: the module's `RST`, an ESP32's `EN`.
    pub held: bool,
    /// How many times it has been switched off or put in reset. Whatever
    /// was running in an earlier epoch is gone.
    pub epoch: u64,
}

impl ComputerState {
    /// Powered and out of reset: the processor runs.
    pub fn on(&self) -> bool {
        self.powered && !self.held
    }
}

/// Result of advancing the simulation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Outcome {
    /// Events processed.
    pub events: u64,
    /// `run_until`: the target time was reached. `run_until_enable`: that,
    /// or what it stops at came first. `settle`: the circuit went quiet.
    /// False means the event budget or the deadline ran out first.
    pub complete: bool,
}

#[derive(Clone, Debug)]
enum Runtime {
    Chip {
        /// What each output drives right now.
        driven: Vec<Signal>,
        /// A scheduled change per output: (event sequence number, new signal).
        pending: Vec<Option<(u64, Signal)>>,
        powered: bool,
        /// The chip's memory: the value of each of its registers.
        state: Vec<Value>,
        /// What each pin read the last time the chip looked.
        seen: Vec<Value>,
        /// What each register's clock amounted to the last time it looked.
        clocks: Vec<Value>,
    },
    Switch {
        closed: bool,
    },
    Led {
        lit: bool,
        overcurrent: bool,
    },
    Display {
        /// Which segments are lit, in the order of `netlist::SEGMENTS`.
        lit: [bool; 8],
        overcurrent: bool,
    },
    Computer {
        state: ComputerState,
        /// What each pin is made to drive, by whoever runs the processor.
        drive: Vec<Signal>,
        /// Which of the buttons on its own board are held down, in the
        /// order of [`ComputerKind::buttons`].
        buttons: Vec<bool>,
    },
    Screen {
        powered: bool,
        /// The computer (an element index) whose picture it shows.
        source: Option<usize>,
    },
    Passive,
}

#[derive(Clone, Debug)]
enum EventKind {
    Output {
        element: usize,
        output: usize,
        signal: Signal,
    },
    Clock {
        key: Arc<str>,
        generation: u64,
    },
}

#[derive(Clone, Debug)]
struct Event {
    time: Time,
    /// Unique and increasing: breaks ties between simultaneous events.
    seq: u64,
    kind: EventKind,
}

impl PartialEq for Event {
    fn eq(&self, other: &Self) -> bool {
        self.seq == other.seq
    }
}

impl Eq for Event {}

impl Ord for Event {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.time, self.seq).cmp(&(other.time, other.seq))
    }
}

impl PartialOrd for Event {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Who is driving a net directly.
enum Source<'a> {
    Supply {
        part: &'a str,
        lead: &'static str,
    },
    Output {
        part: &'a str,
        number: usize,
        name: &'a str,
    },
    /// A button on a computer's own board, while it is held.
    Button {
        part: &'a str,
        label: &'static str,
    },
    Driver {
        key: &'a str,
    },
}

impl Source<'_> {
    fn label(&self) -> String {
        match self {
            Source::Supply { part, lead } => format!("{part}.{lead}"),
            Source::Output { part, number, name } => format!("{part}.{number} ({name})"),
            Source::Button { part, label } => format!("the {label} button of {part}"),
            Source::Driver { key } => format!("the signal driver at {key}"),
        }
    }

    fn part(&self) -> Option<&str> {
        match self {
            Source::Supply { part, .. }
            | Source::Output { part, .. }
            | Source::Button { part, .. } => Some(part),
            Source::Driver { .. } => None,
        }
    }
}

fn is_hard(signal: Signal) -> bool {
    signal.strength >= Strength::Strong
}

/// The outcome of combining every source in the circuit.
struct Resolution {
    /// Nets joined by closed switches.
    joined: UnionFind,
    /// Per joined group: what its direct sources add up to.
    direct: Vec<Signal>,
    /// Undriven groups joined to each other by resistors.
    soft: UnionFind,
    /// Per soft group: what reaches it through resistors.
    weak: Vec<Signal>,
}

impl Resolution {
    fn signal(&mut self, net: NetId) -> Signal {
        let root = self.joined.find(net);
        let direct = self.direct[root];
        if is_hard(direct) {
            direct
        } else {
            self.weak[self.soft.find(root)]
        }
    }
}

pub struct Sim {
    netlist: Netlist,
    runtime: Vec<Runtime>,
    /// Element id → index.
    index: BTreeMap<String, usize>,
    /// Net → chips that react when it changes.
    fanout: Vec<Vec<usize>>,
    signals: Vec<Signal>,
    time: Time,
    queue: BinaryHeap<Reverse<Event>>,
    seq: u64,
    /// Chip output changes still in flight.
    pending_outputs: usize,
    dirty: Vec<usize>,
    is_dirty: Vec<bool>,
    drivers: BTreeMap<Arc<str>, Driver>,
    probes: Vec<Probe>,
    /// Bumped whenever anything observable changes.
    changes: u64,
    /// Bumped whenever the enable pin of an ESP32 puts it in reset, and
    /// whenever it lets it go.
    enables: u64,
    events: u64,
    scratch: Vec<Value>,
}

impl Sim {
    pub fn new(netlist: Netlist) -> Sim {
        let mut sim = Sim {
            netlist: Netlist::default(),
            runtime: Vec::new(),
            index: BTreeMap::new(),
            fanout: Vec::new(),
            signals: Vec::new(),
            time: 0,
            queue: BinaryHeap::new(),
            seq: 0,
            pending_outputs: 0,
            dirty: Vec::new(),
            is_dirty: Vec::new(),
            drivers: BTreeMap::new(),
            probes: Vec::new(),
            changes: 0,
            enables: 0,
            events: 0,
            scratch: Vec::new(),
        };
        sim.install(netlist, BTreeMap::new());
        sim.propagate();
        sim
    }

    /// Swap in a recompiled netlist after an edit, keeping what still makes
    /// sense: the time, held buttons, what each surviving chip is driving,
    /// and the drivers and probes whose attachment point still exists
    /// (`net_of_key` maps a driver or probe key to its net in the new
    /// netlist). Output changes that were in flight are recomputed.
    pub fn rebuild(&mut self, netlist: Netlist, net_of_key: &dyn Fn(&str) -> Option<NetId>) {
        let elements = std::mem::take(&mut self.netlist.elements);
        let runtime = std::mem::take(&mut self.runtime);
        let previous = elements
            .into_iter()
            .zip(runtime)
            .map(|(element, runtime)| (element.id().to_string(), (element, runtime)))
            .collect();
        self.install(netlist, previous);

        self.drivers.retain(|key, driver| match net_of_key(key) {
            Some(net) => {
                driver.net = net;
                true
            }
            None => false,
        });
        let clocks: Vec<(Arc<str>, u64, Time)> = self
            .drivers
            .iter()
            .filter(|(_, driver)| matches!(driver.kind, DriverKind::Clock { .. }))
            .map(|(key, driver)| (Arc::clone(key), driver.generation, driver.next_toggle))
            .collect();
        for (key, generation, time) in clocks {
            self.push(time, EventKind::Clock { key, generation });
        }
        self.probes
            .retain_mut(|probe| match net_of_key(&probe.key) {
                Some(net) => {
                    probe.net = net;
                    true
                }
                None => false,
            });

        self.changes += 1;
        self.propagate();
        // An edit can change a probed net even when no net ends up driven
        // (the last source was removed), so sample the probes regardless.
        self.record_probes();
    }

    /// Back to time zero: chips forget their state, drivers are removed,
    /// buttons are released and recorded traces are cleared. Probes stay.
    pub fn restart(&mut self) {
        let netlist = std::mem::take(&mut self.netlist);
        self.time = 0;
        self.events = 0;
        self.drivers.clear();
        for probe in &mut self.probes {
            probe.changes.clear();
        }
        self.install(netlist, BTreeMap::new());
        self.changes += 1;
        self.propagate();
        self.record_probes();
    }

    fn install(&mut self, netlist: Netlist, mut previous: BTreeMap<String, (Element, Runtime)>) {
        let net_count = netlist.nets.len();
        self.runtime = netlist
            .elements
            .iter()
            .map(|element| match (element, previous.remove(element.id())) {
                (
                    Element::Chip { def, .. },
                    Some((
                        Element::Chip { def: old, .. },
                        Runtime::Chip {
                            driven,
                            powered,
                            state,
                            seen,
                            clocks,
                            ..
                        },
                    )),
                ) if Arc::ptr_eq(def, &old) => Runtime::Chip {
                    pending: vec![None; driven.len()],
                    driven,
                    powered,
                    state,
                    seen,
                    clocks,
                },
                (Element::Chip { def, .. }, _) => Runtime::Chip {
                    driven: vec![Signal::Z; def.outputs.len()],
                    pending: vec![None; def.outputs.len()],
                    powered: false,
                    state: vec![Value::X; def.registers.len()],
                    seen: vec![Value::X; def.pin_count],
                    clocks: vec![Value::X; def.registers.len()],
                },
                // A held push button stays held through an edit; a toggle
                // switch takes its position from the project.
                (
                    Element::Switch {
                        momentary: true, ..
                    },
                    Some((_, Runtime::Switch { closed })),
                ) => Runtime::Switch { closed },
                (Element::Switch { closed, .. }, _) => Runtime::Switch { closed: *closed },
                (Element::Led { .. }, _) => Runtime::Led {
                    lit: false,
                    overcurrent: false,
                },
                (Element::Display { .. }, _) => Runtime::Display {
                    lit: [false; 8],
                    overcurrent: false,
                },
                // A computer goes on running through an edit of the board,
                // and a button of its own that is held stays held.
                (
                    Element::Computer { pins, .. },
                    Some((
                        _,
                        Runtime::Computer {
                            state,
                            drive,
                            buttons,
                        },
                    )),
                ) if drive.len() == pins.len() => Runtime::Computer {
                    state,
                    drive,
                    buttons,
                },
                (Element::Computer { pins, kind, .. }, _) => {
                    // What is true of a new one before the nets have been
                    // looked at: the module has no power yet, and an ESP32
                    // is in reset until its `EN` is seen to be high. (So one
                    // whose `EN` is tied low from the start has not been on
                    // and gone off again.)
                    let (powered, held) = match kind {
                        ComputerKind::Module => (false, false),
                        ComputerKind::Pi4 => (true, false),
                        ComputerKind::Esp32 => (true, true),
                    };
                    Runtime::Computer {
                        state: ComputerState {
                            powered,
                            held,
                            epoch: 0,
                        },
                        drive: vec![Signal::Z; pins.len()],
                        buttons: vec![false; kind.buttons().len()],
                    }
                }
                (Element::Screen { .. }, _) => Runtime::Screen {
                    powered: false,
                    source: None,
                },
                _ => Runtime::Passive,
            })
            .collect();

        self.fanout = vec![Vec::new(); net_count];
        self.index.clear();
        self.is_dirty = vec![false; netlist.elements.len()];
        self.dirty.clear();
        for (e, element) in netlist.elements.iter().enumerate() {
            self.index.insert(element.id().to_string(), e);
            if let Element::Chip { def, nets, .. } = element {
                for (pin, &net) in nets.iter().enumerate() {
                    if def.watched[pin] && !self.fanout[net].contains(&e) {
                        self.fanout[net].push(e);
                    }
                }
                // Every chip needs a first look at its inputs.
                self.is_dirty[e] = true;
                self.dirty.push(e);
            }
        }
        self.signals = vec![Signal::Z; net_count];
        self.queue.clear();
        self.pending_outputs = 0;
        self.netlist = netlist;
    }

    // ---------------------------------------------------------------- queries

    pub fn time(&self) -> Time {
        self.time
    }

    pub fn netlist(&self) -> &Netlist {
        &self.netlist
    }

    pub fn signal(&self, net: NetId) -> Signal {
        self.signals[net]
    }

    /// Changes whenever anything a front end might display has changed.
    pub fn changes(&self) -> u64 {
        self.changes
    }

    /// Chip output changes that have been scheduled but not yet happened.
    pub fn pending_outputs(&self) -> usize {
        self.pending_outputs
    }

    /// Total events processed since time zero.
    pub fn events(&self) -> u64 {
        self.events
    }

    pub fn switch_closed(&self, id: &str) -> Option<bool> {
        match self.runtime.get(*self.index.get(id)?)? {
            Runtime::Switch { closed } => Some(*closed),
            _ => None,
        }
    }

    /// Which segments of a display are lit (in the order of
    /// `netlist::SEGMENTS`), and whether any is lit without a resistor.
    pub fn display(&self, id: &str) -> Option<([bool; 8], bool)> {
        match self.runtime.get(*self.index.get(id)?)? {
            Runtime::Display { lit, overcurrent } => Some((*lit, *overcurrent)),
            _ => None,
        }
    }

    /// `(lit, overcurrent)` for an LED.
    pub fn led(&self, id: &str) -> Option<(bool, bool)> {
        match self.runtime.get(*self.index.get(id)?)? {
            Runtime::Led { lit, overcurrent } => Some((*lit, *overcurrent)),
            _ => None,
        }
    }

    /// The value of each register of a chip, in the order of its spec.
    pub fn chip_registers(&self, id: &str) -> Option<&[Value]> {
        match self.runtime.get(*self.index.get(id)?)? {
            Runtime::Chip { state, .. } => Some(state),
            _ => None,
        }
    }

    pub fn chip_powered(&self, id: &str) -> Option<bool> {
        match self.runtime.get(*self.index.get(id)?)? {
            Runtime::Chip { powered, .. } => Some(*powered),
            _ => None,
        }
    }

    /// Whether a computer module has power and is out of reset.
    pub fn computer(&self, id: &str) -> Option<ComputerState> {
        match self.runtime.get(*self.index.get(id)?)? {
            Runtime::Computer { state, .. } => Some(*state),
            _ => None,
        }
    }

    /// The buttons that a computer has on its own board, and whether each
    /// is held. Most have none.
    pub fn computer_buttons(&self, id: &str) -> Option<Vec<(&'static OwnButton, bool)>> {
        let &element = self.index.get(id)?;
        match (&self.netlist.elements[element], &self.runtime[element]) {
            (Element::Computer { kind, .. }, Runtime::Computer { buttons, .. }) => {
                Some(kind.buttons().iter().zip(buttons.iter().copied()).collect())
            }
            _ => None,
        }
    }

    /// What each pin of a computer reads right now, in pin order.
    pub fn computer_reads(&self, id: &str) -> Option<Vec<Value>> {
        match self.netlist.elements.get(*self.index.get(id)?)? {
            Element::Computer { pins, .. } => {
                Some(pins.iter().map(|&net| self.signals[net].read()).collect())
            }
            _ => None,
        }
    }

    /// `(powered, source)` for a screen: `source` is the id of the computer
    /// whose picture it shows, if exactly one video output reaches it.
    pub fn screen(&self, id: &str) -> Option<(bool, Option<&str>)> {
        match self.runtime.get(*self.index.get(id)?)? {
            Runtime::Screen { powered, source } => Some((
                *powered,
                source.map(|element| self.netlist.elements[element].id()),
            )),
            _ => None,
        }
    }

    pub fn drivers(&self) -> impl Iterator<Item = (&str, &Driver)> {
        self.drivers.iter().map(|(key, driver)| (&**key, driver))
    }

    pub fn probes(&self) -> &[Probe] {
        &self.probes
    }

    // ---------------------------------------------------------------- stimulus

    /// Clip a constant strong level onto a net. `key` names the attachment
    /// point; driving the same key again replaces the earlier driver.
    pub fn drive_level(&mut self, key: &str, net: NetId, value: Value) {
        self.seq += 1;
        let driver = Driver {
            net,
            kind: DriverKind::Level,
            level: value,
            next_toggle: 0,
            generation: self.seq,
        };
        self.drivers.insert(Arc::from(key), driver);
        self.changes += 1;
        self.propagate();
    }

    /// Clip a square wave onto a net. It starts low and first rises after the
    /// low part of one period. Requires `0 < high < period`.
    pub fn drive_clock(&mut self, key: &str, net: NetId, period: Time, high: Time) {
        assert!(high > 0 && high < period, "clock needs 0 < high < period");
        let key: Arc<str> = Arc::from(key);
        self.seq += 1;
        let generation = self.seq;
        let next_toggle = self.time.saturating_add(period - high);
        let kind = DriverKind::Clock { period, high };
        self.drivers.insert(
            Arc::clone(&key),
            Driver {
                net,
                kind,
                level: Value::Zero,
                next_toggle,
                generation,
            },
        );
        self.push(next_toggle, EventKind::Clock { key, generation });
        self.changes += 1;
        self.propagate();
    }

    /// Change several level drivers in the same instant: `Some` clips a
    /// level on, `None` lets go. The circuit sees all of it at once, which
    /// matters to a clocked chip: data that changes together with the clock
    /// is not what the clock edge loads.
    pub fn drive_levels(&mut self, changes: &[(&str, NetId, Option<Value>)]) {
        for &(key, net, level) in changes {
            match level {
                Some(level) => {
                    self.seq += 1;
                    let driver = Driver {
                        net,
                        kind: DriverKind::Level,
                        level,
                        next_toggle: 0,
                        generation: self.seq,
                    };
                    self.drivers.insert(Arc::from(key), driver);
                }
                None => {
                    self.drivers.remove(key);
                }
            }
        }
        self.changes += 1;
        self.propagate();
    }

    pub fn remove_driver(&mut self, key: &str) -> bool {
        let removed = self.drivers.remove(key).is_some();
        if removed {
            self.changes += 1;
            self.propagate();
        }
        removed
    }

    /// Open or close a button or switch. Returns false if `id` is not one.
    pub fn set_switch(&mut self, id: &str, closed: bool) -> bool {
        let Some(&element) = self.index.get(id) else {
            return false;
        };
        let Runtime::Switch { closed: state } = &mut self.runtime[element] else {
            return false;
        };
        if *state != closed {
            *state = closed;
            self.changes += 1;
            self.propagate();
        }
        true
    }

    /// Hold a button on a computer's own board, or let it go: `button` is
    /// its place in [`ComputerKind::buttons`]. Returns false if `id` is not
    /// a computer that has it.
    pub fn set_computer_button(&mut self, id: &str, button: usize, held: bool) -> bool {
        let Some(&element) = self.index.get(id) else {
            return false;
        };
        let Runtime::Computer { buttons, .. } = &mut self.runtime[element] else {
            return false;
        };
        let Some(state) = buttons.get_mut(button) else {
            return false;
        };
        if *state != held {
            *state = held;
            self.changes += 1;
            self.propagate();
        }
        true
    }

    /// Say what every pin of a computer drives from now on, in pin order:
    /// `Signal::Z` for a pin that is an input or is left alone. Returns
    /// false, and does nothing, if `id` is not a computer that is on: a
    /// module without power drives nothing, whatever its processor wants.
    pub fn set_computer_pins(&mut self, id: &str, pins: &[Signal]) -> bool {
        let Some(&element) = self.index.get(id) else {
            return false;
        };
        let Element::Computer { kind, .. } = self.netlist.elements[element] else {
            return false;
        };
        let Runtime::Computer { state, drive, .. } = &mut self.runtime[element] else {
            return false;
        };
        if !state.on() || pins.len() != drive.len() {
            return false;
        }
        let mut changed = false;
        let (high, ground) = kind.supply();
        for (pin, (now, &wanted)) in drive.iter_mut().zip(pins).enumerate() {
            // The power and reset pins are not the processor's to drive.
            // Nor are the positions that an ESP32's board connects to
            // nothing.
            let own = high.contains(&pin)
                || ground.contains(&pin)
                || match kind {
                    ComputerKind::Module => {
                        [COMPUTER_VCC, COMPUTER_GND, COMPUTER_RST].contains(&pin)
                    }
                    ComputerKind::Pi4 => false,
                    ComputerKind::Esp32 => pin == ESP32_EN || ESP32_UNCONNECTED.contains(&pin),
                };
            let wanted = if own { Signal::Z } else { wanted };
            if *now != wanted {
                *now = wanted;
                changed = true;
            }
        }
        if changed {
            self.changes += 1;
            self.propagate();
        }
        true
    }

    /// Start recording a net. Returns false if the name is already in use.
    pub fn add_probe(&mut self, name: &str, key: &str, net: NetId) -> bool {
        if self.probes.iter().any(|probe| probe.name == name) {
            return false;
        }
        self.probes.push(Probe {
            name: name.to_string(),
            key: key.to_string(),
            net,
            changes: vec![(self.time, self.signals[net])],
        });
        self.changes += 1;
        true
    }

    pub fn remove_probe(&mut self, name: &str) -> bool {
        let before = self.probes.len();
        self.probes.retain(|probe| probe.name != name);
        self.changes += 1;
        self.probes.len() != before
    }

    // ---------------------------------------------------------------- time

    /// Advance to `until`, processing at most `max_events` events. If the
    /// budget runs out first, time stops at the last event processed.
    pub fn run_until(&mut self, until: Time, max_events: u64) -> Outcome {
        self.run(until, max_events, false)
    }

    /// [`Sim::run_until`], but no further than the moment at which the
    /// enable pin of an ESP32 puts it in reset or lets it go, if that comes
    /// first: [`Sim::time`] is then that moment, short of `until`, and
    /// everything due at it has happened.
    ///
    /// This is for whoever runs the processors of the computers. What an
    /// ESP32 ran is over at that moment, or begins at it, and `EN` may be
    /// low for a nanosecond: at the end of a longer run nobody could tell
    /// how often it had been, or when. (The reset pin of a computer module
    /// does not end a run.)
    pub fn run_until_enable(&mut self, until: Time, max_events: u64) -> Outcome {
        self.run(until, max_events, true)
    }

    fn run(&mut self, until: Time, max_events: u64, stop_at_enable: bool) -> Outcome {
        let enables = self.enables;
        let mut events = 0;
        while let Some(next) = self.next_event_time() {
            if next > until {
                break;
            }
            if events >= max_events {
                return Outcome {
                    events,
                    complete: false,
                };
            }
            self.time = next;
            events += self.apply_due();
            self.propagate();
            if stop_at_enable && self.enables != enables {
                return Outcome {
                    events,
                    complete: true,
                };
            }
        }
        self.time = self.time.max(until);
        Outcome {
            events,
            complete: true,
        }
    }

    /// Advance until no chip output change is in flight, giving up at
    /// `deadline` or after `max_events`. Time stops at the last change; it is
    /// not pushed on to the deadline when the circuit settles early. Free
    /// running clocks do not count as activity by themselves.
    pub fn settle(&mut self, deadline: Time, max_events: u64) -> Outcome {
        let mut events = 0;
        while self.pending_outputs > 0 {
            let Some(next) = self.next_event_time() else {
                break;
            };
            if next > deadline {
                self.time = self.time.max(deadline);
                return Outcome {
                    events,
                    complete: false,
                };
            }
            if events >= max_events {
                return Outcome {
                    events,
                    complete: false,
                };
            }
            self.time = next;
            events += self.apply_due();
            self.propagate();
        }
        Outcome {
            events,
            complete: true,
        }
    }

    /// Which of these computers, by their ids, the chips leave on for `span`
    /// from now: those that are on, and that neither the output changes in
    /// flight nor any that they lead to switch off or put in reset before
    /// `span` is over, not even for a moment.
    ///
    /// Just after time zero, say, a computer may be on for no better reason
    /// than that the chip which holds it in reset has not put anything out
    /// yet. What is asked is what the chips make of the circuit as it is
    /// driven now, with every clock standing still: see [`Sim::ahead`].
    ///
    /// Nothing is looked at that is `max_events` events away or more.
    pub fn left_on(&self, computers: &[&str], span: Time, max_events: u64) -> Vec<bool> {
        let now: Vec<_> = computers.iter().map(|id| self.computer(id)).collect();
        let mut left: Vec<bool> = now
            .iter()
            .map(|state| state.is_some_and(|state| state.on()))
            .collect();
        let until = self.time.saturating_add(span);
        let (mut ahead, mut events) = (self.ahead(), 0);
        while events < max_events && left.contains(&true) {
            match ahead.next_event_time() {
                Some(next) if next < until => ahead.time = next,
                _ => break,
            }
            events += ahead.apply_due();
            ahead.propagate();
            for ((left, id), now) in left.iter_mut().zip(computers).zip(&now) {
                *left &= ahead.computer(id) == *now;
            }
        }
        left
    }

    /// A copy of this simulation to look ahead in, which leaves the
    /// simulation itself as it is and where it is. The chip output changes
    /// that are in flight are in the copy, and nothing else that is to
    /// happen by itself: every clock stands still at the level it has. It
    /// has no probes either. It is for looking at, not for running on.
    ///
    /// Just after time zero, say, no chip has put anything out yet. The
    /// copy, once it has been let settle, tells what the chips make of the
    /// circuit as it is driven now, without time having to pass first.
    pub fn ahead(&self) -> Sim {
        // (One that has been superseded is skipped there as it is here.)
        let outputs = self
            .queue
            .iter()
            .filter(|Reverse(event)| matches!(event.kind, EventKind::Output { .. }));
        Sim {
            netlist: self.netlist.clone(),
            runtime: self.runtime.clone(),
            index: self.index.clone(),
            fanout: self.fanout.clone(),
            signals: self.signals.clone(),
            time: self.time,
            queue: outputs.cloned().collect(),
            seq: self.seq,
            pending_outputs: self.pending_outputs,
            dirty: self.dirty.clone(),
            is_dirty: self.is_dirty.clone(),
            drivers: self.drivers.clone(),
            probes: Vec::new(),
            changes: self.changes,
            enables: self.enables,
            events: self.events,
            scratch: Vec::new(),
        }
    }

    fn push(&mut self, time: Time, kind: EventKind) {
        self.seq += 1;
        self.queue.push(Reverse(Event {
            time,
            seq: self.seq,
            kind,
        }));
    }

    /// Whether a queued event still means anything. Events are never removed
    /// from the middle of the queue; they are superseded and skipped here.
    fn is_live(&self, event: &Event) -> bool {
        match &event.kind {
            EventKind::Output {
                element, output, ..
            } => match &self.runtime[*element] {
                Runtime::Chip { pending, .. } => {
                    pending[*output].is_some_and(|(seq, _)| seq == event.seq)
                }
                _ => false,
            },
            EventKind::Clock { key, generation } => self
                .drivers
                .get(&**key)
                .is_some_and(|driver| driver.generation == *generation),
        }
    }

    /// When the next thing is due to happen by itself, if anything is: a
    /// chip output changing, a clock ticking over.
    pub fn next_event_time(&mut self) -> Option<Time> {
        while let Some(Reverse(event)) = self.queue.peek() {
            if self.is_live(event) {
                return Some(event.time);
            }
            self.queue.pop();
        }
        None
    }

    /// Apply every event due at the current time. Returns how many were live.
    fn apply_due(&mut self) -> u64 {
        let mut applied = 0;
        while self
            .queue
            .peek()
            .is_some_and(|Reverse(event)| event.time <= self.time)
        {
            let Reverse(event) = self.queue.pop().expect("an event was just peeked");
            if !self.is_live(&event) {
                continue;
            }
            applied += 1;
            match event.kind {
                EventKind::Output {
                    element,
                    output,
                    signal,
                } => {
                    if let Runtime::Chip {
                        driven, pending, ..
                    } = &mut self.runtime[element]
                    {
                        driven[output] = signal;
                        pending[output] = None;
                        self.pending_outputs -= 1;
                    }
                }
                EventKind::Clock { key, generation } => {
                    let Some(driver) = self.drivers.get_mut(&*key) else {
                        continue;
                    };
                    let DriverKind::Clock { period, high } = driver.kind else {
                        continue;
                    };
                    let rising = driver.level != Value::One;
                    driver.level = Value::from_bool(rising);
                    driver.next_toggle =
                        self.time
                            .saturating_add(if rising { high } else { period - high });
                    let next = driver.next_toggle;
                    self.push(next, EventKind::Clock { key, generation });
                }
            }
        }
        self.events += applied;
        applied
    }

    // ---------------------------------------------------------------- resolution

    fn sources<'a>(&'a self, mut visit: impl FnMut(NetId, Signal, Source<'a>)) {
        for (element, runtime) in self.netlist.elements.iter().zip(&self.runtime) {
            match (element, runtime) {
                (Element::Power { id, vcc, gnd }, _) => {
                    visit(
                        *vcc,
                        Signal::supply(Value::One),
                        Source::Supply {
                            part: id,
                            lead: "vcc",
                        },
                    );
                    visit(
                        *gnd,
                        Signal::supply(Value::Zero),
                        Source::Supply {
                            part: id,
                            lead: "gnd",
                        },
                    );
                }
                (Element::Chip { id, def, nets }, Runtime::Chip { driven, .. }) => {
                    for (output, signal) in def.outputs.iter().zip(driven) {
                        if !signal.is_z() {
                            let source = Source::Output {
                                part: id,
                                number: output.pin + 1,
                                name: def.pin_name(output.pin),
                            };
                            visit(nets[output.pin], *signal, source);
                        }
                    }
                }
                (
                    Element::Computer { id, kind, pins },
                    Runtime::Computer {
                        state,
                        drive,
                        buttons,
                    },
                ) => {
                    let output = |pin: usize| Source::Output {
                        part: id,
                        number: pin + 1,
                        name: kind.pins()[pin],
                    };
                    // A supply of its own is on its pins: 3.3 V, 5 V, ground.
                    let (high, ground) = kind.supply();
                    for &pin in high {
                        visit(pins[pin], Signal::supply(Value::One), output(pin));
                    }
                    for &pin in ground {
                        visit(pins[pin], Signal::supply(Value::Zero), output(pin));
                    }
                    match kind {
                        // The reset pin is pulled high inside the module.
                        ComputerKind::Module if state.powered => visit(
                            pins[COMPUTER_RST],
                            Signal::weak(Value::One),
                            output(COMPUTER_RST),
                        ),
                        ComputerKind::Module | ComputerKind::Pi4 => {}
                        // An ESP32's enable pin is pulled high on its board,
                        // which always has power.
                        ComputerKind::Esp32 => {
                            visit(pins[ESP32_EN], Signal::weak(Value::One), output(ESP32_EN))
                        }
                    }
                    // A button that is held puts its pin at the ground of
                    // the board it is on, which is as firm as the ground
                    // pins are, whether the processor runs or not.
                    for (button, &held) in kind.buttons().iter().zip(buttons) {
                        if held {
                            let source = Source::Button {
                                part: id,
                                label: button.label,
                            };
                            visit(pins[button.pin], Signal::supply(Value::Zero), source);
                        }
                    }
                    if state.on() {
                        for (pin, signal) in drive.iter().enumerate() {
                            if !signal.is_z() {
                                visit(pins[pin], *signal, output(pin));
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        for (key, driver) in &self.drivers {
            visit(
                driver.net,
                Signal::strong(driver.level),
                Source::Driver { key },
            );
        }
    }

    fn resolution(&self) -> Resolution {
        let net_count = self.netlist.nets.len();

        // Closed switches merge nets outright.
        let mut joined = UnionFind::new(net_count);
        for (element, runtime) in self.netlist.elements.iter().zip(&self.runtime) {
            if let (Element::Switch { a, b, .. }, Runtime::Switch { closed: true }) =
                (element, runtime)
            {
                joined.union(*a, *b);
            }
        }

        // Strongest direct source wins on each merged group.
        let mut direct = vec![Signal::Z; net_count];
        self.sources(|net, signal, _| {
            let root = joined.find(net);
            direct[root] = direct[root].resolve(signal);
        });

        // Groups with no hard source are "soft": whatever reaches them comes
        // through resistors, and resistors between soft groups tie those
        // groups together. A hard group is never affected by a resistor, and
        // it also stops weak levels from passing through it.
        let mut soft = UnionFind::new(net_count);
        for element in &self.netlist.elements {
            if let Element::Resistor { a, b, .. } = element {
                let (a, b) = (joined.find(*a), joined.find(*b));
                if a != b && !is_hard(direct[a]) && !is_hard(direct[b]) {
                    soft.union(a, b);
                }
            }
        }
        let mut weak = vec![Signal::Z; net_count];
        for (net, &signal) in direct.iter().enumerate() {
            if joined.find(net) == net && !is_hard(signal) {
                let group = soft.find(net);
                weak[group] = weak[group].resolve(signal);
            }
        }
        for element in &self.netlist.elements {
            if let Element::Resistor { a, b, .. } = element {
                let (a, b) = (joined.find(*a), joined.find(*b));
                for (from, to) in [(a, b), (b, a)] {
                    if is_hard(direct[from]) && !is_hard(direct[to]) {
                        let group = soft.find(to);
                        weak[group] = weak[group].resolve(Signal::weak(direct[from].value));
                    }
                }
            }
        }

        Resolution {
            joined,
            direct,
            soft,
            weak,
        }
    }

    /// Recompute every net at the current instant and note which chips need
    /// to look at their inputs again.
    fn resolve(&mut self) {
        // More rounds than any board needs; a guard, not a limit in use.
        const ROUNDS: usize = 8;
        let mut changed = false;
        for round in 0.. {
            let mut resolution = self.resolution();
            for net in 0..self.signals.len() {
                let signal = resolution.signal(net);
                if self.signals[net] != signal {
                    self.signals[net] = signal;
                    changed = true;
                    for &chip in &self.fanout[net] {
                        if !self.is_dirty[chip] {
                            self.is_dirty[chip] = true;
                            self.dirty.push(chip);
                        }
                    }
                }
            }
            // The nets say which computers have power, and that changes the
            // nets in turn: a computer with power pulls its reset pin up,
            // and one that went off has let go of its pins. So once more,
            // until nothing moves. A computer cannot come back on with pins
            // still driven, so this ends.
            let moved = self.refresh_computers();
            changed |= moved;
            if !moved || round == ROUNDS {
                changed |= self.refresh_screens(&mut resolution);
                break;
            }
        }
        changed |= self.refresh_leds();
        if changed {
            self.changes += 1;
            self.record_probes();
        }
    }

    fn is_solid(&self, net: NetId, want: Value) -> bool {
        let signal = self.signals[net];
        is_hard(signal) && signal.value == want
    }

    /// See which computers have power and which are held in reset; one that
    /// went off lets go of its pins. Returns whether any of that changed.
    fn refresh_computers(&mut self) -> bool {
        let mut changed = false;
        for element in 0..self.runtime.len() {
            let Element::Computer { pins, kind, .. } = &self.netlist.elements[element] else {
                continue;
            };
            let (powered, held) = match kind {
                ComputerKind::Module => (
                    self.is_solid(pins[COMPUTER_VCC], Value::One)
                        && self.is_solid(pins[COMPUTER_GND], Value::Zero),
                    self.signals[pins[COMPUTER_RST]].is_low(),
                ),
                // With a supply of its own and no reset pin on its header.
                ComputerKind::Pi4 => (true, false),
                // Fed through its USB socket, and in reset while `EN` is low.
                ComputerKind::Esp32 => (true, self.signals[pins[ESP32_EN]].is_low()),
            };
            let Runtime::Computer { state, drive, .. } = &mut self.runtime[element] else {
                unreachable!("computer elements always have computer runtime state")
            };
            if (state.powered, state.held) == (powered, held) {
                continue;
            }
            let was_on = state.on();
            (state.powered, state.held) = (powered, held);
            changed = true;
            if *kind == ComputerKind::Esp32 {
                self.enables += 1;
            }
            if was_on && !state.on() {
                // Whatever was running is gone, and its pins with it.
                state.epoch += 1;
                drive.fill(Signal::Z);
            }
        }
        changed
    }

    /// See which screens have power, and whose picture each one is given: a
    /// screen shows the one computer whose video output drives its input.
    fn refresh_screens(&mut self, resolution: &mut Resolution) -> bool {
        // Video outputs that are on, by the group of nets each one drives.
        let mut videos: Vec<(usize, usize)> = Vec::new();
        for (element, runtime) in self.runtime.iter().enumerate() {
            // (The module's. A Raspberry Pi's picture does not come out of
            // its header.)
            let module = ComputerKind::Module;
            if let (Element::Computer { pins, kind, .. }, Runtime::Computer { state, drive, .. }) =
                (&self.netlist.elements[element], runtime)
                && *kind == module
            {
                let video = drive[COMPUTER_VIDEO];
                if state.on() && is_hard(video) && video.value == Value::One {
                    videos.push((resolution.joined.find(pins[COMPUTER_VIDEO]), element));
                }
            }
        }
        let mut changed = false;
        for element in 0..self.runtime.len() {
            let Element::Screen {
                vcc, gnd, input, ..
            } = &self.netlist.elements[element]
            else {
                continue;
            };
            let now_powered = self.is_solid(*vcc, Value::One) && self.is_solid(*gnd, Value::Zero);
            let mut now_source = None;
            if now_powered && self.is_solid(*input, Value::One) {
                let group = resolution.joined.find(*input);
                let mut reaching = videos.iter().filter(|(root, _)| *root == group);
                // Two outputs on one input make no picture at all.
                if let (Some((_, computer)), None) = (reaching.next(), reaching.next()) {
                    now_source = Some(*computer);
                }
            }
            let Runtime::Screen { powered, source } = &mut self.runtime[element] else {
                unreachable!("screen elements always have screen runtime state")
            };
            if (*powered, *source) != (now_powered, now_source) {
                (*powered, *source) = (now_powered, now_source);
                changed = true;
            }
        }
        changed
    }

    fn refresh_leds(&mut self) -> bool {
        let mut changed = false;
        for (element, runtime) in self.netlist.elements.iter().zip(&mut self.runtime) {
            match (element, runtime) {
                (Element::Led { anode, cathode, .. }, Runtime::Led { lit, overcurrent }) => {
                    let (anode, cathode) = (self.signals[*anode], self.signals[*cathode]);
                    let now_lit = anode.is_high() && cathode.is_low();
                    // Lit with nothing but hard sources on both sides: there
                    // is no resistor anywhere in the path to limit the current.
                    let now_over = now_lit && is_hard(anode) && is_hard(cathode);
                    if (*lit, *overcurrent) != (now_lit, now_over) {
                        (*lit, *overcurrent) = (now_lit, now_over);
                        changed = true;
                    }
                }
                (
                    Element::Display {
                        segments, commons, ..
                    },
                    Runtime::Display { lit, overcurrent },
                ) => {
                    // The two common pins are one cathode inside the part:
                    // grounding either is enough. Take the harder of the two.
                    let cathode = commons
                        .iter()
                        .map(|&net| self.signals[net])
                        .filter(|signal| signal.is_low())
                        .max_by_key(|signal| signal.strength);
                    let mut now_lit = [false; 8];
                    let mut now_over = false;
                    if let Some(cathode) = cathode {
                        for (segment, &net) in segments.iter().enumerate() {
                            let anode = self.signals[net];
                            now_lit[segment] = anode.is_high();
                            now_over |= now_lit[segment] && is_hard(anode) && is_hard(cathode);
                        }
                    }
                    if (*lit, *overcurrent) != (now_lit, now_over) {
                        (*lit, *overcurrent) = (now_lit, now_over);
                        changed = true;
                    }
                }
                _ => {}
            }
        }
        changed
    }

    fn record_probes(&mut self) {
        for probe in &mut self.probes {
            let signal = self.signals[probe.net];
            match probe.changes.last_mut() {
                Some((_, last)) if *last == signal => continue,
                // Several changes in one instant: keep only the final one.
                Some((time, last)) if *time == self.time => *last = signal,
                _ => probe.changes.push((self.time, signal)),
            }
            // ... and if that final value undid the change, drop the entry.
            let n = probe.changes.len();
            if n >= 2 && probe.changes[n - 1].1 == probe.changes[n - 2].1 {
                probe.changes.pop();
            }
        }
    }

    /// Bring the current instant up to date: resolve the nets, then let every
    /// affected chip schedule its reaction. Chip delays are at least 1 ps, so
    /// nothing a chip does here can change the present.
    fn propagate(&mut self) {
        self.resolve();
        let mut dirty = std::mem::take(&mut self.dirty);
        for &chip in &dirty {
            self.is_dirty[chip] = false;
            self.eval_chip(chip);
        }
        dirty.clear();
        self.dirty = dirty;
    }

    fn eval_chip(&mut self, element: usize) {
        let Element::Chip { def, nets, .. } = &self.netlist.elements[element] else {
            return;
        };
        let def = Arc::clone(def);

        let mut inputs = std::mem::take(&mut self.scratch);
        inputs.clear();
        inputs.extend(nets.iter().map(|&net| self.signals[net].read()));
        let solid = |pin: Option<usize>, want: Value| {
            pin.is_none_or(|pin| {
                let signal = self.signals[nets[pin]];
                is_hard(signal) && signal.value == want
            })
        };
        let now_powered = solid(def.vcc, Value::One) && solid(def.gnd, Value::Zero);

        let Runtime::Chip {
            driven,
            pending,
            powered,
            state,
            seen,
            clocks,
        } = &mut self.runtime[element]
        else {
            unreachable!("chip elements always have chip runtime state")
        };
        if *powered != now_powered {
            *powered = now_powered;
            self.changes += 1;
        }

        // The registers first: they decide what the outputs will show.
        if !now_powered {
            // Without power the memory is gone.
            state.fill(Value::X);
            clocks.fill(Value::X);
        } else if !def.registers.is_empty() {
            // Expressions see the pins followed by the registers. `before`
            // is the chip as it was when it last looked: a clock edge loads
            // what was there just before it, as a real flip-flop does.
            let with_state = |pins: &[Value]| -> Vec<Value> {
                pins.iter().chain(state.iter()).copied().collect()
            };
            let (before, now) = (with_state(seen), with_state(&inputs));
            let mut next_state = state.clone();
            for (r, register) in def.registers.iter().enumerate() {
                let current = state[r];
                let clock = register.clock.eval(&now);
                let was = std::mem::replace(&mut clocks[r], clock);
                let loaded = || {
                    let next = register.next.eval(&before);
                    match register
                        .enable
                        .as_ref()
                        .map_or(Value::One, |e| e.eval(&before))
                    {
                        Value::One => next,
                        Value::Zero => current,
                        // Maybe enabled: only certain if loading changes nothing.
                        Value::X if next == current => current,
                        Value::X => Value::X,
                    }
                };
                let mut value = match (was, clock) {
                    (Value::Zero, Value::One) => loaded(),
                    // There may have been an edge, or not.
                    (Value::Zero, Value::X) | (Value::X, Value::One) if loaded() != current => {
                        Value::X
                    }
                    _ => current,
                };
                // Preset and clear need no clock; clear has the last word.
                for (input, forced) in [
                    (&register.preset, Value::One),
                    (&register.clear, Value::Zero),
                ] {
                    match input.as_ref().map(|expr| expr.eval(&now)) {
                        Some(Value::One) => value = forced,
                        Some(Value::X) if value != forced => value = Value::X,
                        _ => {}
                    }
                }
                next_state[r] = value;
            }
            if *state != next_state {
                *state = next_state;
                self.changes += 1;
            }
        }
        seen.clear();
        seen.extend_from_slice(&inputs);
        // From here on `inputs` is what the output expressions see.
        inputs.extend(state.iter().copied());
        for (k, output) in def.outputs.iter().enumerate() {
            let desired = if now_powered {
                def.output_signal(output, &inputs)
            } else {
                Signal::Z
            };
            let heading_for = pending[k].map_or(driven[k], |(_, signal)| signal);
            if desired == heading_for {
                continue;
            }
            // Inertial delay: a newer decision replaces the one in flight.
            if pending[k].take().is_some() {
                self.pending_outputs -= 1;
            }
            if desired != driven[k] {
                self.seq += 1;
                pending[k] = Some((self.seq, desired));
                self.pending_outputs += 1;
                self.queue.push(Reverse(Event {
                    time: self.time.saturating_add(output.delay),
                    seq: self.seq,
                    kind: EventKind::Output {
                        element,
                        output: k,
                        signal: desired,
                    },
                }));
            }
        }
        self.scratch = inputs;
    }

    // ---------------------------------------------------------------- diagnostics

    /// Is anything besides the chip's own pin looking at this net?
    fn observed(&self, net: NetId) -> bool {
        self.netlist.nets[net].leads > 1
            || self.drivers.values().any(|driver| driver.net == net)
            || self.probes.iter().any(|probe| probe.net == net)
    }

    /// Problems with the circuit as it stands at the current instant, most
    /// severe first.
    pub fn diagnostics(&self) -> Vec<Diagnostic> {
        let mut found = Vec::new();
        let mut resolution = self.resolution();
        let net_count = self.netlist.nets.len();
        let nets = &self.netlist.nets;

        // Names of the nets in each joined group (closed switches merge nets).
        let mut group_nets: Vec<Vec<String>> = vec![Vec::new(); net_count];
        for (net, info) in nets.iter().enumerate() {
            group_nets[resolution.joined.find(net)].push(info.name.clone());
        }

        // Hard sources fighting each other.
        let mut by_group: Vec<Vec<(Signal, String, Option<String>)>> = vec![Vec::new(); net_count];
        self.sources(|net, signal, source| {
            let root = resolution.joined.find(net);
            by_group[root].push((signal, source.label(), source.part().map(str::to_string)));
        });
        for (root, sources) in by_group.iter().enumerate() {
            let pick =
                |strength: Strength, value: Value| -> Vec<&(Signal, String, Option<String>)> {
                    sources
                        .iter()
                        .filter(|(s, ..)| s.strength == strength && s.value == value)
                        .collect()
                };
            let labels = |list: &[&(Signal, String, Option<String>)]| {
                list.iter()
                    .map(|(_, label, _)| label.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let parts = |lists: &[&[&(Signal, String, Option<String>)]]| {
                let mut parts: Vec<String> = lists
                    .iter()
                    .flat_map(|l| l.iter())
                    .filter_map(|(.., part)| part.clone())
                    .collect();
                parts.dedup();
                parts
            };
            let (vcc, gnd) = (
                pick(Strength::Supply, Value::One),
                pick(Strength::Supply, Value::Zero),
            );
            let (high, low) = (
                pick(Strength::Strong, Value::One),
                pick(Strength::Strong, Value::Zero),
            );
            let net_names = group_nets[root].clone();

            if !vcc.is_empty() && !gnd.is_empty() {
                found.push(Diagnostic {
                    severity: Severity::Error,
                    code: "power_short",
                    message: format!(
                        "power supply short circuit: {} and {} are connected together",
                        labels(&vcc),
                        labels(&gnd)
                    ),
                    parts: parts(&[&vcc, &gnd]),
                    nets: net_names,
                });
            } else if !vcc.is_empty() || !gnd.is_empty() {
                let (rail, level, fighting) = if vcc.is_empty() {
                    ("GND", '1', &high)
                } else {
                    ("VCC", '0', &low)
                };
                if !fighting.is_empty() {
                    found.push(Diagnostic {
                        severity: Severity::Error,
                        code: "overdriven",
                        message: format!(
                            "{} is driving {level} straight into {rail}",
                            labels(fighting)
                        ),
                        parts: parts(&[fighting]),
                        nets: net_names,
                    });
                }
            } else if !high.is_empty() && !low.is_empty() {
                found.push(Diagnostic {
                    severity: Severity::Error,
                    code: "contention",
                    message: format!(
                        "bus contention on {}: {} drives 1 while {} drives 0",
                        net_names.first().map_or("a net", String::as_str),
                        labels(&high),
                        labels(&low)
                    ),
                    parts: parts(&[&high, &low]),
                    nets: net_names,
                });
            }
        }

        // Resistors pulling an undriven group both ways.
        let mut pulls: BTreeMap<usize, (bool, bool, Vec<String>)> = BTreeMap::new();
        for element in &self.netlist.elements {
            if let Element::Resistor { id, a, b } = element {
                let (a, b) = (resolution.joined.find(*a), resolution.joined.find(*b));
                let (hard_a, hard_b) =
                    (is_hard(resolution.direct[a]), is_hard(resolution.direct[b]));
                if a == b || (hard_a && hard_b) {
                    continue;
                }
                let group = resolution.soft.find(if hard_a { b } else { a });
                let entry = pulls.entry(group).or_default();
                entry.2.push(id.clone());
                for (hard, from) in [(hard_a, a), (hard_b, b)] {
                    match (hard, resolution.direct[from].value) {
                        (true, Value::Zero) => entry.0 = true,
                        (true, Value::One) => entry.1 = true,
                        _ => {}
                    }
                }
            }
        }
        for (group, (pulled_low, pulled_high, resistors)) in pulls {
            if pulled_low && pulled_high {
                let mut names = Vec::new();
                for (root, members) in group_nets.iter().enumerate() {
                    if resolution.joined.find(root) == root
                        && !is_hard(resolution.direct[root])
                        && resolution.soft.find(root) == group
                    {
                        names.extend(members.iter().cloned());
                    }
                }
                found.push(Diagnostic {
                    severity: Severity::Warning,
                    code: "divider",
                    message: format!(
                        "{} is pulled both high and low through {}: that is an analog voltage \
                         divider, which this digital engine reports as unknown (X)",
                        names.join(", "),
                        resistors.join(", ")
                    ),
                    parts: resistors,
                    nets: names,
                });
            }
        }

        for (element, runtime) in self.netlist.elements.iter().zip(&self.runtime) {
            match (element, runtime) {
                (
                    Element::Chip {
                        id,
                        def,
                        nets: pin_nets,
                    },
                    Runtime::Chip { powered, .. },
                ) => {
                    let pin_label = |pin: usize| format!("{} (pin {})", def.pin_name(pin), pin + 1);
                    if !powered {
                        if def.vcc.is_none() && def.gnd.is_none() {
                            continue;
                        }
                        let reading = |pin: Option<usize>| {
                            pin.map(|pin| {
                                format!(
                                    "{} reads {}",
                                    pin_label(pin),
                                    self.signals[pin_nets[pin]].level()
                                )
                            })
                        };
                        let readings: Vec<String> = [reading(def.vcc), reading(def.gnd)]
                            .into_iter()
                            .flatten()
                            .collect();
                        found.push(Diagnostic {
                            severity: Severity::Warning,
                            code: "unpowered",
                            message: format!(
                                "{id} ({}) is not powered: {}",
                                def.name,
                                readings.join(", ")
                            ),
                            parts: vec![id.clone()],
                            nets: Vec::new(),
                        });
                        // Its inputs are irrelevant until it has power.
                        continue;
                    }
                    let (mut used, mut unused) = (Vec::new(), Vec::new());
                    for pin in 0..def.pin_count {
                        let is_input = matches!(def.roles[pin], PinRole::Input | PinRole::Bidir);
                        if !is_input || !self.signals[pin_nets[pin]].is_z() {
                            continue;
                        }
                        let matters = def.outputs.iter().any(|output| {
                            output.reads.contains(&pin) && self.observed(pin_nets[output.pin])
                        });
                        if matters {
                            used.push(pin_label(pin))
                        } else {
                            unused.push(pin_label(pin))
                        }
                    }
                    if !used.is_empty() {
                        found.push(Diagnostic {
                            severity: Severity::Warning,
                            code: "floating_input",
                            message: format!(
                                "{id} ({}): {} {} floating, so the outputs that depend on {} are unknown",
                                def.name,
                                used.join(", "),
                                if used.len() == 1 { "is" } else { "are" },
                                if used.len() == 1 { "it" } else { "them" },
                            ),
                            parts: vec![id.clone()],
                            nets: Vec::new(),
                        });
                    }
                    if !unused.is_empty() {
                        found.push(Diagnostic {
                            severity: Severity::Info,
                            code: "unused_input",
                            message: format!(
                                "{id} ({}): unused inputs {} are floating; on a real CMOS chip, tie \
                                 them to a rail",
                                def.name,
                                unused.join(", ")
                            ),
                            parts: vec![id.clone()],
                            nets: Vec::new(),
                        });
                    }
                }
                (Element::Computer { id, kind, pins }, Runtime::Computer { state, .. }) => {
                    let reads = |pin: usize| {
                        format!(
                            "{} (pin {}) reads {}",
                            kind.pins()[pin],
                            pin + 1,
                            self.signals[pins[pin]].level()
                        )
                    };
                    // The pins it is fed through, if the board feeds it,
                    // and the pin that holds it in reset, if it has one.
                    let (power, reset) = match kind {
                        ComputerKind::Module => {
                            (Some((COMPUTER_VCC, COMPUTER_GND)), Some(COMPUTER_RST))
                        }
                        ComputerKind::Pi4 => (None, None),
                        ComputerKind::Esp32 => (None, Some(ESP32_EN)),
                    };
                    let noun = kind.noun();
                    if let (false, Some((vcc, gnd))) = (state.powered, power) {
                        found.push(Diagnostic {
                            severity: Severity::Warning,
                            code: "unpowered",
                            message: format!(
                                "{id} ({noun}) is not powered: {}, {}",
                                reads(vcc),
                                reads(gnd)
                            ),
                            parts: vec![id.clone()],
                            nets: Vec::new(),
                        });
                    } else if let (true, Some(reset)) = (state.held, reset) {
                        found.push(Diagnostic {
                            severity: Severity::Info,
                            code: "in_reset",
                            message: format!("{id} ({noun}) is held in reset: {}", reads(reset)),
                            parts: vec![id.clone()],
                            nets: Vec::new(),
                        });
                    }
                }
                (
                    Element::Screen {
                        id,
                        vcc,
                        gnd,
                        input,
                    },
                    Runtime::Screen { powered, source },
                ) => {
                    if !powered {
                        found.push(Diagnostic {
                            severity: Severity::Warning,
                            code: "unpowered",
                            message: format!(
                                "{id} (screen) is not powered: VCC reads {}, GND reads {}",
                                self.signals[*vcc].level(),
                                self.signals[*gnd].level()
                            ),
                            parts: vec![id.clone()],
                            nets: Vec::new(),
                        });
                    } else if source.is_none() {
                        found.push(Diagnostic {
                            severity: Severity::Info,
                            code: "no_signal",
                            message: format!(
                                "{id} (screen) has no picture: IN reads {}. It shows the one \
                                 running computer whose VIDEO pin is wired to it",
                                self.signals[*input].level()
                            ),
                            parts: vec![id.clone()],
                            nets: Vec::new(),
                        });
                    }
                }
                (
                    Element::Led { id, .. },
                    Runtime::Led {
                        overcurrent: true, ..
                    },
                ) => {
                    found.push(Diagnostic {
                        severity: Severity::Warning,
                        code: "led_overcurrent",
                        message: format!(
                            "{id} is lit with no resistor anywhere in its path; a real LED would \
                             burn out"
                        ),
                        parts: vec![id.clone()],
                        nets: Vec::new(),
                    });
                }
                (
                    Element::Display { id, .. },
                    Runtime::Display {
                        overcurrent: true, ..
                    },
                ) => {
                    found.push(Diagnostic {
                        severity: Severity::Warning,
                        code: "led_overcurrent",
                        message: format!(
                            "{id} has segments lit with no resistor anywhere in their path; a real \
                             display would burn out"
                        ),
                        parts: vec![id.clone()],
                        nets: Vec::new(),
                    });
                }
                _ => {}
            }
        }

        found.sort_by_key(|diagnostic| diagnostic.severity);
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chip::{ChipDef, Library, parse_spec_toml};
    use crate::netlist::Net;
    use crate::time::NS;

    /// Build a netlist by hand: nets are just numbered.
    fn circuit(net_count: usize, elements: Vec<Element>) -> Sim {
        let nets = (0..net_count)
            .map(|i| Net {
                name: format!("n{i}"),
                leads: 1,
                ..Net::default()
            })
            .collect();
        Sim::new(Netlist {
            nets,
            elements,
            strip_net: Vec::new(),
        })
    }

    fn power(vcc: NetId, gnd: NetId) -> Element {
        Element::Power {
            id: "PWR1".into(),
            vcc,
            gnd,
        }
    }

    fn resistor(id: &str, a: NetId, b: NetId) -> Element {
        Element::Resistor {
            id: id.into(),
            a,
            b,
        }
    }

    fn button(id: &str, a: NetId, b: NetId) -> Element {
        Element::Switch {
            id: id.into(),
            a,
            b,
            closed: false,
            momentary: true,
        }
    }

    fn led(id: &str, anode: NetId, cathode: NetId) -> Element {
        Element::Led {
            id: id.into(),
            anode,
            cathode,
        }
    }

    fn chip(id: &str, name: &str, nets: Vec<NetId>) -> Element {
        let def = Arc::clone(Library::default().get(name).unwrap());
        Element::Chip {
            id: id.into(),
            def,
            nets,
        }
    }

    fn codes(sim: &Sim) -> Vec<&'static str> {
        sim.diagnostics().iter().map(|d| d.code).collect()
    }

    const VCC: NetId = 0;
    const GND: NetId = 1;

    #[test]
    fn supply_levels() {
        let sim = circuit(3, vec![power(VCC, GND)]);
        assert_eq!(sim.signal(VCC), Signal::supply(Value::One));
        assert_eq!(sim.signal(GND), Signal::supply(Value::Zero));
        assert_eq!(sim.signal(2), Signal::Z);
        assert!(sim.diagnostics().is_empty());
    }

    #[test]
    fn pull_down_and_button() {
        // VCC --button-- n2 --resistor-- GND
        let mut sim = circuit(
            3,
            vec![
                power(VCC, GND),
                button("SW1", VCC, 2),
                resistor("R1", 2, GND),
            ],
        );
        assert_eq!(sim.signal(2), Signal::weak(Value::Zero));
        assert_eq!(sim.signal(2).code(), 'L');
        assert!(sim.set_switch("SW1", true));
        assert_eq!(sim.signal(2), Signal::supply(Value::One));
        assert_eq!(sim.switch_closed("SW1"), Some(true));
        sim.set_switch("SW1", false);
        assert_eq!(sim.signal(2), Signal::weak(Value::Zero));
        assert!(!sim.set_switch("R1", true));
        assert!(!sim.set_switch("nope", true));
        assert!(sim.diagnostics().is_empty());
    }

    #[test]
    fn led_needs_the_right_polarity_and_a_resistor() {
        // VCC --R1-- n2 --LED1-- GND, and LED2 the wrong way round.
        let mut sim = circuit(
            3,
            vec![
                power(VCC, GND),
                resistor("R1", VCC, 2),
                led("LED1", 2, GND),
                led("LED2", GND, 2),
            ],
        );
        assert_eq!(sim.signal(2), Signal::weak(Value::One));
        assert_eq!(sim.led("LED1"), Some((true, false)));
        assert_eq!(sim.led("LED2"), Some((false, false)));
        assert!(sim.diagnostics().is_empty());
        // Clip a strong 1 onto the anode: now there is no resistor in the path.
        sim.drive_level("probe", 2, Value::One);
        assert_eq!(sim.led("LED1"), Some((true, true)));
        assert_eq!(codes(&sim), ["led_overcurrent"]);
        sim.drive_level("probe", 2, Value::Zero);
        assert_eq!(sim.led("LED1"), Some((false, false)));
        assert_eq!(sim.led("R1"), None);
    }

    #[test]
    fn an_led_is_lit_only_between_a_1_and_a_0() {
        let levels = [Some(Value::Zero), Some(Value::One), Some(Value::X), None];
        for anode in levels {
            for cathode in levels {
                let mut sim = circuit(2, vec![led("LED1", 0, 1)]);
                sim.drive_levels(&[("anode", 0, anode), ("cathode", 1, cathode)]);
                let (lit, _) = sim.led("LED1").unwrap();
                assert_eq!(
                    lit,
                    anode == Some(Value::One) && cathode == Some(Value::Zero),
                    "anode {anode:?}, cathode {cathode:?}"
                );
            }
        }
    }

    #[test]
    fn weak_levels_pass_through_chains_but_not_through_driven_nets() {
        // VCC --R1-- n2 --R2-- n3 : both read weak 1.
        let mut sim = circuit(
            5,
            vec![
                power(VCC, GND),
                resistor("R1", VCC, 2),
                resistor("R2", 2, 3),
            ],
        );
        assert_eq!(sim.signal(2), Signal::weak(Value::One));
        assert_eq!(sim.signal(3), Signal::weak(Value::One));
        // Hold n2 low with a strong driver: n3 now follows n2, not VCC.
        sim.drive_level("hold", 2, Value::Zero);
        assert_eq!(sim.signal(2), Signal::strong(Value::Zero));
        assert_eq!(sim.signal(3), Signal::weak(Value::Zero));
        assert!(sim.diagnostics().is_empty());
    }

    #[test]
    fn a_divider_is_unknown_and_says_why() {
        // VCC --R1-- n2 --R2-- GND
        let sim = circuit(
            3,
            vec![
                power(VCC, GND),
                resistor("R1", VCC, 2),
                resistor("R2", 2, GND),
            ],
        );
        assert_eq!(sim.signal(2), Signal::weak(Value::X));
        assert_eq!(sim.signal(2).code(), 'W');
        let diagnostics = sim.diagnostics();
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].code, "divider");
        assert_eq!(diagnostics[0].severity, Severity::Warning);
        assert_eq!(diagnostics[0].parts, ["R1", "R2"]);
        assert_eq!(diagnostics[0].nets, ["n2"]);
    }

    #[test]
    fn a_divider_takes_in_the_nets_between_its_resistors_and_no_others() {
        // VCC --R1-- n2 --R2-- n3 --R3-- GND, and R4 pulls n4 up to the same
        // rail. It makes no difference which way round a resistor is put in.
        for turned in [false, true] {
            let between = |id, a, b| {
                if turned {
                    resistor(id, b, a)
                } else {
                    resistor(id, a, b)
                }
            };
            let sim = circuit(
                5,
                vec![
                    power(VCC, GND),
                    between("R1", VCC, 2),
                    between("R2", 2, 3),
                    between("R3", 3, GND),
                    between("R4", VCC, 4),
                ],
            );
            assert_eq!(sim.signal(2), Signal::weak(Value::X));
            assert_eq!(sim.signal(3), Signal::weak(Value::X));
            assert_eq!(sim.signal(4), Signal::weak(Value::One));
            let diagnostics = sim.diagnostics();
            assert_eq!(diagnostics.len(), 1);
            assert_eq!(diagnostics[0].code, "divider");
            assert_eq!(diagnostics[0].nets, ["n2", "n3"]);
            assert_eq!(diagnostics[0].parts, ["R1", "R2", "R3"]);
        }
    }

    #[test]
    fn shorts_and_contention_are_errors() {
        let mut sim = circuit(4, vec![power(VCC, GND), button("SW1", VCC, GND)]);
        assert!(sim.diagnostics().is_empty());
        sim.set_switch("SW1", true);
        assert_eq!(sim.signal(VCC), Signal::supply(Value::X));
        let diagnostics = sim.diagnostics();
        assert_eq!(diagnostics[0].code, "power_short");
        assert_eq!(diagnostics[0].severity, Severity::Error);
        assert_eq!(diagnostics[0].parts, ["PWR1"]);
        assert_eq!(diagnostics[0].nets, ["n0", "n1"]);
        sim.set_switch("SW1", false);

        // Two drivers disagreeing on one net.
        sim.drive_level("a", 2, Value::One);
        sim.drive_level("b", 2, Value::Zero);
        assert_eq!(sim.signal(2), Signal::strong(Value::X));
        assert_eq!(codes(&sim), ["contention"]);
        sim.remove_driver("b");
        assert_eq!(sim.signal(2), Signal::strong(Value::One));
        assert!(sim.diagnostics().is_empty());

        // A driver fighting a supply rail loses, loudly.
        sim.drive_level("c", GND, Value::One);
        assert_eq!(sim.signal(GND), Signal::supply(Value::Zero));
        assert_eq!(codes(&sim), ["overdriven"]);
        sim.drive_level("c", GND, Value::Zero);
        assert!(sim.diagnostics().is_empty());
    }

    /// 74HC00 with power on nets 0/1 and gate 1 on nets 2 (1A), 3 (1B), 4 (1Y).
    /// Nets 14 and 15 are spare.
    fn nand_circuit(extra: Vec<Element>) -> Sim {
        let mut elements = vec![
            power(VCC, GND),
            chip(
                "U1",
                "74HC00",
                vec![2, 3, 4, 5, 6, 7, GND, 8, 9, 10, 11, 12, 13, VCC],
            ),
        ];
        elements.extend(extra);
        circuit(16, elements)
    }

    #[test]
    fn chip_outputs_change_after_the_propagation_delay() {
        let mut sim = nand_circuit(vec![]);
        sim.drive_level("a", 2, Value::One);
        sim.drive_level("b", 3, Value::One);
        // Nothing has had time to happen yet. All four gates have a change in
        // flight: gate 1 towards 0, the three with floating inputs towards X.
        assert_eq!(sim.signal(4), Signal::Z);
        assert_eq!(sim.pending_outputs(), 4);
        sim.run_until(9 * NS - 1, u64::MAX);
        assert_eq!(sim.signal(4), Signal::Z);
        sim.run_until(9 * NS, u64::MAX);
        assert_eq!(sim.signal(4), Signal::strong(Value::Zero));
        assert_eq!(sim.signal(7), Signal::strong(Value::X));
        assert_eq!(sim.pending_outputs(), 0);

        sim.drive_level("a", 2, Value::Zero);
        let outcome = sim.settle(sim.time() + 100 * NS, u64::MAX);
        assert_eq!(
            outcome,
            Outcome {
                events: 1,
                complete: true
            }
        );
        assert_eq!(sim.time(), 18 * NS);
        assert_eq!(sim.signal(4), Signal::strong(Value::One));
    }

    #[test]
    fn each_output_has_a_delay_of_its_own() {
        let spec = parse_spec_toml(
            r#"
            name = "BUF2"
            package = "DIP-4"
            pins = ["A", "NC", "SLOW", "FAST"]
            delay_ns = 50

            [[output]]
            pin = "SLOW"
            expr = "A"

            [[output]]
            pin = "FAST"
            expr = "A"
            delay_ns = 9
            "#,
        )
        .unwrap();
        let mut sim = circuit(
            4,
            vec![Element::Chip {
                id: "U1".into(),
                def: Arc::new(ChipDef::compile(spec).unwrap()),
                nets: vec![0, 1, 2, 3],
            }],
        );
        sim.add_probe("slow", "slow", 2);
        sim.add_probe("fast", "fast", 3);
        sim.drive_level("a", 0, Value::One);
        sim.run_until(100 * NS, u64::MAX);
        let high_from = |time: Time| [(0, Signal::Z), (time, Signal::strong(Value::One))];
        assert_eq!(sim.probes()[0].changes, high_from(50 * NS));
        assert_eq!(sim.probes()[1].changes, high_from(9 * NS));
    }

    #[test]
    fn short_pulses_are_swallowed() {
        let mut sim = nand_circuit(vec![]);
        sim.drive_level("a", 2, Value::One);
        sim.drive_level("b", 3, Value::One);
        sim.run_until(20 * NS, u64::MAX);
        assert_eq!(sim.signal(4), Signal::strong(Value::Zero));
        // A 3 ns low pulse on an input is shorter than the 9 ns delay.
        sim.drive_level("a", 2, Value::Zero);
        assert_eq!(sim.pending_outputs(), 1);
        sim.run_until(23 * NS, u64::MAX);
        sim.drive_level("a", 2, Value::One);
        assert_eq!(sim.pending_outputs(), 0);
        sim.run_until(60 * NS, u64::MAX);
        assert_eq!(sim.signal(4), Signal::strong(Value::Zero));
    }

    #[test]
    fn floating_inputs_give_unknown_outputs_and_a_warning() {
        let mut sim = nand_circuit(vec![]);
        sim.add_probe("y", "y", 4);
        sim.drive_level("a", 2, Value::One);
        sim.settle(100 * NS, u64::MAX);
        // 1A = 1, 1B floating: the output cannot be known.
        assert_eq!(sim.signal(4), Signal::strong(Value::X));
        let diagnostics = sim.diagnostics();
        let floating = diagnostics
            .iter()
            .find(|d| d.code == "floating_input")
            .unwrap();
        assert_eq!(floating.severity, Severity::Warning);
        assert!(
            floating.message.contains("1B (pin 2) is floating"),
            "{}",
            floating.message
        );
        // The other three gates are unused; that is only worth a note.
        let unused = diagnostics
            .iter()
            .find(|d| d.code == "unused_input")
            .unwrap();
        assert_eq!(unused.severity, Severity::Info);
        assert!(unused.message.contains("2A (pin 4)"));
        assert!(!unused.message.contains("1B"));
        // A NAND with one input at 0 does not care about the other.
        sim.drive_level("a", 2, Value::Zero);
        sim.settle(200 * NS, u64::MAX);
        assert_eq!(sim.signal(4), Signal::strong(Value::One));
    }

    #[test]
    fn a_chip_without_power_drives_nothing() {
        // Same chip, but its VCC pin is on net 13, which nothing powers.
        let mut sim = circuit(
            15,
            vec![
                power(VCC, GND),
                chip(
                    "U1",
                    "74HC00",
                    vec![2, 3, 4, 5, 6, 7, GND, 8, 9, 10, 11, 12, 13, 14],
                ),
                button("SW1", VCC, 14),
            ],
        );
        sim.drive_level("a", 2, Value::One);
        sim.drive_level("b", 3, Value::One);
        sim.settle(100 * NS, u64::MAX);
        assert_eq!(sim.chip_powered("U1"), Some(false));
        assert_eq!(sim.signal(4), Signal::Z);
        let diagnostics = sim.diagnostics();
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].code, "unpowered");
        assert!(
            diagnostics[0].message.contains("VCC (pin 14) reads Z"),
            "{}",
            diagnostics[0].message
        );
        // Connect power: the chip wakes up.
        sim.set_switch("SW1", true);
        sim.settle(sim.time() + 100 * NS, u64::MAX);
        assert_eq!(sim.chip_powered("U1"), Some(true));
        assert_eq!(sim.signal(4), Signal::strong(Value::Zero));
    }

    #[test]
    fn open_drain_outputs_make_a_wired_and() {
        // Two 74HC03 gates share net 4, pulled up through R1.
        let mut sim = circuit(
            14,
            vec![
                power(VCC, GND),
                chip(
                    "U1",
                    "74HC03",
                    vec![2, 3, 4, 5, 6, 4, GND, 8, 9, 10, 11, 12, 13, VCC],
                ),
                resistor("R1", VCC, 4),
            ],
        );
        let set = |sim: &mut Sim, levels: [u8; 4]| {
            for (net, level) in [2, 3, 5, 6].into_iter().zip(levels) {
                sim.drive_level(&format!("in{net}"), net, Value::from_bool(level == 1));
            }
            sim.settle(sim.time() + 100 * NS, u64::MAX);
            sim.signal(4)
        };
        // Neither gate pulls low: the pull-up wins.
        assert_eq!(set(&mut sim, [0, 0, 0, 0]), Signal::weak(Value::One));
        // One gate pulls low.
        assert_eq!(set(&mut sim, [1, 1, 0, 0]), Signal::strong(Value::Zero));
        assert_eq!(set(&mut sim, [0, 0, 1, 1]), Signal::strong(Value::Zero));
        // Both pull low: no fight, they agree.
        assert_eq!(set(&mut sim, [1, 1, 1, 1]), Signal::strong(Value::Zero));
        assert!(!codes(&sim).contains(&"contention"));
    }

    #[test]
    fn push_pull_outputs_tied_together_fight() {
        let mut sim = circuit(
            14,
            vec![
                power(VCC, GND),
                chip(
                    "U1",
                    "74HC00",
                    vec![2, 3, 4, 5, 6, 4, GND, 8, 9, 10, 11, 12, 13, VCC],
                ),
            ],
        );
        for (net, level) in [(2, 1), (3, 1), (5, 0), (6, 0)] {
            sim.drive_level(&format!("in{net}"), net, Value::from_bool(level == 1));
        }
        sim.settle(100 * NS, u64::MAX);
        assert_eq!(sim.signal(4), Signal::strong(Value::X));
        let diagnostics = sim.diagnostics();
        assert_eq!(diagnostics[0].code, "contention");
        assert_eq!(
            diagnostics[0].message,
            "bus contention on n4: U1.6 (2Y) drives 1 while U1.3 (1Y) drives 0"
        );
        assert_eq!(diagnostics[0].parts, ["U1"]);
    }

    #[test]
    fn diagnostics_come_most_severe_first() {
        // In the order of the parts, the note that U1 has gates to spare
        // would come before the warning that U2 has no power.
        let mut sim = circuit(
            29,
            vec![
                power(VCC, GND),
                chip(
                    "U1",
                    "74HC00",
                    vec![2, 3, 4, 5, 6, 7, GND, 8, 9, 10, 11, 12, 13, VCC],
                ),
                chip("U2", "74HC00", (14..28).collect()),
            ],
        );
        sim.drive_level("a", 28, Value::One);
        sim.drive_level("b", 28, Value::Zero);
        let found: Vec<(Severity, &str)> = sim
            .diagnostics()
            .iter()
            .map(|d| (d.severity, d.code))
            .collect();
        assert_eq!(
            found,
            [
                (Severity::Error, "contention"),
                (Severity::Warning, "unpowered"),
                (Severity::Info, "unused_input"),
            ]
        );
    }

    /// Put a chip spec through its own test vectors, which say in a line or
    /// two what a register does. Returns the ones that went wrong.
    fn run_vectors(spec: &str) -> Vec<String> {
        let spec = parse_spec_toml(spec).unwrap();
        Arc::new(ChipDef::compile(spec).unwrap()).run_tests()
    }

    #[test]
    fn an_enable_counts_as_it_was_before_the_clock_edge() {
        let failures = run_vectors(
            r#"
            name = "DFFE"
            package = "DIP-4"
            pins = ["EN", "D", "CLK", "Q"]

            [[register]]
            name = "ff"
            clock = "CLK"
            next = "D"
            enable = "EN"

            [[output]]
            pin = "Q"
            expr = "ff"

            [[test]]
            inputs = ["EN", "D", "CLK"]
            outputs = ["Q"]
            vectors = [
                "100 X", "101 0", # enabled: the edge loads D
                "010 0", "111 0", # EN comes together with the edge: too late
                "110 0", "011 1", # EN goes together with the edge: in time
            ]
            "#,
        );
        assert_eq!(failures, Vec::<String>::new());
    }

    #[test]
    fn an_unknown_input_spoils_a_register_only_if_it_could_change_it() {
        // A Z lets go of a pin, and what the chip reads there is anybody's
        // guess.
        let failures = run_vectors(
            r#"
            name = "DFF"
            package = "DIP-6"
            pins = ["CLR", "PRE", "D", "CLK", "NC", "Q"]

            [[register]]
            name = "ff"
            clock = "CLK"
            next = "D"
            clear = "CLR"
            preset = "PRE"

            [[output]]
            pin = "Q"
            expr = "ff"

            [[test]]
            name = "the clock"
            inputs = ["CLR", "PRE", "D", "CLK"]
            outputs = ["Q"]
            vectors = [
                "1000 0", "0000 0", "000Z 0", # an edge would load a 0 over a 0
                "1010 0", "0010 0", "001Z X", # an edge would load a 1
                "101Z 0", "0011 X",           # high now: since when?
            ]

            [[test]]
            name = "clear and preset"
            inputs = ["CLR", "PRE", "D", "CLK"]
            outputs = ["Q"]
            vectors = [
                "1000 0", "0000 0", "Z000 0", "0Z00 X",
                "0100 1", "0000 1", "0Z00 1", "Z000 X",
            ]
            "#,
        );
        assert_eq!(failures, Vec::<String>::new());
    }

    #[test]
    fn clock_driver_toggles_on_schedule() {
        let mut sim = circuit(3, vec![]);
        sim.drive_clock("clk", 2, 10 * NS, 4 * NS);
        assert!(sim.add_probe("clk", "clk", 2));
        assert!(!sim.add_probe("clk", "other", 2));
        let outcome = sim.run_until(25 * NS, u64::MAX);
        assert_eq!(
            outcome,
            Outcome {
                events: 4,
                complete: true
            }
        );
        assert_eq!(sim.time(), 25 * NS);
        let seen: Vec<(Time, char)> = sim.probes()[0]
            .changes
            .iter()
            .map(|(t, s)| (*t, s.level()))
            .collect();
        // Low for 6 ns, high for 4 ns, repeating.
        assert_eq!(
            seen,
            [
                (0, '0'),
                (6 * NS, '1'),
                (10 * NS, '0'),
                (16 * NS, '1'),
                (20 * NS, '0')
            ]
        );
        // Settle ignores a free-running clock: nothing else is pending.
        assert_eq!(
            sim.settle(sim.time() + 1000 * NS, u64::MAX),
            Outcome {
                events: 0,
                complete: true
            }
        );
        assert_eq!(sim.time(), 25 * NS);
        // Replacing the driver cancels the old schedule.
        sim.drive_level("clk", 2, Value::One);
        assert_eq!(sim.run_until(100 * NS, u64::MAX).events, 0);
        assert_eq!(sim.signal(2), Signal::strong(Value::One));
    }

    #[test]
    fn the_event_budget_stops_a_runaway() {
        // A NAND gate feeding its own input: a ring oscillator, gated by 1A.
        // (An inverter alone would sit at X forever: not-X is X.)
        let mut sim = circuit(
            14,
            vec![
                power(VCC, GND),
                chip(
                    "U1",
                    "74HC00",
                    vec![3, 2, 2, 5, 6, 7, GND, 8, 9, 10, 11, 12, 13, VCC],
                ),
            ],
        );
        sim.drive_level("enable", 3, Value::Zero);
        sim.run_until(20 * NS, u64::MAX);
        assert_eq!(sim.signal(2), Signal::strong(Value::One));
        assert_eq!(sim.pending_outputs(), 0);

        // Enabled, it flips every 9 ns for as long as anyone lets it run.
        sim.drive_level("enable", 3, Value::One);
        let outcome = sim.run_until(1_000_000 * NS, 100);
        assert_eq!(
            outcome,
            Outcome {
                events: 100,
                complete: false
            }
        );
        assert_eq!(sim.time(), (20 + 100 * 9) * NS);

        // It never settles either: settle gives up at its deadline.
        let outcome = sim.settle(sim.time() + 400 * NS, u64::MAX);
        assert_eq!(
            outcome,
            Outcome {
                events: 44,
                complete: false
            }
        );
        assert_eq!(sim.time(), (920 + 400) * NS);
        assert!(sim.pending_outputs() > 0);

        sim.drive_level("enable", 3, Value::Zero);
        assert!(sim.settle(sim.time() + 400 * NS, u64::MAX).complete);
        assert_eq!(sim.signal(2), Signal::strong(Value::One));
    }

    #[test]
    fn settle_has_an_event_budget_as_well() {
        // While the button is held, the output of gate 1 is its own input 1B:
        // a ring oscillator again, gated by 1A.
        let mut sim = nand_circuit(vec![button("LOOP", 4, 3)]);
        sim.set_switch("LOOP", true);
        sim.drive_level("enable", 2, Value::Zero);
        assert!(sim.settle(sim.time() + 100 * NS, 100).complete);

        let start = sim.time();
        sim.drive_level("enable", 2, Value::One);
        let outcome = sim.settle(start + 1_000_000 * NS, 100);
        assert_eq!(
            outcome,
            Outcome {
                events: 100,
                complete: false
            }
        );
        // It stopped at the last of them, long before its deadline.
        assert_eq!(sim.time(), start + 100 * 9 * NS);
        assert!(sim.pending_outputs() > 0);
    }

    #[test]
    fn what_a_circuit_settles_to_can_be_asked_without_time_passing() {
        let mut sim = nand_circuit(vec![button("LOOP", 4, 3)]);
        sim.add_probe("y", "y", 4);
        sim.drive_level("a", 2, Value::One);
        sim.drive_level("b", 3, Value::One);
        // Gate 1 has yet to answer: its output is nothing, and will be 0.
        assert_eq!(sim.signal(4), Signal::Z);
        let settled = |sim: &Sim, max_events| {
            let mut ahead = sim.ahead();
            let complete = ahead.settle(Time::MAX, max_events).complete;
            assert_eq!(complete, ahead.pending_outputs() == 0);
            ahead
        };
        let ahead = settled(&sim, u64::MAX);
        assert_eq!(ahead.signal(4), Signal::strong(Value::Zero));
        assert_eq!((ahead.time(), ahead.pending_outputs()), (9 * NS, 0));
        assert!(ahead.probes().is_empty());
        // The circuit itself is where it was, and goes on as it would have.
        assert_eq!((sim.time(), sim.pending_outputs(), sim.events()), (0, 4, 0));
        assert_eq!(sim.signal(4), Signal::Z);
        sim.run_until(9 * NS, u64::MAX);
        assert_eq!(sim.signal(4), ahead.signal(4));
        assert_eq!(sim.events(), ahead.events());
        assert_eq!(
            sim.probes()[0].changes,
            [(0, Signal::Z), (9 * NS, Signal::strong(Value::Zero))]
        );
        // One that has settled is what it settles to, at once.
        sim.run_until(50 * NS, u64::MAX);
        let ahead = settled(&sim, u64::MAX);
        assert_eq!((ahead.time(), ahead.events()), (50 * NS, sim.events()));
        assert_eq!(ahead.signal(4), sim.signal(4));

        // A clock stands still in the copy: what is asked is what the
        // chips make of the levels that are there now. Here input A of the
        // gate is low for 5 ns and then high, which a gate that takes 9 ns
        // to answer never shows: it is high by the time the gate has
        // answered that it is low.
        sim.remove_driver("a");
        sim.drive_clock("a", 2, 10 * NS, 5 * NS);
        let ahead = settled(&sim, u64::MAX);
        assert_eq!(ahead.signal(2), Signal::strong(Value::Zero));
        assert_eq!(ahead.signal(4), Signal::strong(Value::One));
        assert_eq!(ahead.time(), 59 * NS);
        sim.run_until(59 * NS, u64::MAX);
        assert_eq!(sim.signal(2), Signal::strong(Value::One));
        assert_eq!(sim.signal(4), Signal::strong(Value::Zero));
        sim.remove_driver("a");
        sim.drive_level("a", 2, Value::One);
        sim.run_until(100 * NS, u64::MAX);

        // And one that never settles is taken as it is after so many
        // events: here a ring oscillator that flips every 9 ns.
        sim.remove_driver("b");
        sim.set_switch("LOOP", true);
        let start = sim.time();
        let ahead = settled(&sim, 100);
        assert_eq!(ahead.time(), start + 100 * 9 * NS);
        assert!(ahead.pending_outputs() > 0);
        assert_eq!(sim.time(), start);
    }

    #[test]
    fn whether_the_chips_leave_a_computer_on_can_be_asked_without_time_passing() {
        // Three inverters in a row, 8 ns each, and a NAND gate, 9 ns, of
        // what goes into the first and what comes out of the last: when A
        // goes high, the NAND gate is low for the 24 ns that the row takes.
        // It has the enable pin of an ESP32. The row has the reset pin of a
        // computer module, which goes low after those 24 ns and stays low.
        let [a, b, c, d, en]: [NetId; 5] = [2, 3, 4, 5, 6];
        const ESP32: NetId = 7;
        const MODULE: NetId = ESP32 + 38;
        let mut esp32: Vec<NetId> = (ESP32..MODULE).collect();
        esp32[ESP32_EN] = en;
        let mut module: Vec<NetId> = (MODULE..MODULE + 20).collect();
        (module[COMPUTER_VCC], module[COMPUTER_GND]) = (VCC, GND);
        module[COMPUTER_RST] = d;
        let row = vec![a, b, b, c, c, d, GND, 65, GND, 66, GND, 67, GND, VCC];
        let gate = vec![a, d, en, GND, GND, 68, GND, 69, GND, GND, 70, GND, GND, VCC];
        let mut sim = circuit(
            71,
            vec![
                power(VCC, GND),
                chip("U1", "74HC04", row),
                chip("U2", "74HC00", gate),
                Element::Computer {
                    id: "ESP1".into(),
                    kind: ComputerKind::Esp32,
                    pins: esp32,
                },
                Element::Computer {
                    id: "CPU1".into(),
                    kind: ComputerKind::Module,
                    pins: module,
                },
            ],
        );
        let both = ["ESP1", "CPU1"];
        let on = |sim: &Sim| both.map(|id| sim.computer(id).unwrap().on());
        // Before anything has been put out, both are on. With A high from
        // the start, the ten outputs that there are change after 8 ns and 9
        // ns, and then C after 16 and D after 24: twelve changes, and it is
        // the last of them that puts the module in reset.
        sim.drive_level("a", a, Value::One);
        for (events, left) in [(11, [true, true]), (12, [true, false])] {
            let answer = sim.left_on(&both, 1000 * NS, events);
            assert_eq!(answer, left, "{events} events from the start");
        }

        sim.drive_level("a", a, Value::Zero);
        assert!(sim.settle(1000 * NS, u64::MAX).complete);
        assert_eq!(on(&sim), [true, true]);
        // With nothing in flight, there is nothing to wait for.
        assert_eq!(sim.left_on(&both, Time::MAX, u64::MAX), [true, true]);

        sim.drive_level("a", a, Value::One);
        let start = sim.time();
        let seen = (sim.computer("ESP1"), sim.events(), sim.pending_outputs());
        // Off by the end of that time is not left on: at the end is.
        for (span, left) in [
            (0, [true, true]),
            (9 * NS, [true, true]),
            (9 * NS + 1, [false, true]),
            (24 * NS, [false, true]),
            (24 * NS + 1, [false, false]),
            // The ESP32 is on again after 33 ns, and has been off.
            (1000 * NS, [false, false]),
            (Time::MAX, [false, false]),
        ] {
            assert_eq!(sim.left_on(&both, span, u64::MAX), left, "{span} ps");
        }
        let mut whole = sim.ahead();
        assert!(whole.settle(Time::MAX, u64::MAX).complete);
        assert_eq!(on(&whole), [true, false]);
        // The answers are in the order of the questions, and about whom
        // they ask. One that is not there is not left on.
        let ask = |ids: &[&str]| sim.left_on(ids, 20 * NS, u64::MAX);
        assert_eq!(ask(&["CPU1", "ESP1"]), [true, false]);
        assert_eq!(ask(&["CPU1"]), [true]);
        assert_eq!(ask(&["CPU2", "CPU1"]), [false, true]);
        assert!(ask(&[]).is_empty());
        // The changes come one after the other, B, EN, C and D: what is
        // more events away than it may take is not seen.
        for (events, left) in [
            (0, [true, true]),
            (1, [true, true]),
            (2, [false, true]),
            (3, [false, true]),
            (4, [false, false]),
        ] {
            let answer = sim.left_on(&both, 1000 * NS, events);
            assert_eq!(answer, left, "{events} events");
        }
        // Nothing of all this has happened.
        assert_eq!((sim.time(), on(&sim)), (start, [true, true]));
        assert_eq!(
            (sim.computer("ESP1"), sim.events(), sim.pending_outputs()),
            seen
        );

        // One that is off is not left on, whatever becomes of it.
        sim.run_until(start + 10 * NS, u64::MAX);
        assert_eq!(on(&sim), [false, true]);
        assert_eq!(sim.left_on(&both, 5 * NS, u64::MAX), [false, true]);
        assert_eq!(sim.left_on(&both, 1000 * NS, u64::MAX), [false, false]);

        // A clock is not a chip: its next edge would have the NAND gate go
        // low, and it is not asked about that.
        sim.drive_level("a", a, Value::Zero);
        sim.settle(sim.time() + 1000 * NS, u64::MAX);
        sim.remove_driver("a");
        sim.drive_clock("a", a, 200 * NS, 100 * NS);
        while sim.signal(a).is_high() || sim.pending_outputs() > 0 {
            sim.run_until(sim.time() + NS, u64::MAX);
        }
        let epoch = |sim: &Sim| sim.computer("ESP1").unwrap().epoch;
        let before = epoch(&sim);
        assert_eq!(sim.left_on(&both, Time::MAX, u64::MAX), [true, true]);
        sim.run_until(sim.time() + 200 * NS, u64::MAX);
        assert_eq!(epoch(&sim), before + 1);
    }

    #[test]
    fn a_run_can_end_where_the_enable_pin_of_an_esp32_acts() {
        // An ESP32 whose enable pin a clock has low for the first
        // nanosecond of every microsecond, and beside it a computer module
        // whose reset pin another clock has low for 100 ns of every 300.
        const ESP32: NetId = 2;
        const MODULE: NetId = ESP32 + 38;
        let computer = |id: &str, kind: ComputerKind, first: NetId| Element::Computer {
            id: id.into(),
            kind,
            pins: (first..first + kind.pins().len()).collect(),
        };
        let board = || {
            let mut sim = circuit(
                MODULE + 20,
                vec![
                    power(MODULE + COMPUTER_VCC, MODULE + COMPUTER_GND),
                    computer("ESP1", ComputerKind::Esp32, ESP32),
                    computer("CPU1", ComputerKind::Module, MODULE),
                ],
            );
            sim.drive_clock("en", ESP32 + ESP32_EN, 1000 * NS, 999 * NS);
            sim.drive_clock("rst", MODULE + COMPUTER_RST, 300 * NS, 200 * NS);
            sim
        };
        let until = 2500 * NS;
        let mut sim = board();
        let (mut ends, mut events) = (Vec::new(), 0);
        while sim.time() < until {
            let outcome = sim.run_until_enable(until, u64::MAX);
            assert!(outcome.complete);
            events += outcome.events;
            ends.push((sim.time(), sim.computer("ESP1").unwrap().on()));
        }
        // It ends each time the ESP32 is let go and each time it is put in
        // reset, and not for the module.
        assert_eq!(
            ends,
            [
                (NS, true),
                (1000 * NS, false),
                (1001 * NS, true),
                (2000 * NS, false),
                (2001 * NS, true),
                (until, true),
            ]
        );
        // What happens on the way is what happens in any other run, which
        // passes over all of that.
        let mut whole = board();
        let outcome = whole.run_until(until, u64::MAX);
        assert_eq!((whole.time(), outcome.complete), (until, true));
        assert_eq!(outcome.events, events);
        for (id, epoch) in [("ESP1", 3), ("CPU1", 9)] {
            assert_eq!(sim.computer(id), whole.computer(id), "{id}");
            assert_eq!(sim.computer(id).unwrap().epoch, epoch, "{id}");
        }
        // It has a budget of events as any other has.
        assert_eq!(
            board().run_until_enable(until, 0),
            Outcome {
                events: 0,
                complete: false
            }
        );
    }

    #[test]
    fn a_run_ends_as_well_where_an_esp32_is_in_reset_for_no_time_at_all() {
        // GPIO2 of an ESP32 is wired to its own enable pin and is low, and
        // a buffer drives the two of them high against that, which leaves
        // them at neither level, and so not low. When the buffer lets go
        // the enable pin is low: the ESP32 is in reset and lets go of
        // GPIO2, and the enable pin is high again.
        const OE: NetId = 2;
        const ESP32: NetId = 3;
        let (gpio2, en) = (ComputerKind::Esp32.line_pin(2).unwrap(), ESP32 + ESP32_EN);
        let mut pins: Vec<NetId> = (ESP32..ESP32 + 38).collect();
        pins[gpio2] = en;
        // (The other three buffers have nothing to do.)
        let buffer = vec![
            OE, VCC, en, VCC, GND, 41, GND, 42, GND, VCC, 43, GND, VCC, VCC,
        ];
        let mut sim = circuit(
            44,
            vec![
                power(VCC, GND),
                chip("U1", "74HC125", buffer),
                Element::Computer {
                    id: "ESP1".into(),
                    kind: ComputerKind::Esp32,
                    pins,
                },
            ],
        );
        sim.drive_level("oe", OE, Value::Zero);
        sim.settle(100 * NS, u64::MAX);
        let mut low = vec![Signal::Z; 38];
        low[gpio2] = Signal::strong(Value::Zero);
        assert!(sim.set_computer_pins("ESP1", &low));
        let before = sim.computer("ESP1").unwrap();
        assert!(before.on());

        let start = sim.time();
        sim.drive_level("oe", OE, Value::One);
        // Which is not to be left on, however short it is.
        assert_eq!(sim.left_on(&["ESP1"], 10 * NS, u64::MAX), [true]);
        assert_eq!(sim.left_on(&["ESP1"], 1000 * NS, u64::MAX), [false]);
        assert!(sim.run_until_enable(start + 1000 * NS, u64::MAX).complete);
        assert_eq!(sim.time(), start + 10 * NS);
        let after = sim.computer("ESP1").unwrap();
        assert_eq!((after.on(), after.epoch), (true, before.epoch + 1));
    }

    #[test]
    fn rebuild_keeps_time_state_and_attachments() {
        let mut sim = nand_circuit(vec![button("SW1", VCC, 3)]);
        sim.drive_level("a", 2, Value::One);
        sim.set_switch("SW1", true);
        sim.drive_clock("clk", 14, 10 * NS, 5 * NS);
        sim.add_probe("y", "y", 4);
        sim.run_until(22 * NS, u64::MAX);
        assert_eq!(sim.signal(4), Signal::strong(Value::Zero));

        // Rebuild with an identical netlist (as after an unrelated edit).
        let elements = sim.netlist().elements.clone();
        let nets = sim.netlist().nets.clone();
        let keys: BTreeMap<&str, NetId> = [("a", 2), ("clk", 14), ("y", 4)].into();
        sim.rebuild(
            Netlist {
                nets,
                elements,
                strip_net: Vec::new(),
            },
            &|key| keys.get(key).copied(),
        );

        assert_eq!(sim.time(), 22 * NS);
        assert_eq!(sim.switch_closed("SW1"), Some(true));
        // The output did not glitch: it is still driven and nothing is pending.
        assert_eq!(sim.signal(4), Signal::strong(Value::Zero));
        assert_eq!(sim.pending_outputs(), 0);
        assert_eq!(sim.probes()[0].changes.len(), 2);
        // The clock kept its phase: next edges at 25 ns and 30 ns.
        assert_eq!(sim.signal(14).level(), '0');
        sim.run_until(25 * NS, u64::MAX);
        assert_eq!(sim.signal(14).level(), '1');
        sim.run_until(30 * NS, u64::MAX);
        assert_eq!(sim.signal(14).level(), '0');

        // A rebuild that drops an attachment point drops what was attached.
        let elements = sim.netlist().elements.clone();
        let nets = sim.netlist().nets.clone();
        sim.rebuild(
            Netlist {
                nets,
                elements,
                strip_net: Vec::new(),
            },
            &|key| (key != "clk").then(|| keys[key]),
        );
        assert_eq!(sim.drivers().map(|(key, _)| key).collect::<Vec<_>>(), ["a"]);
        assert_eq!(sim.signal(14), Signal::Z);
    }

    #[test]
    fn whatever_a_front_end_shows_counts_as_a_change() {
        // All of this is to be seen on the board, though every net stays at
        // the level that it has.
        type Action = fn(&mut Sim);
        let actions: [(&str, Action); 7] = [
            ("a driver is clipped on", |sim| {
                sim.drive_level("vcc", VCC, Value::One)
            }),
            ("a clock is clipped on, and starts low", |sim| {
                sim.drive_clock("gnd", GND, 10 * NS, 5 * NS)
            }),
            ("several drivers are set at once", |sim| {
                sim.drive_levels(&[("vcc", VCC, None), ("gnd", GND, Some(Value::Zero))])
            }),
            ("a driver is taken off", |sim| {
                assert!(sim.remove_driver("gnd"))
            }),
            ("a button is pressed", |sim| {
                assert!(sim.set_switch("SW1", true))
            }),
            ("a net is watched", |sim| {
                assert!(sim.add_probe("n2", "n2", 2))
            }),
            ("a net is no longer watched", |sim| {
                assert!(sim.remove_probe("n2"))
            }),
        ];
        let mut sim = circuit(4, vec![power(VCC, GND), button("SW1", 2, 3)]);
        let levels = |sim: &Sim| (0..4).map(|net| sim.signal(net)).collect::<Vec<_>>();
        let before = levels(&sim);
        for (what, action) in actions {
            let count = sim.changes();
            action(&mut sim);
            assert_ne!(sim.changes(), count, "{what}");
            assert_eq!(levels(&sim), before, "{what}");
        }
        // Time that merely passes does not count: a server tells its clients the
        // time by itself, without sending them the whole state again.
        let count = sim.changes();
        sim.run_until(1000 * NS, u64::MAX);
        assert_eq!(sim.changes(), count);
    }

    #[test]
    fn restart_returns_to_time_zero() {
        let mut sim = nand_circuit(vec![button("SW1", VCC, 3)]);
        sim.drive_level("a", 2, Value::One);
        sim.set_switch("SW1", true);
        sim.add_probe("y", "y", 4);
        sim.run_until(50 * NS, u64::MAX);
        assert_eq!(sim.signal(4), Signal::strong(Value::Zero));
        sim.restart();
        assert_eq!(sim.time(), 0);
        assert_eq!(sim.events(), 0);
        assert_eq!(sim.drivers().count(), 0);
        assert_eq!(sim.switch_closed("SW1"), Some(false));
        assert_eq!(sim.signal(4), Signal::Z);
        assert_eq!(sim.probes()[0].changes, [(0, Signal::Z)]);
    }

    #[test]
    fn runs_are_reproducible() {
        let run = || {
            let mut sim = nand_circuit(vec![resistor("R1", 4, 8), led("LED1", 8, GND)]);
            sim.add_probe("y", "y", 4);
            sim.drive_clock("a", 2, 40 * NS, 20 * NS);
            sim.drive_clock("b", 3, 100 * NS, 30 * NS);
            sim.run_until(1000 * NS, u64::MAX);
            (
                sim.probes()[0].changes.clone(),
                sim.events(),
                sim.led("LED1"),
            )
        };
        assert_eq!(run(), run());
        assert!(run().0.len() > 10);
    }

    #[test]
    fn a_chip_with_no_power_pins_is_always_on() {
        let spec = parse_spec_toml(
            "name = \"BUF\"\npackage = \"DIP-4\"\npins = [\"A\", \"NC\", \"NC\", \"Y\"]\ndelay_ns = 0\n\
             [[output]]\npin = \"Y\"\nexpr = \"A\"\n",
        )
        .unwrap();
        let def = Arc::new(ChipDef::compile(spec).unwrap());
        let mut sim = circuit(
            4,
            vec![Element::Chip {
                id: "U1".into(),
                def,
                nets: vec![0, 1, 2, 3],
            }],
        );
        sim.drive_level("a", 0, Value::One);
        // A zero delay still takes one picosecond.
        assert_eq!(sim.signal(3), Signal::Z);
        sim.run_until(1, u64::MAX);
        assert_eq!(sim.signal(3), Signal::strong(Value::One));
        assert!(codes(&sim).is_empty());
    }
}
