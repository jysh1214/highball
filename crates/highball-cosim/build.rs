//! Builds the Spike that comes with highball, in `third-party/spike`, so
//! that computers run with nothing else to install.
//!
//! It is built once, into `target/spike`, and found there again by every
//! later build, whatever the profile. Three things are up to the user:
//!
//! * `HIGHBALL_BUILD_SPIKE=0` (when building) leaves it out. Computers
//!   then run only on a Spike of the user's own.
//! * `HIGHBALL_SPIKE=/path/to/spike` (when running) names that Spike, and
//!   is preferred to the one built here even when both are there.
//! * With neither, and no Spike built here, `spike` on the `PATH` is used.
//!
//! Where the source is not there to build (this crate on its own, away
//! from the repository), nothing is built and nothing is said.

use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=HIGHBALL_BUILD_SPIKE");
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets it"));
    let source = manifest.join("../../third-party/spike");
    if !wanted() || !source.join("configure").is_file() {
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

/// Whether the user has not said no.
fn wanted() -> bool {
    let said = env::var("HIGHBALL_BUILD_SPIKE").unwrap_or_default();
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
