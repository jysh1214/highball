//! The session: a project, its running simulation, and the command protocol
//! that every front end speaks.
//!
//! A command is a JSON object with a `"cmd"` field; the reply is
//! `{"ok": true, "result": …}` or `{"ok": false, "error": {"code", "message"}}`.
//! `{"cmd": "help"}` lists every command. The browser UI, the Python package
//! and plain `curl` all go through [`Session::execute`], so none of them can
//! do something the others cannot.
//!
//! Edits are transactional: a command is applied to a copy of the project,
//! the copy is checked against the physical rules, and only then does it
//! replace the current project (and become an undo step). A rejected command
//! changes nothing.

use std::sync::Arc;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value as Json, json};

use crate::board::{self, BoardKind, Hole, Rail, Strip};
use crate::chip::{ChipDef, ChipSpec, Library, parse_spec_toml};
use crate::error::{Result, bail, err};
use crate::logic::{Signal, Value};
use crate::netlist::{NetId, Netlist, SEGMENTS};
use crate::pcb;
use crate::project::{
    COMPUTER_PINS, ComputerKind, ESP32_LABELS, ESP32_PINS, Firmware, KINDS, LED_COLORS, Occupancy,
    PI_PINS, Part, PartSpec, Placed, Project, SCREEN_PINS, SCREEN_SIZE, WIRE_COLORS,
};
use crate::sim::{DriverKind, Sim};
use crate::time::{Dur, MS, Time, format_time, parse_frequency, period_of_hz};
use crate::vcd;

const HISTORY_LIMIT: usize = 200;
/// Events a single `step` or `settle` may process unless told otherwise.
pub const DEFAULT_MAX_EVENTS: u64 = 5_000_000;
/// How long `settle` waits, in simulated time, unless told otherwise.
pub const DEFAULT_SETTLE: Time = MS;

/// Every command with a one-line description, for `help`.
const COMMANDS: &[(&str, &str)] = &[
    ("help", "List the commands."),
    (
        "state",
        "Everything at once: parts with pin levels, nets, drivers, probes, diagnostics, time.",
    ),
    (
        "layout",
        "Static board geometry: every hole with its position and strip.",
    ),
    (
        "library",
        "Available chips (built-in and custom) with their pins, plus part kinds and colors.",
    ),
    (
        "netlist",
        "Nets with the pins on them. Args: all (bool, include empty strips).",
    ),
    (
        "diagnostics",
        "Problems with the circuit as it stands: shorts, contention, floating inputs, ...",
    ),
    (
        "pcb",
        "A printed circuit board laid out from the circuit: board size, parts with their pads, tracks, vias, and what could not be routed.",
    ),
    (
        "read",
        "Level on a net. Args: target (hole \"A5\", rail \"T+\", or pin \"U1.3\" / \"U1.1Y\"), or targets (list).",
    ),
    (
        "new",
        "Start an empty project. Args: board (\"half\" or \"full\").",
    ),
    (
        "load",
        "Replace the project. Args: project (object, as returned by save).",
    ),
    (
        "save",
        "Return the project, as an object (\"project\") and as the text of a file (\"text\").",
    ),
    (
        "place",
        "Add a part. Args: kind plus its fields, optional id, dry_run. Kinds: power {vcc, gnd}, chip {chip, at}, computer {at, firmware}, raspberry_pi {at, firmware}, esp32 {at, firmware}, screen {at}, resistor {a, b, ohms}, led {anode, cathode, color}, seven_segment {at, color}, button {a, b}, switch {a, b}, wire {from, to, color}. A chip name works as kind: {kind: \"74HC00\", at: \"F10\"}. With dry_run: true the placement is only checked.",
    ),
    (
        "update",
        "Move a part or change its parameters. Args: id plus the fields to change, dry_run.",
    ),
    ("remove", "Remove parts. Args: id, or ids (list)."),
    (
        "connect",
        "Add a wire between two nets, choosing free holes (one under the board of an ESP32 only where a strip has no other). Args: a, b (hole, rail or pin), color, dry_run.",
    ),
    ("undo", "Undo the last edit."),
    ("redo", "Redo the last undone edit."),
    (
        "define_chip",
        "Add a custom chip from a spec; its test vectors must pass. Args: spec (object) or toml (string).",
    ),
    (
        "flash",
        "Say what a computer runs, by file name: its firmware. Args: id, elf (a bare-metal program, or the computer module's boot firmware), and for an operating system kernel, initrd, bootargs; a Raspberry Pi starts in the kernel itself and also takes dtb (its device tree) and sd (an SD card image); an ESP32 takes either elf (a program with nothing under it) or image (the image of its flash, as ESP-IDF, Arduino or MicroPython make it), and none of the others. With only an id the computer is wiped.",
    ),
    (
        "drive",
        "Clip a strong signal onto a net. Args: target, value (0, 1, or null / \"z\" to let go).",
    ),
    (
        "clock",
        "Clip a square wave onto a net. Args: target, period (\"1us\") or freq (\"1MHz\"), duty (0-1).",
    ),
    (
        "press",
        "Hold a button down, or close a switch. Args: id, button (for an ESP32, which has two on its board: \"en\" or \"boot\").",
    ),
    (
        "release",
        "Let a button go, or open a switch. Args: id, button (for an ESP32: \"en\" or \"boot\").",
    ),
    (
        "set_switch",
        "Open or close a button or switch. Args: id, closed (bool), button (for an ESP32: \"en\" or \"boot\").",
    ),
    (
        "step",
        "Advance simulated time. Args: duration (\"20ns\"; a bare number is ns), max_events.",
    ),
    (
        "settle",
        "Advance until no chip output is still changing. Args: max (\"1ms\"), max_events.",
    ),
    (
        "reset",
        "Back to time zero: chips forget, drivers are removed, traces are cleared.",
    ),
    ("watch", "Record a net over time. Args: target, name."),
    ("unwatch", "Stop recording. Args: name."),
    (
        "trace",
        "Recorded changes of every watched net. Args: format (\"json\" or \"vcd\").",
    ),
];

pub struct Session {
    project: Project,
    library: Library,
    occupancy: Occupancy,
    sim: Sim,
    undo: Vec<Project>,
    redo: Vec<Project>,
    version: u64,
    /// The last circuit board laid out, and what it was laid out from.
    pcb_cache: Option<(pcb::Input, pcb::Layout)>,
}

impl Default for Session {
    fn default() -> Self {
        Session::new(BoardKind::default())
    }
}

/// One end of a `connect`.
struct Endpoint {
    text: String,
    strip: Strip,
    /// The very hole that was asked for, when the end was given as a hole.
    exact: Option<Hole>,
    /// Where the thing being connected is, to keep the wire short.
    anchor: Option<Hole>,
}

fn signal_json(signal: Signal) -> (String, &'static str, String) {
    (
        signal.level().to_string(),
        signal.strength.name(),
        signal.code().to_string(),
    )
}

/// Wrap a result in the reply envelope.
pub fn envelope(reply: Result<Json>) -> Json {
    match reply {
        Ok(result) => json!({ "ok": true, "result": result }),
        Err(e) => json!({ "ok": false, "error": { "code": e.code, "message": e.message } }),
    }
}

fn parse<T: DeserializeOwned>(cmd: &str, args: Map<String, Json>) -> Result<T> {
    serde_json::from_value(Json::Object(args)).map_err(|e| err!("bad_request", "{cmd}: {e}"))
}

fn take_bool(args: &mut Map<String, Json>, key: &str) -> Result<bool> {
    match args.remove(key) {
        None => Ok(false),
        Some(Json::Bool(flag)) => Ok(flag),
        Some(other) => bail!(
            "bad_request",
            "\"{key}\" must be true or false, not {other}"
        ),
    }
}

fn take_string(args: &mut Map<String, Json>, key: &str) -> Result<Option<String>> {
    match args.remove(key) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::String(text)) => Ok(Some(text)),
        Some(other) => bail!("bad_request", "\"{key}\" must be a string, not {other}"),
    }
}

/// `0`, `1`, `true`, `false`, `"high"`… give a level; `null` or `"z"` means
/// "stop driving".
fn parse_level(value: &Json) -> Result<Option<Value>> {
    let level = match value {
        Json::Null => None,
        Json::Bool(high) => Some(Value::from_bool(*high)),
        Json::Number(n) if n.as_u64() == Some(0) => Some(Value::Zero),
        Json::Number(n) if n.as_u64() == Some(1) => Some(Value::One),
        Json::String(text) => match text.trim().to_ascii_lowercase().as_str() {
            "0" | "low" | "l" => Some(Value::Zero),
            "1" | "high" | "h" => Some(Value::One),
            "z" => None,
            _ => bail!(
                "bad_value",
                "cannot drive {text:?}: use 0, 1, or null / \"z\" to let go"
            ),
        },
        other => bail!(
            "bad_value",
            "cannot drive {other}: use 0, 1, or null / \"z\" to let go"
        ),
    };
    Ok(level)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoArgs {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BoardArgs {
    #[serde(default)]
    board: BoardKind,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LoadArgs {
    project: Project,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NetlistArgs {
    #[serde(default)]
    all: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadArgs {
    #[serde(default)]
    target: Option<String>,
    #[serde(default)]
    targets: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RemoveArgs {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    ids: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConnectArgs {
    a: String,
    b: String,
    #[serde(default)]
    color: Option<String>,
    #[serde(default)]
    dry_run: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DefineChipArgs {
    #[serde(default)]
    spec: Option<ChipSpec>,
    #[serde(default)]
    toml: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FlashArgs {
    id: String,
    #[serde(default)]
    elf: String,
    #[serde(default)]
    kernel: String,
    #[serde(default)]
    dtb: String,
    #[serde(default)]
    initrd: String,
    #[serde(default)]
    bootargs: String,
    #[serde(default)]
    sd: String,
    #[serde(default)]
    image: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DriveArgs {
    target: String,
    value: Json,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClockArgs {
    target: String,
    #[serde(default)]
    period: Option<Dur>,
    #[serde(default)]
    freq: Option<Json>,
    #[serde(default)]
    duty: Option<f64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ButtonArgs {
    id: String,
    #[serde(default)]
    button: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SwitchArgs {
    id: String,
    closed: bool,
    #[serde(default)]
    button: Option<String>,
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
struct WatchArgs {
    target: String,
    #[serde(default)]
    name: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NameArgs {
    name: String,
}

#[derive(Deserialize, Default, PartialEq)]
#[serde(rename_all = "snake_case")]
enum TraceFormat {
    #[default]
    Json,
    Vcd,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TraceArgs {
    #[serde(default)]
    format: TraceFormat,
}

impl Session {
    pub fn new(board: BoardKind) -> Session {
        Session::from_project(Project::new(board)).expect("an empty project is always valid")
    }

    /// Open a project. Fails if it breaks a rule (see [`Project::validate`]).
    pub fn from_project(project: Project) -> Result<Session> {
        let library = Library::from_specs(&project.chips)?;
        let occupancy = project.validate(&library)?;
        let sim = Sim::new(Netlist::compile(&project, &library)?);
        Ok(Session {
            project,
            library,
            occupancy,
            sim,
            undo: Vec::new(),
            redo: Vec::new(),
            version: 0,
            pcb_cache: None,
        })
    }

    pub fn project(&self) -> &Project {
        &self.project
    }

    pub fn sim(&self) -> &Sim {
        &self.sim
    }

    pub fn sim_mut(&mut self) -> &mut Sim {
        &mut self.sim
    }

    pub fn library(&self) -> &Library {
        &self.library
    }

    /// Bumped by every change to the project.
    pub fn version(&self) -> u64 {
        self.version
    }

    // ------------------------------------------------------------ editing

    /// Apply `change` to a copy of the project and commit it if the result
    /// is a valid board. With `dry_run` the copy is checked and then thrown
    /// away: the caller learns what would happen, and nothing does.
    ///
    /// `subject` names the part the edit is about, so that a collision is
    /// reported as that part's problem.
    fn edit<T>(
        &mut self,
        dry_run: bool,
        subject: Option<&str>,
        change: impl FnOnce(&mut Project, &Library) -> Result<T>,
    ) -> Result<T> {
        let mut next = self.project.clone();
        let result = change(&mut next, &self.library)?;
        let occupancy = next.validate_for(&self.library, subject)?;
        let netlist = Netlist::compile(&next, &self.library)?;
        if !dry_run {
            self.commit(next, occupancy, netlist);
        }
        Ok(result)
    }

    fn commit(&mut self, project: Project, occupancy: Occupancy, netlist: Netlist) {
        self.undo
            .push(std::mem::replace(&mut self.project, project));
        if self.undo.len() > HISTORY_LIMIT {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.occupancy = occupancy;
        self.version += 1;
        self.swap_netlist(netlist);
    }

    /// Hand the simulator a new netlist. Drivers and probes are clipped to
    /// holes, so they follow the hole into whatever net it now belongs to.
    fn swap_netlist(&mut self, netlist: Netlist) {
        let board = self.project.board;
        let strip_net = netlist.strip_net.clone();
        self.sim.rebuild(netlist, &|key| {
            let hole: Hole = key.parse().ok()?;
            board
                .contains(hole)
                .then(|| strip_net[hole.strip().index(board)])
        });
    }

    /// Switch to another version of the project (undo / redo).
    fn restore(&mut self, mut project: Project) -> Result<()> {
        // A toggle switch keeps the position it has now; flipping one is not
        // an edit, so history should not flip it back.
        for part in &mut project.parts {
            if let PartSpec::Switch { closed, .. } = &mut part.spec {
                if let Some(now) = self.sim.switch_closed(&part.id) {
                    *closed = now;
                }
            }
        }
        // Reuse the compiled chips when they did not change, so running
        // chips keep their identity (and their state) across the swap.
        let library = if project.chips == self.project.chips {
            self.library.clone()
        } else {
            Library::from_specs(&project.chips)?
        };
        let occupancy = project.validate(&library)?;
        let netlist = Netlist::compile(&project, &library)?;
        self.project = project;
        self.library = library;
        self.occupancy = occupancy;
        self.version += 1;
        self.swap_netlist(netlist);
        Ok(())
    }

    pub fn undo(&mut self) -> Result<()> {
        let Some(previous) = self.undo.pop() else {
            bail!("nothing_to_undo", "nothing to undo")
        };
        let current = self.project.clone();
        self.restore(previous)?;
        self.redo.push(current);
        Ok(())
    }

    pub fn redo(&mut self) -> Result<()> {
        let Some(next) = self.redo.pop() else {
            bail!("nothing_to_redo", "nothing to redo")
        };
        let current = self.project.clone();
        self.restore(next)?;
        self.undo.push(current);
        Ok(())
    }

    /// Replace the whole project. History, drivers and probes are dropped and
    /// the simulation starts again from time zero.
    pub fn load(&mut self, project: Project) -> Result<()> {
        let version = self.version + 1;
        *self = Session::from_project(project)?;
        self.version = version;
        Ok(())
    }

    /// Add a part; returns its id.
    pub fn place(&mut self, id: Option<String>, spec: PartSpec) -> Result<String> {
        Ok(self.place_part(id, spec, false)?.id)
    }

    fn place_part(&mut self, id: Option<String>, spec: PartSpec, dry_run: bool) -> Result<Part> {
        // A new part goes last in the list, so it is the subject already.
        self.edit(dry_run, None, |project, library| {
            let spec = canonical(spec, library)?;
            let id = id.unwrap_or_else(|| project.next_id(spec.id_prefix()));
            let part = Part { id, spec };
            project.parts.push(part.clone());
            Ok(part)
        })
    }

    /// Change some fields of a part: where it sits, or its parameters.
    pub fn update(&mut self, id: &str, changes: Map<String, Json>) -> Result<()> {
        self.update_part(id, changes, false).map(|_| ())
    }

    fn update_part(&mut self, id: &str, changes: Map<String, Json>, dry_run: bool) -> Result<Part> {
        let subject = self.project.require(id)?.id.clone();
        self.edit(dry_run, Some(&subject), |project, library| {
            let index = project.position(id)?;
            let part = &project.parts[index];
            let mut fields = part.spec.to_map();
            for (key, value) in changes {
                if key == "kind" || key == "id" {
                    bail!(
                        "bad_request",
                        "the {key} of {} cannot be changed; remove it and place a new part",
                        part.id
                    );
                }
                fields.insert(key, value);
            }
            let spec = PartSpec::from_map(fields)
                .map_err(|e| err!(e.code, "{}: {}", part.id, e.message))?;
            project.parts[index].spec = canonical(spec, library)?;
            Ok(project.parts[index].clone())
        })
    }

    pub fn remove(&mut self, ids: &[String]) -> Result<()> {
        if ids.is_empty() {
            bail!("bad_request", "remove: give an \"id\" or a list of \"ids\"");
        }
        self.edit(false, None, |project, _| {
            for id in ids {
                let index = project.position(id)?;
                project.parts.remove(index);
            }
            Ok(())
        })
    }

    /// Say what a computer runs. Blank firmware wipes it.
    pub fn flash(&mut self, id: &str, firmware: Firmware) -> Result<Json> {
        let part = self.project.require(id)?;
        if part.spec.computer().is_none() {
            bail!(
                "bad_target",
                "{} is a {}, not a computer: there is nothing in it to flash",
                part.id,
                part.spec.kind()
            );
        }
        let id = part.id.clone();
        let mut changes = Map::new();
        changes.insert("firmware".to_string(), json!(firmware));
        self.update_part(&id, changes, false)?;
        Ok(json!({ "id": id, "firmware": firmware }))
    }

    /// Import a chip spec. It must compile and pass its own test vectors.
    pub fn define_chip(&mut self, spec: ChipSpec) -> Result<Json> {
        let def = Arc::new(ChipDef::compile(spec)?);
        let failures = def.run_tests();
        if !failures.is_empty() {
            bail!(
                "spec_test_failed",
                "chip spec {:?} fails {} of its own test checks:\n  {}",
                def.name,
                failures.len(),
                failures.join("\n  ")
            );
        }
        let mut library = self.library.clone();
        library.insert(Arc::clone(&def))?;
        let mut next = self.project.clone();
        next.chips.insert(def.name.clone(), def.spec.clone());
        // Redefining a chip that is on the board can change its footprint.
        let occupancy = next.validate(&library)?;
        let netlist = Netlist::compile(&next, &library)?;
        self.library = library;
        self.commit(next, occupancy, netlist);

        let mut reply = json!({
            "name": def.name,
            "pins": def.pin_count,
            "tests_passed": def.test_count(),
        });
        if def.test_count() == 0 {
            reply["warning"] = json!(
                "this spec has no test vectors, so nothing checked that it behaves as intended"
            );
        }
        Ok(reply)
    }

    // ------------------------------------------------------------ targets

    fn net_of(&self, hole: Hole) -> NetId {
        self.sim.netlist().net_of_hole(&self.project, hole)
    }

    fn net_name(&self, net: NetId) -> &str {
        &self.sim.netlist().nets[net].name
    }

    fn pin_hole(&self, part_id: &str, pin: &str) -> Result<Hole> {
        let part = self.project.require(part_id)?;
        let placed = part.placed(self.project.board, &self.library)?;
        let pin = pin.trim();
        let by_number = !pin.is_empty() && pin.bytes().all(|b| b.is_ascii_digit());
        let is_esp32 = matches!(part.spec, PartSpec::Esp32 { .. });
        // What an ESP32 has printed beside a pin is a name of it as well:
        // `TX` is `GPIO1`. (Where that is a number it is none: a number
        // alone is that of the pin.)
        let printed: &[&str] = if is_esp32 { &ESP32_LABELS } else { &[] };
        let named = |matches: &dyn Fn(&str) -> bool| {
            placed.pins.iter().find(|candidate| {
                let label = printed.get(candidate.number - 1);
                (candidate.name != "NC" && matches(&candidate.name))
                    || label.is_some_and(|label| matches(label))
            })
        };
        let found = if by_number {
            placed
                .pins
                .iter()
                .find(|candidate| pin.parse() == Ok(candidate.number))
        } else {
            // An exact match wins over one that differs in case: a chip may
            // well have both an input `A` and a segment output `a`.
            named(&|name| name == pin).or_else(|| named(&|name| name.eq_ignore_ascii_case(pin)))
        };
        found.map(|pin| pin.hole).ok_or_else(|| {
            let names: Vec<&str> = placed.pins.iter().map(|p| p.name.as_str()).collect();
            let hint = match gpio_meant(pin).filter(|_| is_esp32) {
                Some(name) => format!(
                    ": did you mean {name}? A number alone is a pin number, 1 to {}",
                    names.len()
                ),
                None => String::new(),
            };
            err!(
                "unknown_pin",
                "{} has no pin {pin:?}{hint} (its pins: {})",
                part.id,
                names.join(", ")
            )
        })
    }

    /// Turn `"A5"`, `"T+3"`, `"T+"`, `"U1.3"`, `"U1.1Y"` or `"LED1.anode"`
    /// into the hole it refers to.
    fn target_hole(&self, target: &str) -> Result<Hole> {
        let text = target.trim();
        if let Some((part, pin)) = text.split_once('.') {
            return self.pin_hole(part, pin);
        }
        if let Some(rail) = Rail::from_label(text) {
            return Ok(Hole::Rail { rail, idx: 1 });
        }
        let hole: Hole = text.parse().map_err(|_| {
            err!(
                "bad_target",
                "{target:?} is neither a hole (\"A5\", \"T+3\"), a rail (\"T+\") nor a pin \
                 (\"U1.3\", \"U1.1Y\", \"LED1.anode\")"
            )
        })?;
        self.project.board.check(hole)
    }

    fn reading(&self, target: &str) -> Result<Json> {
        let hole = self.target_hole(target)?;
        let net = self.net_of(hole);
        let (level, strength, code) = signal_json(self.sim.signal(net));
        Ok(json!({
            "target": target,
            "hole": hole.to_string(),
            "net": self.net_name(net),
            "level": level,
            "strength": strength,
            "code": code,
        }))
    }

    // ------------------------------------------------------------ connect

    fn endpoint(&self, text: &str) -> Result<Endpoint> {
        let trimmed = text.trim();
        let (strip, exact, anchor) = if let Some(rail) = Rail::from_label(trimmed) {
            (Strip::Rail(rail), None, None)
        } else {
            let hole = self.target_hole(trimmed)?;
            let exact = (!trimmed.contains('.')).then_some(hole);
            (hole.strip(), exact, Some(hole))
        };
        Ok(Endpoint {
            text: trimmed.to_string(),
            strip,
            exact,
            anchor,
        })
    }

    /// Choose the hole a new wire end goes into: the hole asked for if it is
    /// free, otherwise the free hole on the same strip nearest to `toward`.
    /// A hole out in the open comes before any that is under the board of
    /// an ESP32 or its antenna: those are for when the strip has no other.
    fn pick_hole(&self, end: &Endpoint, toward: Option<Hole>) -> Result<Hole> {
        if let Some(hole) = end.exact.filter(|hole| self.occupancy.is_free(*hole)) {
            return Ok(hole);
        }
        let board = self.project.board;
        let (open, under): (Vec<Hole>, Vec<Hole>) = end
            .strip
            .holes(board)
            .into_iter()
            .filter(|hole| self.occupancy.is_free(*hole))
            .partition(|hole| self.occupancy.is_open(*hole));
        let mut free = if open.is_empty() { under } else { open }.into_iter();
        let best = match toward.or(end.anchor) {
            Some(reference) => {
                let (rx, ry) = reference.pos(board);
                let distance = |hole: &Hole| {
                    let (x, y) = hole.pos(board);
                    (x - rx).powi(2) + (y - ry).powi(2)
                };
                free.min_by(|a, b| distance(a).total_cmp(&distance(b)))
            }
            None => free.next(),
        };
        best.ok_or_else(|| {
            err!(
                "strip_full",
                "cannot connect {}: every hole on {} is taken",
                end.text,
                end.strip.label()
            )
        })
    }

    /// Default color for a new wire: red on a supply, black on ground, and
    /// otherwise the next of a rotating set so neighbours differ.
    fn wire_color(&self, from: Hole, to: Hole) -> &'static str {
        let ends = [from, to].map(|hole| (hole.strip(), self.net_name(self.net_of(hole))));
        let on = |plus: bool, prefix: &str| {
            ends.iter().any(|(strip, net)| {
                matches!(strip, Strip::Rail(rail) if rail.is_plus() == plus)
                    || net.starts_with(prefix)
            })
        };
        if on(true, "VCC") {
            return "red";
        }
        if on(false, "GND") {
            return "black";
        }
        const SIGNAL_COLORS: [&str; 6] = ["yellow", "green", "blue", "orange", "white", "purple"];
        let wires = self
            .project
            .parts
            .iter()
            .filter(|p| matches!(p.spec, PartSpec::Wire { .. }))
            .count();
        SIGNAL_COLORS[wires % SIGNAL_COLORS.len()]
    }

    /// Join the nets of `a` and `b` with a wire, picking free holes on their
    /// strips. Does nothing if they are already the same net. With `dry_run`
    /// it only reports the wire it would add.
    pub fn connect(
        &mut self,
        a: &str,
        b: &str,
        color: Option<String>,
        dry_run: bool,
    ) -> Result<Json> {
        let (end_a, end_b) = (self.endpoint(a)?, self.endpoint(b)?);
        let board = self.project.board;
        let net_of_strip = |strip: Strip| self.sim.netlist().strip_net[strip.index(board)];
        let net = net_of_strip(end_a.strip);
        if net == net_of_strip(end_b.strip) {
            return Ok(json!({ "id": null, "already_connected": true, "net": self.net_name(net) }));
        }
        // Pick one end, then the other end near it, then let the first end
        // move closer to the second: short, tidy wires.
        let from = self.pick_hole(&end_a, end_b.anchor)?;
        let to = self.pick_hole(&end_b, Some(from))?;
        let from = self.pick_hole(&end_a, Some(to))?;
        let color = color.unwrap_or_else(|| self.wire_color(from, to).to_string());
        let id = self
            .place_part(None, PartSpec::Wire { from, to, color }, dry_run)?
            .id;
        Ok(json!({ "id": id, "from": from.to_string(), "to": to.to_string() }))
    }

    // ------------------------------------------------------------ stimulus

    pub fn drive(&mut self, target: &str, level: Option<Value>) -> Result<Hole> {
        let hole = self.target_hole(target)?;
        let key = hole.to_string();
        match level {
            Some(value) => self.sim.drive_level(&key, self.net_of(hole), value),
            None => {
                self.sim.remove_driver(&key);
            }
        }
        Ok(hole)
    }

    pub fn clock(&mut self, target: &str, period: Time, duty: f64) -> Result<Hole> {
        if period < 2 {
            bail!("bad_time", "a clock period must be at least 2ps");
        }
        if !(duty > 0.0 && duty < 1.0) {
            bail!(
                "bad_value",
                "duty must be between 0 and 1 (exclusive), not {duty}"
            );
        }
        let high = ((period as f64 * duty).round() as Time).clamp(1, period - 1);
        let hole = self.target_hole(target)?;
        self.sim
            .drive_clock(&hole.to_string(), self.net_of(hole), period, high);
        Ok(hole)
    }

    /// Open or close a button or a toggle switch: a button is closed for as
    /// long as it is held. An ESP32 has two buttons on its board, and there
    /// `button` says which of them is meant, by name.
    pub fn set_switch(&mut self, id: &str, button: Option<&str>, closed: bool) -> Result<()> {
        let index = self.project.position(id)?;
        let part = &mut self.project.parts[index];
        if let Some(name) = button {
            let place = own_button(part, name)?;
            self.sim.set_computer_button(&part.id, place, closed);
            return Ok(());
        }
        match &mut part.spec {
            // A toggle switch remembers its position in the project, but
            // flipping it is not an edit: no undo step, no rebuild.
            PartSpec::Switch { closed: saved, .. } => *saved = closed,
            PartSpec::Button { .. } => {}
            PartSpec::Esp32 { .. } => bail!(
                "bad_request",
                "{} is an ESP32, which has two buttons: say which one with \"button\", \"en\" or \
                 \"boot\"",
                part.id
            ),
            other => bail!(
                "bad_target",
                "{} is a {}, not a button or switch",
                part.id,
                other.kind()
            ),
        }
        let id = part.id.clone();
        self.sim.set_switch(&id, closed);
        Ok(())
    }

    pub fn step(&mut self, duration: Time, max_events: Option<u64>) -> Result<Json> {
        let budget = max_events.unwrap_or(DEFAULT_MAX_EVENTS);
        let until = self.sim.time().saturating_add(duration);
        let outcome = self.sim.run_until(until, budget);
        if !outcome.complete {
            bail!(
                "event_budget",
                "stopped at {} after {} events, short of {}: the circuit is very busy, probably \
                 oscillating. Pass max_events to go further",
                format_time(self.sim.time()),
                outcome.events,
                format_time(until)
            );
        }
        Ok(json!({
            "time_ps": self.sim.time(),
            "time": format_time(self.sim.time()),
            "events": outcome.events,
        }))
    }

    pub fn settle(&mut self, max: Option<Time>, max_events: Option<u64>) -> Result<Json> {
        let budget = max_events.unwrap_or(DEFAULT_MAX_EVENTS);
        let deadline = self
            .sim
            .time()
            .saturating_add(max.unwrap_or(DEFAULT_SETTLE));
        let outcome = self.sim.settle(deadline, budget);
        if !outcome.complete {
            bail!(
                "not_settled",
                "outputs were still changing at {} ({} events): the circuit is oscillating, or \
                 needs a longer \"max\"",
                format_time(self.sim.time()),
                outcome.events
            );
        }
        Ok(json!({
            "time_ps": self.sim.time(),
            "time": format_time(self.sim.time()),
            "events": outcome.events,
        }))
    }

    // ------------------------------------------------------------ reports

    fn part_json(&self, part: &Part) -> Json {
        let mut entry = match serde_json::to_value(part) {
            Ok(Json::Object(map)) => map,
            _ => unreachable!("a part always serializes to an object"),
        };
        if matches!(part.spec, PartSpec::Wire { .. }) {
            return Json::Object(entry);
        }
        let placed = part
            .placed(self.project.board, &self.library)
            .expect("the current project has been validated");
        let pins: Vec<Json> = placed
            .pins
            .iter()
            .map(|pin| {
                let net = self.net_of(pin.hole);
                json!({
                    "n": pin.number,
                    "name": pin.name,
                    "hole": pin.hole.to_string(),
                    "net": self.net_name(net),
                    "level": self.sim.signal(net).level().to_string(),
                })
            })
            .collect();
        entry.insert("pins".to_string(), Json::Array(pins));
        if let Some(holes) = wire_only_json(&placed) {
            entry.insert("wire_only".to_string(), holes);
        }
        let state = match &part.spec {
            PartSpec::Led { .. } => self
                .sim
                .led(&part.id)
                .map(|(lit, overcurrent)| json!({ "lit": lit, "overcurrent": overcurrent })),
            PartSpec::Button { .. } | PartSpec::Switch { .. } => self
                .sim
                .switch_closed(&part.id)
                .map(|closed| json!({ "closed": closed })),
            PartSpec::Chip { chip, .. } => self.sim.chip_powered(&part.id).map(|powered| {
                let mut state = json!({ "powered": powered });
                // A sequential chip also shows what it remembers.
                let names = self.library.get(chip).map(|def| &def.registers);
                if let (Some(names), Some(values)) = (names, self.sim.chip_registers(&part.id)) {
                    if !names.is_empty() {
                        let registers: Map<String, Json> = names
                            .iter()
                            .zip(values)
                            .map(|(register, value)| {
                                (register.name.clone(), json!(value.as_char().to_string()))
                            })
                            .collect();
                        state["registers"] = Json::Object(registers);
                    }
                }
                state
            }),
            PartSpec::Computer { .. } | PartSpec::RaspberryPi { .. } | PartSpec::Esp32 { .. } => {
                self.sim.computer(&part.id).map(|state| {
                    let mut state = json!({
                        "powered": state.powered,
                        "reset": state.held,
                        "on": state.on(),
                    });
                    // One with buttons on its board shows which are held.
                    let buttons = self.sim.computer_buttons(&part.id).unwrap_or_default();
                    if !buttons.is_empty() {
                        let held: Map<String, Json> = buttons
                            .into_iter()
                            .map(|(button, held)| (button.name.to_string(), json!(held)))
                            .collect();
                        state["buttons"] = Json::Object(held);
                    }
                    state
                })
            }
            PartSpec::Screen { .. } => self.sim.screen(&part.id).map(|(powered, source)| {
                json!({
                    "powered": powered,
                    "source": source,
                    "width": SCREEN_SIZE.0,
                    "height": SCREEN_SIZE.1,
                })
            }),
            PartSpec::SevenSegment { .. } => {
                self.sim.display(&part.id).map(|(lit, overcurrent)| {
                    let segments: String = SEGMENTS
                        .iter()
                        .zip(lit)
                        .filter(|(_, on)| *on)
                        .map(|(name, _)| *name)
                        .collect::<Vec<_>>()
                        .join(" ");
                    json!({
                        "segments": segments,
                        "shows": shown(&lit),
                        "overcurrent": overcurrent,
                    })
                })
            }
            _ => None,
        };
        if let Some(state) = state {
            entry.insert("state".to_string(), state);
        }
        Json::Object(entry)
    }

    /// Where a part's pins are (or, for a dry run, would be): its id, the
    /// holes in pin order, and the same holes by pin name. Of an ESP32
    /// also the holes under its board and its antenna, which a wire can
    /// still be put in.
    fn placement_json(&self, part: &Part) -> Result<Json> {
        let placed = part.placed(self.project.board, &self.library)?;
        let holes: Vec<String> = placed.pins.iter().map(|pin| pin.hole.to_string()).collect();
        let pins: Map<String, Json> = placed
            .pins
            .iter()
            .filter(|pin| pin.name != "NC")
            .map(|pin| (pin.name.clone(), json!(pin.hole.to_string())))
            .collect();
        let mut placement = json!({ "id": part.id, "holes": holes, "pins": pins });
        if let Some(holes) = wire_only_json(&placed) {
            placement["wire_only"] = holes;
        }
        Ok(placement)
    }

    /// The circuit board for the project as it stands.
    ///
    /// Laying a board out takes a moment, and the result depends only on
    /// which parts there are and how they are joined, so it is kept: moving
    /// a wire to another hole of the same strip, flipping a switch or
    /// recoloring an LED gives the very same board back.
    pub fn pcb(&mut self) -> Result<Json> {
        let (input, nets) =
            pcb::Input::from_project(&self.project, &self.library, self.sim.netlist())?;
        let (input, layout) = match self.pcb_cache.take() {
            Some((kept, layout)) if kept == input => (kept, layout),
            _ => {
                let layout = pcb::generate(&input);
                (input, layout)
            }
        };
        let names: Vec<String> = nets
            .iter()
            .map(|&net| self.net_name(net).to_string())
            .collect();
        let board = layout.to_json(&input, &names);
        self.pcb_cache = Some((input, layout));
        Ok(board)
    }

    fn nets_json(&self, all: bool) -> Vec<Json> {
        let netlist = self.sim.netlist();
        netlist
            .nets
            .iter()
            .enumerate()
            .filter(|(id, net)| all || net.leads > 0 || !self.sim.signal(*id).is_z())
            .map(|(id, net)| {
                let (level, strength, code) = signal_json(self.sim.signal(id));
                let strips: Vec<String> = net.strips.iter().map(|strip| strip.label()).collect();
                let pins: Vec<Json> = net
                    .pins
                    .iter()
                    .map(|pin| json!({ "part": pin.part, "n": pin.number, "name": pin.name }))
                    .collect();
                json!({
                    "name": net.name,
                    "level": level,
                    "strength": strength,
                    "code": code,
                    "strips": strips,
                    "pins": pins,
                })
            })
            .collect()
    }

    fn drivers_json(&self) -> Vec<Json> {
        self.sim
            .drivers()
            .map(|(hole, driver)| {
                let mut entry = json!({
                    "hole": hole,
                    "net": self.net_name(driver.net),
                    "kind": "level",
                    "value": driver.level.as_char().to_string(),
                });
                if let DriverKind::Clock { period, high } = driver.kind {
                    entry["kind"] = json!("clock");
                    entry["period"] = json!(format_time(period));
                    entry["high"] = json!(format_time(high));
                }
                entry
            })
            .collect()
    }

    /// Everything a front end needs to draw the board and its live state.
    pub fn state(&self) -> Json {
        let time = self.sim.time();
        let parts: Vec<Json> = self
            .project
            .parts
            .iter()
            .map(|part| self.part_json(part))
            .collect();
        let probes: Vec<Json> = self
            .sim
            .probes()
            .iter()
            .map(|probe| {
                json!({
                    "name": probe.name,
                    "hole": probe.key,
                    "net": self.net_name(probe.net),
                    "level": self.sim.signal(probe.net).level().to_string(),
                })
            })
            .collect();
        json!({
            "version": self.version,
            "time_ps": time,
            "time": format_time(time),
            "board": self.project.board.name(),
            "parts": parts,
            "nets": self.nets_json(false),
            "drivers": self.drivers_json(),
            "probes": probes,
            "diagnostics": self.sim.diagnostics(),
            "pending": self.sim.pending_outputs(),
            "can_undo": !self.undo.is_empty(),
            "can_redo": !self.redo.is_empty(),
        })
    }

    fn library_json(&self) -> Json {
        let chips: Vec<Json> = self
            .library
            .iter()
            .map(|(def, builtin)| {
                let pins: Vec<Json> = (0..def.pin_count)
                    .map(|i| json!({ "n": i + 1, "name": def.pin_name(i), "role": def.roles[i] }))
                    .collect();
                json!({
                    "name": def.name,
                    "title": def.spec.title,
                    "description": def.spec.description,
                    "aliases": def.spec.aliases,
                    "package": def.spec.package,
                    "width": def.width,
                    "builtin": builtin,
                    "tests": def.test_count(),
                    "pins": pins,
                })
            })
            .collect();
        let pins = |names: &[&str]| -> Vec<Json> {
            names
                .iter()
                .enumerate()
                .map(|(i, name)| json!({ "n": i + 1, "name": name }))
                .collect()
        };
        let labelled: Vec<Json> = ESP32_PINS
            .iter()
            .zip(ESP32_LABELS)
            .enumerate()
            .map(|(i, (name, label))| json!({ "n": i + 1, "name": name, "label": label }))
            .collect();
        json!({
            "kinds": KINDS,
            "wire_colors": WIRE_COLORS,
            "led_colors": LED_COLORS,
            "chips": chips,
            "computer": {
                "title": "64-bit RISC-V computer module",
                "pins": pins(&COMPUTER_PINS),
                "width": crate::project::COMPUTER_WIDTH,
            },
            "raspberry_pi": {
                "title": "Raspberry Pi 4 Model B, by its 40-pin header",
                "pins": pins(&PI_PINS),
                "width": crate::project::PI_WIDTH,
                // Pins 1 and 2 face each other: they count across the rows.
                "across": true,
            },
            "esp32": {
                "title": "ESP32-DevKitC V4",
                // With what the board has printed beside each pin.
                "pins": labelled,
                "width": crate::project::ESP32_WIDTH,
            },
            "screen": {
                "title": "Screen for a computer's video output",
                "pins": pins(&SCREEN_PINS),
                "width": SCREEN_SIZE.0,
                "height": SCREEN_SIZE.1,
            },
        })
    }

    fn trace_json(&self) -> Json {
        let probes: Vec<Json> = self
            .sim
            .probes()
            .iter()
            .map(|probe| {
                let changes: Vec<Json> = probe
                    .changes
                    .iter()
                    .map(|(time, signal)| json!([time, signal.code().to_string()]))
                    .collect();
                json!({ "name": probe.name, "hole": probe.key, "changes": changes })
            })
            .collect();
        json!({ "time_ps": self.sim.time(), "probes": probes })
    }

    // ------------------------------------------------------------ protocol

    /// Shorthands accepted by `place`, expanded before the strict parse:
    /// a chip name as the kind, and a sensible color for a new wire.
    fn expand_place(&self, args: &mut Map<String, Json>) {
        let kind = args.get("kind").and_then(Json::as_str).map(str::to_string);
        match kind.as_deref() {
            None if args.contains_key("chip") => {
                args.insert("kind".into(), json!("chip"));
            }
            Some(kind) if !KINDS.contains(&kind) => {
                if let Some(def) = self.library.get(kind) {
                    args.insert("kind".into(), json!("chip"));
                    args.insert("chip".into(), json!(def.name));
                }
            }
            Some("wire") if !args.contains_key("color") => {
                let hole = |key: &str| {
                    let hole: Hole = args.get(key)?.as_str()?.parse().ok()?;
                    self.project.board.contains(hole).then_some(hole)
                };
                if let (Some(from), Some(to)) = (hole("from"), hole("to")) {
                    args.insert("color".into(), json!(self.wire_color(from, to)));
                }
            }
            _ => {}
        }
    }

    /// Run one command. See the module documentation for the protocol.
    pub fn execute(&mut self, request: Json) -> Result<Json> {
        let Json::Object(mut args) = request else {
            bail!(
                "bad_request",
                "a command is a JSON object with a \"cmd\" field"
            );
        };
        let cmd = match args.remove("cmd") {
            Some(Json::String(cmd)) => cmd,
            _ => bail!(
                "bad_request",
                "a command needs a \"cmd\" field naming it; try {{\"cmd\": \"help\"}}"
            ),
        };
        let cmd = cmd.as_str();
        match cmd {
            "help" => {
                parse::<NoArgs>(cmd, args)?;
                let commands: Map<String, Json> = COMMANDS
                    .iter()
                    .map(|(name, about)| (name.to_string(), json!(about)))
                    .collect();
                Ok(json!({
                    "commands": commands,
                    "targets": "a hole (\"A5\", \"T+3\"), a rail (\"T+\", \"B-\") or a pin (\"U1.3\", \"U1.1Y\", \"LED1.anode\")",
                    "times": "a string with a unit (\"20ns\", \"1.5us\", \"3ms\"); a bare number is nanoseconds",
                }))
            }
            "state" => {
                parse::<NoArgs>(cmd, args)?;
                Ok(self.state())
            }
            "layout" => {
                parse::<NoArgs>(cmd, args)?;
                Ok(board::layout(self.project.board))
            }
            "library" => {
                parse::<NoArgs>(cmd, args)?;
                Ok(self.library_json())
            }
            "netlist" => {
                let NetlistArgs { all } = parse(cmd, args)?;
                Ok(json!({ "nets": self.nets_json(all) }))
            }
            "diagnostics" => {
                parse::<NoArgs>(cmd, args)?;
                Ok(json!(self.sim.diagnostics()))
            }
            "pcb" => {
                parse::<NoArgs>(cmd, args)?;
                self.pcb()
            }
            "read" => {
                let ReadArgs { target, targets } = parse(cmd, args)?;
                match (target, targets) {
                    (Some(target), None) => self.reading(&target),
                    (None, Some(targets)) => {
                        let readings: Result<Vec<Json>> =
                            targets.iter().map(|target| self.reading(target)).collect();
                        Ok(Json::Array(readings?))
                    }
                    _ => bail!("bad_request", "read: give either \"target\" or \"targets\""),
                }
            }
            "new" => {
                let BoardArgs { board } = parse(cmd, args)?;
                self.load(Project::new(board))?;
                Ok(json!({ "board": board.name() }))
            }
            "load" => {
                let LoadArgs { project } = parse(cmd, args)?;
                self.load(project)?;
                Ok(json!({ "parts": self.project.parts.len() }))
            }
            "save" => {
                parse::<NoArgs>(cmd, args)?;
                Ok(json!({ "project": self.project, "text": self.project.to_file_text() }))
            }
            "place" => {
                let id = take_string(&mut args, "id")?;
                let dry_run = take_bool(&mut args, "dry_run")?;
                self.expand_place(&mut args);
                let spec = PartSpec::from_map(args)?;
                let part = self.place_part(id, spec, dry_run)?;
                self.placement_json(&part)
            }
            "update" => {
                let Some(id) = take_string(&mut args, "id")? else {
                    bail!("bad_request", "update: missing \"id\"");
                };
                let dry_run = take_bool(&mut args, "dry_run")?;
                if args.is_empty() {
                    bail!("bad_request", "update: give at least one field to change");
                }
                let part = self.update_part(&id, args, dry_run)?;
                self.placement_json(&part)
            }
            "remove" => {
                let RemoveArgs { id, mut ids } = parse(cmd, args)?;
                ids.extend(id);
                self.remove(&ids)?;
                Ok(json!({ "removed": ids.len() }))
            }
            "connect" => {
                let ConnectArgs {
                    a,
                    b,
                    color,
                    dry_run,
                } = parse(cmd, args)?;
                self.connect(&a, &b, color, dry_run)
            }
            "undo" => {
                parse::<NoArgs>(cmd, args)?;
                self.undo()?;
                Ok(json!({}))
            }
            "redo" => {
                parse::<NoArgs>(cmd, args)?;
                self.redo()?;
                Ok(json!({}))
            }
            "define_chip" => {
                let spec = match parse(cmd, args)? {
                    DefineChipArgs {
                        spec: Some(spec),
                        toml: None,
                    } => spec,
                    DefineChipArgs {
                        spec: None,
                        toml: Some(text),
                    } => parse_spec_toml(&text)?,
                    _ => bail!(
                        "bad_request",
                        "define_chip: give either \"spec\" or \"toml\""
                    ),
                };
                self.define_chip(spec)
            }
            "flash" => {
                let FlashArgs {
                    id,
                    elf,
                    kernel,
                    dtb,
                    initrd,
                    bootargs,
                    sd,
                    image,
                } = parse(cmd, args)?;
                let firmware = Firmware {
                    elf,
                    kernel,
                    dtb,
                    initrd,
                    bootargs,
                    sd,
                    image,
                };
                self.flash(&id, firmware)
            }
            "drive" => {
                let DriveArgs { target, value } = parse(cmd, args)?;
                let hole = self.drive(&target, parse_level(&value)?)?;
                Ok(json!({ "hole": hole.to_string() }))
            }
            "clock" => {
                let ClockArgs {
                    target,
                    period,
                    freq,
                    duty,
                } = parse(cmd, args)?;
                let period = match (period, freq) {
                    (Some(period), None) => period.0,
                    (None, Some(Json::String(text))) => parse_frequency(&text)?,
                    (None, Some(Json::Number(hz))) => {
                        period_of_hz(hz.as_f64().unwrap_or(0.0), &hz.to_string())?
                    }
                    _ => bail!(
                        "bad_request",
                        "clock: give either \"period\" (\"1us\") or \"freq\" (\"1MHz\")"
                    ),
                };
                let hole = self.clock(&target, period, duty.unwrap_or(0.5))?;
                Ok(json!({ "hole": hole.to_string(), "period": format_time(period) }))
            }
            "press" | "release" => {
                let ButtonArgs { id, button } = parse(cmd, args)?;
                self.set_switch(&id, button.as_deref(), cmd == "press")?;
                Ok(json!({}))
            }
            "set_switch" => {
                let SwitchArgs { id, closed, button } = parse(cmd, args)?;
                self.set_switch(&id, button.as_deref(), closed)?;
                Ok(json!({}))
            }
            "step" => {
                let StepArgs {
                    duration,
                    max_events,
                } = parse(cmd, args)?;
                self.step(duration.0, max_events)
            }
            "settle" => {
                let SettleArgs { max, max_events } = parse(cmd, args)?;
                self.settle(max.map(|max| max.0), max_events)
            }
            "reset" => {
                parse::<NoArgs>(cmd, args)?;
                self.sim.restart();
                Ok(json!({}))
            }
            "watch" => {
                let WatchArgs { target, name } = parse(cmd, args)?;
                let hole = self.target_hole(&target)?;
                let name = name.unwrap_or_else(|| target.trim().to_string());
                if !self
                    .sim
                    .add_probe(&name, &hole.to_string(), self.net_of(hole))
                {
                    bail!(
                        "duplicate_name",
                        "something is already being watched as {name:?}"
                    );
                }
                Ok(json!({ "name": name, "hole": hole.to_string() }))
            }
            "unwatch" => {
                let NameArgs { name } = parse(cmd, args)?;
                if !self.sim.remove_probe(&name) {
                    bail!("unknown_probe", "nothing is being watched as {name:?}");
                }
                Ok(json!({}))
            }
            "trace" => {
                let TraceArgs { format } = parse(cmd, args)?;
                if format == TraceFormat::Vcd {
                    Ok(json!({ "vcd": vcd::write(self.sim.probes(), self.sim.time()) }))
                } else {
                    Ok(self.trace_json())
                }
            }
            other => {
                let known: Vec<&str> = COMMANDS.iter().map(|(name, _)| *name).collect();
                bail!(
                    "unknown_command",
                    "unknown command {other:?} (known: {})",
                    known.join(", ")
                )
            }
        }
    }

    /// [`Session::execute`] for callers that only have text: takes the
    /// request as JSON text and returns the reply envelope as JSON text.
    pub fn execute_json(&mut self, request: &str) -> String {
        let reply = match serde_json::from_str::<Json>(request) {
            Ok(request) => self.execute(request),
            Err(e) => Err(err!("bad_request", "the request is not valid JSON: {e}")),
        };
        envelope(reply).to_string()
    }
}

/// The pin of an ESP32 that a name which none of them has was meant for, if
/// it is the number of a GPIO that has one: `"IO2"`, or `"0"`, which cannot
/// be the number of a pin.
fn gpio_meant(text: &str) -> Option<&'static str> {
    let letters = text.trim_end_matches(|c: char| c.is_ascii_digit());
    if !"GPIO".ends_with(&letters.to_ascii_uppercase()) {
        return None;
    }
    let line = text[letters.len()..].parse().ok()?;
    ComputerKind::Esp32
        .line_pin(line)
        .map(|pin| ESP32_PINS[pin])
}

/// Which of the buttons on a part's own board is called `name`: its place
/// among them. The name may be in upper or lower case, as that of a pin may.
fn own_button(part: &Part, name: &str) -> Result<usize> {
    let buttons = match part.spec.computer() {
        Some((kind, ..)) => kind.buttons(),
        None => &[],
    };
    let wanted = name.trim();
    let place = buttons
        .iter()
        .position(|button| button.name.eq_ignore_ascii_case(wanted));
    place.ok_or_else(|| {
        let id = &part.id;
        if buttons.is_empty() {
            return err!(
                "unknown_button",
                "{id} has no button {name:?}: only an ESP32 has buttons to choose from, \"en\" and \
                 \"boot\". Leave \"button\" out for any other part"
            );
        }
        let names: Vec<&str> = buttons.iter().map(|button| button.name).collect();
        err!(
            "unknown_button",
            "{id} has no button {name:?} (its buttons: {})",
            names.join(", ")
        )
    })
}

/// The holes under a part that take the end of a wire and nothing else, in
/// reading order; `None` for a part that has no such holes.
fn wire_only_json(placed: &Placed) -> Option<Json> {
    let mut holes: Vec<Hole> = placed.wire_only.iter().map(|(hole, _)| *hole).collect();
    holes.sort();
    let names: Vec<String> = holes.iter().map(Hole::to_string).collect();
    (!names.is_empty()).then(|| json!(names))
}

/// The character a seven-segment display is showing, if its lit segments
/// (a to g; the decimal point is ignored) form one: a digit, or `""` when it
/// is blank. Both ways of drawing 6 and 9, with and without the tail, count.
fn shown(lit: &[bool; 8]) -> Option<&'static str> {
    let pattern: String = SEGMENTS[..7]
        .iter()
        .zip(lit)
        .filter(|(_, on)| **on)
        .map(|(name, _)| *name)
        .collect();
    Some(match pattern.as_str() {
        "" => "",
        "abcdef" => "0",
        "bc" => "1",
        "abdeg" => "2",
        "abcdg" => "3",
        "bcfg" => "4",
        "acdfg" => "5",
        "acdefg" | "cdefg" => "6",
        "abc" => "7",
        "abcdefg" => "8",
        "abcdfg" | "abcfg" => "9",
        _ => return None,
    })
}

/// Store chips under their real part number, whatever alias was typed.
fn canonical(spec: PartSpec, library: &Library) -> Result<PartSpec> {
    Ok(match spec {
        PartSpec::Chip { chip, at } => PartSpec::Chip {
            chip: library.require(&chip)?.name.clone(),
            at,
        },
        other => other,
    })
}
