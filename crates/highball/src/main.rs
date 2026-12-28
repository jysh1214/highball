//! The `highball` command line.
//!
//! * `highball serve [PROJECT]`: one board, shown in the browser and open to
//!   scripts and agents at the same time.
//! * `highball check PROJECT`: load a project, let it settle, report what is
//!   wrong with it.
//! * `highball chip SPEC`: validate a chip spec and run its test vectors.

mod server;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use highball_core::Session;
use highball_core::chip::{ChipDef, parse_spec_toml};
use highball_core::project::Project;
use highball_cosim::Host;
use serde_json::json;

#[derive(Parser)]
#[command(name = "highball", version, about = "A breadboard hardware simulator")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Serve the browser UI and the command API for one board
    Serve {
        /// Project file to open; "Save" in the UI writes back to it
        project: Option<PathBuf>,
        /// Start an empty board if PROJECT does not exist yet; the file is
        /// created on the first save
        #[arg(long)]
        new: bool,
        /// Address to listen on
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        #[arg(long, short, default_value_t = 7878)]
        port: u16,
        /// Start with the clock stopped: time moves only on `step` / `settle`
        #[arg(long)]
        paused: bool,
        /// Serve the UI from this directory instead of the built-in copy
        #[arg(long, value_name = "DIR")]
        web_dir: Option<PathBuf>,
    },
    /// Load a project, let it settle, and report diagnostics
    Check {
        project: PathBuf,
        /// Print the diagnostics as JSON
        #[arg(long)]
        json: bool,
    },
    /// Validate a chip spec (TOML) and run its test vectors
    Chip { spec: PathBuf },
}

/// Read a project file into a fresh session.
fn open(path: &Path) -> Result<Session, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let project: Project =
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    Session::from_project(project).map_err(|e| format!("{}: {}", path.display(), e.message))
}

fn check(path: &Path, as_json: bool) -> Result<ExitCode, String> {
    // With its computers, as a server would have it: what one of them has
    // to say (no firmware, a file that is not there) is part of the answer.
    let mut host = Host::new(open(path)?);
    let beside = path.canonicalize().ok();
    host.set_dir(
        beside
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf),
    );
    let settled = host.execute(json!({ "cmd": "settle" }));
    let diagnostics = host
        .execute(json!({ "cmd": "diagnostics" }))
        .map_err(|e| e.message)?;
    let diagnostics = diagnostics.as_array().cloned().unwrap_or_default();
    let errors = diagnostics
        .iter()
        .filter(|d| d["severity"] == "error")
        .count();

    if as_json {
        let report = json!({
            "settled": settled.is_ok(),
            "time": highball_core::time::format_time(host.session().sim().time()),
            "diagnostics": diagnostics,
        });
        println!("{report:#}");
    } else {
        for diagnostic in &diagnostics {
            let severity = match diagnostic["severity"].as_str() {
                Some("info") => "note",
                Some(other) => other,
                None => "note",
            };
            let (message, code) = (&diagnostic["message"], &diagnostic["code"]);
            println!(
                "{severity}: {} [{}]",
                message.as_str().unwrap_or_default(),
                code.as_str().unwrap_or_default()
            );
        }
        if let Err(e) = &settled {
            println!("warning: {} [{}]", e.message, e.code);
        }
        let parts = host.session().project().parts.len();
        println!(
            "{}: {parts} parts, {} diagnostics, {errors} errors",
            path.display(),
            diagnostics.len()
        );
    }
    Ok(if errors == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

fn chip(path: &Path) -> Result<ExitCode, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let def = parse_spec_toml(&text)
        .and_then(ChipDef::compile)
        .map_err(|e| e.message)?;
    let def = std::sync::Arc::new(def);
    println!(
        "{} ({}, {} pins)",
        def.name, def.spec.package, def.pin_count
    );
    for (i, role) in def.roles.iter().enumerate() {
        let role = serde_json::to_value(role).unwrap_or_default();
        println!(
            "  {:>2}  {:<8} {}",
            i + 1,
            def.pin_name(i),
            role.as_str().unwrap_or("")
        );
    }
    let failures = def.run_tests();
    for failure in &failures {
        println!("FAIL {failure}");
    }
    let checks = def.test_count();
    if checks == 0 {
        println!("warning: no test vectors, so nothing checked that the spec behaves as intended");
    } else {
        println!("{checks} test vectors, {} failed checks", failures.len());
    }
    Ok(if failures.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let outcome = match cli.command {
        Command::Serve {
            project,
            new,
            host,
            port,
            paused,
            web_dir,
        } => server::serve(server::Options {
            project,
            create: new,
            host,
            port,
            paused,
            web_dir,
        })
        .map(|()| ExitCode::SUCCESS),
        Command::Check { project, json } => check(&project, json),
        Command::Chip { spec } => chip(&spec),
    };
    outcome.unwrap_or_else(|message| {
        eprintln!("highball: {message}");
        ExitCode::FAILURE
    })
}
