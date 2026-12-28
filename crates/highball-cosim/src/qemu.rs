//! QEMU, with highball's bridge in it, as a Raspberry Pi.
//!
//! QEMU has the Pi: its processor, its interrupt controller, its serial
//! port, its display. What it lacks is a way to the outside for the pins of
//! the header, and a way to be run in step. Both are in one device of ours,
//! `highball-bridge` (`qemu/bridge.c`), which has to be built into the QEMU
//! that is used: `third-party/build-qemu.sh` does that, from the source in
//! `third-party/qemu`, when this crate is built. [`Emulator::run`] is the
//! other end of the conversation that device holds, and the top of
//! `bridge.c` says what is said.
//!
//! Which QEMU: the one `HIGHBALL_QEMU` names, if it is set; else the one
//! that was built into `target/qemu`.
//!
//! One of the Pi's four processors runs: see `bridge.c` for why. Linux is
//! told so with `maxcpus=1`.

use std::collections::VecDeque;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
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

const STARTUP: Duration = Duration::from_secs(30);
/// What is typed reaches the Pi's serial port at multiples of this much of
/// its own time, in nanoseconds: every tenth of a millisecond.
const KEYS_EVERY: u64 = 100_000;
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

/// A QEMU to run a Pi in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Qemu {
    pub binary: PathBuf,
}

/// Which QEMU to run: the one the user names, before the one built here.
fn choose(named: Option<&OsStr>, bundled: Option<&Path>) -> Result<PathBuf> {
    if let Some(named) = named {
        let named = PathBuf::from(named);
        if named.is_file() {
            return Ok(named);
        }
        // Said and wrong is not the same as not said: no falling back.
        return Err(Error::new(
            "no_emulator",
            format!(
                "HIGHBALL_QEMU is set to {}, which is not a file",
                named.display()
            ),
        ));
    }
    if let Some(bundled) = bundled.filter(|bundled| bundled.is_file()) {
        return Ok(bundled.to_path_buf());
    }
    Err(Error::new(
        "no_emulator",
        "a Raspberry Pi runs in QEMU, with a device of highball's built into it, and there is \
         none. It is built along with highball, unless that was not wanted or could not be done \
         (the build said so): third-party/build-qemu.sh builds it by hand, into target/qemu. Or \
         set HIGHBALL_QEMU to a qemu-system-aarch64 that has the device in it (see \
         docs/raspberry-pi.md)",
    ))
}

impl Qemu {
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

/// What a Pi's pins do: bit `n` is `GPIOn`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pins {
    /// Pins that are outputs.
    pub drives: u32,
    /// What the outputs drive.
    pub high: u32,
    /// The others, by which way they are pulled.
    pub up: u32,
    pub down: u32,
}

/// How a Pi came to be over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Over {
    /// It switched itself off.
    Off,
    /// It wants to start again.
    Reboot,
    /// QEMU went, for a reason of its own.
    Gone,
}

/// What came of letting a Pi run. Times are nanoseconds of its own clock,
/// from when it was started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ran {
    /// How far it got.
    pub time: u64,
    /// What its pins did on the way, each with its moment.
    pub changes: Vec<(u64, Pins)>,
    /// Whether that was the end of it.
    pub over: Option<Over>,
}

/// One running QEMU.
pub struct Emulator {
    child: Child,
    reader: BufReader<UnixStream>,
    writer: UnixStream,
    dir: PathBuf,
    /// Held for as long as `dir` is in use.
    _lock: File,
    console: Tail,
    /// Nanoseconds within which changes of the pins are told together.
    slice: u64,
    /// Where the machine's clock stands, and how many bytes its serial
    /// port will take.
    time: u64,
    room: usize,
    /// What has been typed and not yet taken.
    typed: VecDeque<u8>,
    /// What its pins had done by the time it first stopped, before running.
    first: Vec<(u64, Pins)>,
    over: Option<Over>,
}

impl Emulator {
    pub fn start(qemu: &Qemu, boot: &Boot) -> Result<Emulator> {
        let (dir, lock) = private_dir()?;
        match Emulator::start_in(qemu, boot, &dir, lock) {
            Ok(emulator) => Ok(emulator),
            Err(e) => {
                let _ = fs::remove_dir_all(&dir);
                Err(e)
            }
        }
    }

    fn start_in(qemu: &Qemu, boot: &Boot, dir: &Path, lock: File) -> Result<Emulator> {
        let io = |what: &Path, e: std::io::Error| failed(format!("{}: {e}", what.display()));
        let (socket, console, log) = (dir.join("pins"), dir.join("console"), dir.join("log"));
        let listener = UnixListener::bind(&socket).map_err(|e| io(&socket, e))?;
        listener.set_nonblocking(true).map_err(|e| io(&socket, e))?;
        // QEMU splits an option at commas, and takes two for one.
        let value = |path: &Path| -> Result<String> {
            let text = path.to_str().ok_or_else(|| {
                failed(format!(
                    "cannot use {}: its name is not text",
                    path.display()
                ))
            })?;
            Ok(text.replace(',', ",,"))
        };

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
            .arg(format!("file,id=hbcon,path={}", value(&console)?))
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
                    let ours = dir.join("pi.dtb");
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
            value(&socket)?,
            value(&dir.join("screen"))?
        ));
        let errors = File::create(&log).map_err(|e| io(&log, e))?;
        command
            .stdin(Stdio::null())
            .stdout(errors.try_clone().map_err(|e| io(&log, e))?)
            .stderr(errors)
            // Out of the way of a Ctrl+C meant for us.
            .process_group(0);
        let mut child = command
            .spawn()
            .map_err(|e| failed(format!("could not start {}: {e}", qemu.binary.display())))?;

        let said = |log: &Path| -> String {
            let text = fs::read_to_string(log).unwrap_or_default();
            let lines: Vec<&str> = text
                .lines()
                .filter(|line| !line.trim().is_empty() && !line.contains("has no peer"))
                .collect();
            let said = lines[lines.len().saturating_sub(6)..].join("\n");
            match said.contains("highball-bridge") && said.contains("not a valid device") {
                true => format!(
                    "{said}\nThis QEMU has not got highball's bridge in it: build one with \
                     third-party/build-qemu.sh (see docs/raspberry-pi.md)"
                ),
                false => said,
            }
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
                    "QEMU would not start ({status}):\n{}",
                    said(&log)
                )));
            }
            if started.elapsed() > STARTUP {
                let _ = child.kill();
                let _ = child.wait();
                return Err(failed(format!(
                    "QEMU did not get going within {} seconds:\n{}",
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
            slice: 0,
            time: 0,
            room: 0,
            typed: VecDeque::new(),
            first: Vec::new(),
            over: None,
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
                    "the bridge in QEMU said {hello:?}, which is not how it should begin: this \
                     QEMU and this highball are not of an age (build it again with \
                     third-party/build-qemu.sh)\n{}",
                    said(&log)
                )));
            }
        }
        // It stops once before it runs, with what its pins are to begin
        // with.
        let ran = emulator.wait();
        if ran.over.is_some() {
            return Err(failed(format!(
                "QEMU went before the Pi was started:\n{}",
                said(&log)
            )));
        }
        emulator.first = ran.changes;
        Ok(emulator)
    }

    /// The next line from the bridge, without its end; empty when the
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

    /// Hear the machine out, up to where it next stops or ends.
    fn wait(&mut self) -> Ran {
        let mut changes = Vec::new();
        loop {
            let line = self.line();
            let mut words = line.split_whitespace();
            let kind = words.next();
            let time = words.next().and_then(|word| word.parse::<u64>().ok());
            match (kind, time) {
                (Some("o"), Some(time)) => {
                    let mut hex =
                        || u32::from_str_radix(words.next().unwrap_or("0"), 16).unwrap_or(0);
                    changes.push((
                        time,
                        Pins {
                            drives: hex(),
                            high: hex(),
                            up: hex(),
                            down: hex(),
                        },
                    ));
                }
                (Some("t"), Some(time)) => {
                    self.time = time;
                    self.room = words.next().and_then(|n| n.parse().ok()).unwrap_or(0);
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
                // The conversation is over without a last word.
                _ => {
                    self.over = Some(Over::Gone);
                    break;
                }
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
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

    /// Let the machine run until its clock says `until`, the board holding
    /// `levels` on its pins (bit `n` is `GPIOn`) all the while. It stops
    /// sooner if its pins change: at the end of the slice of its time in
    /// which the first of them did.
    pub fn run(&mut self, until: u64, levels: u32) -> Ran {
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
        while self.time % KEYS_EVERY == 0 && self.room > 0 && !self.typed.is_empty() {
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
            let reply = self.line();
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
        // And while there is more of it, no further than the next beat.
        let until = match self.typed.is_empty() {
            true => until,
            false => until.min((self.time / KEYS_EVERY + 1) * KEYS_EVERY),
        };
        if writeln!(self.writer, "run {until} {levels:x}").is_err() {
            self.over = Some(Over::Gone);
        }
        self.wait()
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
    /// bytes a pixel, red first. `None` if it has no picture.
    pub fn frame(&mut self) -> Result<Option<(u32, u32, Vec<u8>)>> {
        if self.over.is_some() || writeln!(self.writer, "screen").is_err() {
            return Ok(None);
        }
        let reply = self.line();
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

    /// The last few lines QEMU itself had to say, if any.
    pub fn complaints(&self) -> String {
        let text = fs::read_to_string(self.dir.join("log")).unwrap_or_default();
        let lines: Vec<&str> = text
            .lines()
            .filter(|line| !line.trim().is_empty() && !line.contains("has no peer"))
            .collect();
        lines[lines.len().saturating_sub(4)..].join("\n")
    }
}

/// The number that is word `at` of a line.
fn number_after(line: &str, at: usize) -> Option<u32> {
    line.split_whitespace().nth(at)?.parse().ok()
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
}
