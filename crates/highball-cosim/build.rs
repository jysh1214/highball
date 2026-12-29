//! Builds the three simulators that come with highball, in `third-party/`,
//! so that computers run with nothing else to install: Spike, for the
//! computer module, QEMU, for the Raspberry Pi, and Espressif's QEMU, for
//! the ESP32.
//!
//! Spike is built once, into `target/spike`, and found there again by every
//! later build, whatever the profile. Three things are up to the user:
//!
//! * `HIGHBALL_BUILD_SPIKE=0` (when building) leaves it out. Computers
//!   then run only on a Spike of the user's own.
//! * `HIGHBALL_SPIKE=/path/to/spike` (when running) names that Spike, and
//!   is preferred to the one built here even when both are there.
//! * With neither, and no Spike built here, `spike` on the `PATH` is used.
//!
//! QEMU likewise, into `target/qemu`, by `third-party/build-qemu.sh`:
//!
//! * `HIGHBALL_BUILD_QEMU=0` (when building) leaves it out.
//! * `HIGHBALL_QEMU=/path/to/qemu-system-aarch64` (when running) names one
//!   of the user's own, which has to have highball's bridge in it.
//!
//! And Espressif's QEMU, into `target/qemu-esp32`, by
//! `third-party/build-qemu-esp32.sh`:
//!
//! * `HIGHBALL_BUILD_QEMU_ESP32=0` (when building) leaves it out.
//! * `HIGHBALL_QEMU_ESP32=/path/to/qemu-system-xtensa` (when running) names
//!   one of the user's own, which has to have highball's bridge and its
//!   patches in it.
//!
//! With one difference. A QEMU wants more than Spike does to be built
//! (ninja, python, the headers of two libraries), and only a Raspberry Pi
//! needs the one and only an ESP32 the other: so where one of them cannot
//! be built, that is a warning, and the rest is built all the same. The
//! computer that runs in it then says, on the board, what it lacks. And
//! the warning is gone when somebody has built it by hand since.
//!
//! Where the source is not there to build (this crate on its own, away
//! from the repository), nothing is built and nothing is said.

use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

/// One of the two QEMUs, each of them built by a script of its own in
/// `third-party/`: what it is built from, where it goes, and who needs it.
struct Qemu {
    /// What runs in it, the way the warning says it.
    runs: &'static str,
    /// What the variables call it: `HIGHBALL_BUILD_<this>=0` leaves it out,
    /// `HIGHBALL_BUNDLED_<this>` is where it is, and `HIGHBALL_<this>_BY_HAND`
    /// the command that puts it there.
    variable: &'static str,
    /// In `third-party/`: the script that builds it, and the file that
    /// names the source it is built from.
    script: &'static str,
    version: &'static str,
    /// The directory of its source in `third-party/`, and by the same name
    /// the one in `target/` that it is built into.
    place: &'static str,
    /// What highball adds to it, in this crate: a file, or a directory
    /// with nothing else in it.
    ours: &'static str,
    program: &'static str,
    /// What building it takes, and where more is said about leaving it out.
    takes: &'static str,
    more: &'static str,
}

const PI: Qemu = Qemu {
    runs: "a Raspberry Pi",
    variable: "QEMU",
    script: "build-qemu.sh",
    version: "QEMU_VERSION",
    place: "qemu",
    ours: "qemu/bridge.c",
    program: "qemu-system-aarch64",
    takes: "a C compiler, ninja, python3 (3.12 or newer, with its venv module: python3-venv on \
            Debian and Ubuntu), pkg-config and the headers of glib and pixman",
    more: "docs/raspberry-pi.md",
};

const ESP32: Qemu = Qemu {
    runs: "an ESP32",
    variable: "QEMU_ESP32",
    script: "build-qemu-esp32.sh",
    version: "QEMU_ESP32_VERSION",
    place: "qemu-esp32",
    // The bridge, and the patches beside it.
    ours: "qemu/esp32",
    program: "qemu-system-xtensa",
    takes: "a C compiler, ninja, python3 (3.8 or newer, with its venv module: python3-venv on \
            Debian and Ubuntu), pkg-config, patch and the headers of glib and libgcrypt",
    more: "docs/esp32.md",
};

fn main() {
    let began = SystemTime::now();
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=HIGHBALL_BUILD_SPIKE");
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets it"));
    // One place for every profile: OUT_DIR is target/<profile>/build/<crate>/out.
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("cargo sets it"));
    let target = out.ancestors().nth(4).unwrap_or(&out);
    for which in [&PI, &ESP32] {
        qemu(which, &manifest, target, began);
    }
    let source = manifest.join("../../third-party/spike");
    if !wanted("HIGHBALL_BUILD_SPIKE") || !source.join("configure").is_file() {
        return;
    }
    let source = source.canonicalize().unwrap_or(source);
    // Any change to the source builds it again.
    println!("cargo:rerun-if-changed={}", source.display());
    match build(&source) {
        Ok(spike) => println!("cargo:rustc-env=HIGHBALL_BUNDLED_SPIKE={}", spike.display()),
        Err(why) => {
            eprintln!(
                "\nCould not build the Spike in third-party/spike: {why}\n\n\
                 It takes make and a C++ compiler. highball can also be built without it:\n\
                 \n    HIGHBALL_BUILD_SPIKE=0 cargo build\n\n\
                 Computers on the board then need a Spike of your own, named by HIGHBALL_SPIKE\n\
                 or on the PATH; everything else works as it is. See docs/computers.md.\n"
            );
            std::process::exit(1);
        }
    }
}

/// The QEMU that a Raspberry Pi runs in, or the one that an ESP32 does:
/// built here if it can be, and where it is (or would be), and how to build
/// it there by hand, passed on either way. `began` is when this run of
/// cargo's did.
fn qemu(which: &Qemu, manifest: &Path, target: &Path, began: SystemTime) {
    let third = manifest.join("../../third-party");
    let (script, version) = (third.join(which.script), third.join(which.version));
    let ours = manifest.join(which.ours);
    let leave_out = format!("HIGHBALL_BUILD_{}", which.variable);
    println!("cargo:rerun-if-env-changed={leave_out}");
    // What it is built from, as far as it changes: the source that is in
    // third-party/ is named in the file that says which it is. (Not the
    // source itself: that is ten thousand files to look at on every build,
    // or sixty thousand.)
    for input in [&script, &version, &ours] {
        println!("cargo:rerun-if-changed={}", input.display());
    }
    if !script.is_file() {
        return;
    }
    let out = target.join(which.place);
    let program = out.join("bin").join(which.program);
    // Also when it is not built here: its script in third-party/, run by
    // hand, puts it in the same place.
    println!(
        "cargo:rustc-env=HIGHBALL_BUNDLED_{}={}",
        which.variable,
        program.display()
    );
    // Its script puts it into the target/ of the tree that it is in, unless
    // it is told otherwise; and that need not be cargo's. Nor can QEMU be
    // built just anywhere: it takes no directory with a space or a colon in
    // its path, and stumbles over quotes and the like. By hand that can be
    // done in another. (Where a link leads to counts as well.)
    let work = target.join(format!("{}-build", which.place));
    let real = target.canonicalize().unwrap_or(target.to_path_buf());
    let own = third.join("../target").canonicalize();
    let own = own.is_ok_and(|own| own == real);
    let plain = is_plain(&work) && is_plain(&real);
    let script_by_hand = format!("sh third-party/{}", which.script);
    let work_by_hand = match plain {
        true => work.display().to_string(),
        false => r#""$(mktemp -d)""#.to_string(),
    };
    let by_hand = match (own, plain) {
        (true, true) => script_by_hand,
        (true, false) => format!("{script_by_hand} {work_by_hand}"),
        (false, _) => format!("{script_by_hand} {work_by_hand} {}", quoted(&out)),
    };
    println!(
        "cargo:rustc-env=HIGHBALL_{}_BY_HAND={by_hand}",
        which.variable
    );
    if !wanted(&leave_out) || !third.join(which.place).join("configure").is_file() {
        return;
    }
    let built = build_qemu(&script, &work, &out);
    // Whatever becomes of it outside cargo is looked at again: somebody
    // builds it by hand, or takes it away. (The directory, which is there
    // also when the program is not: a file that is missing would have this
    // run, and the crate compiled, at every build.)
    let place = out.join("bin");
    println!("cargo:rerun-if-changed={}", place.display());
    if fs::create_dir_all(&place).is_ok() {
        not_news(&place, began);
    }
    if let Err(why) = built {
        let first = why.lines().find(|line| !line.trim().is_empty());
        for line in [
            format!(
                "QEMU, which {} on the board runs in, was not built:",
                which.runs
            ),
            first.unwrap_or("its build failed").trim().to_string(),
            format!("It takes {}.", which.takes),
            format!(
                "Only {} needs it: everything else is built and works as it is. To build it later: {by_hand}",
                which.runs
            ),
            format!(
                "To leave it out and hear no more of it: {leave_out}=0 (see {}).",
                which.more
            ),
        ] {
            println!("cargo:warning={line}");
        }
        let rest: Vec<&str> = why.lines().skip(1).collect();
        if !rest.is_empty() {
            eprintln!("{}", rest.join("\n"));
        }
    }
}

/// Whether a path has nothing in it that means something to a shell.
fn is_plain(path: &Path) -> bool {
    let plain = |c: char| c.is_alphanumeric() || "/._-+=@%,".contains(c);
    path.to_string_lossy().chars().all(plain)
}

/// A path as a shell takes it for one word.
fn quoted(path: &Path) -> String {
    let word = path.display().to_string();
    match is_plain(path) {
        true => word,
        false => format!("'{}'", word.replace('\'', r"'\''")),
    }
}

/// Have what a run that began at `began` has done to the files in `place`
/// look older than that run, by their times, which is what cargo goes by:
/// or it would be a reason for the next one, and that for nothing.
fn not_news(place: &Path, began: SystemTime) {
    let Some(before) = began.checked_sub(Duration::from_secs(10)) else {
        return;
    };
    let entries = fs::read_dir(place).into_iter().flatten().flatten();
    let files = entries.map(|entry| entry.path());
    for path in files.chain([place.to_path_buf()]) {
        let Ok(file) = File::open(&path) else {
            continue;
        };
        let time = file.metadata().and_then(|meta| meta.modified());
        if time.is_ok_and(|time| time > before) {
            let _ = file.set_modified(before);
        }
    }
}

/// Run the script that builds QEMU, which does only what is still to do.
fn build_qemu(script: &Path, work: &Path, out: &Path) -> Result<(), String> {
    let io = |what: &Path, e: std::io::Error| format!("{}: {e}", what.display());
    // One build at a time, as with Spike below: a debug build and a release
    // build share this place.
    fs::create_dir_all(out).map_err(|e| io(out, e))?;
    let lock = out.join("lock");
    let held = File::create(&lock).map_err(|e| io(&lock, e))?;
    // SAFETY: the descriptor is open for as long as `held` is, which is to
    // the end of this function.
    if unsafe { libc::flock(held.as_raw_fd(), libc::LOCK_EX) } != 0 {
        return Err(io(&lock, std::io::Error::last_os_error()));
    }
    let mut build = Command::new("sh");
    build.arg(script).arg(work).arg(out).stdin(Stdio::null());
    // As many jobs at a time as cargo itself was told to run.
    if let Ok(jobs) = env::var("NUM_JOBS") {
        build.env("HIGHBALL_JOBS", jobs);
    }
    let output = build
        .output()
        .map_err(|e| format!("{} could not be run: {e}", script.display()))?;
    if output.status.success() {
        return Ok(());
    }
    // What the script had to say for itself, which begins with the reason.
    let said = String::from_utf8_lossy(&output.stderr).trim().to_string();
    Err(match said.is_empty() {
        true => format!("{} failed ({})", script.display(), output.status),
        false => said,
    })
}

/// Whether the user has not said no, with the variable of this name.
fn wanted(variable: &str) -> bool {
    let said = env::var(variable).unwrap_or_default();
    !matches!(
        said.trim().to_ascii_lowercase().as_str(),
        "0" | "no" | "false" | "off"
    )
}

/// What the source looks like right now, in a number: the name, size and
/// time of every file in it. Cheap, and enough to tell that it has changed.
fn fingerprint(dir: &Path) -> u64 {
    fn mix(hash: &mut u64, bytes: &[u8]) {
        for &byte in bytes.iter().chain(&[0xff]) {
            *hash = (*hash ^ byte as u64).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    fn walk(dir: &Path, hash: &mut u64) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        let mut paths: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
        paths.sort();
        for path in paths {
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            mix(hash, path.as_os_str().as_encoded_bytes());
            if meta.is_dir() {
                walk(&path, hash);
                continue;
            }
            mix(hash, &meta.len().to_le_bytes());
            let modified = meta
                .modified()
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok());
            mix(
                hash,
                &modified.map_or(0, |since| since.as_nanos()).to_le_bytes(),
            );
        }
    }
    let mut hash = 0xcbf2_9ce4_8422_2325;
    walk(dir, &mut hash);
    hash
}

/// Run one step of the build, its output going to the log; if it fails,
/// say which step and show the end of what it printed.
fn run(command: &mut Command, what: &str, log: &Path) -> Result<(), String> {
    let output = OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .map_err(|e| format!("{}: {e}", log.display()))?;
    let errors = output.try_clone().map_err(|e| e.to_string())?;
    let status = command
        .stdin(Stdio::null())
        .stdout(output)
        .stderr(errors)
        .status();
    match status {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => {
            let text = fs::read_to_string(log).unwrap_or_default();
            let lines: Vec<&str> = text.lines().collect();
            let tail = lines[lines.len().saturating_sub(15)..].join("\n    ");
            Err(format!(
                "{what} failed ({status}). The end of {}:\n\n    {tail}",
                log.display()
            ))
        }
        Err(e) => Err(format!("{what} could not be run: {e}")),
    }
}

/// Is there a program of this name on the `PATH`?
fn on_path(program: &str) -> bool {
    let path = env::var_os("PATH").unwrap_or_default();
    env::split_paths(&path).any(|dir| dir.join(program).is_file())
}

/// Build and install Spike, unless that was done for this very source;
/// returns where the `spike` program is.
fn build(source: &Path) -> Result<PathBuf, String> {
    // One place for every profile: OUT_DIR is target/<profile>/build/<crate>/out.
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("cargo sets it"));
    let root = out.ancestors().nth(4).unwrap_or(&out).join("spike");
    let (prefix, work) = (root.join("install"), root.join("build"));
    let (stamp, log) = (root.join("built"), root.join("build.log"));
    let spike = prefix.join("bin").join("spike");
    let key = format!("{:016x}", fingerprint(source));
    let io = |what: &Path, e: std::io::Error| format!("{}: {e}", what.display());

    // One build at a time. Cargo keeps two builds of one profile apart, not
    // a debug build and a release build (`cargo test` in one terminal, `uv
    // sync` in another), and those share this place: each would take the
    // other's work apart. Whoever comes second waits here, and then finds
    // it built. The lock goes when this process does, however it ends.
    fs::create_dir_all(&root).map_err(|e| io(&root, e))?;
    let lock = root.join("lock");
    let held = File::create(&lock).map_err(|e| io(&lock, e))?;
    // SAFETY: the descriptor is open for as long as `held` is, which is to
    // the end of this function.
    if unsafe { libc::flock(held.as_raw_fd(), libc::LOCK_EX) } != 0 {
        return Err(io(&lock, std::io::Error::last_os_error()));
    }

    if spike.is_file() && fs::read_to_string(&stamp).is_ok_and(|built| built.trim() == key) {
        return Ok(spike);
    }
    for stale in [&prefix, &work] {
        if stale.exists() {
            fs::remove_dir_all(stale).map_err(|e| io(stale, e))?;
        }
    }
    let _ = fs::remove_file(&stamp);
    fs::create_dir_all(&work).map_err(|e| io(&work, e))?;
    File::create(&log)
        .and_then(|mut file| {
            writeln!(
                file,
                "Building {} into {}",
                source.display(),
                prefix.display()
            )
        })
        .map_err(|e| io(&log, e))?;

    let mut configure = Command::new(source.join("configure"));
    configure
        .current_dir(&work)
        .arg(format!("--prefix={}", prefix.display()))
        // Spike's own flags come first and these last, so these win: no
        // debug information (it makes for gigabytes), and a warning from a
        // compiler newer than Spike knows is not an error.
        .arg("CFLAGS=-g0 -Wno-error")
        .arg("CXXFLAGS=-g0 -Wno-error");
    if !on_path("dtc") {
        // Spike wants the device tree compiler to be there, to make a
        // device tree of its own when it is given none. highball always
        // gives it one, so its absence is no reason not to build.
        configure.arg("DTC=/bin/true");
    }
    run(&mut configure, "configure", &log)?;

    let mut make = Command::new("make");
    make.current_dir(&work);
    // Share cargo's job tokens with make where cargo offers them, so that
    // the two together use the processors once, not twice.
    match env::var("CARGO_MAKEFLAGS") {
        Ok(flags) if !flags.is_empty() => {
            make.env("MAKEFLAGS", flags);
        }
        _ => {
            make.arg(format!(
                "-j{}",
                env::var("NUM_JOBS").unwrap_or_else(|_| "1".into())
            ));
        }
    }
    run(&mut make, "make", &log)?;
    run(
        Command::new("make").current_dir(&work).arg("install"),
        "make install",
        &log,
    )?;
    if !spike.is_file() {
        return Err(format!("the build left no {}", spike.display()));
    }
    // The objects are a few hundred megabytes that nothing needs again.
    let _ = fs::remove_dir_all(&work);
    fs::write(&stamp, &key).map_err(|e| io(&stamp, e))?;
    Ok(spike)
}
