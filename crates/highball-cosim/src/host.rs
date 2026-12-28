//! The host: a session, plus a running machine for every computer on its
//! board that has power and something to run. A computer module's machine
//! is a Spike; a Raspberry Pi's is a QEMU.

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::time::Instant;

use highball_core::Session;
use highball_core::error::{Error, Result};
use highball_core::logic::{Signal, Value};
use highball_core::project::{COMPUTER_VIDEO, ComputerKind, Firmware, PartSpec, SCREEN_SIZE};
use highball_core::session::{DEFAULT_MAX_EVENTS, DEFAULT_SETTLE, envelope};
use highball_core::time::{Dur, NS, Time, format_time};
use serde::Deserialize;
use serde_json::{Value as Json, json};

use crate::machine;
use crate::qemu::{self, Qemu};
use crate::spike::{Boot, Emulator, Pins, Ran, Spike, TICK, checksum};

/// The longest a machine is let run without being asked how it is doing:
/// 1 ms of its time. Shorter makes no difference to what happens, only to
/// how soon a caller with a deadline gets its answer.
const LEASE_TICKS: u64 = 10_000;
const LEASE: Time = LEASE_TICKS * TICK;
/// How much of what a machine has printed is kept.
const CONSOLE_BYTES: usize = 4 << 20;

fn error(code: &'static str, message: impl Into<String>) -> Error {
    Error::new(code, message)
}

/// What runs a computer's processor.
enum Engine {
    Spike(Box<Emulator>),
    Qemu(Box<qemu::Emulator>),
}

enum Running {
    Up(Engine),
    /// Its program ended, or it switched itself off, or what ran it went.
    Halted {
        code: Option<i32>,
        said: String,
    },
    /// It asked to be started again, and will be when the board gets to
    /// where it stopped.
    Restarting,
    /// It could not be started.
    Failed(String),
}

/// The machine of one computer.
struct Machine {
    /// What it is the machine of, what it was started with, and in which
    /// life of the computer: when the last two are no longer true of the
    /// board, the machine is over.
    kind: ComputerKind,
    firmware: Firmware,
    epoch: u64,
    running: Running,
    /// Board time at which its next time slice starts.
    clock: Time,
    /// Board time at which it was started, and the how-manieth start of
    /// this computer that was.
    since: Time,
    boot: u64,
    /// What it has done to its pins that the board has yet to see: what
    /// each of them drives from then on. `None` is its last act: letting go
    /// of all of them, as its program ends.
    pending: VecDeque<(Time, Option<Vec<Signal>>)>,
    /// Everything it has printed, less `dropped` bytes from the start.
    console: Vec<u8>,
    dropped: u64,
}

/// How far [`Host::advance`] got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Advance {
    /// Board events processed.
    pub events: u64,
    /// The time asked for was reached.
    pub reached: bool,
    /// It was not reached because the event budget ran out.
    pub busy: bool,
}

/// A picture off a screen.
pub struct Frame {
    /// The computer it comes from.
    pub source: String,
    pub width: u32,
    pub height: u32,
    /// Changes when the picture does.
    pub checksum: u64,
    /// Four bytes a pixel: red, green, blue, and 255.
    pub rgba: Vec<u8>,
}

pub struct Host {
    session: Session,
    /// Where firmware files that the project names are looked for first.
    dir: Option<PathBuf>,
    spike: Option<Spike>,
    qemu: Option<Qemu>,
    machines: BTreeMap<String, Machine>,
    /// How many times each computer has been started.
    boots: BTreeMap<String, u64>,
    /// Bumped when anything about a machine that the state reports changes.
    changes: u64,
}

impl Default for Host {
    fn default() -> Self {
        Host::new(Session::default())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StepArgs {
    duration: Dur,
    #[serde(default)]
    max_events: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SettleArgs {
    #[serde(default)]
    max: Option<Dur>,
    #[serde(default)]
    max_events: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DirArgs {
    #[serde(default)]
    path: Option<PathBuf>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SaveArgs {
    /// The directory of the file that the project is being saved to.
    #[serde(default)]
    dir: Option<PathBuf>,
}

/// A path as it is, less the `.` and `..` in it: what it would lead to,
/// were there no links on the way.
fn tidy(path: &Path) -> PathBuf {
    let mut tidy = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                tidy.pop();
            }
            other => tidy.push(other),
        }
    }
    tidy
}

/// The way from the directory `from` to `to`: `../firmware/blink.elf`.
/// Both are whole paths, from the root.
fn way(from: &Path, to: &Path) -> PathBuf {
    let (from, to) = (tidy(from), tidy(to));
    let shared = from
        .components()
        .zip(to.components())
        .take_while(|(a, b)| a == b)
        .count();
    let mut way = PathBuf::new();
    for _ in from.components().skip(shared) {
        way.push("..");
    }
    way.extend(to.components().skip(shared));
    way
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConsoleArgs {
    id: String,
    #[serde(default)]
    from: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TypeArgs {
    id: String,
    text: String,
}

fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScreenArgs {
    id: String,
    #[serde(default = "default_true")]
    data: bool,
}

fn parse<T: serde::de::DeserializeOwned>(cmd: &str, mut request: Json) -> Result<T> {
    if let Some(args) = request.as_object_mut() {
        args.remove("cmd");
    }
    serde_json::from_value(request).map_err(|e| error("bad_request", format!("{cmd}: {e}")))
}

/// What the pins of a computer drive when those of them that its processor
/// works are in this state: bit `n` of each word is line `n`. A pin drives,
/// or is pulled one way or the other, or is left alone.
fn drive(kind: ComputerKind, drives: u32, high: u32, up: u32, down: u32) -> Vec<Signal> {
    let mut drive = vec![Signal::Z; kind.pins().len()];
    for line in 0..kind.lines() {
        let bit = |word: u32| word >> line & 1 == 1;
        drive[kind.line_pin(line)] = if bit(drives) {
            Signal::strong(Value::from_bool(bit(high)))
        } else if bit(up) {
            Signal::weak(Value::One)
        } else if bit(down) {
            Signal::weak(Value::Zero)
        } else {
            Signal::Z
        };
    }
    drive
}

/// What the twenty pins of a module drive when its GPIO block is in the
/// state `pins`. A running machine always sends a picture.
fn signals(pins: Pins) -> Vec<Signal> {
    let mut drive = drive(
        ComputerKind::Module,
        pins.enabled,
        pins.value,
        pins.pulled,
        0,
    );
    drive[COMPUTER_VIDEO] = Signal::strong(Value::One);
    drive
}

/// What Linux on a Pi is told when the project says nothing: its console
/// is the screen and the serial port on GPIO14 and GPIO15.
fn qemu_bootargs() -> &'static str {
    "console=tty0 console=ttyAMA0,115200"
}

/// A kernel command line as a Pi's kernel gets it here.
///
/// A Pi's own firmware reads `console=serial0`, which is how the command
/// line on a Pi's SD card names the serial port on the header, as the port
/// that is: here the full one, `ttyAMA0`. (The kernel itself knows no
/// `serial0`, and would have no console there.) And one processor runs (see
/// qemu.rs): Linux is not to wait for more.
fn pi_bootargs(bootargs: &str) -> String {
    let mut words: Vec<String> = bootargs
        .split_whitespace()
        .map(|word| match word.strip_prefix("console=serial0") {
            Some(rest) if rest.is_empty() || rest.starts_with(',') => {
                format!("console=ttyAMA0{rest}")
            }
            _ => word.to_string(),
        })
        .collect();
    if !words.iter().any(|word| word.starts_with("maxcpus=")) {
        words.push("maxcpus=1".to_string());
    }
    words.join(" ")
}

/// What the forty pins of a Pi's header drive.
fn pi_signals(pins: qemu::Pins) -> Vec<Signal> {
    drive(
        ComputerKind::Pi4,
        pins.drives,
        pins.high,
        pins.up,
        pins.down,
    )
}

/// How much of `bytes` can be shown as text without cutting a character in
/// two: all of it, less an unfinished UTF-8 sequence at the very end.
fn whole_characters(bytes: &[u8]) -> usize {
    for back in 1..=bytes.len().min(3) {
        let byte = bytes[bytes.len() - back];
        if byte & 0xc0 == 0x80 {
            continue; // in the middle of a sequence: look further back
        }
        let needs = match byte {
            0xc0..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf7 => 4,
            _ => 1,
        };
        return if needs > back {
            bytes.len() - back
        } else {
            bytes.len()
        };
    }
    bytes.len()
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let word = (chunk[0] as u32) << 16
            | (chunk.get(1).copied().unwrap_or(0) as u32) << 8
            | chunk.get(2).copied().unwrap_or(0) as u32;
        for (i, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            if i <= chunk.len() {
                text.push(ALPHABET[(word >> shift & 63) as usize] as char);
            } else {
                text.push('=');
            }
        }
    }
    text
}

impl Host {
    pub fn new(session: Session) -> Host {
        Host {
            session,
            dir: None,
            spike: None,
            qemu: None,
            machines: BTreeMap::new(),
            boots: BTreeMap::new(),
            changes: 0,
        }
    }

    pub fn session(&self) -> &Session {
        &self.session
    }

    /// Say where the project lives: firmware files it names are looked for
    /// there first, then in the current directory, then in the directory
    /// that `HIGHBALL_FIRMWARE` names. The command `dir` does the same.
    pub fn set_dir(&mut self, dir: Option<PathBuf>) {
        self.dir = dir;
    }

    /// Changes whenever something the state says about a machine does.
    pub fn changes(&self) -> u64 {
        self.changes
    }

    // ------------------------------------------------------------ machines

    fn find(&self, name: &str) -> Result<PathBuf> {
        let path = Path::new(name);
        let mut places: Vec<PathBuf> = Vec::new();
        if path.is_absolute() {
            places.push(path.to_path_buf());
        } else {
            places.extend(self.dir.as_ref().map(|dir| dir.join(path)));
            places.push(path.to_path_buf());
            let extra = std::env::var_os("HIGHBALL_FIRMWARE").filter(|dir| !dir.is_empty());
            places.extend(extra.map(|dir| PathBuf::from(dir).join(path)));
        }
        if let Some(found) = places.iter().find(|place| place.is_file()) {
            return Ok(found.canonicalize().unwrap_or_else(|_| found.clone()));
        }
        let looked: Vec<String> = places
            .iter()
            .map(|place| place.display().to_string())
            .collect();
        Err(error(
            "bad_firmware",
            format!(
                "the firmware file {name:?} was not found (looked for {})",
                looked.join(", ")
            ),
        ))
    }

    /// Start what runs a computer of this kind with this firmware.
    fn boot(&mut self, kind: ComputerKind, firmware: &Firmware) -> Result<Engine> {
        Ok(match kind {
            ComputerKind::Module => Engine::Spike(Box::new(self.boot_module(firmware)?)),
            ComputerKind::Pi4 => Engine::Qemu(Box::new(self.boot_pi(firmware)?)),
        })
    }

    fn boot_pi(&mut self, firmware: &Firmware) -> Result<qemu::Emulator> {
        let optional = |name: &str| (!name.is_empty()).then(|| self.find(name)).transpose();
        // A kernel with its device tree, or a program of the Pi's own.
        let kernel = match firmware.kernel.is_empty() {
            true => self.find(&firmware.elf)?,
            false => self.find(&firmware.kernel)?,
        };
        let linux = !firmware.kernel.is_empty();
        let dtb = if linux {
            optional(&firmware.dtb)?
        } else {
            None
        };
        let initrd = if linux {
            optional(&firmware.initrd)?
        } else {
            None
        };
        let sd = optional(&firmware.sd)?;
        let bootargs = match firmware.bootargs.is_empty() {
            true => pi_bootargs(qemu_bootargs()),
            false => pi_bootargs(&firmware.bootargs),
        };
        let qemu = match &self.qemu {
            Some(qemu) => qemu.clone(),
            None => self.qemu.insert(Qemu::locate()?).clone(),
        };
        qemu::Emulator::start(
            &qemu,
            &qemu::Boot {
                kernel,
                dtb,
                initrd,
                bootargs,
                sd,
            },
        )
    }

    fn boot_module(&mut self, firmware: &Firmware) -> Result<Emulator> {
        let elf = self.find(&firmware.elf)?;
        let optional = |name: &str| (!name.is_empty()).then(|| self.find(name)).transpose();
        let (kernel, initrd) = (optional(&firmware.kernel)?, optional(&firmware.initrd)?);
        // Spike leaves out, without a word, a file that does not fit in the
        // machine's memory. Better to say so than to start a machine that
        // looks for a kernel which is not there.
        let size = |path: &PathBuf| {
            let meta = std::fs::metadata(path);
            meta.map(|meta| meta.len())
                .map_err(|e| error("bad_firmware", format!("{}: {e}", path.display())))
        };
        let kernel_size = kernel.as_ref().map(size).transpose()?;
        let initrd_size = initrd.as_ref().map(size).transpose()?;
        let initrd_range = machine::fit(kernel_size, initrd_size).map_err(|what| {
            let named = if what.starts_with("the kernel") {
                &firmware.kernel
            } else {
                &firmware.initrd
            };
            error("bad_firmware", format!("{what}: {named:?}"))
        })?;
        let bootargs = if firmware.bootargs.is_empty() && kernel.is_some() {
            machine::DEFAULT_BOOTARGS
        } else {
            &firmware.bootargs
        };
        let spike = match &self.spike {
            Some(spike) => spike.clone(),
            None => self.spike.insert(Spike::locate()?).clone(),
        };
        Emulator::start(
            &spike,
            &Boot {
                elf,
                kernel,
                initrd,
                dtb: machine::device_tree(bootargs, initrd_range, SCREEN_SIZE),
                isa: machine::ISA.to_string(),
                ram_mib: machine::RAM_MIB,
                screen: SCREEN_SIZE,
            },
        )
    }

    /// Let go of every pin of a computer: its machine is no more.
    fn release(&mut self, id: &str) {
        let pins = self
            .session
            .sim()
            .computer_reads(id)
            .map_or(0, |pins| pins.len());
        let released = vec![Signal::Z; pins];
        self.session.sim_mut().set_computer_pins(id, &released);
    }

    /// Whether the machine of `id`, if it has one, is still the machine of
    /// what is on the board: the same firmware, in the same life of a
    /// computer that is on.
    fn current(&self, id: &str, machine: &Machine) -> bool {
        let part = self.session.project().find(id).filter(|part| part.id == id);
        let Some((kind, _, firmware)) = part.and_then(|part| part.spec.computer()) else {
            return false;
        };
        // One that is to start again is over when the board has got to
        // where it stopped, and has seen the last of its pins.
        let now = self.session.sim().time();
        if matches!(machine.running, Running::Restarting)
            && machine.pending.is_empty()
            && machine.clock <= now
        {
            return false;
        }
        let state = self.session.sim().computer(id);
        kind == machine.kind
            && *firmware == machine.firmware
            && state.is_some_and(|state| state.on() && state.epoch == machine.epoch)
    }

    /// Make the machines match the board: one that was running for a
    /// computer that has since been removed, reflashed, switched off or
    /// reset is stopped, and its pins are let go; with `start`, one is
    /// started for every computer that is on, has firmware and has none.
    fn reconcile(&mut self, start: bool) {
        let over: Vec<String> = self
            .machines
            .iter()
            .filter(|(id, machine)| !self.current(id, machine))
            .map(|(id, _)| id.clone())
            .collect();
        for id in over {
            self.machines.remove(&id);
            // Whatever the old program was driving, nobody is driving now.
            self.release(&id);
            self.changes += 1;
        }
        if !start {
            return;
        }
        let waiting: Vec<(String, ComputerKind, Firmware, u64)> = self
            .session
            .project()
            .parts
            .iter()
            .filter_map(|part| {
                let (kind, _, firmware) = part.spec.computer()?;
                if firmware.is_blank() || self.machines.contains_key(&part.id) {
                    return None;
                }
                let state = self.session.sim().computer(&part.id)?;
                state
                    .on()
                    .then(|| (part.id.clone(), kind, firmware.clone(), state.epoch))
            })
            .collect();
        let now = self.session.sim().time();
        for (id, kind, firmware, epoch) in waiting {
            let mut running = match self.boot(kind, &firmware) {
                Ok(engine) => Running::Up(engine),
                Err(e) => Running::Failed(e.message),
            };
            // What its pins are before it has run at all.
            let first = match &mut running {
                Running::Up(Engine::Spike(_)) => Some(signals(Pins::default())),
                Running::Up(Engine::Qemu(emulator)) => {
                    emulator.first().pop().map(|(_, pins)| pi_signals(pins))
                }
                _ => None,
            };
            if let Some(first) = first {
                self.session.sim_mut().set_computer_pins(&id, &first);
            }
            let boot = self.boots.entry(id.clone()).or_insert(0);
            *boot += 1;
            self.machines.insert(
                id,
                Machine {
                    kind,
                    firmware,
                    epoch,
                    running,
                    clock: now,
                    since: now,
                    boot: *boot,
                    pending: VecDeque::new(),
                    console: Vec::new(),
                    dropped: 0,
                },
            );
            self.changes += 1;
        }
    }

    /// Whether some computer that has firmware is not running: switched
    /// off, in reset, halted, or unable to start. The board may yet switch
    /// such a one on (or off and on again) by itself.
    fn some_idle(&self) -> bool {
        self.session
            .project()
            .parts
            .iter()
            .any(|part| match &part.spec {
                // (The module. A Raspberry Pi is not the board's to switch.)
                PartSpec::Computer { firmware, .. } if !firmware.is_blank() => {
                    let machine = self.machines.get(&part.id);
                    !machine.is_some_and(|machine| matches!(machine.running, Running::Up(_)))
                }
                _ => false,
            })
    }

    /// Show the board every pin change that is due by now.
    fn apply_due(&mut self, now: Time) {
        for (id, machine) in &mut self.machines {
            while machine
                .pending
                .front()
                .is_some_and(|(time, _)| *time <= now)
            {
                let (_, pins) = machine.pending.pop_front().expect("just seen");
                let drive = pins.unwrap_or_else(|| vec![Signal::Z; machine.kind.pins().len()]);
                self.session.sim_mut().set_computer_pins(id, &drive);
            }
        }
    }

    /// Let the machine of `id` run from `now`, where its next time slice
    /// starts, for as long as nothing on the board can change before `until`.
    fn run_machine(&mut self, id: &str, until: Time) {
        // Nothing reaches a machine's pins between one reading and the
        // next, so it may run on up to the first thing that could change
        // them: a board event, a pin change still to come, another machine.
        let mut horizon = until;
        if let Some(next) = self.session.sim_mut().next_event_time() {
            horizon = horizon.min(next);
        }
        for (other, machine) in &self.machines {
            if let Some((time, _)) = machine.pending.front() {
                horizon = horizon.min(*time);
            }
            if other != id && matches!(machine.running, Running::Up(_)) {
                horizon = horizon.min(machine.clock);
            }
        }
        let reads = self.session.sim().computer_reads(id).unwrap_or_default();
        let Some(machine) = self.machines.get_mut(id) else {
            return;
        };
        let kind = machine.kind;
        let mut inputs = 0u32;
        for line in 0..kind.lines() {
            if reads.get(kind.line_pin(line)) == Some(&Value::One) {
                inputs |= 1 << line;
            }
        }
        let keep = |machine: &mut Machine| {
            if machine.console.len() > CONSOLE_BYTES {
                let excess = machine.console.len() - CONSOLE_BYTES / 2;
                machine.console.drain(..excess);
                machine.dropped += excess as u64;
            }
        };
        let emulator = match &mut machine.running {
            Running::Up(Engine::Spike(emulator)) => emulator,
            Running::Up(Engine::Qemu(emulator)) => {
                // A Pi keeps its own time, to the nanosecond, and says
                // when each thing happened by it. It is run by whole slices
                // of that time, counted from its start: to the end of the
                // one the horizon is in, so that it reads its pins at the
                // same moments wherever the board's steps happen to end.
                let slice = emulator.slice().max(1);
                let (done, most) = (emulator.time() / slice, (LEASE / NS / slice).max(1));
                let wanted = horizon.saturating_sub(machine.since).div_ceil(NS);
                let until = wanted.div_ceil(slice).clamp(done + 1, done + most) * slice;
                let ran = emulator.run(until, inputs);
                emulator.read_console(&mut machine.console);
                let said = ran.over.map(|_| emulator.complaints());
                keep(machine);
                let at = |time: u64| machine.since + time * NS;
                for (time, pins) in ran.changes {
                    machine
                        .pending
                        .push_back((at(time), Some(pi_signals(pins))));
                }
                machine.clock = at(ran.time).max(machine.clock);
                if let Some(over) = ran.over {
                    // Its pins are let go where it stopped, after whatever
                    // it last did to them.
                    machine.pending.push_back((machine.clock, None));
                    machine.running = match over {
                        qemu::Over::Off => Running::Halted {
                            code: Some(0),
                            said: String::new(),
                        },
                        qemu::Over::Reboot => Running::Restarting,
                        qemu::Over::Gone => Running::Halted {
                            code: None,
                            said: said.unwrap_or_default(),
                        },
                    };
                    self.changes += 1;
                }
                return;
            }
            _ => return,
        };
        let slice = emulator.slice();
        let wanted = horizon.saturating_sub(machine.clock).div_ceil(TICK);
        let ticks = wanted.clamp(slice, LEASE_TICKS.max(slice)).div_ceil(slice) * slice;
        let ran = emulator.run(ticks, inputs);
        emulator.read_console(&mut machine.console);
        let said = matches!(ran, Ran::Exited { .. }).then(|| emulator.complaints());
        keep(machine);
        // The pins moved during the last slice of a run: in this order, at
        // moments nobody knows. Spread them over it.
        let spread = |machine: &mut Machine, ticks: u64, pins: Vec<Pins>| {
            let end = machine.clock + ticks * TICK;
            let start = end.saturating_sub(slice * TICK).max(machine.clock);
            let count = pins.len() as u64;
            for (i, state) in pins.into_iter().enumerate() {
                let at = start + (i as u64 + 1) * (end - start) / (count + 1);
                machine.pending.push_back((at, Some(signals(state))));
            }
            machine.clock = end;
        };
        match ran {
            Ran::Stopped { ticks, pins } => spread(machine, ticks, pins),
            Ran::Exited { code, ran } => {
                machine.running = Running::Halted {
                    code,
                    said: said.unwrap_or_default(),
                };
                match ran {
                    // It said how far it got: its pins are let go there,
                    // after whatever it last did to them.
                    Some((ticks, pins)) => {
                        spread(machine, ticks, pins);
                        machine.pending.push_back((machine.clock, None));
                    }
                    // It did not (Spike itself was stopped, or fell over):
                    // there is no knowing when, so now.
                    None => {
                        machine.pending.clear();
                        self.release(id);
                    }
                }
                self.changes += 1;
            }
        }
    }

    /// Advance the board and its machines together to `until`, processing
    /// at most `max_events` board events. With a `deadline`, give up once
    /// it has passed (having got somewhere first): a machine may well run
    /// slower than real time, and a server has other things to do.
    pub fn advance(&mut self, until: Time, max_events: u64, deadline: Option<Instant>) -> Advance {
        let mut events = 0;
        loop {
            self.reconcile(true);
            let now = self.session.sim().time();
            self.apply_due(now);
            if now >= until {
                return Advance {
                    events,
                    reached: true,
                    busy: false,
                };
            }
            let due: Vec<String> = self
                .machines
                .iter()
                .filter(|(_, machine)| {
                    matches!(machine.running, Running::Up(_)) && machine.clock <= now
                })
                .map(|(id, _)| id.clone())
                .collect();
            for id in due {
                self.run_machine(&id, until);
            }
            // The board goes on to the next moment a machine matters.
            let mut target = until;
            for machine in self.machines.values() {
                if let Some((time, _)) = machine.pending.front() {
                    target = target.min(*time);
                }
                if matches!(machine.running, Running::Up(_) | Running::Restarting) {
                    target = target.min(machine.clock);
                }
            }
            // And while a computer waits to be switched on, no further than
            // the next thing the board does by itself: that may be what
            // switches it on, and it starts then, not when this step ends.
            if self.some_idle() {
                if let Some(next) = self.session.sim_mut().next_event_time() {
                    target = target.min(next.max(now));
                }
            }
            let outcome = self
                .session
                .sim_mut()
                .run_until(target, max_events.saturating_sub(events));
            events += outcome.events;
            if !outcome.complete {
                return Advance {
                    events,
                    reached: false,
                    busy: true,
                };
            }
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) && target < until {
                return Advance {
                    events,
                    reached: false,
                    busy: false,
                };
            }
        }
    }

    /// Whether there is a computer on the board at all. Without one, time
    /// is the session's own business.
    fn has_computers(&self) -> bool {
        let parts = &self.session.project().parts;
        parts.iter().any(|part| part.spec.computer().is_some())
    }

    fn step(&mut self, duration: Time, max_events: Option<u64>) -> Result<Json> {
        if !self.has_computers() {
            return self.session.step(duration, max_events);
        }
        let until = self.session.sim().time().saturating_add(duration);
        let outcome = self.advance(until, max_events.unwrap_or(DEFAULT_MAX_EVENTS), None);
        let time = self.session.sim().time();
        if outcome.busy {
            return Err(error(
                "event_budget",
                format!(
                    "stopped at {} after {} events, short of {}: the circuit is very busy, probably \
                     oscillating. Pass max_events to go further",
                    format_time(time),
                    outcome.events,
                    format_time(until)
                ),
            ));
        }
        Ok(json!({ "time_ps": time, "time": format_time(time), "events": outcome.events }))
    }

    fn settle(&mut self, max: Option<Time>, max_events: Option<u64>) -> Result<Json> {
        if !self.has_computers() {
            return self.session.settle(max, max_events);
        }
        let budget = max_events.unwrap_or(DEFAULT_MAX_EVENTS);
        let start = self.session.sim().time();
        let deadline = start.saturating_add(max.unwrap_or(DEFAULT_SETTLE));
        let mut events = 0;
        let settled = loop {
            self.reconcile(true);
            let now = self.session.sim().time();
            self.apply_due(now);
            // Still to come: chip outputs in flight, and what the machines
            // have done to their pins. A machine that goes on running is
            // not by itself a board that has not settled.
            let mut next = None;
            if self.session.sim().pending_outputs() > 0 {
                next = self.session.sim_mut().next_event_time();
            }
            for machine in self.machines.values() {
                if let Some((time, _)) = machine.pending.front() {
                    next = Some(next.map_or(*time, |next: Time| next.min(*time)));
                }
            }
            let Some(next) = next else {
                break true;
            };
            if next > deadline || events >= budget {
                break false;
            }
            let outcome = self.advance(next, budget - events, None);
            events += outcome.events;
            if outcome.busy {
                break false;
            }
        };
        let time = self.session.sim().time();
        if !settled {
            return Err(error(
                "not_settled",
                format!(
                    "outputs were still changing at {} ({events} events): the circuit is \
                     oscillating, a computer keeps its pins busy, or it needs a longer \"max\"",
                    format_time(time)
                ),
            ));
        }
        Ok(json!({ "time_ps": time, "time": format_time(time), "events": events }))
    }

    // ------------------------------------------------------------ reports

    /// The firmware of the computer called `id`, and its id as the project
    /// spells it.
    /// The project, as it is to be written to a file in `dir` (or, with
    /// none, as it is).
    ///
    /// A project names its firmware from where the project file is. Written
    /// into another directory than the one this project lives in, the file
    /// has to name it from there, or what it names is not found from there:
    /// so in the file, and only there, the names lead from `dir` to the
    /// same files. The project itself stays as it is, where it lives; one
    /// that lived nowhere yet lives in `dir` from now on.
    fn save(&mut self, dir: Option<PathBuf>) -> Result<Json> {
        let absolute = |dir: &Path| dir.canonicalize().unwrap_or_else(|_| tidy(dir));
        let (Some(to), Some(home)) = (
            dir.as_deref().map(absolute),
            self.dir.as_deref().map(absolute),
        ) else {
            if let Some(dir) = dir.filter(|dir| dir.is_absolute()) {
                self.dir = Some(dir);
            }
            return self.session.execute(json!({ "cmd": "save" }));
        };
        let mut project = self.session.project().clone();
        if to != home && to.is_absolute() && home.is_absolute() {
            for part in &mut project.parts {
                let Some(firmware) = part.spec.firmware_mut() else {
                    continue;
                };
                for name in [
                    &mut firmware.elf,
                    &mut firmware.kernel,
                    &mut firmware.dtb,
                    &mut firmware.initrd,
                    &mut firmware.sd,
                ] {
                    // Those it finds next to itself; a name that is found
                    // some other way is found that way from anywhere.
                    let here = home.join(&*name);
                    if !name.is_empty() && Path::new(&*name).is_relative() && here.is_file() {
                        if let Some(from_there) = way(&to, &here).to_str() {
                            *name = from_there.to_string();
                        }
                    }
                }
            }
        }
        Ok(json!({ "project": project, "text": project.to_file_text() }))
    }

    fn computer(&self, id: &str) -> Result<(String, Firmware)> {
        let part = self.session.project().require(id)?;
        match part.spec.computer() {
            Some((_, _, firmware)) => Ok((part.id.clone(), firmware.clone())),
            None => Err(error(
                "bad_target",
                format!("{} is a {}, not a computer", part.id, part.spec.kind()),
            )),
        }
    }

    /// What a computer is doing, in a word, and anything worth adding.
    fn status(&self, id: &str, firmware: &Firmware) -> (&'static str, Option<String>, Option<i32>) {
        let on = self
            .session
            .sim()
            .computer(id)
            .is_some_and(|state| state.on());
        match self.machines.get(id).map(|machine| &machine.running) {
            _ if !on => ("off", None, None),
            Some(Running::Up(_) | Running::Restarting) => ("running", None, None),
            Some(Running::Halted { code, said }) => {
                let pi =
                    self.machines.get(id).map(|machine| machine.kind) == Some(ComputerKind::Pi4);
                let message = match code {
                    Some(0) if pi => "it has switched itself off".to_string(),
                    Some(0) => "its program has ended".to_string(),
                    Some(code) => format!("its program ended with exit code {code}"),
                    None => "the simulator running it was stopped".to_string(),
                };
                let message = if said.is_empty() {
                    message
                } else {
                    format!("{message}:\n{said}")
                };
                ("halted", Some(message), *code)
            }
            Some(Running::Failed(message)) => ("failed", Some(message.clone()), None),
            None if firmware.is_blank() => ("blank", None, None),
            // It starts as soon as time moves.
            None => ("ready", None, None),
        }
    }

    fn machine_diagnostics(&self) -> Vec<Json> {
        let mut found = Vec::new();
        for part in &self.session.project().parts {
            let Some((kind, _, firmware)) = part.spec.computer() else {
                continue;
            };
            let id = &part.id;
            let noun = kind.noun();
            let (severity, code, message) = match self.status(id, firmware) {
                ("blank", ..) => (
                    "info",
                    "no_firmware",
                    format!("{id} ({noun}) has nothing to run: flash a program into it"),
                ),
                ("failed", Some(message), _) => (
                    "warning",
                    "emulator_failed",
                    format!("{id} ({noun}) cannot run: {message}"),
                ),
                ("halted", Some(message), code) => (
                    if code == Some(0) { "info" } else { "warning" },
                    "halted",
                    format!("{id} ({noun}) has stopped: {message}"),
                ),
                _ => continue,
            };
            found.push(
                json!({ "severity": severity, "code": code, "message": message, "parts": [id] }),
            );
        }
        found
    }

    fn with_machine_diagnostics(&self, diagnostics: &mut Json) {
        let Some(list) = diagnostics.as_array_mut() else {
            return;
        };
        list.extend(self.machine_diagnostics());
        let rank = |entry: &Json| match entry["severity"].as_str() {
            Some("error") => 0,
            Some("warning") => 1,
            _ => 2,
        };
        list.sort_by_key(rank);
    }

    /// The session's state, with what each computer is up to.
    pub fn state(&self) -> Json {
        let mut state = self.session.state();
        if let Some(parts) = state["parts"].as_array_mut() {
            for part in parts {
                if part["kind"] != "computer" && part["kind"] != "raspberry_pi" {
                    continue;
                }
                let id = part["id"].as_str().unwrap_or_default().to_string();
                let firmware: Firmware =
                    serde_json::from_value(part["firmware"].clone()).unwrap_or_default();
                let (status, message, code) = self.status(&id, &firmware);
                let entry = &mut part["state"];
                entry["status"] = json!(status);
                if let Some(message) = message {
                    entry["message"] = json!(message);
                }
                if let Some(code) = code {
                    entry["exit_code"] = json!(code);
                }
                if let Some(machine) = self.machines.get(&id) {
                    entry["boot"] = json!(machine.boot);
                    entry["since_ps"] = json!(machine.since);
                    entry["console"] = json!(machine.dropped + machine.console.len() as u64);
                }
            }
        }
        self.with_machine_diagnostics(&mut state["diagnostics"]);
        state
    }

    fn console(&self, id: &str, from: Option<u64>) -> Result<Json> {
        let (id, firmware) = self.computer(id)?;
        let (status, message, _) = self.status(&id, &firmware);
        let machine = self.machines.get(&id);
        let (text, from, next) = match machine {
            Some(machine) => {
                let end = machine.dropped + machine.console.len() as u64;
                let from = from.unwrap_or(0).clamp(machine.dropped, end);
                let bytes = &machine.console[(from - machine.dropped) as usize..];
                let bytes = &bytes[..whole_characters(bytes)];
                (
                    String::from_utf8_lossy(bytes).into_owned(),
                    from,
                    from + bytes.len() as u64,
                )
            }
            None => (String::new(), 0, 0),
        };
        Ok(json!({
            "id": id,
            "status": status,
            "message": message,
            // Which start of the computer this is the console of: offsets
            // into one mean nothing in another.
            "boot": machine.map(|machine| machine.boot),
            "from": from,
            "next": next,
            "text": text,
        }))
    }

    /// Type at a computer: the text arrives on its serial port, a
    /// character a time slice.
    fn type_text(&mut self, id: &str, text: &str) -> Result<Json> {
        let (id, firmware) = self.computer(id)?;
        let (status, ..) = self.status(&id, &firmware);
        match self
            .machines
            .get_mut(&id)
            .map(|machine| &mut machine.running)
        {
            Some(Running::Up(Engine::Spike(emulator))) => emulator.type_bytes(text.as_bytes())?,
            Some(Running::Up(Engine::Qemu(emulator))) => emulator.type_bytes(text.as_bytes()),
            _ => {
                return Err(error(
                    "not_running",
                    format!("{id} is not running ({status}): there is nothing to type at"),
                ));
            }
        }
        Ok(json!({ "id": id, "bytes": text.len() }))
    }

    /// The picture on a screen, or straight out of a computer: `None` when
    /// there is none to be had (no power, no signal, nothing running).
    pub fn frame(&mut self, id: &str) -> Result<Option<Frame>> {
        let part = self.session.project().require(id)?;
        let source = match &part.spec {
            PartSpec::Computer { .. } | PartSpec::RaspberryPi { .. } => Some(part.id.clone()),
            PartSpec::Screen { .. } => {
                let screen = self.session.sim().screen(&part.id);
                screen.and_then(|(_, source)| source.map(str::to_string))
            }
            other => {
                return Err(error(
                    "bad_target",
                    format!(
                        "{} is a {}: only a screen or a computer has a picture",
                        part.id,
                        other.kind()
                    ),
                ));
            }
        };
        let Some(source) = source else {
            return Ok(None);
        };
        let engine = self
            .machines
            .get_mut(&source)
            .map(|machine| &mut machine.running);
        let (width, height, mut rgba) = match engine {
            // The module's picture is the size of the module's screen.
            Some(Running::Up(Engine::Spike(emulator))) => match emulator.frame()? {
                Some(rgba) => (SCREEN_SIZE.0, SCREEN_SIZE.1, rgba),
                None => return Ok(None),
            },
            // A Pi's is whatever size its system has made it.
            Some(Running::Up(Engine::Qemu(emulator))) => match emulator.frame()? {
                Some(picture) => picture,
                None => return Ok(None),
            },
            _ => return Ok(None),
        };
        rgba.resize(width as usize * height as usize * 4, 0);
        // The fourth byte of a pixel means nothing to the machine.
        for pixel in rgba.chunks_exact_mut(4) {
            pixel[3] = 255;
        }
        Ok(Some(Frame {
            source,
            width,
            height,
            checksum: checksum(&rgba),
            rgba,
        }))
    }

    fn screen(&mut self, id: &str, data: bool) -> Result<Json> {
        let id = self.session.project().require(id)?.id.clone();
        let (width, height) = SCREEN_SIZE;
        Ok(match self.frame(&id)? {
            Some(frame) => json!({
                "id": id,
                "source": frame.source,
                "width": frame.width,
                "height": frame.height,
                "frame": format!("{:016x}", frame.checksum),
                "format": "rgba8",
                "data": data.then(|| base64(&frame.rgba)),
            }),
            None => json!({
                "id": id,
                "source": null,
                "width": width,
                "height": height,
                "frame": null,
                "format": "rgba8",
                "data": null,
            }),
        })
    }

    // ------------------------------------------------------------ protocol

    /// Run one command: the session's, or one of the host's own.
    pub fn execute(&mut self, request: Json) -> Result<Json> {
        let cmd = request
            .get("cmd")
            .and_then(Json::as_str)
            .unwrap_or_default()
            .to_string();
        let cmd = cmd.as_str();
        match cmd {
            "step" => {
                let StepArgs {
                    duration,
                    max_events,
                } = parse(cmd, request)?;
                self.step(duration.0, max_events)
            }
            "settle" => {
                let SettleArgs { max, max_events } = parse(cmd, request)?;
                self.settle(max.map(|max| max.0), max_events)
            }
            "save" => {
                let SaveArgs { dir } = parse(cmd, request)?;
                self.save(dir)
            }
            "dir" => {
                let DirArgs { path } = parse(cmd, request)?;
                if let Some(path) = &path {
                    if !path.is_dir() {
                        return Err(error(
                            "bad_value",
                            format!("{} is not a directory", path.display()),
                        ));
                    }
                }
                self.dir = path;
                // A computer whose firmware was not found may find it now.
                let before = self.machines.len();
                self.machines
                    .retain(|_, machine| !matches!(machine.running, Running::Failed(_)));
                if self.machines.len() != before {
                    self.changes += 1;
                }
                Ok(json!({ "dir": self.dir }))
            }
            "console" => {
                let ConsoleArgs { id, from } = parse(cmd, request)?;
                self.console(&id, from)
            }
            "screen" => {
                let ScreenArgs { id, data } = parse(cmd, request)?;
                self.screen(&id, data)
            }
            "type" => {
                let TypeArgs { id, text } = parse(cmd, request)?;
                self.type_text(&id, &text)
            }
            _ => {
                let mut result = self.session.execute(request)?;
                match cmd {
                    // A new board, or a new start for this one.
                    "reset" | "load" | "new" => {
                        self.machines.clear();
                        self.changes += 1;
                    }
                    // Flashing starts the computer afresh, even with the
                    // same firmware as before.
                    "flash" => {
                        if let Some(id) = result["id"].as_str().map(str::to_string) {
                            self.machines.remove(&id);
                            self.release(&id);
                            self.changes += 1;
                        }
                    }
                    "state" => result = self.state(),
                    "diagnostics" => self.with_machine_diagnostics(&mut result),
                    "help" => {
                        let commands = &mut result["commands"];
                        commands["save"] = json!(
                            "Return the project, as an object (\"project\") and as the text of a file (\"text\"). Args: dir (optional: the directory the file will be in. If that is not where the project lives, the firmware it names from where it lives is named from there in what is returned; a project that lives nowhere yet lives there from now on)."
                        );
                        commands["dir"] = json!(
                            "Say where the project lives: firmware files it names by a relative path are looked for there first. Args: path (a directory; leave it out to forget the place)."
                        );
                        commands["console"] = json!(
                            "What a computer has printed on its serial port. Args: id, from (a byte offset: the \"next\" of an earlier reply, to get only what is new)."
                        );
                        commands["type"] = json!(
                            "Type at a running computer: the text arrives on its serial port. Args: id, text (\"\\r\" or \"\\n\" for Enter)."
                        );
                        commands["screen"] = json!(
                            "The picture on a screen (or straight out of a computer). Args: id, data (false for only the \"frame\" checksum, which changes when the picture does). The picture is \"data\": base64 of width x height pixels, four bytes each (red, green, blue, 255)."
                        );
                    }
                    _ => {}
                }
                self.reconcile(false);
                Ok(result)
            }
        }
    }

    /// [`Host::execute`] for callers that only have text.
    pub fn execute_json(&mut self, request: &str) -> String {
        let reply = match serde_json::from_str::<Json>(request) {
            Ok(request) => self.execute(request),
            Err(e) => Err(error(
                "bad_request",
                format!("the request is not valid JSON: {e}"),
            )),
        };
        envelope(reply).to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_cut_between_characters() {
        assert_eq!(whole_characters(b"abc"), 3);
        assert_eq!(whole_characters(b""), 0);
        let text = "a\u{e9}\u{4e2d}\u{1f600}".as_bytes(); // 1 + 2 + 3 + 4 bytes
        assert_eq!(whole_characters(text), 10);
        for (cut, whole) in [
            (9, 6),
            (8, 6),
            (7, 6),
            (6, 6),
            (5, 3),
            (4, 3),
            (3, 3),
            (2, 1),
            (1, 1),
        ] {
            assert_eq!(whole_characters(&text[..cut]), whole, "cut at {cut}");
        }
    }

    #[test]
    fn base64_pads_the_last_group() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64(&[0xff, 0xfe, 0xfd, 0xfc]), "//79/A==");
    }

    #[test]
    fn the_way_to_a_file_goes_up_to_where_the_two_paths_part_and_down_from_there() {
        for (from, to, expected) in [
            ("/home/a/board", "/home/a/board/fw.elf", "fw.elf"),
            ("/home/a", "/home/a/board/fw.elf", "board/fw.elf"),
            ("/home/a/board/old", "/home/a/fw.elf", "../../fw.elf"),
            ("/", "/home/a/fw.elf", "home/a/fw.elf"),
            // Where they have parted they have parted: directories further
            // down that have the same name are not the same ones.
            ("/b/pi", "/a/pi/fw.elf", "../../a/pi/fw.elf"),
            // Nor is a directory whose name only begins the same.
            ("/home/fw", "/home/fw-old/fw.elf", "../fw-old/fw.elf"),
            // It is the places that count, not how they are written.
            ("/home/./a/x/..", "/home/b/../a/fw.elf", "fw.elf"),
        ] {
            let way = way(Path::new(from), Path::new(to));
            assert_eq!(way, Path::new(expected), "from {from} to {to}");
        }
    }

    #[test]
    fn firmware_is_looked_for_beside_the_project_and_then_in_the_current_directory() {
        // Tests are run in the directory of their crate, where there is a
        // file of this name. One project has a file of its own beside it,
        // the other a directory that is called that.
        let name = "Cargo.toml";
        let current = Path::new(name).canonicalize().unwrap();
        let scratch =
            std::env::temp_dir().join(format!("highball-test-find-{}", std::process::id()));
        let (project, other) = (scratch.join("project"), scratch.join("other"));
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join(name), "").unwrap();
        std::fs::create_dir_all(other.join(name)).unwrap();

        let mut host = Host::default();
        let mut found = |dir: Option<&Path>| {
            let told = host.execute(json!({"cmd": "dir", "path": dir}));
            (told.err().map(|e| e.code), host.find(name).ok())
        };
        let beside = project.join(name).canonicalize().unwrap();
        let with_file = found(Some(&project));
        let within_a_file = found(Some(&beside));
        let nowhere = found(None);
        let with_dir = found(Some(&other));
        std::fs::remove_dir_all(&scratch).unwrap();
        let (beside, current) = (Some(beside), Some(current));
        assert_eq!(with_file, (None, beside.clone()));
        // Nothing lives in a file: the project stays where it was.
        assert_eq!(within_a_file, (Some("bad_value"), beside));
        assert_eq!(nowhere, (None, current.clone()));
        assert_eq!(with_dir, (None, current), "a directory is no firmware");
    }

    #[test]
    fn an_argument_that_a_command_does_not_have_is_refused_by_name() {
        // Passed over, one that is misspelled would do nothing, and nobody
        // would be told why.
        let mut host = Host::default();
        for (mut request, unknown) in [
            (json!({"cmd": "step", "duration": "1ms"}), "max_event"),
            (json!({"cmd": "settle"}), "within"),
            (json!({"cmd": "save"}), "path"),
            (json!({"cmd": "dir"}), "dir"),
            (json!({"cmd": "console", "id": "CPU1"}), "form"),
            (json!({"cmd": "type", "id": "CPU1", "text": "x"}), "enter"),
            (json!({"cmd": "screen", "id": "CPU1"}), "date"),
        ] {
            request[unknown] = json!(1);
            let refused = host.execute(request.clone()).unwrap_err();
            assert_eq!(refused.code, "bad_request", "{request}: {refused}");
            assert!(
                refused.message.contains(&format!("`{unknown}`")),
                "{request}: {refused}"
            );
        }
    }

    #[test]
    fn a_pis_command_line_is_read_as_its_firmware_would_read_it() {
        assert_eq!(
            pi_bootargs("console=serial0,115200 console=tty1 root=PARTUUID=22d631a0-02 rootwait"),
            "console=ttyAMA0,115200 console=tty1 root=PARTUUID=22d631a0-02 rootwait maxcpus=1"
        );
        assert_eq!(pi_bootargs("console=serial0"), "console=ttyAMA0 maxcpus=1");
        // Only that: other names are the kernel's own, or somebody's business.
        assert_eq!(
            pi_bootargs("console=serial01 console=ttyAMA0,115200  quiet maxcpus=4"),
            "console=serial01 console=ttyAMA0,115200 quiet maxcpus=4"
        );
        assert_eq!(
            pi_bootargs(qemu_bootargs()),
            "console=tty0 console=ttyAMA0,115200 maxcpus=1"
        );
    }

    #[test]
    fn a_pis_pins_become_signals_by_their_gpio_numbers() {
        let drive = pi_signals(qemu::Pins {
            drives: 1 << 17 | 1 << 4,
            high: 1 << 17,
            up: 1 << 27 | 1 << 2,
            down: 1 << 22,
        });
        let pins = ComputerKind::Pi4.pins();
        assert_eq!(drive.len(), 40);
        let named = |name: &str| drive[pins.iter().position(|pin| *pin == name).unwrap()];
        assert_eq!(named("GPIO17"), Signal::strong(Value::One));
        assert_eq!(named("GPIO4"), Signal::strong(Value::Zero));
        assert_eq!(named("GPIO27"), Signal::weak(Value::One));
        assert_eq!(named("GPIO2"), Signal::weak(Value::One));
        assert_eq!(named("GPIO22"), Signal::weak(Value::Zero));
        assert_eq!(named("GPIO3"), Signal::Z);
        // The supply pins are not among them: the board has those itself.
        for name in ["3V3", "5V", "GND", "GND_39"] {
            assert_eq!(named(name), Signal::Z);
        }
    }

    #[test]
    fn pins_become_signals() {
        let drive = signals(Pins {
            enabled: 0b0101,
            value: 0b0001,
            pulled: 0b1000_0000_0000_0010,
        });
        let pins = ComputerKind::Module.pins();
        let named = |name: &str| drive[pins.iter().position(|pin| *pin == name).unwrap()];
        assert_eq!(named("GP0"), Signal::strong(Value::One));
        assert_eq!(named("GP2"), Signal::strong(Value::Zero));
        assert_eq!(named("GP1"), Signal::weak(Value::One));
        assert_eq!(named("GP15"), Signal::weak(Value::One));
        assert_eq!(named("GP3"), Signal::Z);
        assert_eq!(named("VIDEO"), Signal::strong(Value::One));
        for supply in ["VCC", "GND", "RST"] {
            assert_eq!(named(supply), Signal::Z);
        }
    }
}
