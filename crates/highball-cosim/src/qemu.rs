//! QEMU, with highball's bridge in it, as a computer on the board: a
//! Raspberry Pi, or an ESP32.
//!
//! A QEMU has the machine: its processors, its interrupts, its serial port.
//! What it lacks is a way to the outside for the pins, and a way to be run
//! in step. Both are in one device of ours, `highball-bridge`, which has to
//! be built into the QEMU that is used. There are two QEMUs, and so two of
//! that device, each built in when this crate is built:
//!
//! * A Raspberry Pi runs in QEMU as it comes (`third-party/qemu`), with
//!   `qemu/bridge.c` in it: `third-party/build-qemu.sh`.
//! * An ESP32 runs in Espressif's QEMU (`third-party/qemu-esp32`), with
//!   `qemu/esp32/bridge.c` and the patches beside it:
//!   `third-party/build-qemu-esp32.sh`.
//!
//! The two devices hold the same conversation with the board, and
//! [`Emulator`] is the other end of it for both: the top of either
//! `bridge.c` says what is said. What differs is how a QEMU is started, and
//! what its machine is called when there is something to say about it. For
//! the Pi that is here; for the ESP32 it is in `esp32.rs`.
//!
//! Which QEMU a Pi runs in: the one `HIGHBALL_QEMU` names, if it is set;
//! else the one that was built into `target/qemu`.
//!
//! One of the Pi's four processors runs: see `bridge.c` for why. Linux is
//! told so with `maxcpus=1`.

use std::collections::VecDeque;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::net::Shutdown;
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use highball_core::error::{Error, Result};

use crate::fdt::Tree;
use crate::spike::{Tail, private_dir};

/// The QEMU that is built along with this crate (`build.rs`), if it was
/// built where the source of one is.
pub const BUNDLED: Option<&str> = option_env!("HIGHBALL_BUNDLED_QEMU");
/// The command that builds it there by hand.
const BY_HAND: Option<&str> = option_env!("HIGHBALL_QEMU_BY_HAND");

const STARTUP: Duration = Duration::from_secs(30);
/// How long a QEMU is waited for that has yet to answer, and has neither
/// said anything nor, as far as the system tells, done anything: one that
/// somebody has stopped, or that is stuck. And how long one is waited for
/// at the very most, busy as it may be. A machine may well take seconds of
/// real time over a millisecond of its own, which is the most it is ever
/// let run at a time, and whatever it takes it is given: only a QEMU that
/// will never answer is to be told from that, and not to hold the board
/// for good.
const SILENCE: Duration = Duration::from_secs(30);
const ANSWER: Duration = Duration::from_secs(600);
/// How often a QEMU that has yet to answer is looked at.
const LOOK: Duration = Duration::from_millis(100);
/// How many times in a row a machine may stop where it stood before it is
/// given up on. Once is what a machine does whose pins change at the very
/// moment of a stop (see [`Emulator::run`]); no machine that runs does it
/// this often.
const STANDSTILL: u32 = 1000;
/// How long a QEMU that has been told that the board has gone may take to
/// finish what it was writing and go, before it is stopped.
const LEAVING: Duration = Duration::from_secs(5);
/// What is typed reaches the machine's serial port at multiples of this
/// much of its own time, in nanoseconds: every tenth of a millisecond.
const KEYS_EVERY: u64 = 100_000;
/// A serial port that has taken nothing at this many beats running is one
/// that the firmware does not read. From then on it is offered what was
/// typed only every so many nanoseconds, until it takes something again:
/// a machine with something typed at it is stopped wherever its port is
/// offered that, and one that nobody reads is not to be stopped ten times
/// as often as any other for as long as it runs.
const KEYS_REFUSED: u32 = 100;
const KEYS_SLOWLY: u64 = 10 * KEYS_EVERY;
/// How much is kept of what QEMU itself has had to say.
const SAID_BYTES: usize = 64 << 10;
/// The board QEMU's `raspi4b` is, as a Pi's firmware puts it: a Raspberry
/// Pi 4 Model B, revision 1.5, with 2 GiB of memory.
pub const REVISION: u32 = 0x00b0_3115;
/// The Pi's two serial ports, where a BCM2711's device tree has them: the
/// full one (a PL011), which is the console here, and the small one.
const FULL_UART: &str = "soc/serial@7e201000";
const MINI_UART: &str = "soc/serial@7e215040";

/// A device tree as a Pi's own firmware would hand it to the kernel, as far
/// as that matters here; `None` if it is that already. The firmware of a
/// real Pi reads the tree from the SD card and changes it before the kernel
/// gets it, and there is no such firmware in this Pi. Two things:
///
/// - It says which board this is (`/system/linux,revision`), which is what
///   `/proc/cpuinfo` shows and what programs go by to know the pins.
/// - The serial port on the header is the full one, and the console
///   (`serial0`). As the trees come, that port is given to the Bluetooth
///   chip, so that Linux has no terminal on it, and `serial0` is the small
///   port, which QEMU's Pi does not run. This is what `dtoverlay=disable-bt`
///   in a real Pi's `config.txt` does.
pub fn as_firmware_would(blob: &[u8]) -> std::result::Result<Option<Vec<u8>>, String> {
    let mut tree = Tree::read(blob)?;
    let before = tree.clone();

    let system = tree.root.child_or_new("system");
    if system.get("linux,revision").is_none() {
        system.set("linux,revision", REVISION.to_be_bytes().to_vec());
    }
    if system.get("linux,serial").is_none() {
        system.set("linux,serial", vec![0; 8]);
    }

    let bluetooth = format!("{FULL_UART}/bluetooth");
    let taken = tree.root.at(&bluetooth);
    if taken.is_some_and(|node| node.text("status") != Some("disabled")) {
        if let Some(node) = tree.root.at_mut(&bluetooth) {
            node.set_text("status", "disabled");
        }
        if let Some(aliases) = tree.root.child_mut("aliases") {
            aliases.set_text("serial0", &format!("/{FULL_UART}"));
            aliases.set_text("serial1", &format!("/{MINI_UART}"));
        }
    }
    Ok((tree != before).then(|| tree.write()))
}

fn failed(message: impl Into<String>) -> Error {
    Error::new("emulator_failed", message)
}

/// A QEMU to run a Pi in, or an ESP32: they are two programs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Qemu {
    pub binary: PathBuf,
}

/// What tells the machines that run in a QEMU apart, beyond how each is
/// started.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Kind {
    /// What the machine is called in a message: "the Pi".
    pub(crate) name: &'static str,
    /// The script that builds its QEMU, and the page that says more of it.
    pub(crate) script: &'static str,
    pub(crate) page: &'static str,
    /// Whether what it writes to its drives is kept when it is over. Its
    /// QEMU is then not stopped but told that the board has gone, and
    /// waited for: it finishes what it was writing first.
    pub(crate) keeps: bool,
    /// What its QEMU says of itself at every start, and is no complaint:
    /// lines with one of these in them.
    pub(crate) chatter: &'static [&'static str],
    /// What there is to do about something that its QEMU says as it
    /// refuses to start: words of QEMU's, and what is added when it has
    /// said them.
    pub(crate) advice: &'static [(&'static str, &'static str)],
}

impl Kind {
    /// Whether a line that its QEMU said is one that it says at every
    /// start.
    fn is_chatter(&self, line: &str) -> bool {
        self.chatter.iter().any(|said| line.contains(said))
    }
}

/// A Raspberry Pi. What it writes to its card is gone when it is.
const PI: Kind = Kind {
    name: "the Pi",
    script: "third-party/build-qemu.sh",
    page: "docs/raspberry-pi.md",
    keeps: false,
    chatter: &["has no peer"],
    advice: &[],
};

/// Which QEMU to run: the one the user names with `variable`, before the
/// one built here. With neither, `none` says what there is to do about it.
pub(crate) fn choose_for(
    variable: &str,
    named: Option<&OsStr>,
    bundled: Option<&Path>,
    none: &str,
) -> Result<PathBuf> {
    if let Some(named) = named {
        let named = PathBuf::from(named);
        if named.is_file() {
            return Ok(named);
        }
        // Said and wrong is not the same as not said: no falling back.
        return Err(Error::new(
            "no_emulator",
            format!(
                "{variable} is set to {}, which is not a file",
                named.display()
            ),
        ));
    }
    if let Some(bundled) = bundled.filter(|bundled| bundled.is_file()) {
        return Ok(bundled.to_path_buf());
    }
    Err(Error::new("no_emulator", none))
}

/// What to do about a QEMU of this kind that is not where it should be
/// (`bundled`), up to the name of the variable that names another. `by_hand`
/// is the command that builds it there.
pub(crate) fn how_to_build(kind: &Kind, by_hand: Option<&str>, bundled: Option<&Path>) -> String {
    let script = kind.script;
    match bundled {
        Some(_) => format!(
            "It is built along with highball, unless that was not wanted or could not be done. \
             This builds it by hand, or says what is missing for that: {}. Or set",
            by_hand.unwrap_or(script)
        ),
        None => format!(
            "This highball was built away from its repository, and so without one. In the \
             repository, {script} builds it: set"
        ),
    }
}

/// Which QEMU to run a Pi in.
fn choose(named: Option<&OsStr>, bundled: Option<&Path>) -> Result<PathBuf> {
    let none = format!(
        "a Raspberry Pi runs in QEMU, with a device of highball's built into it, and there is \
         none. {} HIGHBALL_QEMU to a qemu-system-aarch64 that has the device in it (see \
         docs/raspberry-pi.md)",
        how_to_build(&PI, BY_HAND, bundled)
    );
    choose_for("HIGHBALL_QEMU", named, bundled, &none)
}

impl Qemu {
    /// The QEMU that a Raspberry Pi runs in. (An ESP32's is found by
    /// `esp32::locate`.)
    pub fn locate() -> Result<Qemu> {
        let named = std::env::var_os("HIGHBALL_QEMU").filter(|value| !value.is_empty());
        let binary = choose(named.as_deref(), BUNDLED.map(Path::new))?;
        Ok(Qemu { binary })
    }
}

/// What a Pi is started with.
#[derive(Clone, Debug)]
pub struct Boot {
    /// What it starts in: a kernel image, or a program of its own (an ELF
    /// file) with nothing under it.
    pub kernel: PathBuf,
    /// For a kernel: the Pi's device tree, an initial file system, and the
    /// command line.
    pub dtb: Option<PathBuf>,
    pub initrd: Option<PathBuf>,
    pub bootargs: String,
    /// The image of the card in its slot. It is read, never written: what
    /// the Pi writes to its card is gone when the Pi is.
    pub sd: Option<PathBuf>,
}

/// What a machine's pins do: bit `n` is `GPIOn`. A Pi has twenty-eight of
/// them on its header, and an ESP32 numbers its own up to `GPIO39`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pins {
    /// Pins that are outputs.
    pub drives: u64,
    /// What the outputs drive.
    pub high: u64,
    /// The others, by which way they are pulled. (A pin of an ESP32 can be
    /// pulled both ways at once; a Pi's cannot.)
    pub up: u64,
    pub down: u64,
}

/// How a machine came to be over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Over {
    /// It switched itself off. (A Pi does. An ESP32 has no way to.)
    Off,
    /// It wants to start again. (A Pi: an ESP32 that resets itself does so
    /// inside its QEMU, and nothing is over.)
    Reboot,
    /// QEMU went, for a reason of its own.
    Gone,
}

/// What came of letting a machine run. Times are nanoseconds of its own
/// clock, from when it was started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ran {
    /// How far it got.
    pub time: u64,
    /// What its pins did on the way, each with its moment.
    pub changes: Vec<(u64, Pins)>,
    /// Whether that was the end of it.
    pub over: Option<Over>,
}

/// Where the files of one machine are: its directory, and in it the socket
/// that its bridge is to connect to and the file that its serial port is to
/// print into.
pub(crate) struct Files<'a> {
    pub(crate) dir: &'a Path,
    pub(crate) socket: &'a Path,
    pub(crate) console: &'a Path,
}

/// A path as one of QEMU's options takes it: QEMU splits an option at
/// commas, and takes two for one.
pub(crate) fn value(path: &Path) -> Result<String> {
    let text = path.to_str().ok_or_else(|| {
        failed(format!(
            "cannot use {}: its name is not text",
            path.display()
        ))
    })?;
    Ok(text.replace(',', ",,"))
}

/// The command line of a QEMU that is a Pi.
fn pi_command(qemu: &Qemu, boot: &Boot, files: &Files) -> Result<Command> {
    let io = |what: &Path, e: std::io::Error| failed(format!("{}: {e}", what.display()));
    let mut command = Command::new(&qemu.binary);
    command
        .args(["-M", "raspi4b", "-accel", "tcg"])
        // One nanosecond an instruction, and no waiting for the real
        // clock when the processor sleeps: the machine's time is its
        // own, and the bridge's to hand out.
        .args(["-icount", "shift=0,sleep=off"])
        // Its processors held until the bridge lets the first one go.
        .arg("-S")
        .args(["-display", "none", "-monitor", "none", "-nodefaults"])
        // Starting again is for the board to do, with a new machine.
        .arg("-no-reboot")
        // The same "random" numbers every time. (And each at the same
        // moment: the bridge sees to that.)
        .args(["-seed", "1"])
        // What the Pi prints on its serial port goes to a file, which
        // is read back after each stop: the text is there exactly when
        // the machine has got that far. (Its second serial port goes
        // nowhere.)
        .arg("-chardev")
        .arg(format!("file,id=hbcon,path={}", value(files.console)?))
        .args(["-serial", "chardev:hbcon", "-serial", "null"])
        .arg("-kernel")
        .arg(&boot.kernel);
    if let Some(dtb) = &boot.dtb {
        // The kernel gets the device tree as a Pi's firmware would have
        // left it: a copy with that done to it, if there is anything to
        // do.
        let blob = fs::read(dtb).map_err(|e| io(dtb, e))?;
        let changed = as_firmware_would(&blob).map_err(|why| {
            failed(format!(
                "{} is not a device tree to start a Pi with: {why}",
                dtb.display()
            ))
        })?;
        match changed {
            Some(blob) => {
                let ours = files.dir.join("pi.dtb");
                fs::write(&ours, blob).map_err(|e| io(&ours, e))?;
                command.arg("-dtb").arg(ours);
            }
            None => {
                command.arg("-dtb").arg(dtb);
            }
        }
    }
    if let Some(initrd) = &boot.initrd {
        command.arg("-initrd").arg(initrd);
    }
    if boot.dtb.is_some() {
        command.arg("-append").arg(&boot.bootargs);
    }
    if let Some(sd) = &boot.sd {
        command
            .arg("-drive")
            .arg(format!("if=sd,format=raw,snapshot=on,file={}", value(sd)?));
    }
    command.arg("-device").arg(format!(
        "highball-bridge,socket={},console=hbcon,screen={}",
        value(files.socket)?,
        value(&files.dir.join("screen"))?
    ));
    Ok(command)
}

/// One running QEMU.
pub struct Emulator {
    kind: Kind,
    child: Child,
    reader: BufReader<UnixStream>,
    writer: UnixStream,
    dir: PathBuf,
    /// Held for as long as `dir` is in use.
    _lock: File,
    console: Tail,
    /// What QEMU itself has to say goes to a file as well, and the last of
    /// what it has said so far is kept here.
    log: Tail,
    said: Vec<u8>,
    /// Nanoseconds within which changes of the pins are told together.
    slice: u64,
    /// Where the machine's clock stands, and how many bytes its serial
    /// port will take.
    time: u64,
    room: usize,
    /// What has been typed and not yet taken; when on the machine's clock
    /// its port is next offered that; and at how many beats running the
    /// port has taken nothing.
    typed: VecDeque<u8>,
    keys_at: u64,
    refused: u32,
    /// What its pins had done by the time it first stopped, before running.
    first: Vec<(u64, Pins)>,
    over: Option<Over>,
    /// How long it is waited for; since when it has been starting, for as
    /// long as it is; and at how many stops running its clock has not
    /// moved.
    patience: Patience,
    starting: Option<Instant>,
    stood: u32,
    /// Why it was given up on, where it was the board that ended it: it
    /// did not answer, or what it said made no sense.
    why: Option<String>,
}

/// How long a QEMU is waited for: to get going, to do anything at all,
/// and for one answer at the most.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Patience {
    start: Duration,
    silence: Duration,
    answer: Duration,
}

const PATIENCE: Patience = Patience {
    start: STARTUP,
    silence: SILENCE,
    answer: ANSWER,
};

/// How much time of the processors a process has had so far, in the
/// system's own units, where the system says: Linux does, in a file.
fn processor_time(process: u32) -> Option<u64> {
    let stat = fs::read_to_string(format!("/proc/{process}/stat")).ok()?;
    // After the name, which is in brackets and may have anything in it:
    // the time as its own and the time in the system are the twelfth and
    // the thirteenth word.
    let (_, rest) = stat.rsplit_once(')')?;
    let mut words = rest.split_whitespace().skip(11);
    let own: u64 = words.next()?.parse().ok()?;
    let system: u64 = words.next()?.parse().ok()?;
    Some(own + system)
}

/// The longest path that a socket can have: what the system has room for,
/// less the byte that ends it.
fn socket_path_most() -> usize {
    // SAFETY: a structure of plain numbers, of which all zeros is one.
    let address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    address.sun_path.len() - 1
}

impl Emulator {
    /// Start a Raspberry Pi.
    pub fn start(qemu: &Qemu, boot: &Boot) -> Result<Emulator> {
        Emulator::launch(PI, |files| pi_command(qemu, boot, files))
    }

    /// Start a QEMU for a machine of this kind, and hear its bridge out as
    /// far as the machine's first stop, which is before it has run at all.
    /// `command` makes the command line, when it has been told where the
    /// machine's files are.
    pub(crate) fn launch(
        kind: Kind,
        command: impl FnOnce(&Files) -> Result<Command>,
    ) -> Result<Emulator> {
        Emulator::launch_within(kind, command, PATIENCE)
    }

    /// [`Emulator::launch`], for whoever has more patience, or less.
    fn launch_within(
        kind: Kind,
        command: impl FnOnce(&Files) -> Result<Command>,
        patience: Patience,
    ) -> Result<Emulator> {
        let (dir, lock) = private_dir()?;
        match Emulator::launch_in(kind, command, &dir, lock, patience) {
            Ok(emulator) => Ok(emulator),
            Err(e) => {
                let _ = fs::remove_dir_all(&dir);
                Err(e)
            }
        }
    }

    fn launch_in(
        kind: Kind,
        command: impl FnOnce(&Files) -> Result<Command>,
        dir: &Path,
        lock: File,
        patience: Patience,
    ) -> Result<Emulator> {
        let io = |what: &Path, e: std::io::Error| failed(format!("{}: {e}", what.display()));
        let (socket, console, log) = (dir.join("pins"), dir.join("console"), dir.join("log"));
        // The system has only so much room for the path of a socket, and
        // says so in words of its own that name nothing anybody can change.
        if socket.as_os_str().len() > socket_path_most() {
            return Err(failed(format!(
                "{} is too long a path for a socket, which has room for {} bytes: the files of a \
                 machine are in a directory of their own in XDG_RUNTIME_DIR or, where that is \
                 not set, in TMPDIR. Set that to a directory with a shorter path",
                socket.display(),
                socket_path_most()
            )));
        }
        let listener = UnixListener::bind(&socket).map_err(|e| io(&socket, e))?;
        listener.set_nonblocking(true).map_err(|e| io(&socket, e))?;
        let mut command = command(&Files {
            dir,
            socket: &socket,
            console: &console,
        })?;
        let program = PathBuf::from(command.get_program());
        let errors = File::create(&log).map_err(|e| io(&log, e))?;
        command
            .stdin(Stdio::null())
            .stdout(errors.try_clone().map_err(|e| io(&log, e))?)
            .stderr(errors)
            // Out of the way of a Ctrl+C meant for us.
            .process_group(0);
        let mut child = command
            .spawn()
            .map_err(|e| failed(format!("could not start {}: {e}", program.display())))?;

        let said = |log: &Path| -> String {
            let text = fs::read_to_string(log).unwrap_or_default();
            let lines: Vec<&str> = text
                .lines()
                .filter(|line| !line.trim().is_empty() && !kind.is_chatter(line))
                .collect();
            let mut said = lines[lines.len().saturating_sub(6)..].join("\n");
            if said.contains("highball-bridge") && said.contains("not a valid device") {
                said = format!(
                    "{said}\nThis QEMU has not got highball's bridge in it: build one with \
                     {} (see {})",
                    kind.script, kind.page
                );
            }
            for (heard, advice) in kind.advice {
                if said.contains(heard) {
                    said = format!("{said}\n{advice}");
                }
            }
            said
        };
        let started = Instant::now();
        let stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(io(&socket, e));
                }
            }
            if let Ok(Some(status)) = child.try_wait() {
                // One that went without a word is hardly a QEMU at all.
                let said = match said(&log) {
                    said if said.is_empty() => format!(
                        "{} ended without saying why, which a QEMU does not: one that can be \
                         used is built by {} (see {})",
                        program.display(),
                        kind.script,
                        kind.page
                    ),
                    said => said,
                };
                return Err(failed(format!("QEMU would not start ({status}):\n{said}")));
            }
            if started.elapsed() > patience.start {
                let _ = child.kill();
                let _ = child.wait();
                return Err(failed(format!(
                    "QEMU did not get going within {} seconds:\n{}",
                    patience.start.as_secs(),
                    said(&log)
                )));
            }
            std::thread::sleep(Duration::from_millis(2));
        };
        let opened = (|| {
            stream.set_nonblocking(false).map_err(|e| io(&socket, e))?;
            // No answer is waited for without looking up now and then.
            let look = Some(LOOK.min(patience.silence));
            stream.set_read_timeout(look).map_err(|e| io(&socket, e))?;
            let writer = stream.try_clone().map_err(|e| io(&socket, e))?;
            let printed = Tail::open(&console).map_err(|e| io(&console, e))?;
            let said = Tail::open(&log).map_err(|e| io(&log, e))?;
            Ok((writer, printed, said))
        })();
        let (writer, printed, heard) = match opened {
            Ok(opened) => opened,
            Err(e) => {
                // Nothing has it yet that would stop it when it goes.
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
        };
        let mut emulator = Emulator {
            kind,
            child,
            reader: BufReader::new(stream),
            writer,
            dir: dir.to_path_buf(),
            _lock: lock,
            console: printed,
            log: heard,
            said: Vec::new(),
            slice: 0,
            time: 0,
            room: 0,
            typed: VecDeque::new(),
            keys_at: 0,
            refused: 0,
            first: Vec::new(),
            over: None,
            patience,
            starting: Some(started),
            stood: 0,
            why: None,
        };
        // What comes of a start that the board has given up on.
        let given_up = |why: String| failed(format!("{why}\n{}", said(&log)));
        let hello = emulator.line();
        if let Some(why) = emulator.why.take() {
            return Err(given_up(why));
        }
        let mut words = hello.split_whitespace();
        match (
            words.next(),
            words.next(),
            words.next().and_then(|n| n.parse::<u64>().ok()),
        ) {
            (Some("hello"), Some("2"), Some(slice)) if slice > 0 => emulator.slice = slice,
            _ => {
                return Err(failed(format!(
                    "the bridge in QEMU said {hello:?}, which is not how it should begin: this \
                     QEMU and this highball are not of an age (build it again with \
                     {})\n{}",
                    kind.script,
                    said(&log)
                )));
            }
        }
        // It stops once before it runs, with what its pins are to begin
        // with.
        let ran = emulator.wait();
        if let Some(why) = emulator.why.take() {
            return Err(given_up(why));
        }
        if ran.over.is_some() {
            return Err(failed(format!(
                "QEMU went before {} was started:\n{}",
                kind.name,
                said(&log)
            )));
        }
        emulator.first = ran.changes;
        emulator.starting = None;
        Ok(emulator)
    }

    /// The next line from the bridge, without its end; empty when the
    /// machine has gone, or has been given up on: then `why` says so.
    ///
    /// A QEMU that is starting is given so long to get going, counted from
    /// when it was started. One that runs is waited for as long as it is
    /// at work, which shows in the time of the processors that it uses, up
    /// to a most that no machine comes near; and given up on when it has
    /// neither said nor done anything for a while. (Where the system does
    /// not tell how much time a process has had, only the most counts.)
    fn line(&mut self) -> String {
        let mut line = String::new();
        let asked = Instant::now();
        // Since when it has done nothing, as far as can be told, and how
        // much time of the processors it had had by then. (Not looked at
        // for one that answers at once, as nearly all do.)
        let mut idle: Option<(Instant, Option<u64>)> = None;
        let mut wanting = false;
        loop {
            match self.reader.read_line(&mut line) {
                Ok(_) if line.ends_with('\n') => {
                    line.pop();
                    return line;
                }
                // Nothing yet, or not all of a line: what there is of it
                // is kept, and the rest is waited for.
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                _ => return String::new(),
            }
            let Patience {
                start,
                silence,
                answer,
            } = self.patience;
            let why = match self.starting {
                Some(started) => (started.elapsed() > start).then(|| {
                    let seconds = start.as_secs();
                    format!("QEMU did not get going within {seconds} seconds:")
                }),
                None => {
                    let used = processor_time(self.child.id());
                    let since = match idle {
                        Some((since, before)) if before == used => since,
                        _ => idle.insert((Instant::now(), used)).0,
                    };
                    if used.is_some() && since.elapsed() >= silence {
                        let seconds = silence.as_secs();
                        Some(format!(
                            "its QEMU said nothing and did nothing for {seconds} seconds: it was \
                             taken to be stuck, or stopped by somebody, and was ended"
                        ))
                    } else if asked.elapsed() >= answer {
                        let seconds = answer.as_secs();
                        Some(format!(
                            "its QEMU did not answer within {seconds} seconds, busy as it was, \
                             and was ended"
                        ))
                    } else {
                        None
                    }
                }
            };
            // It is given up on when it has been found wanting twice
            // running, with a look for its answer in between: so that an
            // answer which came while nobody looked, this program itself
            // having been stopped for a while, is still heard.
            if wanting && why.is_some() {
                self.why = why;
                return String::new();
            }
            wanting = why.is_some();
        }
    }

    /// The bridge's answer to something other than being told to let the
    /// machine run: its next line. A machine whose bridge has none is over.
    fn answer(&mut self) -> String {
        let line = self.line();
        if line.is_empty() && self.over.is_none() {
            self.over = Some(Over::Gone);
            self.end();
            self.hear();
        }
        line
    }

    /// Take in what QEMU itself has said since this was last done, and
    /// keep the last of it. Done at every stop, so that the file it says it
    /// into does not grow without end: there is firmware that can make a
    /// QEMU say the same thing over and over, and where these files are
    /// kept is memory.
    fn hear(&mut self) {
        self.log.read(&mut self.said);
        if self.said.len() > SAID_BYTES {
            let excess = self.said.len() - SAID_BYTES;
            self.said.drain(..excess);
        }
    }

    /// End QEMU, if it has not ended by itself.
    ///
    /// One whose machine keeps what it has written is not stopped: it is
    /// told that the board has gone, which its bridge takes the end of the
    /// conversation for, and it finishes what it was still writing to its
    /// drives before it goes. Stopped at once, it could leave a file short
    /// of something that the machine had written by the moment it last
    /// stopped. Only one that does not go is stopped after all. (And one
    /// that never got as far as running: it has written nothing.)
    fn end(&mut self) {
        if self.kind.keeps && self.starting.is_none() {
            let _ = self.writer.shutdown(Shutdown::Both);
            let told = Instant::now();
            while matches!(self.child.try_wait(), Ok(None)) && told.elapsed() < LEAVING {
                std::thread::sleep(Duration::from_micros(200));
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    /// Hear the machine out, up to where it next stops or ends.
    fn wait(&mut self) -> Ran {
        let mut changes = Vec::new();
        loop {
            let line = self.line();
            let mut words = line.split_whitespace();
            let kind = words.next();
            let time = words.next().and_then(|word| word.parse::<u64>().ok());
            // What its pins do, in four words: a line that has fewer, or
            // one that is no number, is not one to guess at.
            let mut hex = || u64::from_str_radix(words.next()?, 16).ok();
            let pins = match kind {
                Some("o") => (|| {
                    Some(Pins {
                        drives: hex()?,
                        high: hex()?,
                        up: hex()?,
                        down: hex()?,
                    })
                })(),
                _ => None,
            };
            match (kind, time) {
                (Some("o"), Some(time)) if pins.is_some() => {
                    changes.extend(pins.map(|pins| (time, pins)));
                }
                (Some("t"), Some(time)) => {
                    self.time = time;
                    self.room = words.next().and_then(|n| n.parse().ok()).unwrap_or(0);
                    self.hear();
                    return Ran {
                        time,
                        changes,
                        over: None,
                    };
                }
                (Some("x"), Some(time)) => {
                    self.time = time;
                    self.over = Some(match words.next() {
                        Some("off") => Over::Off,
                        Some("reboot") => Over::Reboot,
                        _ => Over::Gone,
                    });
                    break;
                }
                // The conversation is over without a last word: the
                // bridge has gone, or it has said something that the board
                // cannot make out, and is not listened to any further.
                _ => {
                    if !line.is_empty() {
                        self.why = Some(format!(
                            "the bridge in its QEMU said {line:?}, which is not understood: \
                             this QEMU and this highball are not of an age (build it again \
                             with {})",
                            self.kind.script
                        ));
                    }
                    self.over = Some(Over::Gone);
                    break;
                }
            }
        }
        self.end();
        // Its last words are in the file now, if it had any.
        self.hear();
        Ran {
            time: self.time,
            changes,
            over: self.over,
        }
    }

    /// Nanoseconds in a slice of the machine's time. Changes of the pins
    /// within one are told together: a run that the pins cut short ends
    /// with the slice of the first change.
    pub fn slice(&self) -> u64 {
        self.slice
    }

    /// Where the machine's clock stands.
    pub fn time(&self) -> u64 {
        self.time
    }

    /// What the pins were before the machine ran at all.
    pub fn first(&mut self) -> Vec<(u64, Pins)> {
        std::mem::take(&mut self.first)
    }

    /// The same in one word, for as long as nobody has asked for all of
    /// it: what the pins are as the machine begins.
    pub(crate) fn began(&self) -> Option<Pins> {
        self.first.last().map(|(_, pins)| *pins)
    }

    /// Let the machine run until its clock says `until`, the board holding
    /// `levels` on its pins (bit `n` is `GPIOn`) all the while. It stops
    /// sooner if its pins change: at the end of the slice of its time in
    /// which the first of them did.
    ///
    /// Two things a caller must not count on. A run can end where it began:
    /// when the machine's pins change at the very moment of a stop, without
    /// an instruction having run (an ESP32's watchdog that resets it just
    /// then). And a change can carry the time of the stop it is told at, or
    /// of the stop before that one.
    pub fn run(&mut self, until: u64, levels: u64) -> Ran {
        if self.over.is_some() {
            return Ran {
                time: self.time,
                changes: Vec::new(),
                over: self.over,
            };
        }
        // What has been typed goes in on the beat of the machine's own
        // clock, as much at a time as the port takes: at moments that do
        // not depend on where the board happened to stop it.
        let offered = self.time % KEYS_EVERY == 0 && self.time >= self.keys_at;
        if offered && !self.typed.is_empty() {
            let waiting = self.typed.len();
            while self.room > 0 && !self.typed.is_empty() {
                let count = self.room.min(self.typed.len()).min(32);
                let hex: String = self
                    .typed
                    .iter()
                    .take(count)
                    .map(|byte| format!("{byte:02x}"))
                    .collect();
                if writeln!(self.writer, "key {hex}").is_err() {
                    break;
                }
                let reply = self.answer();
                let taken = match reply
                    .strip_prefix("k ")
                    .and_then(|n| n.parse::<usize>().ok())
                {
                    Some(taken) => taken.min(count),
                    None => break,
                };
                self.typed.drain(..taken);
                self.room -= taken.min(self.room);
                if taken < count {
                    break;
                }
            }
            // The port is offered the rest at the next beat; or, when it
            // has taken nothing for many beats, some beats on. (These are
            // moments of the machine's clock like the others: when
            // something is typed goes by nothing else.)
            self.refused = match self.typed.len() < waiting {
                true => 0,
                false => self.refused + 1,
            };
            self.keys_at = self.time
                + match self.refused < KEYS_REFUSED {
                    true => KEYS_EVERY,
                    false => KEYS_SLOWLY,
                };
        }
        if self.over.is_some() {
            return Ran {
                time: self.time,
                changes: Vec::new(),
                over: self.over,
            };
        }
        // And while there is more of it, no further than where the port is
        // next offered it.
        let beat = (self.time / KEYS_EVERY + 1) * KEYS_EVERY;
        let until = match self.typed.is_empty() {
            true => until,
            false => until.min(beat.max(self.keys_at)),
        };
        if writeln!(self.writer, "run {until} {levels:x}").is_err() {
            self.over = Some(Over::Gone);
        }
        let stood_at = self.time;
        let mut ran = self.wait();
        // A machine that does not move is asked again, and not for ever.
        self.stood = match ran.over.is_none() && ran.time <= stood_at {
            true => self.stood + 1,
            false => 0,
        };
        if self.stood >= STANDSTILL {
            self.why = Some(format!(
                "its QEMU was told {STANDSTILL} times running to let the machine run on, and \
                 the machine's clock did not move: it was ended"
            ));
            self.over = Some(Over::Gone);
            self.end();
            self.hear();
            ran.over = self.over;
        }
        ran
    }

    /// Append to `text` whatever the machine has printed since the last
    /// time this was asked.
    pub fn read_console(&mut self, text: &mut Vec<u8>) {
        // The machine is stopped whenever this is asked, so nothing is
        // being written.
        self.console.read(text);
    }

    /// Type at the machine: these bytes arrive on its serial port on the
    /// next beats of its clock (`KEYS_EVERY`), as many at each as the port
    /// has room for.
    pub fn type_bytes(&mut self, bytes: &[u8]) {
        self.typed.extend(bytes);
    }

    /// What is on the Pi's display now: its width and height, and four
    /// bytes a pixel, red first. `None` if it has no picture. (An ESP32
    /// never has one.)
    pub fn frame(&mut self) -> Result<Option<(u32, u32, Vec<u8>)>> {
        if self.over.is_some() || writeln!(self.writer, "screen").is_err() {
            return Ok(None);
        }
        let reply = self.answer();
        let (Some(width), Some(height)) = (number_after(&reply, 1), number_after(&reply, 2)) else {
            return Ok(None);
        };
        if !reply.starts_with("s ") || width == 0 || height == 0 {
            return Ok(None);
        }
        let path = self.dir.join("screen");
        let pixels = fs::read(&path).map_err(|e| failed(format!("{}: {e}", path.display())))?;
        if pixels.len() != width as usize * height as usize * 4 {
            return Ok(None);
        }
        Ok(Some((width, height, pixels)))
    }

    /// Why the machine was given up on, if it was the board that ended
    /// it, and the last few lines QEMU itself had to say, if any.
    pub fn complaints(&self) -> String {
        let text = String::from_utf8_lossy(&self.said);
        let lines: Vec<&str> = text
            .lines()
            .filter(|line| !line.trim().is_empty() && !self.kind.is_chatter(line))
            .collect();
        let said = &lines[lines.len().saturating_sub(4)..];
        let why = self.why.as_deref();
        let all: Vec<&str> = why.into_iter().chain(said.iter().copied()).collect();
        all.join("\n")
    }
}

/// The number that is word `at` of a line.
fn number_after(line: &str, at: usize) -> Option<u32> {
    line.split_whitespace().nth(at)?.parse().ok()
}

impl Drop for Emulator {
    fn drop(&mut self) {
        self.end();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// For tests: an [`Emulator`] with no QEMU behind it, so that what is said
/// to it can be said exactly.
#[cfg(test)]
pub(crate) mod stand_in {
    use std::io::Read;
    use std::sync::{Arc, Mutex};

    use super::*;

    /// A kind of machine that there is none of.
    pub(crate) const KIND: Kind = Kind {
        name: "the machine",
        script: "third-party/build-it.sh",
        page: "docs/it.md",
        keeps: false,
        chatter: &["as always"],
        advice: &[("no such thing", "Here is what to do about that")],
    };

    /// A machine of this kind whose QEMU is something else altogether:
    /// `program` runs in its place, and `bridge` holds the bridge's end of
    /// the conversation, in a thread of its own, knowing where the files
    /// of the machine are.
    pub(crate) fn emulator(
        kind: Kind,
        program: Command,
        bridge: impl FnOnce(UnixStream, PathBuf) + Send + 'static,
    ) -> Result<Emulator> {
        let patience = (PATIENCE.start, PATIENCE.silence, PATIENCE.answer);
        emulator_within(kind, program, bridge, patience)
    }

    /// The same, waited for no longer than this: to get going, to do
    /// anything at all, and for one answer at the most.
    pub(crate) fn emulator_within(
        kind: Kind,
        program: Command,
        bridge: impl FnOnce(UnixStream, PathBuf) + Send + 'static,
        (start, silence, answer): (Duration, Duration, Duration),
    ) -> Result<Emulator> {
        let patience = Patience {
            start,
            silence,
            answer,
        };
        let command = |files: &Files| {
            let stream = UnixStream::connect(files.socket).map_err(|e| failed(e.to_string()))?;
            // (A QEMU makes the file that its machine prints into.)
            File::create(files.console).map_err(|e| failed(e.to_string()))?;
            let dir = files.dir.to_path_buf();
            std::thread::spawn(move || bridge(stream, dir));
            Ok(program)
        };
        Emulator::launch_within(kind, command, patience)
    }

    /// A program that does nothing but use a processor, until it is
    /// stopped.
    pub(crate) fn busy() -> Command {
        let mut busy = Command::new("sh");
        busy.arg("-c").arg("while :; do :; done");
        busy
    }

    /// A program that does nothing, for longer than a test takes.
    pub(crate) fn idle() -> Command {
        let mut idle = Command::new("sleep");
        idle.arg("600");
        idle
    }

    /// The bridge's end of a conversation that goes by a script. It says
    /// `first`, which is its greeting and what leads up to the machine's
    /// first stop, and then answers each `run` with the next of `replies`;
    /// when those are used up, with a stop where the board said to stop.
    /// Of what is typed it takes a byte at a time. Also: every line that
    /// the board has said so far.
    pub(crate) fn scripted(
        first: &str,
        replies: &[&str],
    ) -> (
        impl FnOnce(UnixStream, PathBuf) + Send + 'static,
        Arc<Mutex<Vec<String>>>,
    ) {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let (first, said) = (first.to_string(), Arc::clone(&heard));
        let mut replies: VecDeque<String> = replies.iter().map(|reply| reply.to_string()).collect();
        let bridge = move |stream: UnixStream, _: PathBuf| {
            let Ok(mut writer) = stream.try_clone() else {
                return;
            };
            let _ = writer.write_all(first.as_bytes());
            for line in BufReader::new(stream).lines().map_while(|line| line.ok()) {
                said.lock().unwrap().push(line.clone());
                let words: Vec<&str> = line.split_whitespace().collect();
                let reply = match words[..] {
                    ["run", until, _] => replies
                        .pop_front()
                        .unwrap_or_else(|| format!("t {until} 1\n")),
                    ["key", _] => "k 1\n".to_string(),
                    _ => "s 0 0\n".to_string(),
                };
                if writer.write_all(reply.as_bytes()).is_err() {
                    break;
                }
            }
        };
        (bridge, heard)
    }

    /// Wait in the bridge's place, where there is no machine's time to go
    /// by, until what the stand-in for QEMU has said into its log is as
    /// `done` wants it: what it has said, then.
    pub(crate) fn said_when(dir: &Path, done: impl Fn(&str) -> bool) -> String {
        let waiting = Instant::now();
        loop {
            let mut said = String::new();
            if let Ok(mut log) = File::open(dir.join("log")) {
                let _ = log.read_to_string(&mut said);
            }
            if done(&said) || waiting.elapsed() > STARTUP {
                return said;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::os::unix::fs::MetadataExt;

    use super::*;
    use crate::fdt::Fdt;

    /// A device tree with the serial ports of a Pi 4 as its makers have
    /// them: the full one with the Bluetooth chip on it.
    fn stock() -> Vec<u8> {
        let mut fdt = Fdt::new();
        fdt.begin("").string("model", "Raspberry Pi 4 Model B");
        fdt.begin("aliases")
            .string("serial0", "/soc/serial@7e215040")
            .string("serial1", "/soc/serial@7e201000")
            .string("bluetooth", "/soc/serial@7e201000/bluetooth")
            .end();
        fdt.begin("soc");
        fdt.begin("serial@7e201000").string("status", "okay");
        fdt.begin("bluetooth")
            .string("compatible", "brcm,bcm43438-bt")
            .string("status", "okay")
            .end();
        fdt.end();
        fdt.begin("serial@7e215040").string("status", "okay").end();
        fdt.end();
        fdt.end();
        fdt.finish_with(&[(0, 0x1000)], 0)
    }

    #[test]
    fn a_device_tree_is_left_as_a_pis_firmware_would_leave_it() {
        let ours = as_firmware_would(&stock())
            .unwrap()
            .expect("something to do");
        let tree = Tree::read(&ours).unwrap();
        // Which board it is, as /proc/cpuinfo and gpiozero want to know.
        let system = tree.root.at("system").expect("a system node");
        assert_eq!(
            system.get("linux,revision"),
            Some([0x00, 0xb0, 0x31, 0x15].as_slice())
        );
        assert_eq!(system.get("linux,serial"), Some([0; 8].as_slice()));
        // The full serial port is the console's, and nobody else's.
        let aliases = tree.root.at("aliases").unwrap();
        assert_eq!(aliases.text("serial0"), Some("/soc/serial@7e201000"));
        assert_eq!(aliases.text("serial1"), Some("/soc/serial@7e215040"));
        let bluetooth = tree.root.at("soc/serial@7e201000/bluetooth").unwrap();
        assert_eq!(bluetooth.text("status"), Some("disabled"));
        assert_eq!(bluetooth.text("compatible"), Some("brcm,bcm43438-bt"));
        // Nothing else is touched.
        assert_eq!(tree.root.text("model"), Some("Raspberry Pi 4 Model B"));
        assert_eq!(
            tree.root.at("soc/serial@7e201000").unwrap().text("status"),
            Some("okay")
        );
        assert_eq!(
            aliases.text("bluetooth"),
            Some("/soc/serial@7e201000/bluetooth")
        );
        assert_eq!(tree.reserved, [(0, 0x1000)]);

        // Done once, there is nothing more to do; and what a tree already
        // says about the board is its own business.
        assert_eq!(as_firmware_would(&ours).unwrap(), None);
        let mut said = Tree::read(&stock()).unwrap();
        said.root
            .child_or_new("system")
            .set("linux,revision", vec![0, 0xc0, 0x31, 0x11]);
        let kept = as_firmware_would(&said.write()).unwrap().unwrap();
        let system = Tree::read(&kept)
            .unwrap()
            .root
            .at("system")
            .cloned()
            .unwrap();
        assert_eq!(
            system.get("linux,revision"),
            Some([0, 0xc0, 0x31, 0x11].as_slice())
        );

        // A tree without the Bluetooth chip keeps its serial ports as they are.
        let mut plain = Tree::read(&stock()).unwrap();
        plain
            .root
            .at_mut("soc/serial@7e201000")
            .unwrap()
            .children
            .clear();
        let plain = Tree::read(&as_firmware_would(&plain.write()).unwrap().unwrap()).unwrap();
        assert_eq!(
            plain.root.at("aliases").unwrap().text("serial0"),
            Some("/soc/serial@7e215040")
        );

        // And what is no device tree is said to be none.
        assert!(as_firmware_would(b"not a device tree at all, whatever its name says").is_err());
        assert!(as_firmware_would(&stock()[..100]).is_err());
    }

    #[test]
    fn a_bluetooth_chip_that_says_nothing_of_its_status_is_in_use() {
        // A node without a status is one that is in use, and Linux's own
        // tree for the Pi 4 has the chip like that.
        let mut tree = Tree::read(&stock()).unwrap();
        let bluetooth = "soc/serial@7e201000/bluetooth";
        let node = tree.root.at_mut(bluetooth).unwrap();
        node.properties.retain(|(name, _)| name != "status");
        let ours = as_firmware_would(&tree.write()).unwrap().unwrap();
        let tree = Tree::read(&ours).unwrap();
        assert_eq!(
            tree.root.at(bluetooth).unwrap().text("status"),
            Some("disabled")
        );
        assert_eq!(
            tree.root.at("aliases").unwrap().text("serial0"),
            Some("/soc/serial@7e201000")
        );
    }

    #[test]
    fn the_users_qemu_comes_before_the_one_built_here() {
        let dir = std::env::temp_dir().join(format!("highball-test-qemu-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (own, built) = (dir.join("own"), dir.join("built"));
        fs::write(&own, "").unwrap();
        fs::write(&built, "").unwrap();
        let named = |path: &Path| Some(path.as_os_str().to_owned());

        assert_eq!(choose(named(&own).as_deref(), Some(&built)).unwrap(), own);
        assert_eq!(choose(None, Some(&built)).unwrap(), built);
        // Named and not there: an error, not a reason to look further.
        let gone = dir.join("gone");
        let e = choose(named(&gone).as_deref(), Some(&built)).unwrap_err();
        assert_eq!(e.code, "no_emulator");
        assert!(
            e.message.contains("HIGHBALL_QEMU is set to"),
            "{}",
            e.message
        );
        // None at all: said, with what to do about it.
        for bundled in [None, Some(gone.as_path())] {
            let e = choose(None, bundled).unwrap_err();
            assert_eq!(e.code, "no_emulator");
            assert!(
                e.message.contains("third-party/build-qemu.sh"),
                "{}",
                e.message
            );
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_a_file_is_taken_for_a_qemu() {
        // There is always a directory to be had, and a program: this one.
        let (directory, program) = (std::env::temp_dir(), std::env::current_exe().unwrap());
        assert_eq!(choose(None, Some(&program)).unwrap(), program);
        for (named, bundled) in [(Some(&directory), &program), (None, &directory)] {
            let e = choose(named.map(|name| name.as_os_str()), Some(bundled)).unwrap_err();
            assert_eq!(e.code, "no_emulator");
        }
    }

    #[test]
    fn a_run_may_end_where_it_began_and_a_change_may_have_the_time_of_a_stop() {
        // What an ESP32's bridge says when a watchdog resets the chip at
        // the very moment of a stop: the stop; then, in the run after it,
        // what the reset did to the pins, with that same time, and a stop
        // that is at that time once more. And what it says when the last
        // instruction of a slice changes a pin: the change and the stop
        // with one time. Its words are of forty bits.
        let (bridge, heard) = stand_in::scripted(
            "hello 2 5000\no 0 0 0 c02b 3014\nt 0 1\n",
            &[
                "t 5000 1\n",
                "o 5000 4 4 c02b 3010\nt 5000 0\n",
                "o 10000 8200000004 200000000 1000000000 c000\nt 10000 1\n",
            ],
        );
        let mut emulator =
            stand_in::emulator(stand_in::KIND, stand_in::idle(), bridge).expect("a machine");
        assert_eq!(emulator.slice(), 5000);
        let pulls = Pins {
            up: 0xc02b,
            down: 0x3014,
            ..Pins::default()
        };
        assert_eq!(emulator.began(), Some(pulls));
        assert_eq!(emulator.first(), [(0, pulls)]);
        assert_eq!(emulator.began(), None);

        let stopped = |time, changes: &[(u64, Pins)]| Ran {
            time,
            changes: changes.to_vec(),
            over: None,
        };
        assert_eq!(emulator.run(5000, 0), stopped(5000, &[]));
        let reset = Pins {
            drives: 4,
            high: 4,
            up: 0xc02b,
            down: 0x3010,
        };
        assert_eq!(
            emulator.run(10000, 0x9f_0eef_f03f),
            stopped(5000, &[(5000, reset)])
        );
        assert_eq!(emulator.time(), 5000);
        let last = Pins {
            drives: 0x82_0000_0004,
            high: 0x2_0000_0000,
            up: 0x10_0000_0000,
            down: 0xc000,
        };
        assert_eq!(emulator.run(10000, 4), stopped(10000, &[(10000, last)]));
        assert_eq!(emulator.run(15000, 0), stopped(15000, &[]));
        assert_eq!(
            *heard.lock().unwrap(),
            [
                "run 5000 0",
                "run 10000 9f0eeff03f",
                "run 10000 4",
                "run 15000 0"
            ]
        );
    }

    #[test]
    fn what_is_typed_goes_in_on_the_beat_and_no_run_goes_past_the_next_one() {
        // A serial port that takes a byte a beat, as an ESP32's does: the
        // bridge says so with a room of one at every stop.
        let (bridge, heard) =
            stand_in::scripted("hello 2 5000\no 0 0 0 0 0\nt 0 1\n", &["t 50000 1\n"]);
        let mut emulator =
            stand_in::emulator(stand_in::KIND, stand_in::idle(), bridge).expect("a machine");
        emulator.type_bytes(b"hi!");
        // The first byte goes in now, and the run is cut at the next beat;
        // stopped between two beats, the machine is given nothing.
        assert_eq!(emulator.run(1_000_000, 0).time, 50_000);
        assert_eq!(emulator.run(1_000_000, 0).time, 100_000);
        assert_eq!(emulator.run(1_000_000, 0).time, 200_000);
        // With the last byte nothing is left to type: that run goes as far
        // as it is told.
        assert_eq!(emulator.run(1_000_000, 0).time, 1_000_000);
        assert_eq!(
            *heard.lock().unwrap(),
            [
                "key 68",
                "run 100000 0",
                "run 100000 0",
                "key 69",
                "run 200000 0",
                "key 21",
                "run 1000000 0",
            ]
        );
    }

    #[test]
    fn a_qemu_that_does_not_begin_as_it_should_is_said_to_be_of_another_age() {
        let refused = |first: &str| {
            let (bridge, _) = stand_in::scripted(first, &[]);
            let refused = stand_in::emulator(stand_in::KIND, stand_in::idle(), bridge);
            let e = refused.err().expect("no machine");
            assert_eq!(e.code, "emulator_failed");
            e.message
        };
        // Another version of the conversation than this one.
        let said = refused("hello 3 5000\n");
        assert!(
            said.starts_with(
                "the bridge in QEMU said \"hello 3 5000\", which is not how it should begin: \
                 this QEMU and this highball are not of an age (build it again with \
                 third-party/build-it.sh)"
            ),
            "{said}"
        );
        // And one that goes before its machine has stopped the first time.
        let said = refused("hello 2 5000\nx 0 gone\n");
        assert!(
            said.starts_with("QEMU went before the machine was started:"),
            "{said}"
        );
    }

    /// The bridge of a machine that has stopped for the first time, and
    /// then leaves whatever it is told without an answer: it hears the
    /// board out and says nothing.
    fn silent_after(first: &'static str) -> impl FnOnce(UnixStream, PathBuf) + Send + 'static {
        move |mut stream: UnixStream, _: PathBuf| {
            let _ = stream.write_all(first.as_bytes());
            let mut rest = Vec::new();
            let _ = std::io::Read::read_to_end(&mut stream, &mut rest);
        }
    }

    const SOON: Duration = Duration::from_millis(300);
    const LATER: Duration = Duration::from_secs(600);

    #[test]
    fn a_qemu_that_says_and_does_nothing_is_given_up_on() {
        // A QEMU that somebody has stopped, say, or one that is stuck: it
        // takes what it is told and gives no answer, and uses no time of
        // the processors either. The board is not held by it for good.
        let bridge = silent_after("hello 2 5000\no 0 0 0 0 0\nt 0 1\n");
        let patience = (LATER, SOON, LATER);
        let mut emulator =
            stand_in::emulator_within(stand_in::KIND, stand_in::idle(), bridge, patience)
                .expect("a machine");
        let asked = Instant::now();
        let ran = emulator.run(5000, 0);
        assert!(asked.elapsed() < Duration::from_secs(20));
        let gone = Ran {
            time: 0,
            changes: Vec::new(),
            over: Some(Over::Gone),
        };
        assert_eq!(ran, gone);
        assert_eq!(
            emulator.complaints(),
            "its QEMU said nothing and did nothing for 0 seconds: it was taken to be stuck, or \
             stopped by somebody, and was ended"
        );
        // It has been ended, and is not asked again.
        assert!(matches!(emulator.child.try_wait(), Ok(Some(_))));
        let asked = Instant::now();
        assert_eq!(emulator.run(10_000, 0), gone);
        assert!(asked.elapsed() < SOON);
        // The same when it is something else that it leaves unanswered.
        let bridge = silent_after("hello 2 5000\no 0 0 0 0 0\nt 0 1\n");
        let mut emulator =
            stand_in::emulator_within(stand_in::KIND, stand_in::idle(), bridge, patience)
                .expect("a machine");
        assert!(emulator.frame().unwrap().is_none());
        assert_eq!(emulator.run(5000, 0), gone);
        assert!(emulator.complaints().starts_with("its QEMU said nothing"));
    }

    #[test]
    fn a_qemu_that_is_at_work_is_waited_for_but_not_for_ever() {
        // One that takes its time over an answer and is busy meanwhile is
        // not one that is stuck: it is waited for, however long it says
        // nothing. Here three times as long as an idle one would be.
        let slow = |stream: UnixStream, _: PathBuf| {
            let Ok(mut writer) = stream.try_clone() else {
                return;
            };
            let _ = writer.write_all(b"hello 2 5000\no 0 0 0 0 0\nt 0 1\n");
            let mut told = String::new();
            let _ = BufReader::new(stream).read_line(&mut told);
            std::thread::sleep(3 * SOON);
            let _ = writer.write_all(b"t 5000 1\n");
        };
        let patience = (LATER, SOON, LATER);
        let mut emulator =
            stand_in::emulator_within(stand_in::KIND, stand_in::busy(), slow, patience)
                .expect("a machine");
        let ran = emulator.run(5000, 0);
        assert_eq!((ran.time, ran.over), (5000, None));
        assert_eq!(emulator.complaints(), "");

        // But there is a most to that too, for one that is busy and will
        // never answer.
        let bridge = silent_after("hello 2 5000\no 0 0 0 0 0\nt 0 1\n");
        let patience = (LATER, LATER, 3 * SOON);
        let mut emulator =
            stand_in::emulator_within(stand_in::KIND, stand_in::busy(), bridge, patience)
                .expect("a machine");
        let asked = Instant::now();
        let ran = emulator.run(5000, 0);
        assert!(asked.elapsed() >= 3 * SOON && asked.elapsed() < Duration::from_secs(20));
        assert_eq!(ran.over, Some(Over::Gone));
        assert_eq!(
            emulator.complaints(),
            "its QEMU did not answer within 0 seconds, busy as it was, and was ended"
        );
    }

    #[test]
    fn a_line_that_comes_in_pieces_is_one_line_however_long_the_rest_of_it_takes() {
        // The board looks up now and then while it waits for a line. What
        // had come of the line by then is kept, and the rest goes on from
        // there: here the stop that ends a run, said in two halves with
        // more time between them than between two looks.
        let halting = |stream: UnixStream, _: PathBuf| {
            let Ok(mut writer) = stream.try_clone() else {
                return;
            };
            let _ = writer.write_all(b"hello 2 5000\no 0 0 0 0 0\nt 0 1\n");
            let mut told = String::new();
            let _ = BufReader::new(stream).read_line(&mut told);
            let _ = writer.write_all(b"o 2500 4 4 0 0\nt 50");
            std::thread::sleep(3 * LOOK);
            let _ = writer.write_all(b"00 1\n");
        };
        let mut emulator =
            stand_in::emulator(stand_in::KIND, stand_in::idle(), halting).expect("a machine");
        let ran = emulator.run(5000, 0);
        let pins = Pins {
            drives: 4,
            high: 4,
            ..Pins::default()
        };
        assert_eq!((ran.time, ran.over), (5000, None));
        assert_eq!(ran.changes, [(2500, pins)]);
    }

    #[test]
    fn a_qemu_that_connects_and_then_does_not_get_going_is_not_waited_for_for_ever() {
        // One whose bridge says nothing at all, one that greets and says no
        // more, and one that never gets as far as its machine's first stop.
        // (Of a kind that keeps what it writes, and would be given time to
        // finish that: this one has not run, and is given none.)
        let kind = Kind {
            keeps: true,
            ..stand_in::KIND
        };
        for first in ["", "hello 2 5000\n", "hello 2 5000\no 0 0 0 0 0\n"] {
            let asked = Instant::now();
            let patience = (SOON, LATER, LATER);
            let bridge = silent_after(first);
            let refused = stand_in::emulator_within(kind, stand_in::idle(), bridge, patience);
            let e = refused.err().expect("no machine");
            assert!(asked.elapsed() < LEAVING, "{first:?}");
            assert_eq!(e.code, "emulator_failed");
            assert_eq!(
                e.message, "QEMU did not get going within 0 seconds:\n",
                "{first:?}"
            );
        }
    }

    #[test]
    fn a_machine_that_does_not_move_is_not_asked_to_for_ever() {
        // A bridge that answers every run with a stop where the machine
        // stood. Once is what an ESP32 does whose watchdog resets it at
        // the very moment of a stop; this one never gets anywhere.
        let stuck = |stream: UnixStream, _: PathBuf| {
            let Ok(mut writer) = stream.try_clone() else {
                return;
            };
            let _ = writer.write_all(b"hello 2 5000\no 0 0 0 0 0\nt 0 1\n");
            for _ in BufReader::new(stream).lines().map_while(|line| line.ok()) {
                if writer.write_all(b"t 0 1\n").is_err() {
                    break;
                }
            }
        };
        let mut emulator =
            stand_in::emulator(stand_in::KIND, stand_in::idle(), stuck).expect("a machine");
        let stood = Ran {
            time: 0,
            changes: Vec::new(),
            over: None,
        };
        for _ in 1..STANDSTILL {
            assert_eq!(emulator.run(5000, 0), stood);
        }
        assert_eq!(emulator.complaints(), "");
        let gone = Ran {
            over: Some(Over::Gone),
            ..stood
        };
        assert_eq!(emulator.run(5000, 0), gone);
        assert_eq!(
            emulator.complaints(),
            "its QEMU was told 1000 times running to let the machine run on, and the machine's \
             clock did not move: it was ended"
        );
        assert!(matches!(emulator.child.try_wait(), Ok(Some(_))));

        // One that moves in between starts the count anew.
        let (bridge, _) = stand_in::scripted(
            "hello 2 5000\no 0 0 0 0 0\nt 0 1\n",
            &["t 0 1\n", "t 0 1\n", "t 5000 1\n", "t 5000 1\n"],
        );
        let mut emulator =
            stand_in::emulator(stand_in::KIND, stand_in::idle(), bridge).expect("a machine");
        let times: Vec<u64> = (0..5).map(|_| emulator.run(5000, 0).time).collect();
        assert_eq!(times, [0, 0, 5000, 5000, 5000]);
        assert_eq!((emulator.stood, emulator.over), (2, None));
    }

    #[test]
    fn a_line_about_the_pins_that_cannot_be_read_ends_the_machine() {
        // A word that is no number, and two words too few: what the pins
        // do is not guessed at. Such a bridge is of another age than this
        // board, and so it is said.
        for line in ["o 5000 zz 4 c02b 3010", "o 5000 4 4", "o 5000", "o"] {
            let reply = format!("{line}\nt 5000 1\n");
            let (bridge, _) =
                stand_in::scripted("hello 2 5000\no 0 0 0 0 0\nt 0 1\n", &[reply.as_str()]);
            let mut emulator =
                stand_in::emulator(stand_in::KIND, stand_in::idle(), bridge).expect("a machine");
            let ran = emulator.run(5000, 0);
            assert_eq!((ran.changes.len(), ran.over), (0, Some(Over::Gone)));
            assert_eq!(
                emulator.complaints(),
                format!(
                    "the bridge in its QEMU said {line:?}, which is not understood: this QEMU \
                     and this highball are not of an age (build it again with \
                     third-party/build-it.sh)"
                )
            );
        }
        // Before the machine has first stopped, too: then it is not
        // started.
        let (bridge, _) = stand_in::scripted("hello 2 5000\no 0 0 0 c02b\nt 0 1\n", &[]);
        let refused = stand_in::emulator(stand_in::KIND, stand_in::idle(), bridge);
        assert_eq!(
            refused.err().expect("no machine").message,
            "the bridge in its QEMU said \"o 0 0 0 c02b\", which is not understood: this QEMU \
             and this highball are not of an age (build it again with third-party/build-it.sh)\n"
        );
        // A bridge that has gone has said nothing, and nothing is said of
        // what it said.
        let (bridge, _) = stand_in::scripted("hello 2 5000\no 0 0 0 0 0\nt 0 1\n", &["\n"]);
        let mut emulator =
            stand_in::emulator(stand_in::KIND, stand_in::idle(), bridge).expect("a machine");
        assert_eq!(emulator.run(5000, 0).over, Some(Over::Gone));
        assert_eq!(emulator.complaints(), "");
    }

    #[test]
    fn a_qemu_that_connected_and_whose_files_cannot_be_opened_is_not_left_running() {
        // A stand-in that says which process it is, and makes no file for
        // its machine to print into. Whoever holds its bridge's end
        // connects when the process is known, and hears the board out.
        let mut qemu = Command::new("sh");
        qemu.arg("-c").arg("echo $$; exec sleep 600");
        let (tell, told) = std::sync::mpsc::channel();
        let refused = Emulator::launch(stand_in::KIND, |files| {
            let (dir, socket) = (files.dir.to_path_buf(), files.socket.to_path_buf());
            std::thread::spawn(move || {
                let said = stand_in::said_when(&dir, |said| said.ends_with('\n'));
                let _ = tell.send(said.trim().parse::<libc::pid_t>().unwrap_or(0));
                if let Ok(mut stream) = UnixStream::connect(socket) {
                    let mut rest = Vec::new();
                    let _ = std::io::Read::read_to_end(&mut stream, &mut rest);
                }
            });
            Ok(qemu)
        });
        let process = told.recv_timeout(STARTUP).expect("a process");
        // SAFETY: signals to a process that this test has started.
        let there = process > 0 && unsafe { libc::kill(process, 0) } == 0;
        if there {
            // (Not to leave it behind when this fails.)
            unsafe { libc::kill(process, libc::SIGKILL) };
        }
        let e = refused.err().expect("no machine");
        assert!(
            e.message
                .ends_with("/console: No such file or directory (os error 2)"),
            "{}",
            e.message
        );
        assert!(!there, "process {process} was left running");
    }

    #[test]
    fn a_directory_whose_path_is_too_long_for_a_socket_is_said_to_be_that() {
        // The system's own words for this name a constant of its headers.
        let base = std::env::temp_dir().join(format!("highball-test-path-{}", std::process::id()));
        let dir = base.join("a".repeat(120));
        fs::create_dir_all(&dir).unwrap();
        let lock = File::create(dir.join("lock")).unwrap();
        let refused = Emulator::launch_in(
            stand_in::KIND,
            |_| Ok(stand_in::idle()),
            &dir,
            lock,
            PATIENCE,
        );
        fs::remove_dir_all(&base).unwrap();
        let said = refused.err().expect("no machine").message;
        let begins = format!(
            "{} is too long a path for a socket",
            dir.join("pins").display()
        );
        assert!(said.starts_with(&begins), "{said}");
        assert!(
            said.ends_with(
                ", which has room for 107 bytes: the files of a machine are in a directory of \
                 their own in XDG_RUNTIME_DIR or, where that is not set, in TMPDIR. Set that to \
                 a directory with a shorter path"
            ),
            "{said}"
        );
    }

    #[test]
    fn a_port_that_takes_nothing_is_offered_what_was_typed_less_often() {
        // A serial port that never has room, as that of firmware that does
        // not read it once it is full: the bridge says so at every stop.
        let full = |stream: UnixStream, _: PathBuf| {
            let Ok(mut writer) = stream.try_clone() else {
                return;
            };
            let _ = writer.write_all(b"hello 2 5000\no 0 0 0 0 0\nt 0 0\n");
            for line in BufReader::new(stream).lines().map_while(|line| line.ok()) {
                let words: Vec<&str> = line.split_whitespace().collect();
                let ["run", until, _] = words[..] else {
                    break;
                };
                if writeln!(writer, "t {until} 0").is_err() {
                    break;
                }
            }
        };
        // Where the machine stops when it is let run as far as it will go,
        // a second of its time at the most each time: at every beat while
        // the port may yet take something, which it is offered a hundred
        // times, the first of them before the machine has run at all; and
        // from then on only at every tenth beat.
        let stops = |lease: u64| {
            let mut emulator =
                stand_in::emulator(stand_in::KIND, stand_in::idle(), full).expect("a machine");
            emulator.type_bytes(b"anybody there?");
            let mut stops = BTreeSet::new();
            while emulator.time() < 30_000_000 {
                let until = (emulator.time() + lease).min(30_000_000);
                stops.insert(emulator.run(until, 0).time);
            }
            stops
        };
        let whole = stops(1_000_000_000);
        let beats = (1..100).map(|beat| beat * KEYS_EVERY);
        let slowly = (1..=20).map(|n| 99 * KEYS_EVERY + n * KEYS_SLOWLY);
        let (expected, end) = (beats.chain(slowly), [30_000_000]);
        assert_eq!(whole, expected.chain(end).collect());
        assert_eq!(whole.len(), 99 + 20 + 1);
        // And at the same moments wherever else the board stops it: when
        // the port is offered something goes by the machine's clock alone.
        for lease in [5000, 35_000, 1_230_000] {
            let cut = stops(lease);
            assert!(cut.is_superset(&whole), "in leases of {lease} ns");
            let offered = |stops: &BTreeSet<u64>| -> Vec<u64> {
                stops
                    .iter()
                    .copied()
                    .filter(|stop| whole.contains(stop))
                    .collect()
            };
            assert_eq!(offered(&cut), offered(&whole));
        }
    }

    #[test]
    fn a_port_that_takes_something_again_is_offered_the_rest_at_every_beat() {
        // A port that has no room for the first 15 ms, and from then on
        // takes a byte at every stop that is on a beat.
        let bridge = |stream: UnixStream, _: PathBuf| {
            let Ok(mut writer) = stream.try_clone() else {
                return;
            };
            let _ = writer.write_all(b"hello 2 5000\no 0 0 0 0 0\nt 0 0\n");
            for line in BufReader::new(stream).lines().map_while(|line| line.ok()) {
                let words: Vec<&str> = line.split_whitespace().collect();
                let reply = match words[..] {
                    ["run", until, _] => {
                        let room = u8::from(until.parse::<u64>().unwrap() >= 15_000_000);
                        format!("t {until} {room}\n")
                    }
                    _ => "k 1\n".to_string(),
                };
                if writer.write_all(reply.as_bytes()).is_err() {
                    break;
                }
            }
        };
        let taken = |lease: u64| {
            let mut emulator =
                stand_in::emulator(stand_in::KIND, stand_in::idle(), bridge).expect("a machine");
            emulator.type_bytes(b"hello");
            // When each byte went in: where the machine stood when there
            // was one fewer left to type.
            let mut taken = Vec::new();
            while emulator.time() < 20_000_000 {
                let (before, at) = (emulator.typed.len(), emulator.time());
                emulator.run((at + lease).min(20_000_000), 0);
                if emulator.typed.len() < before {
                    taken.push(at);
                }
            }
            taken
        };
        // It has been offered them a hundred times by 9.9 ms, and from
        // then on is every millisecond: at 14.9 ms it has no room yet, so
        // the first goes in at 15.9 ms, and the others at the beats after
        // that.
        let whole = taken(1_000_000_000);
        assert_eq!(
            whole,
            [15_900_000, 16_000_000, 16_100_000, 16_200_000, 16_300_000]
        );
        for lease in [5000, 35_000, 1_230_000] {
            assert_eq!(taken(lease), whole, "in leases of {lease} ns");
        }
    }

    #[test]
    fn what_a_qemu_says_as_it_refuses_to_start_comes_with_what_to_do_about_it() {
        // Something that its kind of machine knows what to do about.
        let mut qemu = Command::new("sh");
        qemu.arg("-c")
            .arg("echo \"qemu: there is no such thing here\" >&2; exit 1");
        let refused = Emulator::launch(stand_in::KIND, |_| Ok(qemu));
        assert_eq!(
            refused.err().expect("no machine").message,
            "QEMU would not start (exit status: 1):\nqemu: there is no such thing here\nHere is \
             what to do about that"
        );
        // And a program that ends without a word, which is no QEMU.
        let refused = Emulator::launch(stand_in::KIND, |_| Ok(Command::new("true")));
        assert_eq!(
            refused.err().expect("no machine").message,
            "QEMU would not start (exit status: 0):\ntrue ended without saying why, which a QEMU \
             does not: one that can be used is built by third-party/build-it.sh (see docs/it.md)"
        );
    }

    #[test]
    fn a_qemu_without_the_bridge_in_it_is_said_to_be_one_and_what_builds_one() {
        // It says so itself, in its own words, and is gone. (What it says
        // every time it is started is left out of what is passed on.)
        let mut qemu = Command::new("sh");
        qemu.arg("-c").arg(
            "echo \"qemu: as always\"; \
             echo \"qemu: -device highball-bridge,socket=pins: 'highball-bridge' is not a valid \
             device model name\" >&2; exit 1",
        );
        let refused = Emulator::launch(stand_in::KIND, |_| Ok(qemu));
        let said = refused.err().expect("no machine").message;
        assert!(
            said.starts_with("QEMU would not start (exit status: 1):\nqemu: -device"),
            "{said}"
        );
        assert!(
            said.ends_with(
                "\nThis QEMU has not got highball's bridge in it: build one with \
                 third-party/build-it.sh (see docs/it.md)"
            ),
            "{said}"
        );
    }

    #[test]
    fn the_last_words_of_a_qemu_that_goes_by_itself_are_heard() {
        // A QEMU that goes for a reason of its own says why as it goes,
        // which is after the last stop at which anybody heard it out. Its
        // bridge tells the board that it is going.
        let bridge = |stream: UnixStream, dir: PathBuf| {
            let Ok(mut writer) = stream.try_clone() else {
                return;
            };
            let _ = writer.write_all(b"hello 2 5000\no 0 0 0 0 0\nt 0 1\n");
            let mut told = String::new();
            let _ = BufReader::new(stream).read_line(&mut told);
            let log = fs::OpenOptions::new().append(true).open(dir.join("log"));
            let _ = log.and_then(|mut log| log.write_all(b"qemu: as always\nqemu: it gave way\n"));
            let _ = writer.write_all(b"x 5000 gone\n");
        };
        let mut emulator =
            stand_in::emulator(stand_in::KIND, stand_in::idle(), bridge).expect("a machine");
        assert_eq!(emulator.complaints(), "");
        let gone = Ran {
            time: 5000,
            changes: Vec::new(),
            over: Some(Over::Gone),
        };
        assert_eq!(emulator.run(10_000, 0), gone);
        assert_eq!(emulator.complaints(), "qemu: it gave way");
        // Over is over: it is not asked again.
        assert_eq!(emulator.run(20_000, 0), gone);
        assert!(emulator.frame().unwrap().is_none());
    }

    #[test]
    fn a_raspberry_pis_qemu_is_stopped_outright_when_its_machine_is_over() {
        // What a Pi writes to its card is gone when the Pi is: there is
        // nothing for its QEMU to finish. (An ESP32's is told to go, and
        // waited for: see `a_qemu_whose_machine_keeps_what_it_wrote_...`.)
        assert_eq!((PI.name, PI.keeps), ("the Pi", false));
    }

    #[test]
    fn what_a_qemu_says_of_itself_does_not_pile_up_where_its_files_are() {
        // A stand-in for a QEMU that says the same thing over and over:
        // three megabytes of it before its machine first stops.
        let mut qemu = Command::new("sh");
        qemu.arg("-c").arg(
            "i=0; while [ $i -lt 40000 ]; do \
             echo \"$i: a QEMU that says the same thing over and over, for as long as it runs\"; \
             i=$((i+1)); done; echo as always; echo its last words; exec sleep 600",
        );
        let (bridge, _) = stand_in::scripted("hello 2 5000\no 0 0 0 0 0\nt 0 1\n", &[]);
        let bridge = |stream: UnixStream, dir: PathBuf| {
            stand_in::said_when(&dir, |said| said.ends_with("its last words\n"));
            bridge(stream, dir);
        };
        let mut emulator = stand_in::emulator(stand_in::KIND, qemu, bridge).expect("a machine");
        // It has been heard out as far as the first stop, and what was read
        // is not left lying in the file; nor is all of it kept here.
        let log = emulator.dir.join("log");
        let on_disk = |log: &Path| fs::metadata(log).unwrap().blocks() * 512;
        assert!(on_disk(&log) < 65_536, "{} bytes", on_disk(&log));
        assert_eq!(emulator.said.len(), SAID_BYTES);
        // Its last words are, less what it says every time.
        assert_eq!(
            emulator.complaints(),
            [39_997, 39_998, 39_999]
                .map(|i| format!(
                    "{i}: a QEMU that says the same thing over and over, for as long as it runs\n"
                ))
                .concat()
                + "its last words"
        );
        // And so it stays, stop after stop.
        emulator.run(5000, 0);
        assert!(on_disk(&log) < 65_536, "{} bytes", on_disk(&log));
        assert_eq!(emulator.said.len(), SAID_BYTES);
    }

    #[test]
    fn a_qemu_whose_machine_keeps_what_it_wrote_is_told_to_go_and_not_stopped() {
        // The stand-in for QEMU says which process it is. Its bridge hears
        // the conversation out; when that is over it sees whether its QEMU
        // is still there, to finish what it was writing, and then has it
        // go, as a QEMU that has finished does by itself.
        for keeps in [true, false] {
            let kind = Kind {
                keeps,
                ..stand_in::KIND
            };
            let mut qemu = Command::new("sh");
            qemu.arg("-c").arg("echo $$; exec sleep 600");
            let (told, there) = std::sync::mpsc::channel();
            let bridge = move |mut stream: UnixStream, dir: PathBuf| {
                let said = stand_in::said_when(&dir, |said| said.ends_with('\n'));
                let process: libc::pid_t = said.trim().parse().unwrap_or(0);
                let _ = stream.write_all(b"hello 2 5000\no 0 0 0 0 0\nt 0 1\n");
                let mut rest = Vec::new();
                let _ = std::io::Read::read_to_end(&mut stream, &mut rest);
                // It takes a moment over what it has still to write.
                std::thread::sleep(Duration::from_millis(50));
                // SAFETY: signals to a process that this test has started.
                unsafe {
                    let _ = told.send(process > 0 && libc::kill(process, 0) == 0);
                    libc::kill(process, libc::SIGTERM);
                }
            };
            let emulator = stand_in::emulator(kind, qemu, bridge).expect("a machine");
            let ended = Instant::now();
            drop(emulator);
            let was_there = there.recv_timeout(STARTUP).expect("an answer");
            assert_eq!(was_there, keeps, "one that keeps: {keeps}");
            // Told, it went by itself: nobody had to wait for it to be
            // given up on.
            assert!(ended.elapsed() < LEAVING);
        }
    }
}
