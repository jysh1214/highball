//! Spike, the RISC-V ISA simulator, as the processor of a computer module.
//!
//! Spike runs as a process of its own, with a plugin of ours loaded into it
//! (`spike/bridge.cc`): the module's pins and its frame buffer. The plugin
//! stops the machine after every time slice and reports over a Unix socket;
//! [`Emulator::run`] is the other end of that conversation. The machine only
//! ever runs when it is told to and for as long as it is told to, so the two
//! simulations cannot drift apart, and a run is repeated exactly.
//!
//! Which Spike: the one `HIGHBALL_SPIKE` names, if it is set; else the one
//! that was built along with highball from `third-party/spike` (see
//! `build.rs`), if one was; else `spike` on the `PATH`. Whichever it is, the
//! plugin is compiled against its headers the first time it is needed.

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use highball_core::error::{Error, Result};
use highball_core::time::{NS, Time};

/// One count of the machine's timer, which is what the plugin counts in.
pub const TICK: Time = 100 * NS;

/// Where the Spike that was built along with highball is, if one was.
pub const BUNDLED: Option<&str> = option_env!("HIGHBALL_BUNDLED_SPIKE");

const BRIDGE_SOURCE: &str = include_str!("../spike/bridge.cc");
/// How long a new Spike may take to load its program and say hello.
const STARTUP: Duration = Duration::from_secs(30);
/// How much of what a machine has printed is left lying in its file.
const CONSOLE_FILE_BYTES: u64 = 1 << 20;

fn failed(message: impl Into<String>) -> Error {
    Error::new("emulator_failed", message)
}

/// Where Spike is, and the plugin built for it.
#[derive(Clone, Debug)]
pub struct Spike {
    pub binary: PathBuf,
    pub plugin: PathBuf,
}

fn fnv(parts: &[&[u8]]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for part in parts {
        for &byte in part.iter().chain(&[0xff]) {
            hash = (hash ^ byte as u64).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    hash
}

/// Which Spike to run: the one the user names, before the one that came
/// with highball, before whatever `spike` is on the `PATH`.
fn choose(named: Option<&OsStr>, bundled: Option<&Path>, path: &OsStr) -> Result<PathBuf> {
    if let Some(named) = named {
        let named = PathBuf::from(named);
        if named.is_file() {
            return Ok(named);
        }
        // Said and wrong is not the same as not said: no falling back.
        return Err(Error::new(
            "no_emulator",
            format!(
                "HIGHBALL_SPIKE is set to {}, which is not a file",
                named.display()
            ),
        ));
    }
    if let Some(bundled) = bundled.filter(|bundled| bundled.is_file()) {
        return Ok(bundled.to_path_buf());
    }
    let on_path = std::env::split_paths(path)
        .map(|dir| dir.join("spike"))
        .find(|candidate| candidate.is_file());
    on_path.ok_or_else(|| {
        let own = match bundled {
            Some(gone) => format!(
                "the one that was built with highball is no longer at {}",
                gone.display()
            ),
            None => "this highball was built without the one in third-party/spike".to_string(),
        };
        Error::new(
            "no_emulator",
            format!(
                "a computer needs the Spike RISC-V simulator to run, and there is none: {own}, \
                 HIGHBALL_SPIKE is not set, and `spike` is not on the PATH. Build highball with \
                 its Spike, or set HIGHBALL_SPIKE to one of your own (see docs/computers.md)"
            ),
        )
    })
}

/// A checksum of a picture, to tell whether it has changed.
pub fn checksum(bytes: &[u8]) -> u64 {
    // Eight bytes at a time: this runs over a megabyte for every look.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut chunks = bytes.chunks_exact(8);
    for chunk in &mut chunks {
        let word = u64::from_le_bytes(chunk.try_into().expect("chunks of eight"));
        hash = (hash ^ word).wrapping_mul(0x0000_0100_0000_01b3);
    }
    for &byte in chunks.remainder() {
        hash = (hash ^ byte as u64).wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// The user this process acts as.
fn user() -> u32 {
    // SAFETY: takes no arguments, touches no memory and cannot fail.
    unsafe { libc::geteuid() }
}

/// Take the lock on an open file, if nobody holds it. A lock is let go of
/// when its holder closes the file, or is gone, however that came about.
fn try_lock(file: &File) -> bool {
    // SAFETY: the descriptor is open for as long as `file` is borrowed.
    unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) == 0 }
}

/// Where compiled plugins are kept. What is found there is loaded into
/// Spike and run, so it has to be a place that only this user writes to:
/// see [`own_dir`].
fn cache_dir() -> PathBuf {
    let env = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    if let Some(dir) = env("HIGHBALL_CACHE") {
        return PathBuf::from(dir);
    }
    if let Some(dir) = env("XDG_CACHE_HOME") {
        return PathBuf::from(dir).join("highball");
    }
    if let Some(home) = env("HOME") {
        return PathBuf::from(home).join(".cache").join("highball");
    }
    // No home to keep it in (a service, a container): a directory of this
    // user's in the place for temporary files, which others share.
    std::env::temp_dir().join(format!("highball-cache-{}", user()))
}

/// Make sure `dir` is there and is this user's own: a directory that
/// belongs to somebody else, or that others may write to, is not somewhere
/// to take code from. Others' right to write is taken away from a
/// directory of the user's; one of somebody else's is refused.
fn own_dir(dir: &Path) -> Result<()> {
    let io = |e: std::io::Error| failed(format!("{}: {e}", dir.display()));
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(io)?;
    let meta = fs::metadata(dir).map_err(io)?;
    if meta.uid() != user() {
        return Err(failed(format!(
            "{} is where the plugin that joins Spike to the board would be kept, and it belongs to \
             another user (number {}): what is found there is run as you. Set HIGHBALL_CACHE to a \
             directory of your own",
            dir.display(),
            meta.uid()
        )));
    }
    let mode = meta.permissions().mode();
    if mode & 0o022 != 0 {
        fs::set_permissions(dir, fs::Permissions::from_mode(mode & 0o7755)).map_err(io)?;
    }
    Ok(())
}

/// Whether the file is one that only this user can have written.
fn own_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| {
        meta.is_file() && meta.uid() == user() && meta.permissions().mode() & 0o022 == 0
    })
}

impl Spike {
    /// Find Spike and make sure the plugin for it is built.
    pub fn locate() -> Result<Spike> {
        let binary = Spike::find_binary()?;
        let plugin = Spike::build_plugin(&binary)?;
        Ok(Spike { binary, plugin })
    }

    fn find_binary() -> Result<PathBuf> {
        let named = std::env::var_os("HIGHBALL_SPIKE").filter(|value| !value.is_empty());
        let path = std::env::var_os("PATH").unwrap_or_default();
        choose(named.as_deref(), BUNDLED.map(Path::new), &path)
    }

    /// Where the headers of this Spike are: `include` next to its `bin`.
    fn include_dir(binary: &Path) -> Result<PathBuf> {
        let given = std::env::var_os("HIGHBALL_SPIKE_INCLUDE").filter(|value| !value.is_empty());
        let dir = match given {
            Some(dir) => PathBuf::from(dir),
            None => {
                let real = binary
                    .canonicalize()
                    .unwrap_or_else(|_| binary.to_path_buf());
                let prefix = real
                    .parent()
                    .and_then(Path::parent)
                    .unwrap_or(Path::new("/usr"));
                prefix.join("include")
            }
        };
        if dir.join("riscv").join("abstract_device.h").is_file() {
            Ok(dir)
        } else {
            Err(Error::new(
                "no_emulator",
                format!(
                    "Spike's headers were not found in {} (`make install` puts them next to the \
                     spike binary; set HIGHBALL_SPIKE_INCLUDE if they are somewhere else)",
                    dir.display()
                ),
            ))
        }
    }

    /// Compile the plugin, unless that was done before for this very Spike.
    fn build_plugin(binary: &Path) -> Result<PathBuf> {
        let stamp = fs::metadata(binary).map(|meta| {
            let modified = meta
                .modified()
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok());
            format!("{} {:?}", meta.len(), modified)
        });
        let stamp = stamp.map_err(|e| failed(format!("{}: {e}", binary.display())))?;
        let key = fnv(&[
            BRIDGE_SOURCE.as_bytes(),
            binary.as_os_str().as_encoded_bytes(),
            stamp.as_bytes(),
        ]);
        Spike::build_plugin_in(binary, &cache_dir(), key)
    }

    fn build_plugin_in(binary: &Path, dir: &Path, key: u64) -> Result<PathBuf> {
        let plugin = dir.join(format!("bridge-{key:016x}.so"));
        // One build at a time in this process: whoever comes second finds
        // the plugin made.
        static BUILDING: Mutex<()> = Mutex::new(());
        let _building = BUILDING
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        own_dir(dir)?;
        // A plugin that is there is used only if nobody else can have put
        // it there or changed it; any other is built over.
        if own_file(&plugin) {
            return Ok(plugin);
        }
        let include = Spike::include_dir(binary)?;
        let io = |what: &Path, e: std::io::Error| failed(format!("{}: {e}", what.display()));
        let source = dir.join(format!("bridge-{key:016x}.cc"));
        fs::write(&source, BRIDGE_SOURCE).map_err(|e| io(&source, e))?;
        // Built under a name of its own and moved into place, so that a
        // plugin that is there is always a whole one, whoever else (another
        // process) is building the same thing at the same time.
        static ATTEMPT: AtomicU64 = AtomicU64::new(0);
        let building = dir.join(format!(
            "bridge-{key:016x}.{}-{}.tmp",
            std::process::id(),
            ATTEMPT.fetch_add(1, Ordering::Relaxed)
        ));
        let compiler = std::env::var_os("CXX")
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "c++".into());
        let output = Command::new(&compiler)
            .args(["-O2", "-shared", "-fPIC", "-std=c++20", "-I"])
            .arg(&include)
            .arg("-o")
            .arg(&building)
            .arg(&source)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| {
                failed(format!(
                    "the plugin that joins Spike to the board has to be compiled once, and the C++ \
                     compiler {compiler:?} could not be run: {e}"
                ))
            })?;
        if !output.status.success() {
            let _ = fs::remove_file(&building);
            let errors = String::from_utf8_lossy(&output.stderr);
            let first: Vec<&str> = errors.lines().take(12).collect();
            return Err(failed(format!(
                "could not compile the plugin that joins Spike to the board ({}):\n{}",
                source.display(),
                first.join("\n")
            )));
        }
        // Whatever the user's umask lets through: nobody else writes to it.
        fs::set_permissions(&building, fs::Permissions::from_mode(0o755))
            .map_err(|e| io(&building, e))?;
        fs::rename(&building, &plugin).map_err(|e| io(&plugin, e))?;
        Ok(plugin)
    }
}

/// What a machine is started with.
#[derive(Clone, Debug)]
pub struct Boot {
    /// The program the processor starts in.
    pub elf: PathBuf,
    pub kernel: Option<PathBuf>,
    pub initrd: Option<PathBuf>,
    /// The machine's device tree, as a blob.
    pub dtb: Vec<u8>,
    pub isa: String,
    pub ram_mib: u64,
    /// The size of the frame buffer, in pixels.
    pub screen: (u32, u32),
}

/// What a machine's pins do, straight from its registers: bit `n` is `GPn`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pins {
    /// Pins that are outputs.
    pub enabled: u32,
    /// What the outputs drive.
    pub value: u32,
    /// Inputs with their pull-up on.
    pub pulled: u32,
}

/// What came of letting a machine run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ran {
    /// It ran for `ticks` and stopped as agreed. `pins` is every state its
    /// pins went through during the last time slice of that, in order.
    Stopped { ticks: u64, pins: Vec<Pins> },
    /// The machine is gone: its program ended, or Spike gave up. `ran` is
    /// how far it got first, if it said: the ticks it ran, and what its pins
    /// did in the last time slice of that.
    Exited {
        code: Option<i32>,
        ran: Option<(u64, Vec<Pins>)>,
    },
}

/// Where machines' private directories are made.
fn private_base() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|dir| dir.is_dir())
        .unwrap_or_else(std::env::temp_dir)
}

/// How long a private directory is left alone whatever it looks like: its
/// maker may be between making it and locking it.
const TOO_NEW_TO_JUDGE: Duration = Duration::from_secs(10);

/// Remove the private directories in `base` that machines of processes
/// which are no more have left behind: a process that is stopped without
/// warning has no chance to tidy up, and where these are kept is memory.
///
/// A directory is somebody's while the lock on its `lock` file is held,
/// which lasts exactly as long as the machine it is of. (A directory from
/// before there were locks is somebody's while the process in its name is
/// there.)
fn sweep(base: &Path) {
    let Ok(entries) = fs::read_dir(base) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(rest) = name
            .to_str()
            .and_then(|name| name.strip_prefix("highball-"))
        else {
            continue;
        };
        let mut numbers = rest.split('-').map(str::parse::<u32>);
        let (Some(Ok(pid)), Some(Ok(_)), None) = (numbers.next(), numbers.next(), numbers.next())
        else {
            continue;
        };
        let dir = entry.path();
        let Ok(meta) = fs::symlink_metadata(&dir) else {
            continue;
        };
        let old = meta
            .modified()
            .ok()
            .and_then(|at| at.elapsed().ok())
            .is_some_and(|age| age > TOO_NEW_TO_JUDGE);
        if !meta.is_dir() || meta.uid() != user() || !old {
            continue;
        }
        let abandoned = match File::open(dir.join("lock")) {
            Ok(lock) => try_lock(&lock),
            Err(_) => !Path::new("/proc").join(pid.to_string()).exists(),
        };
        if abandoned {
            let _ = fs::remove_dir_all(&dir);
        }
    }
}

/// A place for one machine's files, which nobody else can get at, and the
/// lock that says it is in use.
pub(crate) fn private_dir() -> Result<(PathBuf, File)> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    static SWEPT: std::sync::Once = std::sync::Once::new();
    let base = private_base();
    SWEPT.call_once(|| sweep(&base));
    for _ in 0..100 {
        let name = format!(
            "highball-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        );
        let dir = base.join(name);
        match fs::DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => {
                let lock = File::create(dir.join("lock")).and_then(|lock| {
                    try_lock(&lock)
                        .then_some(lock)
                        .ok_or_else(std::io::Error::last_os_error)
                });
                return match lock {
                    Ok(lock) => Ok((dir, lock)),
                    Err(e) => {
                        let _ = fs::remove_dir_all(&dir);
                        Err(failed(format!("{}: {e}", dir.join("lock").display())))
                    }
                };
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(failed(format!("{}: {e}", dir.display()))),
        }
    }
    Err(failed(format!(
        "could not make a directory in {}",
        base.display()
    )))
}

/// The reading end of a file that a machine prints into.
pub(crate) struct Tail {
    file: File,
    /// How many bytes have been read, and how many had been when the file
    /// was last emptied.
    read: u64,
    emptied: u64,
}

impl Tail {
    pub(crate) fn open(path: &Path) -> std::io::Result<Tail> {
        let file = fs::OpenOptions::new().read(true).write(true).open(path)?;
        Ok(Tail {
            file,
            read: 0,
            emptied: 0,
        })
    }

    /// Append to `text` what has been written since the last time. Only to
    /// be called while nothing is writing: what has been read is not kept
    /// in the file. The writer goes on where it left off, and so does this,
    /// so the file is left with a hole in it, which takes no room.
    pub(crate) fn read(&mut self, text: &mut Vec<u8>) {
        // No more at a time than a machine could sensibly have printed
        // since it was last asked: whatever is in that file, reading it
        // must not take all the memory there is.
        let mut some = (&mut self.file).take(16 * CONSOLE_FILE_BYTES);
        self.read += some.read_to_end(text).unwrap_or(0) as u64;
        if self.read - self.emptied > CONSOLE_FILE_BYTES && self.file.set_len(0).is_ok() {
            self.emptied = self.read;
        }
    }
}

/// One running Spike.
pub struct Emulator {
    child: Child,
    reader: BufReader<UnixStream>,
    writer: UnixStream,
    dir: PathBuf,
    /// Held for as long as `dir` is in use: see [`sweep`].
    _lock: File,
    console: Tail,
    /// What is typed at the machine: a file that Spike reads as its
    /// terminal, and that is added to here.
    keys: File,
    /// Timer ticks in one time slice.
    slice: u64,
    exited: Option<Option<i32>>,
}

impl Emulator {
    pub fn start(spike: &Spike, boot: &Boot) -> Result<Emulator> {
        let (dir, lock) = private_dir()?;
        match Emulator::start_in(spike, boot, &dir, lock) {
            Ok(emulator) => Ok(emulator),
            Err(e) => {
                let _ = fs::remove_dir_all(&dir);
                Err(e)
            }
        }
    }

    fn start_in(spike: &Spike, boot: &Boot, dir: &Path, lock: File) -> Result<Emulator> {
        let io = |what: &Path, e: std::io::Error| failed(format!("{}: {e}", what.display()));
        let (socket, dtb) = (dir.join("pins"), dir.join("board.dtb"));
        let (console, log, keys) = (dir.join("console"), dir.join("log"), dir.join("keys"));
        fs::write(&dtb, &boot.dtb).map_err(|e| io(&dtb, e))?;
        let listener = UnixListener::bind(&socket).map_err(|e| io(&socket, e))?;
        listener.set_nonblocking(true).map_err(|e| io(&socket, e))?;

        let comma = |path: &Path| -> Result<String> {
            // Spike splits a device's arguments at commas.
            let text = path.to_str().filter(|text| !text.contains(','));
            text.map(str::to_string).ok_or_else(|| {
                failed(format!(
                    "cannot work in {}: its name has a comma in it, or is not text",
                    path.display()
                ))
            })
        };
        let mut command = Command::new(&spike.binary);
        command
            .arg(format!("--isa={}", boot.isa))
            .arg(format!("-m{}", boot.ram_mib))
            .arg(format!("--dtb={}", comma(&dtb)?))
            .arg(format!("--extlib={}", comma(&spike.plugin)?))
            // In this order: the frame buffer makes its file, and then the
            // pins take away the right to make any, before they first wait
            // for the board. So the picture is there to be read from the
            // moment the machine is.
            .arg(format!(
                "--device=highball_fb,{},{},{}",
                comma(&dir.join("screen"))?,
                boot.screen.0,
                boot.screen.1
            ))
            .arg(format!(
                "--device=highball_gpio,{},{}",
                comma(&socket)?,
                comma(&boot.elf)?
            ));
        if let Some(kernel) = &boot.kernel {
            command.arg(format!("--kernel={}", kernel.display()));
        }
        if let Some(initrd) = &boot.initrd {
            command.arg(format!("--initrd={}", initrd.display()));
        }
        command.arg(&boot.elf);
        // What the machine prints goes to a file, which is read back after
        // each stop: that way the text is there exactly when the machine
        // has got that far, not whenever a pipe happens to deliver it.
        let output = File::create(&console).map_err(|e| io(&console, e))?;
        let errors = File::create(&log).map_err(|e| io(&log, e))?;
        // And what is typed at it comes from a file, for the same reason:
        // Spike's serial port takes a character from its terminal at the
        // end of a time slice, if there is one. A file never makes the
        // writer wait, and what was typed while the machine stood still is
        // there, in order, when it next looks.
        let typed = fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(&keys)
            .map_err(|e| io(&keys, e))?;
        let terminal = File::open(&keys).map_err(|e| io(&keys, e))?;
        command
            .stdin(terminal)
            .stdout(output)
            .stderr(errors)
            // Out of the way of a Ctrl+C meant for us: Spike would take it
            // as a request for its debugger.
            .process_group(0);
        let mut child = command
            .spawn()
            .map_err(|e| failed(format!("could not start {}: {e}", spike.binary.display())))?;

        let said = |log: &Path| -> String {
            let text = fs::read_to_string(log).unwrap_or_default();
            let lines: Vec<&str> = text
                .lines()
                .filter(|line| !line.trim().is_empty())
                .collect();
            lines[lines.len().saturating_sub(6)..].join("\n")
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
                return Err(failed(format!(
                    "Spike would not start ({status}):\n{}",
                    said(&log)
                )));
            }
            if started.elapsed() > STARTUP {
                let _ = child.kill();
                let _ = child.wait();
                return Err(failed(format!(
                    "Spike did not get going within {} seconds:\n{}",
                    STARTUP.as_secs(),
                    said(&log)
                )));
            }
            std::thread::sleep(Duration::from_millis(2));
        };
        stream.set_nonblocking(false).map_err(|e| io(&socket, e))?;
        let writer = stream.try_clone().map_err(|e| io(&socket, e))?;
        let mut emulator = Emulator {
            child,
            reader: BufReader::new(stream),
            writer,
            dir: dir.to_path_buf(),
            _lock: lock,
            console: Tail::open(&console).map_err(|e| io(&console, e))?,
            keys: typed,
            slice: 0,
            exited: None,
        };
        let hello = emulator.line();
        let mut words = hello.split_whitespace();
        match (
            words.next(),
            words.next(),
            words.next().and_then(|n| n.parse::<u64>().ok()),
        ) {
            (Some("hello"), Some("2"), Some(slice)) if slice > 0 => emulator.slice = slice,
            _ => {
                return Err(failed(format!(
                    "the plugin in Spike said {hello:?}, which is not how it should begin:\n{}",
                    said(&log)
                )));
            }
        }
        Ok(emulator)
    }

    /// The next line from the plugin, without its end; empty when the
    /// machine has gone.
    fn line(&mut self) -> String {
        let mut line = String::new();
        match self.reader.read_line(&mut line) {
            Ok(_) if line.ends_with('\n') => {
                line.pop();
                line
            }
            _ => String::new(),
        }
    }

    /// The length of the machine's time slices, in timer ticks. It can
    /// only be stopped at the end of one.
    pub fn slice(&self) -> u64 {
        self.slice
    }

    /// Let the machine run for `ticks`, its inputs reading `inputs` (bit
    /// `n` is `GPn`) all the while. It stops sooner, at the end of the time
    /// slice in which that happens, if its pins change.
    pub fn run(&mut self, ticks: u64, inputs: u64) -> Ran {
        if let Some(code) = self.exited {
            return Ran::Exited { code, ran: None };
        }
        let sent = writeln!(self.writer, "run {ticks} {inputs:x}");
        let mut pins = Vec::new();
        let mut ran = None;
        if sent.is_ok() {
            loop {
                let line = self.line();
                let mut words = line.split_whitespace();
                let number = |word: Option<&str>, radix| {
                    word.and_then(|w| u64::from_str_radix(w, radix).ok())
                };
                match words.next() {
                    Some("o") => {
                        let mut hex = || number(words.next(), 16).unwrap_or(0) as u32;
                        pins.push(Pins {
                            enabled: hex(),
                            value: hex(),
                            pulled: hex(),
                        });
                    }
                    Some("t") => {
                        if let Some(ticks) = number(words.next(), 10) {
                            return Ran::Stopped { ticks, pins };
                        }
                        break;
                    }
                    // Its last word: the program has ended, this far on.
                    Some("x") => {
                        ran = number(words.next(), 10)
                            .map(|ticks| (ticks, std::mem::take(&mut pins)));
                        break;
                    }
                    _ => break,
                }
            }
        }
        // The conversation is over: the machine has stopped for good. One
        // that said so is on its way out and is given a moment to go, so
        // that how it ended can be told; any other is stopped.
        let leaving = Instant::now();
        while ran.is_some() && leaving.elapsed() < Duration::from_secs(5) {
            if !matches!(self.child.try_wait(), Ok(None)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let _ = self.child.kill();
        let code = self.child.wait().ok().and_then(|status| status.code());
        self.exited = Some(code);
        Ran::Exited { code, ran }
    }

    /// Append to `text` whatever the machine has printed since the last
    /// time this was asked.
    pub fn read_console(&mut self, text: &mut Vec<u8>) {
        // The machine is stopped whenever this is asked, so nothing is
        // being written.
        self.console.read(text);
    }

    /// Type at the machine: these bytes arrive on its serial port, one at
    /// the end of each time slice from the next one on, for as long as the
    /// machine has room for them.
    pub fn type_bytes(&mut self, bytes: &[u8]) -> Result<()> {
        self.keys
            .write_all(bytes)
            .map_err(|e| failed(format!("could not type at the machine: {e}")))
    }

    /// The frame buffer as it is now: four bytes a pixel, red first. `None`
    /// if the machine has not made one.
    pub fn frame(&self) -> Result<Option<Vec<u8>>> {
        let path = self.dir.join("screen");
        match fs::read(&path) {
            Ok(pixels) => Ok(Some(pixels)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(failed(format!("{}: {e}", path.display()))),
        }
    }

    /// The last few lines Spike itself had to say, if any.
    pub fn complaints(&self) -> String {
        let text = fs::read_to_string(self.dir.join("log")).unwrap_or_default();
        let lines: Vec<&str> = text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .collect();
        lines[lines.len().saturating_sub(4)..].join("\n")
    }
}

impl Drop for Emulator {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_has_been_read_of_a_console_is_not_kept_on_disk() {
        let (dir, _lock) = private_dir().unwrap();
        let path = dir.join("console");
        // The machine's end: an ordinary file, written from the start on.
        let mut writer = File::create(&path).unwrap();
        let mut tail = Tail::open(&path).unwrap();
        let mut text = Vec::new();

        writer.write_all(b"first\n").unwrap();
        tail.read(&mut text);
        assert_eq!(text, b"first\n");
        assert_eq!(
            fs::metadata(&path).unwrap().len(),
            6,
            "a little is left lying"
        );

        // A lot of output: read in full, and then gone from the file.
        let lot: Vec<u8> = (0..CONSOLE_FILE_BYTES + 4096)
            .map(|i| b'a' + (i % 26) as u8)
            .collect();
        writer.write_all(&lot).unwrap();
        text.clear();
        tail.read(&mut text);
        assert_eq!(text, lot);
        assert_eq!(fs::metadata(&path).unwrap().len(), 0);

        // The writer goes on where it was, and nothing is lost or repeated.
        writer.write_all(b"after\n").unwrap();
        writer.write_all(b"more\n").unwrap();
        text.clear();
        tail.read(&mut text);
        assert_eq!(text, b"after\nmore\n");
        let meta = fs::metadata(&path).unwrap();
        assert_eq!(
            meta.len(),
            6 + lot.len() as u64 + 11,
            "as long as ever, by its length"
        );
        assert!(
            meta.blocks() * 512 < 65_536,
            "but nearly all of it a hole: {} blocks",
            meta.blocks()
        );
        tail.read(&mut text);
        assert_eq!(text, b"after\nmore\n", "nothing new, nothing read");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_users_spike_comes_before_ours_and_ours_before_any_other() {
        let (dir, _lock) = private_dir().unwrap();
        let program = |name: &str| {
            let at = dir.join(name);
            fs::create_dir_all(&at).unwrap();
            File::create(at.join("spike")).unwrap();
            at.join("spike")
        };
        let (own, bundled, other) = (program("own"), program("bundled"), program("other"));
        let path = std::env::join_paths([dir.join("empty"), dir.join("other")]).unwrap();
        let nowhere = std::env::join_paths([dir.join("empty")]).unwrap();
        let gone = dir.join("gone").join("spike");

        // Named by the user: that one, whatever else there is.
        assert_eq!(
            choose(Some(own.as_os_str()), Some(&bundled), &path).unwrap(),
            own
        );
        // Not named: the one that came with highball, before the PATH.
        assert_eq!(choose(None, Some(&bundled), &path).unwrap(), bundled);
        // None came with it, or it has gone since: the PATH.
        assert_eq!(choose(None, None, &path).unwrap(), other);
        assert_eq!(choose(None, Some(&gone), &path).unwrap(), other);

        // A name that is wrong is an error, not a reason to look elsewhere.
        let wrong = choose(Some(gone.as_os_str()), Some(&bundled), &path).unwrap_err();
        assert_eq!(wrong.code, "no_emulator");
        assert!(
            wrong.message.starts_with("HIGHBALL_SPIKE is set to"),
            "{}",
            wrong.message
        );
        // And with nothing anywhere, the message says what was looked for.
        let none = choose(None, None, &nowhere).unwrap_err();
        assert!(
            none.message
                .contains("built without the one in third-party/spike"),
            "{}",
            none.message
        );
        let none = choose(None, Some(&gone), &nowhere).unwrap_err();
        assert!(none.message.contains("is no longer at"), "{}", none.message);
        assert!(
            none.message.contains("HIGHBALL_SPIKE is not set"),
            "{}",
            none.message
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn checksums_tell_pictures_apart() {
        let mut picture = vec![0u8; 640 * 480 * 4];
        let black = checksum(&picture);
        assert_eq!(black, checksum(&picture));
        picture[640 * 240 * 4 + 1] = 1;
        assert_ne!(black, checksum(&picture));
        // Pieces that do not fill eight bytes count too.
        assert_ne!(checksum(&[1, 2, 3]), checksum(&[1, 2, 4]));
        assert_ne!(fnv(&[b"ab", b"c"]), fnv(&[b"a", b"bc"]));
    }

    /// A directory of this test's own, gone when the test is over.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Scratch {
            let dir =
                std::env::temp_dir().join(format!("highball-test-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Scratch(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn only_a_file_is_taken_for_a_spike() {
        // A directory of that name is easily come by: the source of Spike
        // is in one, and so is what is built of it.
        let scratch = Scratch::new("choose");
        let (source, bin) = (scratch.0.join("source"), scratch.0.join("bin"));
        let (directory, program) = (source.join("spike"), bin.join("spike"));
        fs::create_dir_all(&directory).unwrap();
        fs::create_dir(&bin).unwrap();
        File::create(&program).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        let path = std::env::join_paths([source, bin]).unwrap();

        // Named by the user, it is an error like any other wrong name.
        let e = choose(Some(directory.as_os_str()), Some(&program), &path).unwrap_err();
        assert_eq!(e.code, "no_emulator");
        // Come upon in the search, it is passed over: where the one built
        // with highball ought to be, and on the PATH, as a shell does.
        assert_eq!(choose(None, Some(&directory), &path).unwrap(), program);
    }

    #[test]
    fn a_plugin_is_taken_only_from_a_place_of_the_users_own() {
        let scratch = Scratch::new("cache");
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o7777;
        let chmod = |path: &Path, mode| {
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap()
        };

        // Made if it is not there, for this user alone.
        let cache = scratch.0.join("a").join("cache");
        own_dir(&cache).unwrap();
        assert_eq!(mode(&cache), 0o700);
        // One that others could write to no longer is; no more is changed.
        chmod(&cache, 0o777);
        own_dir(&cache).unwrap();
        assert_eq!(mode(&cache), 0o755);
        own_dir(&cache).unwrap();
        assert_eq!(mode(&cache), 0o755);

        // A plugin that anyone could have written is not one to load.
        let plugin = cache.join("bridge-0000000000000000.so");
        assert!(!own_file(&plugin));
        fs::write(&plugin, "not a plugin").unwrap();
        chmod(&plugin, 0o755);
        assert!(own_file(&plugin));
        chmod(&plugin, 0o775);
        assert!(!own_file(&plugin));
        chmod(&plugin, 0o757);
        assert!(!own_file(&plugin));
        // Nor one that is a link to somewhere else.
        let link = cache.join("bridge-1111111111111111.so");
        chmod(&plugin, 0o755);
        std::os::unix::fs::symlink(&plugin, &link).unwrap();
        assert!(!own_file(&link));

        // A directory of somebody else's is refused. (Root's, here; unless
        // this is root, who owns it all.)
        if user() != 0 {
            let e = own_dir(Path::new("/")).unwrap_err();
            assert!(
                e.message.contains("belongs to another user (number 0)"),
                "{}",
                e.message
            );
            assert!(e.message.contains("HIGHBALL_CACHE"), "{}", e.message);
        }
        // With no home to keep it in, it is still a place of the user's.
        assert!(format!("highball-cache-{}", user()).len() > "highball-cache-".len());
    }

    #[test]
    fn others_lose_only_the_right_to_write_where_plugins_are_kept() {
        let scratch = Scratch::new("rights");
        for (before, after) in [
            (0o775, 0o755),
            (0o757, 0o755),
            // What was closed to them is not opened on the way.
            (0o770, 0o750),
            // The mark on a directory that many share, as /tmp is, stays.
            (0o1777, 0o1755),
            // Nothing to take away.
            (0o711, 0o711),
        ] {
            let dir = scratch.0.join(format!("{before:o}"));
            fs::create_dir(&dir).unwrap();
            fs::set_permissions(&dir, fs::Permissions::from_mode(before)).unwrap();
            own_dir(&dir).unwrap();
            let mode = fs::metadata(&dir).unwrap().permissions().mode() & 0o7777;
            assert!(mode == after, "{before:o} became {mode:o}, not {after:o}");
        }
    }

    #[test]
    fn directories_that_dead_processes_left_are_swept_and_others_are_not() {
        let scratch = Scratch::new("sweep");
        let base = &scratch.0;
        let aged = |dir: &Path| {
            // Old enough to be judged.
            let then = std::time::SystemTime::now() - Duration::from_secs(60);
            File::open(dir).unwrap().set_modified(then).unwrap();
        };
        let make = |name: &str, lock: bool| {
            let dir = base.join(name);
            fs::create_dir(&dir).unwrap();
            fs::write(dir.join("screen"), [0u8; 64]).unwrap();
            let lock = lock.then(|| File::create(dir.join("lock")).unwrap());
            aged(&dir);
            (dir, lock)
        };
        // No process has this number: more than the kernel hands out.
        let nobody = 4_194_305;
        let me = std::process::id();

        // A machine's directory while the machine is there: locked.
        let (in_use, lock) = make(&format!("highball-{nobody}-0"), true);
        assert!(try_lock(lock.as_ref().unwrap()));
        // One whose machine is gone: the lock is free, whatever the number.
        let (left, gone) = make(&format!("highball-{me}-7"), true);
        drop(gone);
        // From before there were locks: by whether the process is there.
        let (old_dead, _) = make(&format!("highball-{nobody}-1"), false);
        let (old_alive, _) = make(&format!("highball-{me}-1"), false);
        // Too new to tell: its maker may not have got to the lock yet.
        let (new, _) = make(&format!("highball-{nobody}-2"), false);
        File::open(&new)
            .unwrap()
            .set_modified(std::time::SystemTime::now())
            .unwrap();
        // And things that are none of this module's business.
        let (other, _) = make("highball-cache-1000", false);
        let (unrelated, _) = make(&format!("highball-{nobody}-x"), false);
        let (more, _) = make(&format!("highball-{nobody}-3-4"), false);

        sweep(base);
        let there = |dir: &Path| dir.exists();
        assert!(there(&in_use), "in use");
        assert!(!there(&left), "its machine is gone");
        assert!(!there(&old_dead), "its process is gone");
        assert!(there(&old_alive), "its process is there");
        assert!(there(&new), "too new");
        assert!(there(&other) && there(&unrelated) && there(&more));

        // The lock is let go with the file: then that one goes too.
        drop(lock);
        aged(&in_use);
        let swept = before_long(|| {
            sweep(base);
            !there(&in_use)
        });
        assert!(swept);
    }

    /// Whether something comes true before long: tried until it does. A
    /// lock is let go with the file that it was taken on; but a process
    /// that is started from here has a copy of every file that is open
    /// here, locks and all, from the moment it is split off to the moment
    /// it has become what it is to be, and other tests start processes
    /// whenever they like.
    fn before_long(mut does: impl FnMut() -> bool) -> bool {
        let waiting = Instant::now();
        loop {
            if does() {
                return true;
            }
            if waiting.elapsed() > STARTUP {
                return false;
            }
            std::thread::yield_now();
        }
    }

    #[test]
    fn a_private_directory_is_locked_for_as_long_as_it_is_in_use() {
        let (dir, lock) = private_dir().unwrap();
        assert_eq!(
            fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        let again = File::open(dir.join("lock")).unwrap();
        assert!(!try_lock(&again), "held by whoever made it");
        drop(lock);
        assert!(
            before_long(|| try_lock(&again)),
            "and free when they are done"
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_name_that_is_taken_is_passed_over_for_a_private_directory() {
        // The names have the number of the process in them, and numbers come
        // round again; in a container a process has the same one every time.
        // So an earlier process can have left directories of these names.
        let (dir, _lock) = private_dir().unwrap();
        let dir = Scratch(dir);
        let name = dir.0.file_name().unwrap().to_str().unwrap();
        let (process, count) = name.rsplit_once('-').unwrap();
        let count: u64 = count.parse().unwrap();
        // A few of them, as other tests take names at the same time.
        let taken: Vec<Scratch> = (count + 1..count + 20)
            .map(|count| dir.0.with_file_name(format!("{process}-{count}")))
            .filter(|dir| fs::create_dir(dir).is_ok())
            .map(Scratch)
            .collect();

        let (new, _lock) = private_dir().unwrap();
        let new = Scratch(new);
        assert!(taken.iter().all(|taken| taken.0 != new.0));
    }
}
