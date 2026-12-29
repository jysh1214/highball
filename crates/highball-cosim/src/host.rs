//! The host: a session, plus a running machine for every computer on its
//! board that has power and something to run. A computer module's machine
//! is a Spike; a Raspberry Pi's is a QEMU; an ESP32's is another QEMU,
//! Espressif's.

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::time::Instant;

use highball_core::Session;
use highball_core::error::{Error, Result};
use highball_core::logic::{Signal, Value};
use highball_core::netlist::Element;
use highball_core::project::{COMPUTER_VIDEO, ComputerKind, Firmware, PartSpec, SCREEN_SIZE};
use highball_core::session::{DEFAULT_MAX_EVENTS, DEFAULT_SETTLE, envelope};
use highball_core::sim::Sim;
use highball_core::time::{Dur, NS, Time, format_time};
use serde::Deserialize;
use serde_json::{Value as Json, json};

use crate::qemu::{self, Qemu};
use crate::spike::{Boot, Emulator, Pins, Ran, Spike, TICK, checksum};
use crate::{esp32, machine};

/// The longest a machine is let run without being asked how it is doing:
/// 1 ms of its time. Shorter makes no difference to what happens, only to
/// how soon a caller with a deadline gets its answer.
const LEASE_TICKS: u64 = 10_000;
const LEASE: Time = LEASE_TICKS * TICK;
/// How much of what a machine has printed is kept.
const CONSOLE_BYTES: usize = 4 << 20;
/// How far the board is asked what its chips are about to do, when a
/// computer is to start on it: 1 us. For chips that is long, since each
/// answers the others within some nanoseconds: whatever a board comes to
/// when time begins, it has come to by then. For a computer it is nothing:
/// one that the chips let go of for less is not started for it.
const AHEAD: Time = 1000 * NS;
/// And how many events it is given for that: far more than the chips of a
/// full board take. One that is not done by then is taken as it then stands.
const AHEAD_EVENTS: u64 = 10_000;
/// A computer that is started again within this of its last start has not
/// got far: 200 us. (A Raspberry Pi restarts by its watchdog, which software
/// sets to 153 us when it wants that at once.)
const AGAIN: Time = 200_000 * NS;
/// How many events such a start counts for, of those that a command may
/// take: a program is started for it, which takes about as long as that
/// many of them.
const START_EVENTS: u64 = 50_000;
/// How many such starts, one after the other, are too many to be meant.
const OVER_AND_OVER: u64 = 10;

fn error(code: &'static str, message: impl Into<String>) -> Error {
    Error::new(code, message)
}

/// Whether a computer that was last started at `last` is started again too
/// soon at `now`.
fn too_soon(last: Time, now: Time) -> bool {
    now.saturating_sub(last) < AGAIN
}

/// Cut what a machine has printed down to what is kept of it: `console` is
/// all of it less `dropped` bytes from the start.
///
/// Whole blocks go, half of what is kept at the most each, and how many of
/// them goes by how much has been printed in all, not by how much is at
/// hand when somebody looks: so the same part is kept wherever the board
/// happened to stop the machine. Of a console that is longer than the most,
/// between half of that and all of it is there.
fn keep(console: &mut Vec<u8>, dropped: &mut u64) {
    let block = (CONSOLE_BYTES / 2) as u64;
    let printed = *dropped + console.len() as u64;
    let gone = printed.div_ceil(block).saturating_sub(2) * block;
    if gone > *dropped {
        console.drain(..(gone - *dropped) as usize);
        *dropped = gone;
    }
}

/// What runs a computer's processor.
enum Engine {
    Spike(Box<Emulator>),
    /// A Raspberry Pi's, or an ESP32's: the board holds the same
    /// conversation with either.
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

/// How far the start of a computer has got.
enum Start {
    /// Its machine is there.
    Up(Engine),
    /// An ESP32, whose QEMU is started when its straps have been read:
    /// which QEMU, and the files that it keeps.
    Esp32 {
        qemu: Qemu,
        flash: PathBuf,
        efuses: PathBuf,
    },
    /// It cannot be started.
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
    /// For an ESP32 that got as far as being started: what it was strapped
    /// to, by what six of its pins read at that moment.
    strap: Option<u8>,
}

/// The starts of one computer.
#[derive(Default)]
struct Starts {
    /// How many there have been.
    count: u64,
    /// Board time of the last one, if there was one since time last began
    /// and since the computer was last flashed. (A start that somebody asks
    /// for in one of these ways is not one more of the same.)
    last: Option<Time>,
    /// How many of them, up to the last, came one after the other within
    /// [`AGAIN`] of the one before.
    hasty: u64,
    /// How many such starts there have been since a command last began
    /// ([`Host::begin`]).
    lately: u64,
}

/// How far [`Host::advance`] got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Advance {
    /// Board events processed.
    pub events: u64,
    /// The time asked for was reached.
    pub reached: bool,
    /// It was not reached because the event budget ran out: the circuit is
    /// oscillating, or a computer is started over and over.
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
    /// The QEMU that a Raspberry Pi runs in, and the one for an ESP32.
    qemu: Option<Qemu>,
    qemu_esp32: Option<Qemu>,
    machines: BTreeMap<String, Machine>,
    /// What each ESP32 keeps from one start to the next, and what it was
    /// flashed with when that was made: its flash, which it writes to. (It
    /// stands after the machines, which go first: a QEMU is not there
    /// longer than the files that it has open.)
    kept: BTreeMap<String, (Firmware, esp32::Kept)>,
    /// How each computer has been started.
    starts: BTreeMap<String, Starts>,
    /// How many starts of any of them came within [`AGAIN`] of its last.
    hasty: u64,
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
/// or is pulled one way or the other, or is left alone. One that is pulled
/// both ways at once, which an ESP32's firmware can ask for, is weakly at
/// neither level. A line that has no pin on the board drives nothing.
fn drive(kind: ComputerKind, drives: u64, high: u64, up: u64, down: u64) -> Vec<Signal> {
    let mut drive = vec![Signal::Z; kind.pins().len()];
    for line in 0..kind.lines() {
        let Some(pin) = kind.line_pin(line) else {
            continue;
        };
        let bit = |word: u64| word >> line & 1 == 1;
        drive[pin] = match (bit(drives), bit(up), bit(down)) {
            (true, ..) => Signal::strong(Value::from_bool(bit(high))),
            (false, true, true) => Signal::weak(Value::X),
            (false, true, false) => Signal::weak(Value::One),
            (false, false, true) => Signal::weak(Value::Zero),
            (false, false, false) => Signal::Z,
        };
    }
    drive
}

/// What the twenty pins of a module drive when its GPIO block is in the
/// state `pins`. A running machine always sends a picture.
fn signals(pins: Pins) -> Vec<Signal> {
    let mut drive = drive(
        ComputerKind::Module,
        pins.enabled.into(),
        pins.value.into(),
        pins.pulled.into(),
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

/// What the pins of a computer drive whose machine is a QEMU: a Pi's or an
/// ESP32's.
fn qemu_signals(kind: ComputerKind, pins: qemu::Pins) -> Vec<Signal> {
    drive(kind, pins.drives, pins.high, pins.up, pins.down)
}

/// What the pads of the ESP32 `id` are at as it comes out of reset, which
/// is when it is strapped by six of them: bit `n` is `GPIOn`. `board` is the
/// board at that moment, with the first pins of every computer that starts
/// then on it, and is left as it is.
///
/// The chip's own pulls are weak, some 45 kOhm. A pad is where anything else
/// holds it: a wire, a chip's output, a resistor, a pull of another part.
/// Only where nothing does, or what does is at neither level, is it where
/// the chip pulls it. The board has one strength for whatever pulls, and
/// two that disagree leave a pad at neither level: so this is asked of a
/// copy of it, on which the ESP32 lets go of its pads, and then pulls on
/// those alone that are left at nothing.
///
/// It does pull on those, because a chip may stand between two pads, and
/// make a level on the one of the pull on the other. That takes it some
/// nanoseconds, and when time begins no chip has put anything out at all:
/// the copy is let settle, so that a pad is read as it will be when every
/// chip has answered. An answer may leave another pad at nothing, which is
/// then pulled on in its turn. (A chip that takes longer than [`AHEAD`] to
/// put anything out is too late for that, as it is on a real board.)
fn levels_at_reset(board: &Sim, id: &str) -> u64 {
    let kind = ComputerKind::Esp32;
    let until = board.time().saturating_add(AHEAD);
    let mut pulls = qemu::Pins::default();
    loop {
        // (A copy for each look, and so all of the time: where something
        // else on the board does not come to rest, one look takes it all.)
        let mut board = board.ahead();
        board.set_computer_pins(id, &qemu_signals(kind, pulls));
        board.settle(until, AHEAD_EVENTS);
        let mut elements = board.netlist().elements.iter();
        let Some(Element::Computer { pins, .. }) = elements.find(|element| element.id() == id)
        else {
            return 0;
        };
        let (mut high, mut low, mut nothing) = (0, 0, 0);
        for line in 0..kind.lines() {
            let Some(pin) = kind.line_pin(line) else {
                continue;
            };
            let pad = board.signal(pins[pin]);
            high |= u64::from(pad.is_high()) << line;
            low |= u64::from(pad.is_low()) << line;
            nothing |= u64::from(pad.is_z()) << line;
        }
        let up = nothing & esp32::PULLED_UP & !pulls.up;
        let down = nothing & esp32::PULLED_DOWN & !pulls.down;
        if up | down == 0 {
            return high | (esp32::PULLED_UP & !low);
        }
        pulls.up |= up;
        pulls.down |= down;
    }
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
            qemu_esp32: None,
            machines: BTreeMap::new(),
            kept: BTreeMap::new(),
            starts: BTreeMap::new(),
            hasty: 0,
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
        // What is there under that name, and is no file, was found: it is
        // said what it is.
        let other = places.iter().find_map(|place| {
            use std::os::unix::fs::FileTypeExt;
            let kind = std::fs::metadata(place).ok()?.file_type();
            let what = if kind.is_dir() {
                "a directory"
            } else if kind.is_fifo() {
                "a named pipe"
            } else if kind.is_socket() {
                "a socket"
            } else {
                "a device"
            };
            Some((place, what))
        });
        if let Some((place, what)) = other {
            return Err(error(
                "bad_firmware",
                format!(
                    "the firmware file {name:?} is {what}, not a file ({})",
                    place.display()
                ),
            ));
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

    /// Begin to start what runs the computer `id`, which is of this kind
    /// and has this firmware: as far as that goes before its pins are on
    /// the board. Also: what its pins are before it has run at all.
    fn ready(
        &mut self,
        id: &str,
        kind: ComputerKind,
        firmware: &Firmware,
    ) -> Result<(Start, Option<Vec<Signal>>)> {
        Ok(match kind {
            ComputerKind::Module => {
                let emulator = self.boot_module(firmware)?;
                let first = signals(Pins::default());
                (Start::Up(Engine::Spike(Box::new(emulator))), Some(first))
            }
            ComputerKind::Pi4 => {
                let mut emulator = self.boot_pi(firmware)?;
                let first = emulator
                    .first()
                    .pop()
                    .map(|(_, pins)| qemu_signals(ComputerKind::Pi4, pins));
                (Start::Up(Engine::Qemu(Box::new(emulator))), first)
            }
            // A chip comes out of reset with pulls of its own on some of
            // its pads, and reads six of them just then to know how it is
            // to start: this QEMU has to be told what they read as it is
            // started (see `levels_at_reset`). So the pulls go onto the
            // board before there is a QEMU: they may be what another that
            // starts at the same moment is strapped by.
            ComputerKind::Esp32 => {
                let (qemu, flash, efuses) = self.esp32_files(id, firmware)?;
                let pulls = qemu_signals(
                    ComputerKind::Esp32,
                    qemu::Pins {
                        up: esp32::PULLED_UP,
                        down: esp32::PULLED_DOWN,
                        ..qemu::Pins::default()
                    },
                );
                let start = Start::Esp32 {
                    qemu,
                    flash,
                    efuses,
                };
                (start, Some(pulls))
            }
        })
    }

    /// What the board presents on the lines of a computer, as it stands:
    /// bit `n` is line `n`, set where the pin of that line reads 1. A line
    /// whose pin reads anything else is 0, and so is one that has no pin.
    fn levels(&self, id: &str, kind: ComputerKind) -> u64 {
        let reads = self.session.sim().computer_reads(id).unwrap_or_default();
        let mut levels = 0;
        for line in 0..kind.lines() {
            let pin = kind.line_pin(line);
            if pin.and_then(|pin| reads.get(pin)) == Some(&Value::One) {
                levels |= 1 << line;
            }
        }
        levels
    }

    /// What is in the flash of an ESP32 that has just been flashed with
    /// this: the image that the project names, or the one that is made here
    /// of a program with nothing under it.
    fn esp32_flash(&self, firmware: &Firmware) -> Result<Vec<u8>> {
        let (name, image) = match firmware.image.is_empty() {
            true => (&firmware.elf, false),
            false => (&firmware.image, true),
        };
        let path = self.find(name)?;
        let flash = esp32::flash_of_file(&path, image)
            .map_err(|e| error("bad_firmware", format!("{}: {e}", path.display())))?;
        flash.map_err(|what| error("bad_firmware", format!("the firmware file {name:?} {what}")))
    }

    /// The QEMU that the ESP32 `id` is to be started in, and the files
    /// that it keeps from one start to the next: its flash and its eFuses.
    fn esp32_files(&mut self, id: &str, firmware: &Firmware) -> Result<(Qemu, PathBuf, PathBuf)> {
        // Its flash is as the start before this one left it, if it has
        // been started since it was flashed with this. Else it is made of
        // the file, which is looked at before anything else is done.
        let fresh = match self.kept.get(id) {
            Some((of, _)) if of == firmware => None,
            _ => Some(self.esp32_flash(firmware)?),
        };
        let qemu = match &self.qemu_esp32 {
            Some(qemu) => qemu.clone(),
            None => self.qemu_esp32.insert(esp32::locate()?).clone(),
        };
        if let Some(flash) = fresh {
            self.kept.remove(id);
            let kept = esp32::Kept::new(&flash)?;
            self.kept.insert(id.to_string(), (firmware.clone(), kept));
        }
        let (_, kept) = &self.kept[id];
        let (flash, efuses) = (kept.flash(), kept.efuses());
        // They are files, where files are cleared away now and then: a
        // host that runs for days may outlive them. What the firmware had
        // written is gone with them, which is not for this to pass over by
        // making them anew, and QEMU's own words for it say nothing of
        // what there is to do.
        if let Some(gone) = [&flash, &efuses].into_iter().find(|file| !file.is_file()) {
            return Err(error(
                "emulator_failed",
                format!(
                    "what {id} keeps from one start to the next is gone: {} has been cleared \
                     away, and with it what its firmware had written to its flash. Flash {id} \
                     again, or reset the board: it then starts from its firmware file once more",
                    gone.display()
                ),
            ));
        }
        Ok((qemu, flash, efuses))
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
        // An ESP32's flash is its own for as long as it is there with what
        // it was flashed with: taken off the board, or given other
        // firmware by whatever edit, it starts from a new one the next
        // time. (Its machine, if it had one, has just gone.)
        let project = self.session.project();
        self.kept.retain(|id, (of, _)| {
            let part = project.find(id).filter(|part| part.id == *id);
            part.and_then(|part| part.spec.computer())
                .is_some_and(|(kind, _, firmware)| kind == ComputerKind::Esp32 && firmware == of)
        });
        // And one that is taken off the board is not started again: what is
        // given its name next is another computer, and that is a start of
        // its own. (Their number goes on: it tells whoever has the console
        // of the one from that of the other.)
        for (id, starts) in &mut self.starts {
            if project.find(id).is_none_or(|part| part.id != *id) {
                starts.last = None;
            }
        }
        if !start {
            return;
        }
        let mut waiting: Vec<(String, ComputerKind, Firmware, u64)> = self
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
        if waiting.is_empty() {
            return;
        }
        // One that the board is about to switch off again is not started
        // for the moment in between. When time has only just begun, no
        // chip has put anything out yet, and it may be a chip that holds a
        // computer in reset: so the board is asked which of these the chip
        // outputs that are in flight leave on. (One that they do not stays
        // as it is, waiting, and starts when the board does let it.)
        //
        // It is asked about the next microsecond and no more: chips that
        // oscillate switch a computer off again some time, and what they
        // let go of until then is let go.
        //
        // (What the others of these drive as they start is not on the
        // board yet, and not in the answer. One that this puts in reset is
        // started, and is over when the board gets there.)
        if self.session.sim().pending_outputs() > 0 {
            let ids: Vec<&str> = waiting.iter().map(|(id, ..)| id.as_str()).collect();
            let left = self.session.sim().left_on(&ids, AHEAD, AHEAD_EVENTS);
            let mut left = left.into_iter();
            waiting.retain(|_| left.next() == Some(true));
        }
        // Each is made ready, and then the pins of all of them are put on
        // the board as they are before a machine has run at all: of all of
        // them before any ESP32 among them is strapped, so that what one
        // is strapped to does not go by which computer the project happens
        // to list first.
        let now = self.session.sim().time();
        let mut starting = Vec::new();
        for (id, kind, firmware, epoch) in waiting {
            let (start, first) = match self.ready(&id, kind, &firmware) {
                Ok(ready) => ready,
                Err(e) => (Start::Failed(e.message), None),
            };
            starting.push((id, kind, firmware, epoch, start, first));
        }
        for (id, _, _, _, _, first) in &starting {
            if let Some(first) = first {
                self.session.sim_mut().set_computer_pins(id, first);
            }
        }
        // The straps are read off the board with all that on it, and all of
        // them before any QEMU is started: one that will not start takes
        // its pulls off again.
        let board = self.session.sim();
        let straps: Vec<u8> = starting
            .iter()
            .map(|(id, .., start, _)| match start {
                Start::Esp32 { .. } => esp32::strap(levels_at_reset(board, id)),
                Start::Up(_) | Start::Failed(_) => 0,
            })
            .collect();
        for ((id, kind, firmware, epoch, start, _), strap) in starting.into_iter().zip(straps) {
            let (running, strap) = match start {
                Start::Up(engine) => (Running::Up(engine), None),
                Start::Failed(message) => (Running::Failed(message), None),
                Start::Esp32 {
                    qemu,
                    flash,
                    efuses,
                } => {
                    let boot = esp32::Boot {
                        flash,
                        efuses,
                        strap,
                    };
                    match esp32::start(&qemu, &boot) {
                        Ok(emulator) => {
                            let engine = Engine::Qemu(Box::new(emulator));
                            (Running::Up(engine), Some(strap))
                        }
                        Err(e) => {
                            // It has not started after all, and pulls
                            // nothing.
                            self.release(&id);
                            (Running::Failed(e.message), None)
                        }
                    }
                }
            };
            let starts = self.starts.entry(id.clone()).or_default();
            starts.count += 1;
            if starts.last.is_some_and(|last| too_soon(last, now)) {
                starts.hasty += 1;
                starts.lately += 1;
                self.hasty += 1;
            } else {
                starts.hasty = 0;
            }
            starts.last = Some(now);
            self.machines.insert(
                id,
                Machine {
                    kind,
                    firmware,
                    epoch,
                    running,
                    clock: now,
                    since: now,
                    boot: starts.count,
                    pending: VecDeque::new(),
                    console: Vec::new(),
                    dropped: 0,
                    strap,
                },
            );
            self.changes += 1;
        }
    }

    /// How many times in a row, up to now, a computer has been started
    /// within [`AGAIN`] of its start before that. If the last time is longer
    /// ago than that, it is over, and there is none.
    ///
    /// Nothing comes of a computer that something puts in reset as soon as
    /// it runs. It may be its own doing: a pin that it pulls high as it
    /// starts, say, and an inverter from there to its enable pin.
    fn in_a_row(&self, id: &str) -> u64 {
        let now = self.session.sim().time();
        match self.starts.get(id) {
            Some(Starts {
                last: Some(last),
                hasty,
                ..
            }) if too_soon(*last, now) => *hasty,
            _ => 0,
        }
    }

    /// How many hasty starts there may have been by the end of a command
    /// that begins now and may take `max_events` events. Each takes a
    /// program to be started, and time hardly moves for it: without an end
    /// to them, a command that is to go on for a millisecond could take
    /// hours over it.
    fn hasty_by(&self, max_events: u64) -> u64 {
        let more = (max_events / START_EVENTS).max(OVER_AND_OVER);
        self.hasty.saturating_add(more)
    }

    /// A command begins that may take `max_events` events. This is how many
    /// hasty starts there may have been by its end; and from here on it is
    /// counted which computers they are of, to say so if they are more.
    fn begin(&mut self, max_events: u64) -> u64 {
        for starts in self.starts.values_mut() {
            starts.lately = 0;
        }
        self.hasty_by(max_events)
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
                // (The module, by its power and its reset pin, and an ESP32,
                // by its enable pin. A Raspberry Pi is not the board's to
                // switch.)
                PartSpec::Computer { firmware, .. } | PartSpec::Esp32 { firmware, .. }
                    if !firmware.is_blank() =>
                {
                    let machine = self.machines.get(&part.id);
                    !machine.is_some_and(|machine| matches!(machine.running, Running::Up(_)))
                }
                _ => false,
            })
    }

    /// Show the board every pin change that is due by now. Whether there
    /// was any.
    fn apply_due(&mut self, now: Time) -> bool {
        let mut shown = false;
        for (id, machine) in &mut self.machines {
            while machine
                .pending
                .front()
                .is_some_and(|(time, _)| *time <= now)
            {
                let (_, pins) = machine.pending.pop_front().expect("just seen");
                let drive = pins.unwrap_or_else(|| vec![Signal::Z; machine.kind.pins().len()]);
                self.session.sim_mut().set_computer_pins(id, &drive);
                shown = true;
            }
        }
        shown
    }

    /// Bring the machines and the board up to date with each other at the
    /// moment the board has got to: the machines are made to match the
    /// board, and the board is shown what they have done to their pins by
    /// now.
    ///
    /// A pin of one computer may be what holds another in reset, or lets it
    /// go: one that its program has just changed, or one that is as it is
    /// because the computer has just been started, or has ended. So this
    /// goes on until neither has anything new for the other. The other
    /// computer is then stopped or started at the moment of that change, as
    /// it is at the moment of anything else the board does, and not when
    /// the board next stops, which is where a step happens to end.
    ///
    /// Returns whether it came to that. It is given up when there have been
    /// more than `most` hasty starts (see [`Host::hasty_by`]).
    fn meet(&mut self, most: u64) -> bool {
        let now = self.session.sim().time();
        // That a computer is started over and over is said until it has not
        // been for a while, and nothing else has to change at that moment:
        // so this is a change by itself, for whoever shows the state.
        for starts in self.starts.values_mut() {
            let over = !starts.last.is_some_and(|last| too_soon(last, now));
            if over && starts.hasty >= OVER_AND_OVER {
                starts.hasty = 0;
                self.changes += 1;
            }
        }
        loop {
            let changes = self.changes;
            self.reconcile(true);
            if !self.apply_due(now) && self.changes == changes {
                return true;
            }
            if self.hasty > most {
                return false;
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
        let Some(kind) = self.machines.get(id).map(|machine| machine.kind) else {
            return;
        };
        let inputs = self.levels(id, kind);
        let Some(machine) = self.machines.get_mut(id) else {
            return;
        };
        let keep = |machine: &mut Machine| keep(&mut machine.console, &mut machine.dropped);
        let emulator = match &mut machine.running {
            Running::Up(Engine::Spike(emulator)) => emulator,
            Running::Up(Engine::Qemu(emulator)) => {
                // A Pi keeps its own time, to the nanosecond, and says
                // when each thing happened by it; and so does an ESP32. It
                // is run by whole slices of that time, counted from its
                // start: to the end of the one the horizon is in, so that
                // it reads its pins at the same moments wherever the
                // board's steps happen to end.
                //
                // A run may end where it began, and a change may have the
                // time of the stop it is told at or of the one before (see
                // `qemu::Emulator::run`). Neither matters here: a change
                // is due no sooner than the board has got to, and a
                // machine that has not moved is asked again.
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
                        .push_back((at(time), Some(qemu_signals(kind, pins))));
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
        let most = self.hasty_by(max_events);
        self.advance_by(until, max_events, most, deadline)
    }

    /// The same as a part of a command: `most` is how many hasty starts
    /// there may have been by the end of that ([`Host::begin`]).
    fn advance_by(
        &mut self,
        until: Time,
        max_events: u64,
        most: u64,
        deadline: Option<Instant>,
    ) -> Advance {
        let mut events = 0;
        loop {
            let met = self.meet(most);
            let now = self.session.sim().time();
            if met && now >= until {
                return Advance {
                    events,
                    reached: true,
                    busy: false,
                };
            }
            if self.hasty > most {
                return Advance {
                    events,
                    reached: false,
                    busy: true,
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
            // Nor past the moment at which the enable pin of an ESP32 puts
            // it in reset or lets it go. The machine that runs on it may be
            // ahead of the board, at the end of a slice of its time, and the
            // pin may go low and high again on the way there, more than
            // once: each time, what ran is over when the pin goes low, and
            // another start begins when it goes high.
            //
            // (The board does not stop so for a computer module. A pulse on
            // its reset pin that is over before the end of a slice starts it
            // at the end of that slice: a known fault, which stays as it is
            // here, because what a module does on the boards there are is
            // not to change with what is done for an ESP32.)
            let outcome = self
                .session
                .sim_mut()
                .run_until_enable(target, max_events.saturating_sub(events));
            events += outcome.events;
            if !outcome.complete {
                return Advance {
                    events,
                    reached: false,
                    busy: true,
                };
            }
            let short = self.session.sim().time() < until;
            if short && deadline.is_some_and(|deadline| Instant::now() >= deadline) {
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
        let budget = max_events.unwrap_or(DEFAULT_MAX_EVENTS);
        let most = self.begin(budget);
        let outcome = self.advance_by(until, budget, most, None);
        let time = self.session.sim().time();
        if outcome.busy {
            // It was the starts, or else the events.
            let why = self
                .restless(most)
                .unwrap_or("the circuit is very busy, probably oscillating".to_string());
            return Err(error(
                "event_budget",
                format!(
                    "stopped at {} after {} events, short of {}: {why}. Pass max_events to go \
                     further",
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
        let most = self.begin(budget);
        let mut events = 0;
        let settled = loop {
            self.meet(most);
            if self.hasty > most {
                break false;
            }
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
            let outcome = self.advance_by(next, budget - events, most, None);
            events += outcome.events;
            if outcome.busy {
                break false;
            }
        };
        let time = self.session.sim().time();
        if !settled {
            let why = self.restless(most).unwrap_or(
                "the circuit is oscillating, a computer keeps its pins busy, or it needs a \
                 longer \"max\""
                    .to_string(),
            );
            return Err(error(
                "not_settled",
                format!(
                    "outputs were still changing at {} ({events} events): {why}",
                    format_time(time)
                ),
            ));
        }
        Ok(json!({ "time_ps": time, "time": format_time(time), "events": events }))
    }

    /// If a command has had to end because there were more hasty starts than
    /// it may take: which computer it is that is started over and over, in
    /// the words of an error. It is the one that most of them were of since
    /// the command began. One that was started like that before, and has been
    /// put right since, is not to blame; nor is one that came to rest by
    /// itself while the command went on. But what a command may take is for
    /// all of them together: so it says how many were of others.
    fn restless(&self, most: u64) -> Option<String> {
        if self.hasty <= most {
            return None;
        }
        // (There is one: the start that was one too many was at this very
        // moment. Of several it is the first.)
        let still = |id: &&String| self.in_a_row(id) > 0;
        let ids = self.starts.iter().rev().filter(|(id, _)| still(id));
        let (id, starts) = ids.max_by_key(|(_, starts)| starts.lately)?;
        let all: u64 = self.starts.values().map(|starts| starts.lately).sum();
        let others = match all - starts.lately {
            0 => String::new(),
            times => format!(" (and other computers {times} times)"),
        };
        Some(format!(
            "{id} is started over and over, {} times since the command began, each within {} of \
             the last{others}",
            starts.lately,
            format_time(AGAIN)
        ))
    }

    // ------------------------------------------------------------ reports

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
                for name in firmware.files_mut() {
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

    /// The firmware of the computer called `id`, and its id as the project
    /// spells it.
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
            let mut find = |severity: &str, code: &str, message: String| {
                found.push(json!({ "severity": severity, "code": code, "message": message, "parts": [id] }));
            };
            match self.status(id, firmware) {
                ("blank", ..) => find(
                    "info",
                    "no_firmware",
                    format!("{id} ({noun}) has nothing to run: flash a program into it"),
                ),
                ("failed", Some(message), _) => find(
                    "warning",
                    "emulator_failed",
                    format!("{id} ({noun}) cannot run: {message}"),
                ),
                ("halted", Some(message), code) => find(
                    if code == Some(0) { "info" } else { "warning" },
                    "halted",
                    format!("{id} ({noun}) has stopped: {message}"),
                ),
                // An ESP32 that runs, and was strapped as it started to
                // something that whoever wired it may not have meant.
                ("running", ..) => {
                    let strap = self.machines.get(id).and_then(|machine| machine.strap);
                    if strap.is_some_and(esp32::waits_for_download) {
                        find(
                            "warning",
                            "download_mode",
                            format!(
                                "{id} ({noun}) started with GPIO0 low: in that mode it waits for \
                                 a program to be sent to it over its serial port and starts none \
                                 of its own, and nothing can be sent to it that way here. Have \
                                 GPIO0 high when EN goes high, or when time starts"
                            ),
                        );
                    }
                    if strap.is_some_and(esp32::flash_at_1v8) {
                        find(
                            "warning",
                            "flash_voltage",
                            format!(
                                "{id} ({noun}) started with GPIO12 high: on a real \
                                 ESP32-WROOM-32E that sets the supply of the flash to 1.8 V, and \
                                 the module does not start. Here it starts all the same"
                            ),
                        );
                    }
                }
                _ => {}
            }
            // Whatever it is at this moment: such a one is off as often as
            // it runs.
            let times = self.in_a_row(id);
            if times >= OVER_AND_OVER {
                let look = match kind {
                    ComputerKind::Esp32 => {
                        "Something has its EN low again as soon as it runs. Look at what EN is \
                         joined to: a pin of its own by way of a gate, say, or something that \
                         oscillates"
                    }
                    ComputerKind::Module => {
                        "Something has its RST low, or its power off, as soon as it runs. Look at \
                         what RST, VCC and GND are joined to: a pin of its own by way of a gate, \
                         say, or something that oscillates"
                    }
                    ComputerKind::Pi4 => "Its program restarts it as soon as it runs",
                };
                find(
                    "warning",
                    "reset_loop",
                    format!(
                        "{id} ({noun}) is started over and over: {times} times by now, each \
                         within {} of the last. {look}",
                        format_time(AGAIN)
                    ),
                );
            }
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
            // They are listed as the project has them, one for one.
            for (part, on_board) in parts.iter_mut().zip(&self.session.project().parts) {
                if on_board.spec.computer().is_none() {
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
                    if let Some(strap) = machine.strap {
                        entry["strap"] = json!(strap);
                    }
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
            // (An ESP32 has no picture to show: that is then the answer.)
            PartSpec::Computer { .. } | PartSpec::RaspberryPi { .. } | PartSpec::Esp32 { .. } => {
                Some(part.id.clone())
            }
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
        let machine = self.machines.get_mut(&source);
        let engine = machine.map(|machine| (machine.kind, &mut machine.running));
        let (width, height, mut rgba) = match engine {
            // The module's picture is the size of the module's screen.
            Some((_, Running::Up(Engine::Spike(emulator)))) => match emulator.frame()? {
                Some(rgba) => (SCREEN_SIZE.0, SCREEN_SIZE.1, rgba),
                None => return Ok(None),
            },
            // A Pi's is whatever size its system has made it.
            Some((ComputerKind::Pi4, Running::Up(Engine::Qemu(emulator)))) => {
                match emulator.frame()? {
                    Some(picture) => picture,
                    None => return Ok(None),
                }
            }
            // (An ESP32 has none, and need not be asked.)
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
                    // A new board, or a new start for this one: from what
                    // each computer was flashed with, and not from what
                    // an ESP32 has since written to its flash.
                    "reset" | "load" | "new" => {
                        self.machines.clear();
                        self.kept.clear();
                        // Time begins again, and no start is over yet.
                        self.starts
                            .values_mut()
                            .for_each(|starts| starts.last = None);
                        self.changes += 1;
                    }
                    // Flashing starts the computer afresh, even with the
                    // same firmware as before; an ESP32's flash is as the
                    // file has it again.
                    "flash" => {
                        if let Some(id) = result["id"].as_str().map(str::to_string) {
                            self.machines.remove(&id);
                            self.kept.remove(&id);
                            self.release(&id);
                            if let Some(starts) = self.starts.get_mut(&id) {
                                starts.last = None;
                            }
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
    fn the_image_of_an_esp32_is_named_from_where_the_project_is_saved_to() {
        // As every other file of a firmware is: see the tests of the
        // machines for those. This one needs nothing to run.
        let scratch =
            std::env::temp_dir().join(format!("highball-test-save-{}", std::process::id()));
        let copy = scratch.join("copy");
        std::fs::create_dir_all(&copy).unwrap();
        std::fs::write(scratch.join("flash.bin"), "").unwrap();

        let mut host = Host::default();
        host.set_dir(Some(scratch.clone()));
        let firmware = json!({"image": "flash.bin"});
        let placed = host
            .execute(json!({"cmd": "place", "kind": "esp32", "at": "I3", "firmware": firmware}));
        let saved = host.execute(json!({"cmd": "save", "dir": copy}));
        std::fs::remove_dir_all(&scratch).unwrap();
        assert!(placed.is_ok(), "{placed:?}");
        assert_eq!(
            saved.unwrap()["project"]["parts"][0]["firmware"],
            json!({"image": "../flash.bin"})
        );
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
        let drive = qemu_signals(
            ComputerKind::Pi4,
            qemu::Pins {
                drives: 1 << 17 | 1 << 4,
                high: 1 << 17,
                up: 1 << 27 | 1 << 2,
                down: 1 << 22,
            },
        );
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
    fn a_line_without_a_pin_drives_nothing_and_a_line_past_the_thirty_second_is_a_line() {
        // GPIO39, 33 and 2 of an ESP32; GPIO6 and GPIO37 are not on its
        // headers, and the word has their bits set all the same.
        let word = |lines: &[u32]| lines.iter().fold(0u64, |word, line| word | 1 << line);
        let drive = drive(
            ComputerKind::Esp32,
            word(&[39, 2, 6, 37]),
            word(&[39, 6]),
            word(&[33, 37]),
            word(&[4]),
        );
        let pins = ComputerKind::Esp32.pins();
        assert_eq!(drive.len(), 38);
        let named = |name: &str| drive[pins.iter().position(|pin| *pin == name).unwrap()];
        assert_eq!(named("GPIO39"), Signal::strong(Value::One));
        assert_eq!(named("GPIO2"), Signal::strong(Value::Zero));
        assert_eq!(named("GPIO33"), Signal::weak(Value::One));
        assert_eq!(named("GPIO4"), Signal::weak(Value::Zero));
        let driven = drive.iter().filter(|signal| !signal.is_z()).count();
        assert_eq!(driven, 4);
    }

    #[test]
    fn a_pin_of_an_esp32_that_is_pulled_both_ways_is_weakly_at_neither_level() {
        // Firmware can turn both pulls of a pin on. And a pin that drives
        // is at what it drives, whatever its pulls are said to be.
        let word = |lines: &[u32]| lines.iter().fold(0u64, |word, line| word | 1 << line);
        let pins = qemu::Pins {
            drives: word(&[2, 33]),
            high: word(&[33]),
            up: word(&[4, 16, 2, 32]),
            down: word(&[4, 17, 33]),
        };
        let drive = qemu_signals(ComputerKind::Esp32, pins);
        let names = ComputerKind::Esp32.pins();
        let named = |name: &str| drive[names.iter().position(|pin| *pin == name).unwrap()];
        assert_eq!(named("GPIO4"), Signal::weak(Value::X));
        assert_eq!(named("GPIO16"), Signal::weak(Value::One));
        assert_eq!(named("GPIO17"), Signal::weak(Value::Zero));
        assert_eq!(named("GPIO32"), Signal::weak(Value::One));
        assert_eq!(named("GPIO2"), Signal::strong(Value::Zero));
        assert_eq!(named("GPIO33"), Signal::strong(Value::One));
        assert_eq!(named("GPIO5"), Signal::Z);
        // Whose pins they are is the computer's business: line 4 of a Pi
        // is another pin than line 4 of an ESP32.
        let pi = qemu_signals(ComputerKind::Pi4, pins);
        assert_eq!((pi.len(), drive.len()), (40, 38));
        assert_eq!(pi[6], Signal::weak(Value::X), "GPIO4 of a Pi is its pin 7");
    }

    /// Firmware for an ESP32 that names a file that is there.
    fn pulse() -> Firmware {
        let elf = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/firmware/esp32/pulse.elf"
        );
        Firmware {
            elf: elf.to_string(),
            ..Firmware::default()
        }
    }

    /// A board with an ESP32 on it and nothing else, GPIO2 watched; and
    /// the firmware that the ESP32 has, which names a file that is there.
    fn esp32_alone() -> (Host, Firmware) {
        let mut host = Host::default();
        let firmware = pulse();
        for request in [
            json!({"cmd": "place", "kind": "esp32", "at": "I3", "firmware": firmware}),
            json!({"cmd": "watch", "target": "ESP1.GPIO2", "name": "pin"}),
        ] {
            host.execute(request).unwrap();
        }
        (host, firmware)
    }

    /// Give the ESP32 `id`, which has this firmware, a machine that has
    /// just started at the moment the board has got to, and is a stand-in:
    /// `bridge` holds its bridge's end of the conversation. Its first pins
    /// are put on the board, as those of a machine that the board started.
    fn stood_in_for(
        host: &mut Host,
        id: &str,
        firmware: &Firmware,
        bridge: impl FnOnce(std::os::unix::net::UnixStream, PathBuf) + Send + 'static,
    ) {
        use crate::qemu::stand_in;
        let mut emulator = stand_in::emulator(stand_in::KIND, stand_in::idle(), bridge).unwrap();
        let first = emulator
            .first()
            .pop()
            .map(|(_, pins)| qemu_signals(ComputerKind::Esp32, pins));
        host.session
            .sim_mut()
            .set_computer_pins(id, &first.unwrap());
        let now = host.session.sim().time();
        let machine = Machine {
            kind: ComputerKind::Esp32,
            firmware: firmware.clone(),
            epoch: host.session.sim().computer(id).unwrap().epoch,
            running: Running::Up(Engine::Qemu(Box::new(emulator))),
            clock: now,
            since: now,
            boot: 1,
            pending: VecDeque::new(),
            console: Vec::new(),
            dropped: 0,
            strap: Some(0x13),
        };
        host.machines.insert(id.to_string(), machine);
    }

    #[test]
    fn a_machine_whose_pins_change_at_the_very_moment_of_a_stop_is_followed_all_the_same() {
        use crate::qemu::stand_in;
        // An ESP32 whose machine is a stand-in that says what an ESP32's
        // bridge says in two cases that are easy to trip over. A watchdog
        // resets the chip at the very moment at which the board had said to
        // stop: the stop comes first, and in the next run what the reset
        // did to the pins, with the time of that stop, and a stop that is
        // at that time once more. And the last instruction of a slice
        // changes a pin: the change and the stop have one time.
        let (mut host, firmware) = esp32_alone();
        let (bridge, heard) = stand_in::scripted(
            "hello 2 5000\no 0 0 0 c02b 3014\nt 0 1\n",
            &[
                "t 5000 1\n",
                "o 5000 4 4 c02b 3010\nt 5000 1\n",
                "o 10000 4 0 c02b 3010\nt 10000 1\n",
            ],
        );
        let mut emulator = stand_in::emulator(stand_in::KIND, stand_in::idle(), bridge).unwrap();
        let first = emulator
            .first()
            .pop()
            .map(|(_, pins)| qemu_signals(ComputerKind::Esp32, pins));
        host.session
            .sim_mut()
            .set_computer_pins("ESP1", &first.unwrap());
        let machine = Machine {
            kind: ComputerKind::Esp32,
            firmware,
            epoch: host.session.sim().computer("ESP1").unwrap().epoch,
            running: Running::Up(Engine::Qemu(Box::new(emulator))),
            clock: 0,
            since: 0,
            boot: 1,
            pending: VecDeque::new(),
            console: Vec::new(),
            dropped: 0,
            strap: Some(0x13),
        };
        host.machines.insert("ESP1".to_string(), machine);

        let mut step = |duration: &str| {
            let stepped = host.execute(json!({"cmd": "step", "duration": duration}));
            stepped.unwrap()["time"].clone()
        };
        assert_eq!(step("5us"), "5us");
        assert_eq!(step("15us"), "20us");
        // The board has each change at its moment: GPIO2 is pulled down as
        // the chip starts, driven high by the reset at 5 us, and low at
        // 10 us.
        let trace = host.execute(json!({"cmd": "trace"})).unwrap();
        assert_eq!(
            trace["probes"][0]["changes"],
            json!([[0, "L"], [5_000_000, "1"], [10_000_000, "0"]])
        );
        // And the machine was let run from where it stood each time, with
        // what the board then read on its pins: at first its own pulls,
        // which have six of its pins high.
        assert_eq!(
            *heard.lock().unwrap(),
            [
                "run 5000 c02b",
                "run 20000 c02b",
                "run 20000 c02f",
                "run 20000 c02b",
            ]
        );
        assert_eq!(
            host.status("ESP1", &host.machines["ESP1"].firmware).0,
            "running"
        );
        // An ESP32 has no picture, which is known without asking it.
        assert!(host.frame("ESP1").unwrap().is_none());
        assert_eq!(heard.lock().unwrap().len(), 4);
    }

    #[test]
    fn a_computer_that_a_pin_of_another_lets_out_of_reset_starts_at_that_moment() {
        use crate::qemu::stand_in;
        // Two ESP32s, GPIO2 of the first wired to the enable pin of the
        // second. The first is a stand-in that says what an ESP32's bridge
        // would say: it drives the pin low from the start, and high 7 us
        // later, in the middle of a slice of its time. The second has a
        // QEMU that is none, which is as far as this needs it to get: it is
        // started all the same, and the board says when.
        let started = |cut: &[u64]| {
            let (mut host, firmware) = (Host::default(), pulse());
            host.qemu_esp32 = Some(Qemu {
                binary: PathBuf::from("/bin/sh"),
            });
            for request in [
                json!({"cmd": "new", "board": "full"}),
                json!({"cmd": "place", "kind": "esp32", "at": "I3", "firmware": firmware}),
                json!({"cmd": "place", "kind": "esp32", "at": "I25", "firmware": firmware}),
                json!({"cmd": "connect", "a": "ESP1.GPIO2", "b": "ESP2.EN"}),
                json!({"cmd": "watch", "target": "ESP1.GPIO2", "name": "pin"}),
            ] {
                host.execute(request).unwrap();
            }
            let (bridge, _) = stand_in::scripted(
                "hello 2 5000\no 0 4 0 c02b 3010\nt 0 1\n",
                &["o 7000 4 4 c02b 3010\nt 10000 1\n"],
            );
            stood_in_for(&mut host, "ESP1", &firmware, bridge);
            // What is said of the second after every step: whether it is
            // held in reset, and when it was started.
            let mut seen = Vec::new();
            for step in cut {
                host.execute(json!({"cmd": "step", "duration": format!("{step}ps")}))
                    .unwrap();
                let mut second = host.state()["parts"][1]["state"].take();
                seen.push((second["status"].take(), second["since_ps"].take()));
            }
            assert_eq!(host.state()["time_ps"], 20_000_000, "{cut:?}");
            let trace = host.execute(json!({"cmd": "trace"})).unwrap();
            assert_eq!(
                trace["probes"][0]["changes"],
                json!([[0, "0"], [7_000_000, "1"]]),
                "{cut:?}"
            );
            seen
        };
        // In one step, in steps that end where the pin changes and a
        // nanosecond after that, and in steps that end anywhere: it is
        // started when the pin goes high. Not at the end of that slice of
        // the first one's time, which is where the board would next have
        // stopped for the first one's sake, nor where a step happens to
        // end.
        for cut in [
            &[20_000_000][..],
            &[7_000_000, 13_000_000],
            &[7_001_000, 12_999_000],
            &[3_000_000, 4_500_000, 1_000, 12_499_000],
            &[6_999_999, 1, 1, 12_999_999],
        ] {
            let mut reached = 0;
            for (step, said) in cut.iter().zip(started(cut)) {
                reached += step;
                let expected = match reached < 7_000_000 {
                    true => (json!("off"), Json::Null),
                    false => (json!("failed"), json!(7_000_000)),
                };
                assert_eq!(said, expected, "{cut:?}, at {reached} ps");
            }
        }
    }

    #[test]
    fn a_computer_that_a_chip_holds_in_reset_from_the_start_is_not_started_in_between() {
        // An inverter whose input is driven high: its output holds the
        // enable pin of the ESP32 low. From the start, that is; but a chip
        // takes 8 ns to put anything out, and until it has, the pin is
        // pulled high by the ESP32's own board.
        for cut in [&["1us"][..], &["1ns", "6ns", "993ns"], &["8ns", "992ns"]] {
            let (mut host, _) = esp32_alone();
            host.qemu_esp32 = Some(Qemu {
                binary: PathBuf::from("/bin/sh"),
            });
            for request in [
                json!({"cmd": "place", "kind": "74HC04", "at": "F23"}),
                json!({"cmd": "connect", "a": "U1.VCC", "b": "ESP1.3V3"}),
                json!({"cmd": "connect", "a": "U1.GND", "b": "ESP1.GND"}),
                json!({"cmd": "connect", "a": "U1.1Y", "b": "ESP1.EN"}),
                json!({"cmd": "drive", "target": "U1.1A", "value": 1}),
                json!({"cmd": "watch", "target": "ESP1.GPIO0", "name": "pulled"}),
            ] {
                host.execute(request).unwrap();
            }
            let status = |host: &Host| host.state()["parts"][0]["state"]["status"].clone();
            assert_eq!(status(&host), "ready", "{cut:?}");
            for step in cut {
                host.execute(json!({"cmd": "step", "duration": step}))
                    .unwrap();
                // It is not started for the nanoseconds in between: no
                // machine, no start counted, no flash made, and its pulls
                // have never been on the board.
                assert!(host.machines.is_empty(), "{cut:?}, after {step}");
            }
            assert_eq!(status(&host), "off", "{cut:?}");
            assert!(host.starts.is_empty() && host.kept.is_empty(), "{cut:?}");
            let trace = host.execute(json!({"cmd": "trace"})).unwrap();
            assert_eq!(trace["probes"][1]["changes"], json!([[0, "Z"]]), "{cut:?}");

            // When the chip lets go, 8 ns after its input goes low, the
            // ESP32 starts: for the first time.
            host.execute(json!({"cmd": "drive", "target": "U1.1A", "value": 0}))
                .unwrap();
            host.execute(json!({"cmd": "step", "duration": "1us"}))
                .unwrap();
            let state = host.state()["parts"][0]["state"].take();
            assert_eq!(
                (&state["status"], &state["boot"], &state["since_ps"]),
                (&json!("failed"), &json!(1), &json!(1_008_000)),
                "{cut:?}"
            );
        }
    }

    #[test]
    fn an_esp32_that_a_chip_does_not_hold_in_reset_after_all_starts_when_that_is_certain() {
        // A buffer whose output would hold the enable pin low 10 ns after
        // time begins. But a clock switches the output off before that, 5
        // ns after time begins: so the pin has been high all along, and no
        // edge of it says when the ESP32 starts.
        for cut in [
            &[1_000_000][..],
            &[3_000, 997_000],
            &[5_000, 1, 994_999],
            &[999, 999_001],
        ] {
            let (mut host, _) = esp32_alone();
            host.qemu_esp32 = Some(Qemu {
                binary: PathBuf::from("/bin/sh"),
            });
            for request in [
                json!({"cmd": "place", "kind": "74HC125", "at": "F23"}),
                json!({"cmd": "connect", "a": "U1.VCC", "b": "ESP1.3V3"}),
                json!({"cmd": "connect", "a": "U1.GND", "b": "ESP1.GND"}),
                json!({"cmd": "connect", "a": "U1.1A", "b": "ESP1.GND"}),
                json!({"cmd": "connect", "a": "U1.1Y", "b": "ESP1.EN"}),
                json!({"cmd": "clock", "target": "U1.1OE_n", "period": "2us", "duty": 0.9975}),
                json!({"cmd": "watch", "target": "ESP1.EN", "name": "enable"}),
            ] {
                host.execute(request).unwrap();
            }
            for step in cut {
                host.execute(json!({"cmd": "step", "duration": format!("{step}ps")}))
                    .unwrap();
            }
            let trace = host.execute(json!({"cmd": "trace"})).unwrap();
            assert_eq!(trace["probes"][1]["changes"], json!([[0, "H"]]), "{cut:?}");
            let state = host.state()["parts"][0]["state"].take();
            assert_eq!(
                (&state["boot"], &state["since_ps"]),
                (&json!(1), &json!(5_000)),
                "{cut:?}"
            );
        }
    }

    /// The board of [`esp32_alone`] with an inverter between a clock and the
    /// enable pin of the ESP32: the pin is high for a microsecond, and low
    /// for the next, and each edge comes the 8 ns after the clock's that a
    /// 74HC04 takes. The machine of the ESP32 is a stand-in that has run to
    /// the end of its slice, 5 us on, and has raised GPIO2 after 500 ns and
    /// lowered it again after 2.5 us. Any later one is in a QEMU that is
    /// none, which is as far as these tests need it to get: it is started
    /// all the same, and the board says when.
    fn enable_pin_on_a_clock() -> Host {
        use crate::qemu::stand_in;
        let (mut host, firmware) = esp32_alone();
        host.qemu_esp32 = Some(Qemu {
            binary: PathBuf::from("/bin/sh"),
        });
        for request in [
            json!({"cmd": "place", "kind": "74HC04", "at": "F23"}),
            json!({"cmd": "connect", "a": "U1.VCC", "b": "ESP1.3V3"}),
            json!({"cmd": "connect", "a": "U1.GND", "b": "ESP1.GND"}),
            json!({"cmd": "connect", "a": "U1.1Y", "b": "ESP1.EN"}),
            json!({"cmd": "clock", "target": "U1.1A", "period": "2us"}),
            json!({"cmd": "watch", "target": "ESP1.EN", "name": "enable"}),
        ] {
            host.execute(request).unwrap();
        }
        let (bridge, _) = stand_in::scripted(
            "hello 2 5000\no 0 0 0 c02b 3014\nt 0 1\n",
            &["o 500 4 4 c02b 3010\no 2500 4 0 c02b 3010\nt 5000 1\n"],
        );
        stood_in_for(&mut host, "ESP1", &firmware, bridge);
        host
    }

    #[test]
    fn a_pulse_on_an_enable_pin_ends_a_machine_that_is_further_on_than_the_board() {
        // In one step, in steps that end within the pulse and at its ends,
        // and in one that ends where the machine has done something that
        // it does not get to do.
        let runs = [
            &[2_900_000][..],
            &[1_500_000, 1_400_000],
            &[1_008_000, 1_000_000, 892_000],
            &[1_007_999, 1, 1, 999_998, 1, 1, 891_999],
            &[2_500_000, 400_000],
        ]
        .map(|cut| {
            let mut host = enable_pin_on_a_clock();
            for step in cut {
                host.execute(json!({"cmd": "step", "duration": format!("{step}ps")}))
                    .unwrap();
            }
            let state = host.state()["parts"][0]["state"].take();
            let mut trace = host.execute(json!({"cmd": "trace"})).unwrap();
            let [pin, enable] = [0, 1].map(|probe| trace["probes"][probe]["changes"].take());
            let starts = host.starts["ESP1"].count;
            (state["since_ps"].clone(), starts, pin, enable)
        });
        let (since, starts, pin, enable) = &runs[0];
        assert_eq!(
            *enable,
            json!([[0, "H"], [8_000, "1"], [1_008_000, "0"], [2_008_000, "1"]])
        );
        // The pulse is over long before the machine's slice is. What the
        // machine did before it is on the board, what it did after that is
        // not, and the ESP32 was started again as the pin went high.
        assert_eq!(*pin, json!([[0, "L"], [500_000, "1"], [1_008_000, "Z"]]));
        assert_eq!((since, *starts), (&json!(2_008_000), 1));
        for (run, cut) in runs.iter().zip(1..) {
            assert_eq!(*run, runs[0], "cut {cut}");
        }
    }

    #[test]
    fn an_esp32_that_pulls_its_own_enable_pin_low_starts_anew_at_that_moment() {
        use crate::qemu::stand_in;
        // GPIO2 is wired to the enable pin, and the ESP32, whose machine is
        // a stand-in, drives it low: within a slice, or with the last
        // instruction of one. That lets go of GPIO2, and so the enable pin
        // is low for no time at all.
        for (at, cut) in [
            (3_000_000, &[9_000_000][..]),
            (3_000_000, &[3_000_000, 6_000_000]),
            (5_000_000, &[9_000_000]),
            (5_000_000, &[5_000_000, 4_000_000]),
            (5_000_000, &[4_999_999, 4_000_001]),
        ] {
            let (mut host, firmware) = esp32_alone();
            host.qemu_esp32 = Some(Qemu {
                binary: PathBuf::from("/bin/sh"),
            });
            host.execute(json!({"cmd": "connect", "a": "ESP1.GPIO2", "b": "ESP1.EN"}))
                .unwrap();
            let reply = format!("o {} 4 0 c02b 3010\nt 5000 1\n", at / NS);
            let first = "hello 2 5000\no 0 0 0 c02b 3014\nt 0 1\n";
            let (bridge, _) = stand_in::scripted(first, &[&reply]);
            stood_in_for(&mut host, "ESP1", &firmware, bridge);
            for step in cut {
                host.execute(json!({"cmd": "step", "duration": format!("{step}ps")}))
                    .unwrap();
            }
            let state = host.state()["parts"][0]["state"].take();
            assert_eq!(state["on"], true, "at {at}, {cut:?}");
            assert_eq!(state["since_ps"], at, "at {at}, {cut:?}");
            assert_eq!(host.starts["ESP1"].count, 1, "at {at}, {cut:?}");
        }
    }

    /// A chip with one output, which takes `delay` nanoseconds to say what
    /// `says` comes to: an expression of its inputs `A` and `B`, both of
    /// which are low in the first of its test vectors.
    fn slow_chip(says: &str, vectors: [&str; 4], delay: u64) -> Json {
        let toml = format!(
            r#"
            name = "SLOW"
            title = "One gate that takes its time"
            package = "DIP-8"
            pins = ["A", "B", "Y", "GND", "N1", "N2", "N3", "VCC"]
            delay_ns = {delay}
            [power]
            vcc = "VCC"
            gnd = "GND"
            [[output]]
            pin = "Y"
            expr = "{says}"
            [[test]]
            name = "function table"
            inputs = ["A", "B"]
            outputs = ["Y"]
            vectors = {vectors:?}
            "#
        );
        json!({"cmd": "define_chip", "toml": toml})
    }

    #[test]
    fn chips_that_oscillate_start_a_computer_whenever_they_let_it_go_for_a_microsecond() {
        // A gate that takes some time to answer, and whose answer is one of
        // its own inputs: while the other is high, its output is low and
        // high for that long by turns. It has the enable pin of an ESP32,
        // which it is going to put in reset again whenever it lets it go.
        let run = |delay: u64, cut: u64| {
            let (mut host, _) = esp32_alone();
            host.qemu_esp32 = Some(Qemu {
                binary: PathBuf::from("/bin/sh"),
            });
            for request in [
                slow_chip("!(A & B)", ["00 1", "01 1", "10 1", "11 0"], delay),
                json!({"cmd": "place", "kind": "SLOW", "at": "F23"}),
                json!({"cmd": "connect", "a": "U1.VCC", "b": "ESP1.3V3"}),
                json!({"cmd": "connect", "a": "U1.GND", "b": "ESP1.GND"}),
                json!({"cmd": "connect", "a": "U1.Y", "b": "U1.B"}),
                json!({"cmd": "connect", "a": "U1.Y", "b": "ESP1.EN"}),
                json!({"cmd": "watch", "target": "ESP1.EN", "name": "enable"}),
            ] {
                host.execute(request).unwrap();
            }
            // In so many steps, before the gate begins and after.
            for (input, delays) in [(0, 2), (1, 7)] {
                host.execute(json!({"cmd": "drive", "target": "U1.A", "value": input}))
                    .unwrap();
                let duration = format!("{}ps", delays * delay * NS / cut);
                for _ in 0..cut {
                    host.execute(json!({"cmd": "step", "duration": duration}))
                        .unwrap();
                }
            }
            let mut trace = host.execute(json!({"cmd": "trace"})).unwrap();
            let starts = &host.starts["ESP1"];
            (
                starts.count,
                starts.last,
                trace["probes"][1]["changes"].take(),
            )
        };
        for delay in [999, 1_000, 1_000_000] {
            let at = |n: u64| n * delay * NS;
            // The ESP32 is on from the start, and from then on the gate lets
            // it go every other time that it answers.
            let (count, last) = match delay < 1_000 {
                true => (1, Some(0)),
                false => (4, Some(at(8))),
            };
            for cut in [1, 8] {
                let (starts, since, enable) = run(delay, cut);
                assert_eq!(
                    enable,
                    json!([
                        [0, "H"],
                        [at(1), "1"],
                        [at(3), "0"],
                        [at(4), "1"],
                        [at(5), "0"],
                        [at(6), "1"],
                        [at(7), "0"],
                        [at(8), "1"],
                        [at(9), "0"]
                    ]),
                    "{delay} ns"
                );
                assert_eq!((starts, since), (count, last), "{delay} ns, in {cut}");
            }
        }
    }

    #[test]
    fn a_computer_that_is_started_over_and_over_ends_a_command_and_it_is_said_why() {
        // A clock on the enable pin, and nothing else on the board.
        let board = |period: &str| {
            let (mut host, _) = esp32_alone();
            host.qemu_esp32 = Some(Qemu {
                binary: PathBuf::from("/bin/sh"),
            });
            let clock = json!({"cmd": "clock", "target": "ESP1.EN", "period": period});
            host.execute(clock).unwrap();
            host
        };
        let step = |host: &mut Host, duration: &str, max_events: Json| {
            let before = host.starts.get("ESP1").map_or(0, |starts| starts.count);
            let ran = host
                .execute(json!({"cmd": "step", "duration": duration, "max_events": max_events}));
            let starts = host.starts["ESP1"].count - before;
            (starts, ran.map_err(|e| (e.code, e.message)))
        };
        let said = |host: &mut Host| {
            let mut found = host.execute(json!({"cmd": "diagnostics"})).unwrap();
            let found = found.as_array_mut().unwrap().drain(..);
            let mut loops: Vec<Json> = found.filter(|one| one["code"] == "reset_loop").collect();
            assert!(loops.len() <= 1, "{loops:?}");
            loops.pop()
        };

        // Each start takes as long as very many events, and counts for that
        // many: there are a hundred in the five million that a command may
        // take if nothing is said, and the first of all is none of them.
        let mut host = board("2us");
        let (starts, ran) = step(&mut host, "1s", Json::Null);
        let (code, message) = ran.unwrap_err();
        assert_eq!((starts, code), (102, "event_budget"));
        assert!(
            message.contains("short of 1s: ESP1 is started over and over, 101 times since the command began, each within 200us of the last. Pass max_events to go further"),
            "{message}"
        );
        // The time that the board has got to is the time of the last one.
        let state = host.state();
        assert_eq!(state["time_ps"], state["parts"][0]["state"]["since_ps"]);
        let told = said(&mut host).unwrap();
        assert_eq!(
            (&told["severity"], &told["parts"]),
            (&json!("warning"), &json!(["ESP1"]))
        );
        let message = told["message"].as_str().unwrap();
        assert!(
            message.starts_with("ESP1 (ESP32) is started over and over: 101 times by now, each within 200us of the last. Something has its EN low again"),
            "{message}"
        );
        // Whoever goes on goes on from there: as far as they say, and by
        // ten starts at least.
        for (events, starts) in [(json!(1_000_000), 21), (json!(100), 11), (Json::Null, 101)] {
            assert_eq!(step(&mut host, "1s", events.clone()).0, starts, "{events}");
        }
        // It may as well be the events that run out.
        let (starts, ran) = step(&mut host, "1s", json!(7));
        let (code, message) = ran.unwrap_err();
        assert!(starts < 5 && code == "event_budget", "{starts}, {message}");
        assert!(message.contains("probably oscillating"), "{message}");
        // It is said for as long as it goes on. Two hundred microseconds
        // after the last start it is over, and that is a change by itself:
        // whoever shows the state goes by that.
        let ends = |host: &mut Host| {
            assert!(said(host).is_some());
            host.execute(json!({"cmd": "drive", "target": "ESP1.EN", "value": null}))
                .unwrap();
            step(host, "1us", Json::Null).1.unwrap();
            let since = host.state()["parts"][0]["state"]["since_ps"].take();
            let until = since.as_u64().unwrap() + AGAIN;
            let left = until - host.session.sim().time();
            step(host, &format!("{}ps", left - 1), Json::Null)
                .1
                .unwrap();
            assert!(said(host).is_some());
            let changes = host.changes();
            step(host, "1ps", Json::Null).1.unwrap();
            assert_eq!((said(host), host.changes()), (None, changes + 1));
            step(host, "1us", Json::Null).1.unwrap();
            assert_eq!(host.changes(), changes + 1);
        };
        ends(&mut host);
        // One more start is then the first of its own.
        for value in [json!(0), Json::Null] {
            host.execute(json!({"cmd": "drive", "target": "ESP1.EN", "value": value}))
                .unwrap();
            step(&mut host, "1us", Json::Null).1.unwrap();
        }
        assert_eq!((host.in_a_row("ESP1"), said(&mut host)), (0, None));

        // Ten in a row are too many, and nine are not. (The pin goes high
        // for the first time after a microsecond, and every two from then
        // on.)
        let ten = || {
            let mut host = board("2us");
            for (duration, expected) in [("20us", 9), ("1us", 10)] {
                step(&mut host, duration, Json::Null).1.unwrap();
                assert_eq!(host.in_a_row("ESP1"), expected, "after {duration}");
                assert_eq!(said(&mut host).is_some(), expected == 10);
            }
            host
        };
        ends(&mut ten());
        // And when time begins again, so does the counting; as it does for
        // a computer that is given the name of one that was taken away.
        for requests in [
            vec![json!({"cmd": "reset"})],
            vec![
                json!({"cmd": "remove", "id": "ESP1"}),
                json!({"cmd": "place", "kind": "esp32", "at": "I3", "firmware": pulse()}),
            ],
        ] {
            let mut host = ten();
            for request in requests {
                host.execute(request).unwrap();
            }
            assert_eq!(step(&mut host, "1us", Json::Null).0, 1);
            assert_eq!(said(&mut host), None);
        }

        // Two hundred microseconds after the last start is another start, and
        // no more of the same; a nanosecond less is.
        for (period, hasty) in [("200us", 0), ("199.999us", 19)] {
            let mut host = board(period);
            step(&mut host, "4010us", Json::Null).1.unwrap();
            assert_eq!(host.starts["ESP1"].count, 20, "{period}");
            assert_eq!(host.starts["ESP1"].hasty, hasty, "{period}");
            assert_eq!(said(&mut host).is_some(), hasty > 0, "{period}");
        }

        // Of several computers it is the one that this is becoming of now,
        // however often it was the turn of another before; and the first,
        // if there is no difference.
        let mut host = board("2us");
        for request in [
            json!({"cmd": "new", "board": "full"}),
            json!({"cmd": "place", "kind": "esp32", "at": "I3", "firmware": pulse()}),
            json!({"cmd": "place", "kind": "esp32", "at": "I25", "firmware": pulse()}),
        ] {
            host.execute(request).unwrap();
        }
        let clock = |host: &mut Host, id: &str, period: Json| {
            let target = format!("{id}.EN");
            let request = match period.is_null() {
                true => json!({"cmd": "drive", "target": target, "value": null}),
                false => json!({"cmd": "clock", "target": target, "period": period}),
            };
            host.execute(request).unwrap();
        };
        let named = |host: &mut Host, id: &str, times: u64| {
            let (_, ran) = step(host, "1s", json!(500_000));
            let message = ran.unwrap_err().1;
            let expected = format!("{id} is started over and over, {times} times since the");
            assert!(message.contains(&expected), "{message}");
        };
        // (Nor is it one that has been put right, though that was a moment
        // ago and it had more starts than the other has by now. If it was in
        // reset just then, it is started that once more.)
        for (later, starts) in [("0ns", 33), ("1us", 34)] {
            clock(&mut host, "ESP1", Json::Null);
            clock(&mut host, "ESP2", json!("2us"));
            for in_a_row in [11, 22, 33] {
                named(&mut host, "ESP2", 11);
                assert_eq!(host.in_a_row("ESP2"), in_a_row);
            }
            step(&mut host, later, Json::Null).1.unwrap();
            clock(&mut host, "ESP2", Json::Null);
            clock(&mut host, "ESP1", json!("2us"));
            named(&mut host, "ESP1", 11 - (starts - 33));
            assert_eq!(host.in_a_row("ESP2"), starts, "{later}");
            host.execute(json!({"cmd": "reset"})).unwrap();
        }
        clock(&mut host, "ESP1", json!("2us"));
        clock(&mut host, "ESP2", json!("2us"));
        named(&mut host, "ESP1", 6);

        // Nor is it a loop when somebody flashes the ESP32 time and again.
        let (mut host, firmware) = esp32_alone();
        host.qemu_esp32 = Some(Qemu {
            binary: PathBuf::from("/bin/sh"),
        });
        for _ in 0..30 {
            host.execute(json!({"cmd": "flash", "id": "ESP1", "elf": firmware.elf}))
                .unwrap();
            step(&mut host, "1us", json!(1)).1.unwrap();
        }
        assert_eq!(host.starts["ESP1"].count, 30);
        assert_eq!(said(&mut host), None);
    }

    #[test]
    fn a_deadline_that_has_passed_ends_a_run_where_an_enable_pin_acts() {
        // A start takes its time, and there may be any number of them on
        // the way: whoever has something else to do is not kept for all.
        let mut host = enable_pin_on_a_clock();
        let mut stops = Vec::new();
        while stops.last() != Some(&2_400_000) {
            let ran = host.advance(2_400_000, u64::MAX, Some(Instant::now()));
            let time = host.session.sim().time();
            assert_eq!((ran.reached, ran.busy), (time == 2_400_000, false));
            stops.push(time);
        }
        // Where the machine has done something to a pin; where the enable
        // pin goes low; and then, with no machine there, where the clock
        // changes and where the enable pin goes high.
        assert_eq!(stops, [500_000, 1_008_000, 2_000_000, 2_008_000, 2_400_000]);
    }

    /// A board with an ESP32 whose supply is on two rails, a second ESP32,
    /// and an inverter with one input at each rail: its output `1Y` is low
    /// and `2Y` high, as soon as it has said so. Nothing runs here, and time
    /// stands still.
    fn board_to_strap_on(requests: &[Json]) -> Host {
        let mut host = Host::default();
        for request in [
            json!({"cmd": "new", "board": "full"}),
            json!({"cmd": "place", "kind": "esp32", "at": "I3"}),
            json!({"cmd": "place", "kind": "wire", "from": "H16", "to": "B-40"}),
            json!({"cmd": "place", "kind": "wire", "from": "H3", "to": "B+40"}),
            json!({"cmd": "place", "kind": "esp32", "at": "I25"}),
            json!({"cmd": "place", "kind": "74HC04", "at": "F45"}),
            json!({"cmd": "connect", "a": "U1.VCC", "b": "B+"}),
            json!({"cmd": "connect", "a": "U1.GND", "b": "B-"}),
            json!({"cmd": "connect", "a": "U1.1A", "b": "B+"}),
            json!({"cmd": "connect", "a": "U1.2A", "b": "B-"}),
        ]
        .iter()
        .chain(requests)
        {
            host.execute(request.clone())
                .unwrap_or_else(|e| panic!("{request}: {e}"));
        }
        host
    }

    /// What the pads of the first ESP32 on this board are at if it comes
    /// out of reset now, with its own pulls on the board as they are then,
    /// and those of the second.
    fn strapped_with(host: &mut Host, second: qemu::Pins) -> u64 {
        let own = qemu::Pins {
            up: esp32::PULLED_UP,
            down: esp32::PULLED_DOWN,
            ..qemu::Pins::default()
        };
        let sim = host.session.sim_mut();
        assert!(sim.set_computer_pins("ESP1", &qemu_signals(ComputerKind::Esp32, own)));
        assert!(sim.set_computer_pins("ESP2", &qemu_signals(ComputerKind::Esp32, second)));
        levels_at_reset(sim, "ESP1")
    }

    /// A connection, for [`board_to_strap_on`].
    fn wire(a: &str, b: &str) -> Json {
        json!({"cmd": "connect", "a": a, "b": b})
    }

    /// A resistor of 10 kOhm, for the same.
    fn resistor(a: &str, b: &str) -> Json {
        json!({"cmd": "place", "kind": "resistor", "a": a, "b": b, "ohms": 10_000})
    }

    #[test]
    fn an_esp32_is_strapped_by_whatever_holds_a_pad_however_weakly() {
        // What there is to hold a pad with, high or low. (The second ESP32
        // pulls on its GPIO16, to the level that is wanted.)
        type Holder = (&'static str, fn(&str, bool) -> Vec<Json>);
        let holders: [Holder; 5] = [
            ("a wire", |pad, high| {
                vec![wire(pad, if high { "B+" } else { "B-" })]
            }),
            ("a resistor", |pad, high| {
                let rail = if high { "B+45" } else { "B-45" };
                vec![wire(pad, "J55"), resistor("I55", rail)]
            }),
            ("a button that is held", |pad, high| {
                let rail = if high { "B+45" } else { "B-45" };
                vec![
                    wire(pad, "J55"),
                    json!({"cmd": "place", "kind": "button", "id": "SW1", "a": "I55", "b": rail}),
                    json!({"cmd": "press", "id": "SW1"}),
                ]
            }),
            ("the output of a chip", |pad, high| {
                vec![wire(pad, if high { "U1.2Y" } else { "U1.1Y" })]
            }),
            ("the pull of another ESP32", |pad, _| {
                vec![wire(pad, "ESP2.GPIO16")]
            }),
        ];
        for (by, held) in holders {
            for line in [0, 2, 4, 5, 12, 15] {
                for high in [false, true] {
                    let requests = held(&format!("ESP1.GPIO{line}"), high);
                    let second = qemu::Pins {
                        up: u64::from(high) << 16,
                        down: u64::from(!high) << 16,
                        ..qemu::Pins::default()
                    };
                    let levels = strapped_with(&mut board_to_strap_on(&requests), second);
                    // That pad is where it is held, and every other where
                    // the chip pulls it.
                    let expected = esp32::PULLED_UP & !(1 << line) | u64::from(high) << line;
                    assert_eq!(levels, expected, "GPIO{line} held by {by}, high: {high}");
                }
            }
        }
    }

    #[test]
    fn a_pad_of_an_esp32_that_nothing_holds_at_a_level_is_strapped_by_the_chips_own_pull() {
        let boards = [
            // Alone on the board.
            vec![],
            // With a button that nobody presses, with a pad of the second
            // ESP32 that does nothing, and with a resistor that leads
            // nowhere.
            vec![
                wire("ESP1.GPIO0", "J55"),
                json!({"cmd": "place", "kind": "button", "a": "I55", "b": "B-45"}),
                wire("ESP1.GPIO2", "ESP2.GPIO16"),
                wire("ESP1.GPIO15", "J57"),
                resistor("I57", "I59"),
            ],
            // Held high and low at once, by two resistors, which leaves a
            // pad at neither level: one that the chip pulls up, and one
            // that it pulls down.
            vec![
                wire("ESP1.GPIO0", "J55"),
                resistor("I55", "B+45"),
                resistor("H55", "B-45"),
                wire("ESP1.GPIO2", "J57"),
                resistor("I57", "B+47"),
                resistor("H57", "B-47"),
            ],
            // Two of its own wired to each other, of which it pulls one up
            // and one down.
            vec![wire("ESP1.GPIO5", "ESP1.GPIO4")],
        ];
        for requests in boards {
            let mut host = board_to_strap_on(&requests);
            let levels = strapped_with(&mut host, qemu::Pins::default());
            assert_eq!(levels, esp32::PULLED_UP, "{requests:?}");
        }
    }

    #[test]
    fn a_chip_between_two_pads_makes_a_strap_of_the_pull_on_the_other() {
        let (gpio0, gpio2) = (1, 1 << 2);
        let boards = [
            // GPIO15, which the ESP32 pulls up, through an inverter to
            // GPIO4 and through one more to GPIO2, which it pulls down.
            (
                vec![
                    wire("ESP1.GPIO15", "U1.3A"),
                    wire("U1.3Y", "ESP1.GPIO4"),
                    wire("U1.3Y", "U1.4A"),
                    wire("U1.4Y", "ESP1.GPIO2"),
                ],
                esp32::PULLED_UP | gpio2,
            ),
            // GPIO13, which it pulls down and is not strapped by, through
            // an inverter to GPIO2.
            (
                vec![wire("ESP1.GPIO13", "U1.3A"), wire("U1.3Y", "ESP1.GPIO2")],
                esp32::PULLED_UP | gpio2,
            ),
            // GPIO15 through an inverter and a resistor to GPIO0: what the
            // chip makes of the one pull is stronger than the other.
            (
                vec![
                    wire("ESP1.GPIO15", "U1.3A"),
                    wire("U1.3Y", "J55"),
                    resistor("I55", "I57"),
                    wire("J57", "ESP1.GPIO0"),
                ],
                esp32::PULLED_UP & !gpio0,
            ),
            // A buffer that GPIO5 switches: pulled up, that has it let go
            // of GPIO0, of which nothing is known before, and which is then
            // pulled up as well. And a second buffer has GPIO2 follow GPIO0.
            (
                vec![
                    json!({"cmd": "place", "kind": "74HC125", "at": "F55"}),
                    wire("U2.VCC", "B+"),
                    wire("U2.GND", "B-"),
                    wire("ESP1.GPIO5", "U2.1OE_n"),
                    wire("U2.1A", "B-"),
                    wire("U2.1Y", "ESP1.GPIO0"),
                    wire("ESP1.GPIO0", "U2.2A"),
                    wire("U2.2OE_n", "B-"),
                    wire("U2.2Y", "ESP1.GPIO2"),
                ],
                esp32::PULLED_UP | gpio2,
            ),
        ];
        for (requests, expected) in boards {
            let mut host = board_to_strap_on(&requests);
            let levels = strapped_with(&mut host, qemu::Pins::default());
            assert_eq!(levels, expected, "{requests:?}");
        }
    }

    #[test]
    fn an_esp32_is_strapped_by_what_a_chip_says_now_and_not_by_what_it_will_say_in_a_while() {
        // GPIO0 on the output of a buffer whose input has just gone low. It
        // is still high as the ESP32 comes out of reset. It goes low some
        // time after that: soon enough to be what the pad is strapped to,
        // or not.
        for (delay, high) in [(10, 0), (1_000, 0), (1_001, 1), (1_000_000, 1)] {
            let mut host = board_to_strap_on(&[
                slow_chip("A | B", ["00 0", "01 1", "10 1", "11 1"], delay),
                json!({"cmd": "place", "kind": "SLOW", "at": "F55"}),
                wire("U2.VCC", "B+"),
                wire("U2.GND", "B-"),
                wire("U2.B", "B-"),
                wire("U2.Y", "ESP1.GPIO0"),
                json!({"cmd": "drive", "target": "U2.A", "value": 1}),
            ]);
            let settle = json!({"cmd": "settle", "max": "10ms"});
            host.execute(settle).unwrap();
            host.execute(json!({"cmd": "drive", "target": "U2.A", "value": 0}))
                .unwrap();
            let levels = strapped_with(&mut host, qemu::Pins::default());
            assert_eq!(levels, esp32::PULLED_UP & !1 | high, "{delay} ns");
        }
    }

    #[test]
    fn what_goes_on_elsewhere_on_the_board_does_not_change_what_an_esp32_is_strapped_to() {
        // GPIO15, which the ESP32 pulls up, through an inverter to GPIO0;
        // and on the same board, and joined to nothing of that, a chip that
        // has yet to answer after more than a microsecond, or one that
        // never comes to rest.
        let nand = ["00 1", "01 1", "10 1", "11 0"];
        for (delay, back) in [(10, false), (1_001, false), (2_000, false), (10, true)] {
            let mut requests = vec![
                wire("ESP1.GPIO15", "U1.3A"),
                wire("U1.3Y", "ESP1.GPIO0"),
                slow_chip("!(A & B)", nand, delay),
                json!({"cmd": "place", "kind": "SLOW", "at": "F55"}),
                wire("U2.VCC", "B+"),
                wire("U2.GND", "B-"),
                json!({"cmd": "drive", "target": "U2.A", "value": 0}),
            ];
            if back {
                requests.push(wire("U2.Y", "U2.B"));
            }
            let mut host = board_to_strap_on(&requests);
            host.execute(json!({"cmd": "settle"})).unwrap();
            host.execute(json!({"cmd": "drive", "target": "U2.A", "value": 1}))
                .unwrap();
            let levels = strapped_with(&mut host, qemu::Pins::default());
            assert_eq!(
                levels,
                esp32::PULLED_UP & !1,
                "{delay} ns, {}",
                if back { "over and over" } else { "once" }
            );
        }
    }

    #[test]
    fn the_part_of_a_long_console_that_is_kept_goes_by_how_much_was_printed() {
        // Eleven megabytes, taken in at once and in pieces of several
        // sizes, one of them more than is kept. Whoever looks when so much
        // has been printed finds the same part of it.
        let printed: Vec<u8> = (0..11usize << 20).map(|n| (n % 251) as u8).collect();
        let looks = [
            1 << 20,
            4 << 20,
            (4 << 20) + 1,
            6 << 20,
            (6 << 20) + 1,
            9_500_000,
            11 << 20,
        ];
        let kept_at = |piece: usize| {
            let (mut console, mut dropped, mut taken) = (Vec::new(), 0, 0);
            let mut kept = Vec::new();
            for look in looks {
                while taken < look {
                    let more = piece.min(look - taken);
                    console.extend(&printed[taken..taken + more]);
                    taken += more;
                    keep(&mut console, &mut dropped);
                }
                // What is there is the end of what was printed.
                assert!(console[..] == printed[dropped as usize..taken], "{piece}");
                kept.push((dropped, console.len()));
            }
            kept
        };
        let whole = kept_at(usize::MAX);
        // All of it up to four megabytes, and from there on more than two
        // and no more than four: whole blocks of two have gone.
        assert_eq!(
            whole,
            [
                (0, 1 << 20),
                (0, 4 << 20),
                (2 << 20, (2 << 20) + 1),
                (2 << 20, 4 << 20),
                (4 << 20, (2 << 20) + 1),
                (6 << 20, 9_500_000 - (6 << 20)),
                (8 << 20, 3 << 20),
            ]
        );
        for piece in [4097, (1 << 20) + 7, 3 << 20, (5 << 20) + 123] {
            assert_eq!(kept_at(piece), whole, "in pieces of {piece}");
        }
    }

    #[test]
    fn a_long_console_is_the_same_however_the_boards_time_is_cut() {
        use std::io::{BufRead, Write};
        // An ESP32 whose machine is a stand-in that prints a character for
        // every ten nanoseconds of its time: six megabytes in 60 ms, of
        // which not all is kept. How much it has printed when it is stopped
        // goes by where the board's steps end, and what is kept must not.
        let console_in = |step: &str| {
            let (mut host, firmware) = esp32_alone();
            let bridge = |stream: std::os::unix::net::UnixStream, dir: PathBuf| {
                let Ok(mut writer) = stream.try_clone() else {
                    return;
                };
                let mut console = std::fs::OpenOptions::new();
                let mut console = console.write(true).open(dir.join("console")).unwrap();
                let _ = writer.write_all(b"hello 2 5000\no 0 0 0 c02b 3014\nt 0 1\n");
                let mut printed = 0;
                let lines = std::io::BufReader::new(stream).lines();
                for line in lines.map_while(|line| line.ok()) {
                    let words: Vec<&str> = line.split_whitespace().collect();
                    let ["run", until, _] = words[..] else {
                        break;
                    };
                    let until: u64 = until.parse().unwrap();
                    let more: Vec<u8> = (printed..until / 10)
                        .map(|n| b' ' + (n % 95) as u8)
                        .collect();
                    console.write_all(&more).unwrap();
                    printed = until / 10;
                    if writeln!(writer, "t {until} 1").is_err() {
                        break;
                    }
                }
            };
            stood_in_for(&mut host, "ESP1", &firmware, bridge);
            while host.state()["time_ps"].as_u64().unwrap() < 60_000_000_000 {
                host.execute(json!({"cmd": "step", "duration": step}))
                    .unwrap();
            }
            assert_eq!(host.state()["time_ps"], 60_060_000_000_u64, "{step}");
            let printed = host.state()["parts"][0]["state"]["console"].clone();
            let mut console = host
                .execute(json!({"cmd": "console", "id": "ESP1"}))
                .unwrap();
            let text = console["text"].take();
            let text = text.as_str().unwrap();
            // (The text is long: what is said of it is its length and end.)
            let end = text[text.len() - 16..].to_string();
            (
                printed,
                console,
                text.len(),
                end,
                host.machines["ESP1"].console.len(),
            )
        };
        let whole = console_in("60060us");
        assert_eq!(whole.0, 6_006_000);
        assert_eq!(whole.1["from"], 2 << 20);
        assert_eq!(whole.1["next"], 6_006_000);
        assert_eq!(
            (whole.2, whole.4),
            (6_006_000 - (2 << 20), 6_006_000 - (2 << 20))
        );
        for step in ["1001us", "780us", "330us"] {
            assert_eq!(console_in(step), whole, "in steps of {step}");
        }
    }

    #[test]
    fn an_esp32_whose_qemu_will_not_start_pulls_on_nothing() {
        // Its pulls go onto the board before its QEMU is started, for the
        // straps to be read; and off again when that comes to nothing.
        let (mut host, _) = esp32_alone();
        host.qemu_esp32 = Some(Qemu {
            binary: PathBuf::from("/bin/sh"),
        });
        host.execute(json!({"cmd": "step", "duration": "1ms"}))
            .unwrap();
        let state = host.state();
        let esp32 = &state["parts"][0]["state"];
        assert_eq!(esp32["status"], "failed");
        let said = esp32["message"].as_str().unwrap();
        assert!(
            said.starts_with("QEMU would not start (exit status: "),
            "{said}"
        );
        assert_eq!(esp32["strap"], Json::Null);
        let read = |host: &mut Host, pin: &str| {
            host.execute(json!({"cmd": "read", "target": pin})).unwrap()["code"].clone()
        };
        assert_eq!(read(&mut host, "ESP1.GPIO0"), "Z");
        assert_eq!(read(&mut host, "ESP1.GPIO2"), "Z");
        // The flash that was made for it is there for when it does start,
        // and goes with the ESP32.
        assert_eq!(host.kept.len(), 1);
        let flash = host.kept["ESP1"].1.flash();
        assert!(flash.is_file());
        host.execute(json!({"cmd": "remove", "id": "ESP1"}))
            .unwrap();
        assert!(host.kept.is_empty() && !flash.exists());
    }

    #[test]
    fn an_esp32_whose_kept_flash_has_been_cleared_away_says_what_to_do_about_it() {
        // Its QEMU is none, which is as far as this needs it to get: the
        // flash is made all the same when the ESP32 is to start. Then
        // somebody clears away the directory that it is kept in, as
        // whatever tidies temporary files does in the end.
        let (mut host, firmware) = esp32_alone();
        host.qemu_esp32 = Some(Qemu {
            binary: PathBuf::from("/bin/sh"),
        });
        // What comes of starting it once more: it has failed, and is tried
        // anew when it is told where its files are.
        let started = |host: &mut Host| {
            for request in [
                json!({"cmd": "dir"}),
                json!({"cmd": "step", "duration": "1us"}),
            ] {
                host.execute(request).unwrap();
            }
            let state = host.state()["parts"][0]["state"].take();
            assert_eq!(state["status"], "failed");
            state["message"].as_str().unwrap().to_string()
        };
        let cleared = |host: &Host| {
            let flash = host.kept["ESP1"].1.flash();
            std::fs::remove_dir_all(flash.parent().unwrap()).unwrap();
            flash
        };
        assert!(started(&mut host).starts_with("QEMU would not start ("));
        let flash = cleared(&host);
        let said = started(&mut host);
        assert_eq!(
            said,
            format!(
                "what ESP1 keeps from one start to the next is gone: {} has been cleared away, \
                 and with it what its firmware had written to its flash. Flash ESP1 again, or \
                 reset the board: it then starts from its firmware file once more",
                flash.display()
            )
        );
        assert_eq!(started(&mut host), said, "and at every start until then");
        // Either of the two gives it a flash again, made of the file.
        host.execute(json!({"cmd": "flash", "id": "ESP1", "elf": firmware.elf}))
            .unwrap();
        assert!(started(&mut host).starts_with("QEMU would not start ("));
        assert!(host.kept["ESP1"].1.flash().is_file());
        cleared(&host);
        host.execute(json!({"cmd": "reset"})).unwrap();
        assert!(started(&mut host).starts_with("QEMU would not start ("));
        assert!(host.kept["ESP1"].1.flash().is_file());
    }

    #[test]
    fn a_machine_that_does_not_move_does_not_hold_the_board() {
        use std::io::{BufRead, Write};
        // An ESP32 whose machine is a stand-in that answers whatever it is
        // told with a stop where it stood. A step ends all the same: the
        // machine is given up on, and it is said why.
        let (mut host, firmware) = esp32_alone();
        let stuck = |stream: std::os::unix::net::UnixStream, _: PathBuf| {
            let Ok(mut writer) = stream.try_clone() else {
                return;
            };
            let _ = writer.write_all(b"hello 2 5000\no 0 0 0 c02b 3014\nt 0 1\n");
            let lines = std::io::BufReader::new(stream).lines();
            for _ in lines.map_while(|line| line.ok()) {
                if writer.write_all(b"t 0 1\n").is_err() {
                    break;
                }
            }
        };
        stood_in_for(&mut host, "ESP1", &firmware, stuck);
        let stepped = host.execute(json!({"cmd": "step", "duration": "1ms"}));
        assert_eq!(stepped.unwrap()["time"], "1ms");
        let state = host.state()["parts"][0]["state"].take();
        assert_eq!(state["status"], "halted");
        assert_eq!(
            state["message"],
            "the simulator running it was stopped:\nits QEMU was told 1000 times running to let \
             the machine run on, and the machine's clock did not move: it was ended"
        );
        // Its pins are let go, where it stood, and the board has gone on
        // without it.
        let read = host.execute(json!({"cmd": "read", "target": "ESP1.GPIO2"}));
        assert_eq!(read.unwrap()["code"], "Z");
    }

    #[test]
    fn the_flash_of_an_esp32_is_as_it_was_written_until_the_esp32_is_flashed_anew() {
        use std::io::{Read, Seek, SeekFrom, Write};
        // Nothing runs here: the QEMU is none. The flash is made all the
        // same when the ESP32 is to start, and this writes into it what
        // firmware might, where the program is not.
        let (mut host, firmware) = esp32_alone();
        host.qemu_esp32 = Some(Qemu {
            binary: PathBuf::from("/bin/sh"),
        });
        for request in [
            json!({"cmd": "place", "kind": "wire", "from": "J16", "to": "T-16"}),
            json!({"cmd": "place", "kind": "button", "id": "EN", "a": "J4", "b": "T-4"}),
        ] {
            host.execute(request).unwrap();
        }
        let open = |host: &Host| {
            let flash = host.kept.get("ESP1").map(|(_, kept)| kept.flash())?;
            let mut file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(flash);
            let file = file.as_mut().ok()?;
            file.seek(SeekFrom::Start(0x30_0000)).ok()?;
            Some(file.try_clone().unwrap())
        };
        let write = |host: &Host| open(host).unwrap().write_all(b"written").unwrap();
        // What is in the flash there: nothing, if there is no flash now.
        let written = |host: &Host| {
            let mut found = [0; 7];
            open(host)?.read_exact(&mut found).ok()?;
            Some(found)
        };
        let run = |host: &mut Host, requests: &[Json]| {
            for request in requests {
                host.execute(request.clone())
                    .unwrap_or_else(|e| panic!("{request}: {e}"));
            }
        };
        // To start it again, as far as it gets: it has failed, and is tried
        // anew when it is told where its files are.
        let start = [
            json!({"cmd": "dir"}),
            json!({"cmd": "step", "duration": "1us"}),
        ];
        let (as_new, as_written) = (Some([0xff; 7]), Some(*b"written"));

        assert_eq!(written(&host), None, "not before it is to start");
        run(&mut host, &start);
        assert_eq!(written(&host), as_new);
        write(&host);

        // It stays as it was written through a start that the board makes,
        // and through whatever is done around the ESP32.
        let press = ["press", "release"].map(|cmd| json!({"cmd": cmd, "id": "EN"}));
        let around = [
            json!({"cmd": "place", "kind": "resistor", "id": "R9", "a": "A25", "b": "A28"}),
            json!({"cmd": "undo"}),
            json!({"cmd": "redo"}),
            json!({"cmd": "update", "id": "ESP1", "firmware": firmware}),
            json!({"cmd": "settle"}),
            json!({"cmd": "save"}),
        ];
        for kept in [&press[..], &around[..]] {
            run(&mut host, kept);
            assert_eq!(written(&host), as_written, "{kept:?}");
            run(&mut host, &start);
            assert_eq!(written(&host), as_written, "{kept:?}");
        }

        // And it is thrown away, to be made of the file at the next start,
        // by a flash (of the same file too), by a run from time zero, by a
        // project that is loaded, by other firmware however it comes and
        // goes, and when the ESP32 is taken off the board.
        let project = host.execute(json!({"cmd": "save"})).unwrap()["project"].take();
        let other = json!({"elf": "other.elf"});
        let anew: [&[Json]; 6] = [
            &[json!({"cmd": "flash", "id": "ESP1", "elf": firmware.elf})],
            &[json!({"cmd": "reset"})],
            &[json!({"cmd": "load", "project": project})],
            &[
                json!({"cmd": "update", "id": "ESP1", "firmware": other}),
                json!({"cmd": "undo"}),
            ],
            &[
                json!({"cmd": "flash", "id": "ESP1", "image": "other.bin"}),
                json!({"cmd": "undo"}),
            ],
            &[
                json!({"cmd": "remove", "id": "ESP1"}),
                json!({"cmd": "undo"}),
            ],
        ];
        for anew in anew {
            assert_eq!(written(&host), as_written, "{anew:?}");
            run(&mut host, anew);
            assert_eq!(written(&host), None, "{anew:?}");
            run(&mut host, &start);
            assert_eq!(written(&host), as_new, "{anew:?}");
            write(&host);
        }
        // A new board has no ESP32, and nothing of one.
        let flash = host.kept["ESP1"].1.flash();
        run(&mut host, &[json!({"cmd": "new"})]);
        assert!(host.kept.is_empty() && !flash.exists());
    }

    #[test]
    fn what_is_wrong_with_the_firmware_of_an_esp32_is_an_error_of_its_firmware() {
        let (host, good) = esp32_alone();
        assert_eq!(
            host.esp32_flash(&good).map(|flash| flash.len()),
            Ok(4 << 20)
        );
        let image = Firmware {
            image: good.elf.replace(".elf", ".bin"),
            ..Firmware::default()
        };
        assert_eq!(host.esp32_flash(&image), host.esp32_flash(&good));
        // Not there; no program; no image. Each says which file it is.
        let wrong = [
            Firmware {
                elf: "no-such.elf".to_string(),
                ..Firmware::default()
            },
            Firmware {
                elf: image.image.clone(),
                ..Firmware::default()
            },
            Firmware {
                image: good.elf.clone(),
                ..Firmware::default()
            },
        ];
        for (firmware, says) in wrong
            .iter()
            .zip(["was not found", "is not an ELF", "is an ELF"])
        {
            let e = host.esp32_flash(firmware).unwrap_err();
            assert_eq!(e.code, "bad_firmware", "{e}");
            let name = [&firmware.elf, &firmware.image]
                .into_iter()
                .find(|name| !name.is_empty());
            let begins = format!("the firmware file {:?} {says}", name.unwrap());
            assert!(e.message.starts_with(&begins), "{e}");
        }
    }

    #[test]
    fn what_is_named_as_firmware_and_is_no_file_is_said_to_be_what_it_is() {
        // A directory, a named pipe and a device are there, and are not
        // "not found": whoever named one of them is told which it is.
        let scratch =
            std::env::temp_dir().join(format!("highball-test-kinds-{}", std::process::id()));
        let (directory, pipe) = (scratch.join("firmware.elf"), scratch.join("pipe.bin"));
        std::fs::create_dir_all(&directory).unwrap();
        let made = std::process::Command::new("mkfifo").arg(&pipe).status();
        let mut host = Host::default();
        host.set_dir(Some(scratch.clone()));
        let said = |name: &str| {
            let e = host.find(name).unwrap_err();
            assert_eq!(e.code, "bad_firmware", "{e}");
            e.message
        };
        let names = ["firmware.elf", "pipe.bin", "/dev/null", "no-such.elf"];
        let [of_directory, of_pipe, of_device, of_nothing] = names.map(said);
        // The same through the board, for an ESP32: no file is opened to
        // find that it is none.
        let firmware = Firmware {
            image: "/dev/zero".to_string(),
            ..Firmware::default()
        };
        let through = host.esp32_flash(&firmware).unwrap_err().message;
        std::fs::remove_dir_all(&scratch).unwrap();

        assert_eq!(
            of_directory,
            format!(
                "the firmware file \"firmware.elf\" is a directory, not a file ({})",
                directory.display()
            )
        );
        if made.is_ok_and(|made| made.success()) {
            assert_eq!(
                of_pipe,
                format!(
                    "the firmware file \"pipe.bin\" is a named pipe, not a file ({})",
                    pipe.display()
                )
            );
        }
        assert_eq!(
            of_device,
            "the firmware file \"/dev/null\" is a device, not a file (/dev/null)"
        );
        assert_eq!(
            through,
            "the firmware file \"/dev/zero\" is a device, not a file (/dev/zero)"
        );
        // What is not there at all is still not found, and it is said
        // where it was looked for.
        assert!(
            of_nothing.starts_with("the firmware file \"no-such.elf\" was not found (looked for "),
            "{of_nothing}"
        );
    }

    #[test]
    fn the_firmware_file_of_an_esp32_is_not_read_to_be_told_that_it_is_too_long() {
        // The image of a disk, named by mistake as the image of an ESP32's
        // flash or as its program: a gigabyte and a half. (The file is a
        // hole, and takes no room.) What it costs to refuse it is not its
        // length in memory.
        let scratch =
            std::env::temp_dir().join(format!("highball-test-disk-{}", std::process::id()));
        std::fs::create_dir_all(&scratch).unwrap();
        let disk = scratch.join("disk.img");
        let file = std::fs::File::create(&disk).unwrap();
        file.set_len(3 << 29).unwrap();
        let host = Host::default();
        let before = esp32::most_memory();
        for (image, says) in [
            (true, "is not the image of an ESP32's flash: "),
            (false, "is not an ELF file: "),
        ] {
            let name = disk.to_str().unwrap().to_string();
            let firmware = match image {
                true => Firmware {
                    image: name.clone(),
                    ..Firmware::default()
                },
                false => Firmware {
                    elf: name.clone(),
                    ..Firmware::default()
                },
            };
            let e = host.esp32_flash(&firmware).unwrap_err();
            assert_eq!(e.code, "bad_firmware", "{e}");
            let begins = format!("the firmware file {name:?} {says}");
            assert!(e.message.starts_with(&begins), "{e}");
        }
        std::fs::remove_dir_all(&scratch).unwrap();
        if let (Some(before), Some(after)) = (before, esp32::most_memory()) {
            let more = after.saturating_sub(before) >> 20;
            assert!(more < 1024, "{more} MiB more were in use at one time");
        }
    }

    #[test]
    fn the_board_presents_a_level_for_every_line_that_has_a_pin() {
        let (mut host, _) = esp32_alone();
        let levels = |host: &Host| host.levels("ESP1", ComputerKind::Esp32);
        // Nothing drives anything: no pin reads 1.
        assert_eq!(levels(&host), 0);
        // Each line that has a pin, taken high alone, is its own bit.
        let kind = ComputerKind::Esp32;
        for line in (0..kind.lines()).filter(|line| kind.line_pin(*line).is_some()) {
            let target = format!("ESP1.GPIO{line}");
            host.execute(json!({"cmd": "drive", "target": target, "value": 1}))
                .unwrap();
            assert_eq!(levels(&host), 1 << line, "GPIO{line}");
            host.execute(json!({"cmd": "drive", "target": target, "value": null}))
                .unwrap();
        }
        // A pin that is at 0 is not at 1. Nor is one that is at neither
        // level: GPIO39 is in column 6, and two that drive its strip
        // against each other leave it at no level at all.
        let mut drive = |target: &str, value: u8| {
            host.execute(json!({"cmd": "drive", "target": target, "value": value}))
                .unwrap();
            host.levels("ESP1", ComputerKind::Esp32)
        };
        assert_eq!(drive("ESP1.GPIO39", 0), 0);
        assert_eq!(drive("ESP1.GPIO39", 1), 1 << 39);
        assert_eq!(drive("J6", 0), 0);
        let read = host.execute(json!({"cmd": "read", "target": "ESP1.GPIO39"}));
        assert_eq!(read.unwrap()["code"], "X");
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
