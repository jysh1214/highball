//! Chip definitions ("specs").
//!
//! A spec is a small declarative document, TOML or JSON, that says enough
//! about a chip to simulate it: the package, the pin names, which pins are
//! power, and a boolean expression for each output. It also carries its own
//! test vectors, normally the function table from the datasheet. They are run
//! when a spec is imported, so a spec that does not behave as it claims is
//! rejected instead of quietly simulating the wrong chip.
//!
//! The built-in library is written in exactly this format (see `chips/`).

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use serde::{Deserialize, Serialize};

use crate::error::{Result, bail, err};
use crate::expr::{self, Expr};
use crate::logic::{Signal, Value};
use crate::netlist::Netlist;
use crate::sim::Sim;
use crate::time::{NS, Time};

pub const SPEC_VERSION: u32 = 1;
const DEFAULT_DELAY_NS: f64 = 10.0;

fn default_spec_version() -> u32 {
    SPEC_VERSION
}

fn is_push_pull(drive: &DriveKind) -> bool {
    *drive == DriveKind::PushPull
}

/// A chip spec exactly as written by its author.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChipSpec {
    #[serde(default = "default_spec_version")]
    pub spec_version: u32,
    /// Part number, e.g. `"74HC00"`.
    pub name: String,
    /// Other part numbers that behave the same at this level of detail.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// `"DIP-14"`; append `W` for a 0.6" wide body (`"DIP-28W"`).
    pub package: String,
    /// Pin names in pin-number order (the first entry is pin 1). Names use
    /// letters, digits and `_`; use `"NC"` for unconnected pins.
    pub pins: Vec<String>,
    /// Default propagation delay for every output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delay_ns: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub power: Option<PowerSpec>,
    #[serde(default, rename = "register", skip_serializing_if = "Vec::is_empty")]
    pub registers: Vec<RegisterSpec>,
    #[serde(default, rename = "output", skip_serializing_if = "Vec::is_empty")]
    pub outputs: Vec<OutputSpec>,
    #[serde(default, rename = "test", skip_serializing_if = "Vec::is_empty")]
    pub tests: Vec<TestSpec>,
}

/// One bit of memory inside the chip: what makes a chip sequential.
///
/// The bit takes the value of `next` at each rising edge of `clock` (write
/// `"!CLK_n"` for a falling edge), provided `enable` is true. What it
/// captures is what was there just *before* the edge, as in a real
/// flip-flop: data that changes together with the clock arrives too late.
/// `clear` and `preset` act at once, without a clock, for as long as they
/// are true; `clear` wins if both are. The bit is unknown (`X`) from power-up
/// until something sets it.
///
/// Other expressions refer to the bit by `name`, like a pin.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegisterSpec {
    pub name: String,
    pub clock: String,
    pub next: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enable: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clear: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PowerSpec {
    pub vcc: String,
    pub gnd: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutputSpec {
    pub pin: String,
    /// Logic level of the output, as an expression over pin names.
    pub expr: String,
    /// When present and false, the output is high impedance (tri-state).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enable: Option<String>,
    #[serde(default, skip_serializing_if = "is_push_pull")]
    pub drive: DriveKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delay_ns: Option<f64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DriveKind {
    /// Drives both 0 and 1.
    #[default]
    PushPull,
    /// Only ever pulls low; a logic 1 lets go of the net.
    OpenDrain,
}

/// Test vectors: drive `inputs`, wait for the outputs to settle, compare.
///
/// Each vector is `"<inputs> <outputs>"` with one character per listed pin.
/// Inputs: `0`, `1`, or `Z` (leave undriven). Expected outputs: `0`, `1`,
/// `Z` (high impedance), `X` (unknown) or `-` (don't care).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestSpec {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    pub vectors: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PinRole {
    Input,
    Output,
    /// Driven by the chip and also read by it.
    Bidir,
    Vcc,
    Gnd,
    /// Not involved in any expression.
    Unused,
}

#[derive(Debug)]
pub struct Output {
    /// Pin index (0-based).
    pub pin: usize,
    pub expr: Expr,
    pub enable: Option<Expr>,
    pub drive: DriveKind,
    pub delay: Time,
    /// Pins this output depends on, directly or through registers.
    pub reads: Vec<usize>,
}

/// A compiled [`RegisterSpec`]. Expressions index a value list made of the
/// pin readings followed by the register values.
#[derive(Debug)]
pub struct Register {
    pub name: String,
    pub clock: Expr,
    pub next: Expr,
    pub enable: Option<Expr>,
    pub clear: Option<Expr>,
    pub preset: Option<Expr>,
}

#[derive(Debug)]
struct Test {
    name: String,
    inputs: Vec<usize>,
    outputs: Vec<usize>,
    vectors: Vec<Vector>,
}

#[derive(Debug)]
struct Vector {
    text: String,
    drive: Vec<Option<Value>>,
    expect: Vec<Expect>,
}

#[derive(Clone, Copy, Debug)]
enum Expect {
    Level(Value),
    HighZ,
    Unknown,
    Any,
}

/// A validated, ready-to-simulate chip.
#[derive(Debug)]
pub struct ChipDef {
    pub name: String,
    pub spec: ChipSpec,
    pub pin_count: usize,
    /// Row spacing in hole pitches: 3 or 6.
    pub width: u8,
    pub roles: Vec<PinRole>,
    pub vcc: Option<usize>,
    pub gnd: Option<usize>,
    pub outputs: Vec<Output>,
    /// The chip's memory; empty for a combinational chip.
    pub registers: Vec<Register>,
    /// Pins whose level the chip reacts to (inputs and power).
    pub watched: Vec<bool>,
    pub max_delay: Time,
    tests: Vec<Test>,
}

fn valid_pin_name(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !name.bytes().all(|b| b.is_ascii_digit())
}

fn valid_chip_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 40
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// `"DIP-14"` → (14, 3); `"DIP-28W"` → (28, 6).
fn parse_package(text: &str) -> std::result::Result<(usize, u8), String> {
    let upper = text.trim().to_ascii_uppercase();
    let bad = || format!("unsupported package {text:?} (expected e.g. \"DIP-14\" or \"DIP-28W\")");
    let rest = upper
        .strip_prefix("PDIP")
        .or_else(|| upper.strip_prefix("DIP"))
        .ok_or_else(bad)?;
    let rest = rest.strip_prefix('-').unwrap_or(rest);
    let (digits, wide) = match rest.strip_suffix('W') {
        Some(digits) => (digits, true),
        None => (rest, false),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(bad());
    }
    let pins: usize = digits.parse().map_err(|_| bad())?;
    if !(4..=64).contains(&pins) || pins % 2 != 0 {
        return Err(format!(
            "package {text:?}: a DIP needs an even pin count between 4 and 64"
        ));
    }
    Ok((pins, if wide { 6 } else { 3 }))
}

fn delay_ps(ns: f64) -> std::result::Result<Time, String> {
    if !ns.is_finite() || !(0.0..=1e9).contains(&ns) {
        return Err(format!("delay_ns {ns} is out of range"));
    }
    // An output can never change in zero time: every delay is at least 1 ps,
    // which keeps the event queue strictly moving forward.
    Ok(((ns * NS as f64).round() as Time).max(1))
}

struct Compiled {
    width: u8,
    roles: Vec<PinRole>,
    vcc: Option<usize>,
    gnd: Option<usize>,
    outputs: Vec<Output>,
    registers: Vec<Register>,
    watched: Vec<bool>,
    tests: Vec<Test>,
}

fn compile(spec: &ChipSpec) -> std::result::Result<Compiled, String> {
    if spec.spec_version != SPEC_VERSION {
        return Err(format!(
            "spec_version {} is not supported (this build reads version {SPEC_VERSION})",
            spec.spec_version
        ));
    }
    if !valid_chip_name(&spec.name) {
        return Err("the name may only use letters, digits, '-' and '_'".to_string());
    }
    for alias in &spec.aliases {
        if !valid_chip_name(alias) {
            return Err(format!(
                "alias {alias:?} may only use letters, digits, '-' and '_'"
            ));
        }
    }
    let (pin_count, width) = parse_package(&spec.package)?;
    if spec.pins.len() != pin_count {
        return Err(format!(
            "package {} has {pin_count} pins but `pins` lists {}",
            spec.package,
            spec.pins.len()
        ));
    }
    for (i, name) in spec.pins.iter().enumerate() {
        if !valid_pin_name(name) {
            return Err(format!(
                "pin {} is named {name:?}; names use letters, digits and '_' and cannot be a bare number",
                i + 1
            ));
        }
        if name != "NC" && spec.pins[..i].contains(name) {
            return Err(format!("pin name {name:?} is used twice"));
        }
    }
    for (i, register) in spec.registers.iter().enumerate() {
        let name = &register.name;
        if !valid_pin_name(name) || name == "NC" {
            return Err(format!(
                "register name {name:?} must use letters, digits and '_' and cannot be a bare number"
            ));
        }
        if spec.pins.contains(name) {
            return Err(format!("register {name:?} has the same name as a pin"));
        }
        if spec.registers[..i].iter().any(|other| other.name == *name) {
            return Err(format!("register name {name:?} is used twice"));
        }
    }
    // Expressions see the pins first, then the registers.
    let index = |name: &str| {
        if name == "NC" {
            return None;
        }
        spec.pins.iter().position(|pin| pin == name).or_else(|| {
            let register = spec.registers.iter().position(|r| r.name == name)?;
            Some(pin_count + register)
        })
    };
    let pin = |name: &str, what: &str| {
        index(name).ok_or_else(|| format!("{what} refers to unknown pin {name:?}"))
    };

    let (vcc, gnd) = match &spec.power {
        Some(power) => {
            let (vcc, gnd) = (pin(&power.vcc, "power.vcc")?, pin(&power.gnd, "power.gnd")?);
            if vcc == gnd {
                return Err("power.vcc and power.gnd are the same pin".to_string());
            }
            (Some(vcc), Some(gnd))
        }
        None => (None, None),
    };
    let is_power = |i: usize| Some(i) == vcc || Some(i) == gnd;

    let default_delay = delay_ps(spec.delay_ns.unwrap_or(DEFAULT_DELAY_NS))?;
    let parse_expr = |src: &str, what: &str| -> std::result::Result<(Expr, Vec<usize>), String> {
        let expr = expr::parse(src, &index).map_err(|e| format!("{what} {src:?}: {e}"))?;
        let mut reads = Vec::new();
        expr.collect_pins(&mut reads);
        if let Some(&p) = reads.iter().find(|&&p| is_power(p)) {
            return Err(format!("{what} {src:?} reads power pin {}", spec.pins[p]));
        }
        Ok((expr, reads))
    };
    // Clocks and the asynchronous inputs come straight from pins.
    let parse_pin_expr = |src: &str, what: &str| {
        let (expr, reads) = parse_expr(src, what)?;
        match reads.iter().find(|&&i| i >= pin_count) {
            Some(&i) => Err(format!(
                "{what} {src:?} reads register {}; it may only read pins",
                spec.registers[i - pin_count].name
            )),
            None => Ok((expr, reads)),
        }
    };

    let mut registers: Vec<Register> = Vec::new();
    // What each register reads directly: pins and other registers.
    let mut register_reads: Vec<Vec<usize>> = Vec::new();
    for register in &spec.registers {
        let what = format!("register {:?}", register.name);
        let mut reads = Vec::new();
        let (clock, more) = parse_pin_expr(&register.clock, &format!("{what}: clock"))?;
        reads.extend(more);
        let (next, more) = parse_expr(&register.next, &format!("{what}: next"))?;
        reads.extend(more);
        let mut optional = |src: &Option<String>, field: &str, pins_only: bool| match src {
            Some(src) => {
                let what = format!("{what}: {field}");
                let parsed = if pins_only {
                    parse_pin_expr(src, &what)
                } else {
                    parse_expr(src, &what)
                };
                let (expr, more) = parsed?;
                reads.extend(more);
                Ok::<_, String>(Some(expr))
            }
            None => Ok(None),
        };
        let enable = optional(&register.enable, "enable", false)?;
        let clear = optional(&register.clear, "clear", true)?;
        let preset = optional(&register.preset, "preset", true)?;
        registers.push(Register {
            name: register.name.clone(),
            clock,
            next,
            enable,
            clear,
            preset,
        });
        register_reads.push(reads);
    }
    // The pins a set of pin and register indices leads back to.
    let pins_behind = |start: Vec<usize>| {
        let mut pins = Vec::new();
        let mut visited = vec![false; register_reads.len()];
        let mut todo = start;
        while let Some(i) = todo.pop() {
            if i < pin_count {
                pins.push(i);
            } else if !std::mem::replace(&mut visited[i - pin_count], true) {
                todo.extend(&register_reads[i - pin_count]);
            }
        }
        pins.sort_unstable();
        pins.dedup();
        pins
    };

    let mut outputs: Vec<Output> = Vec::new();
    for out in &spec.outputs {
        let what = format!("output {:?}", out.pin);
        let p = pin(&out.pin, "an [[output]]")?;
        if is_power(p) {
            return Err(format!("{what} is a power pin"));
        }
        if outputs.iter().any(|o| o.pin == p) {
            return Err(format!("{what} is defined twice"));
        }
        let (expr, mut reads) = parse_expr(&out.expr, &format!("{what}: expr"))?;
        let enable = match &out.enable {
            Some(src) => {
                let (enable, more) = parse_expr(src, &format!("{what}: enable"))?;
                reads.extend(more);
                Some(enable)
            }
            None => None,
        };
        let reads = pins_behind(reads);
        let delay = match out.delay_ns {
            Some(ns) => delay_ps(ns)?,
            None => default_delay,
        };
        outputs.push(Output {
            pin: p,
            expr,
            enable,
            drive: out.drive,
            delay,
            reads,
        });
    }

    let mut roles = Vec::with_capacity(pin_count);
    let mut watched = Vec::with_capacity(pin_count);
    for i in 0..pin_count {
        let drives = outputs.iter().any(|o| o.pin == i);
        let reads = outputs.iter().any(|o| o.reads.contains(&i))
            || register_reads.iter().any(|reads| reads.contains(&i));
        roles.push(if Some(i) == vcc {
            PinRole::Vcc
        } else if Some(i) == gnd {
            PinRole::Gnd
        } else {
            match (drives, reads) {
                (true, true) => PinRole::Bidir,
                (true, false) => PinRole::Output,
                (false, true) => PinRole::Input,
                (false, false) => PinRole::Unused,
            }
        });
        watched.push(reads || is_power(i));
    }

    let mut tests = Vec::new();
    for (t, test) in spec.tests.iter().enumerate() {
        let label = if test.name.is_empty() {
            format!("test #{}", t + 1)
        } else {
            test.name.clone()
        };
        let what = format!("test {label:?}");
        let mut inputs = Vec::new();
        for name in &test.inputs {
            let p = pin(name, &what)?;
            if is_power(p) {
                return Err(format!("{what} drives power pin {name}"));
            }
            inputs.push(p);
        }
        let mut checked = Vec::new();
        for name in &test.outputs {
            checked.push(pin(name, &what)?);
        }
        let mut vectors = Vec::new();
        for text in &test.vectors {
            let groups: Vec<&str> = text.split_whitespace().collect();
            let [stimulus, expected] = groups[..] else {
                return Err(format!(
                    "{what}: vector {text:?} should be \"<inputs> <outputs>\""
                ));
            };
            if stimulus.chars().count() != inputs.len() || expected.chars().count() != checked.len()
            {
                return Err(format!(
                    "{what}: vector {text:?} needs {} input and {} output characters",
                    inputs.len(),
                    checked.len()
                ));
            }
            let mut drive = Vec::new();
            for c in stimulus.chars() {
                drive.push(match c.to_ascii_uppercase() {
                    '0' => Some(Value::Zero),
                    '1' => Some(Value::One),
                    'Z' => None,
                    _ => return Err(format!("{what}: vector {text:?}: inputs are 0, 1 or Z")),
                });
            }
            let mut expect = Vec::new();
            for c in expected.chars() {
                expect.push(match c.to_ascii_uppercase() {
                    '0' => Expect::Level(Value::Zero),
                    '1' => Expect::Level(Value::One),
                    'Z' => Expect::HighZ,
                    'X' => Expect::Unknown,
                    '-' => Expect::Any,
                    _ => {
                        return Err(format!(
                            "{what}: vector {text:?}: expected outputs are 0, 1, Z, X or -"
                        ));
                    }
                });
            }
            vectors.push(Vector {
                text: text.clone(),
                drive,
                expect,
            });
        }
        tests.push(Test {
            name: label,
            inputs,
            outputs: checked,
            vectors,
        });
    }

    Ok(Compiled {
        width,
        roles,
        vcc,
        gnd,
        outputs,
        registers,
        watched,
        tests,
    })
}

impl ChipDef {
    /// Validate a spec and prepare it for simulation. This checks that the
    /// spec is well formed; [`ChipDef::run_tests`] checks that it is right.
    pub fn compile(spec: ChipSpec) -> Result<ChipDef> {
        let compiled =
            compile(&spec).map_err(|msg| err!("bad_spec", "chip spec {:?}: {msg}", spec.name))?;
        let Compiled {
            width,
            roles,
            vcc,
            gnd,
            outputs,
            registers,
            watched,
            tests,
        } = compiled;
        let max_delay = outputs.iter().map(|o| o.delay).max().unwrap_or(1);
        Ok(ChipDef {
            name: spec.name.clone(),
            pin_count: spec.pins.len(),
            spec,
            width,
            roles,
            vcc,
            gnd,
            outputs,
            registers,
            watched,
            max_delay,
            tests,
        })
    }

    pub fn pin_name(&self, index: usize) -> &str {
        &self.spec.pins[index]
    }

    /// Find a pin by number (`"3"`) or by name (`"1Y"`, case-insensitive).
    pub fn find_pin(&self, text: &str) -> Option<usize> {
        if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) {
            let number: usize = text.parse().ok()?;
            return (1..=self.pin_count).contains(&number).then(|| number - 1);
        }
        let named = |matches: &dyn Fn(&str) -> bool| {
            self.spec
                .pins
                .iter()
                .position(|pin| pin != "NC" && matches(pin))
        };
        // An exact match wins over one that differs only in case.
        named(&|pin| pin == text).or_else(|| named(&|pin| pin.eq_ignore_ascii_case(text)))
    }

    pub fn test_count(&self) -> usize {
        self.tests.iter().map(|t| t.vectors.len()).sum()
    }

    /// Run the spec's own test vectors against the simulated chip, alone on
    /// an ideal supply. Returns one message per failed check.
    pub fn run_tests(self: &Arc<Self>) -> Vec<String> {
        let mut failures = Vec::new();
        for test in &self.tests {
            // Each test starts from a fresh chip.
            let mut sim = Sim::new(Netlist::for_chip(self));
            let budget = self.max_delay * 8 + NS;
            for (v, vector) in test.vectors.iter().enumerate() {
                // The whole vector is applied in one instant.
                let changes: Vec<(&str, usize, Option<Value>)> = test
                    .inputs
                    .iter()
                    .zip(&vector.drive)
                    .map(|(&pin, level)| (self.pin_name(pin), pin, *level))
                    .collect();
                sim.drive_levels(&changes);
                let deadline = sim.time() + budget;
                sim.settle(deadline, u64::MAX);
                for (&pin, expect) in test.outputs.iter().zip(&vector.expect) {
                    let got = sim.signal(pin);
                    let ok = match expect {
                        Expect::Level(value) => !got.is_z() && got.value == *value,
                        Expect::HighZ => got.is_z(),
                        Expect::Unknown => !got.is_z() && got.value == Value::X,
                        Expect::Any => true,
                    };
                    if !ok {
                        failures.push(format!(
                            "{}: vector {} ({:?}): {} is {}, expected {}",
                            test.name,
                            v + 1,
                            vector.text,
                            self.pin_name(pin),
                            got.level(),
                            match expect {
                                Expect::Level(value) => value.as_char(),
                                Expect::HighZ => 'Z',
                                Expect::Unknown => 'X',
                                Expect::Any => '-',
                            }
                        ));
                    }
                }
            }
        }
        failures
    }

    /// What an output drives for the given pin readings.
    pub fn output_signal(&self, output: &Output, pins: &[Value]) -> Signal {
        let enabled = output
            .enable
            .as_ref()
            .map_or(Value::One, |enable| enable.eval(pins));
        match enabled {
            Value::Zero => Signal::Z,
            Value::X => Signal::strong(Value::X),
            Value::One => match (output.drive, output.expr.eval(pins)) {
                (DriveKind::OpenDrain, Value::One) => Signal::Z,
                (_, value) => Signal::strong(value),
            },
        }
    }
}

/// Read a chip spec written in TOML.
pub fn parse_spec_toml(text: &str) -> Result<ChipSpec> {
    toml::from_str(text).map_err(|e| err!("bad_spec", "cannot read chip spec: {e}"))
}

const BUILTIN_SPECS: &[(&str, &str)] = &[
    ("74HC00", include_str!("../chips/74HC00.toml")),
    ("74HC02", include_str!("../chips/74HC02.toml")),
    ("74HC03", include_str!("../chips/74HC03.toml")),
    ("74HC04", include_str!("../chips/74HC04.toml")),
    ("74HC08", include_str!("../chips/74HC08.toml")),
    ("74HC32", include_str!("../chips/74HC32.toml")),
    ("74HC86", include_str!("../chips/74HC86.toml")),
    ("74HC125", include_str!("../chips/74HC125.toml")),
    ("74HC138", include_str!("../chips/74HC138.toml")),
    ("74HC74", include_str!("../chips/74HC74.toml")),
    ("74HC161", include_str!("../chips/74HC161.toml")),
    ("74HC595", include_str!("../chips/74HC595.toml")),
    ("74LS48", include_str!("../chips/74LS48.toml")),
];

fn builtin() -> &'static BTreeMap<String, Arc<ChipDef>> {
    static BUILTIN: OnceLock<BTreeMap<String, Arc<ChipDef>>> = OnceLock::new();
    BUILTIN.get_or_init(|| {
        BUILTIN_SPECS
            .iter()
            .map(|(file, text)| {
                let def = parse_spec_toml(text)
                    .and_then(ChipDef::compile)
                    .unwrap_or_else(|e| panic!("built-in chip {file}: {e}"));
                assert_eq!(
                    def.name, *file,
                    "built-in chip file name must match its `name`"
                );
                (def.name.clone(), Arc::new(def))
            })
            .collect()
    })
}

/// The chips a project can use: the built-in ones plus its own.
#[derive(Clone, Debug, Default)]
pub struct Library {
    custom: BTreeMap<String, Arc<ChipDef>>,
}

impl Library {
    /// Compile a project's embedded chip specs.
    pub fn from_specs(specs: &BTreeMap<String, ChipSpec>) -> Result<Library> {
        let mut library = Library::default();
        for (name, spec) in specs {
            if *name != spec.name {
                bail!(
                    "bad_spec",
                    "chip {name:?} is stored under the wrong name ({:?})",
                    spec.name
                );
            }
            library.insert(Arc::new(ChipDef::compile(spec.clone())?))?;
        }
        Ok(library)
    }

    pub fn is_builtin(name: &str) -> bool {
        builtin()
            .values()
            .any(|def| def.name.eq_ignore_ascii_case(name))
    }

    /// Add or replace a custom chip. Built-in part numbers cannot be reused.
    pub fn insert(&mut self, def: Arc<ChipDef>) -> Result<()> {
        if Library::is_builtin(&def.name) {
            bail!(
                "bad_spec",
                "{} is a built-in chip; give your spec a different name",
                def.name
            );
        }
        self.custom.insert(def.name.clone(), def);
        Ok(())
    }

    /// Look a chip up by part number or alias, ignoring case.
    pub fn get(&self, name: &str) -> Option<&Arc<ChipDef>> {
        let name = name.trim();
        let all = || self.custom.values().chain(builtin().values());
        all()
            .find(|def| def.name.eq_ignore_ascii_case(name))
            .or_else(|| {
                all().find(|def| {
                    def.spec
                        .aliases
                        .iter()
                        .any(|alias| alias.eq_ignore_ascii_case(name))
                })
            })
    }

    pub fn require(&self, name: &str) -> Result<&Arc<ChipDef>> {
        self.get(name).ok_or_else(|| {
            let known: Vec<&str> = self.iter().map(|(def, _)| def.name.as_str()).collect();
            err!(
                "unknown_chip",
                "no chip called {name:?} (available: {})",
                known.join(", ")
            )
        })
    }

    /// Every chip with a flag telling whether it is built in.
    pub fn iter(&self) -> impl Iterator<Item = (&Arc<ChipDef>, bool)> {
        builtin()
            .values()
            .map(|def| (def, true))
            .chain(self.custom.values().map(|def| (def, false)))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use serde_json::json;

    use super::*;

    fn nand_spec() -> ChipSpec {
        parse_spec_toml(
            r#"
            name = "TEST00"
            package = "DIP-8"
            pins = ["A", "B", "Y", "GND", "NC", "NC", "OE_n", "VCC"]
            delay_ns = 5

            [power]
            vcc = "VCC"
            gnd = "GND"

            [[output]]
            pin = "Y"
            expr = "!(A & B)"
            enable = "!OE_n"

            [[test]]
            name = "truth table"
            inputs = ["OE_n", "A", "B"]
            outputs = ["Y"]
            vectors = ["000 1", "001 1", "010 1", "011 0", "111 Z", "0Z1 X", "0Z0 1"]
            "#,
        )
        .unwrap()
    }

    /// What a spec's own test finds wrong with it, given these vectors.
    fn failures(mut spec: ChipSpec, vectors: &[&str]) -> Vec<String> {
        spec.tests[0].vectors = vectors.iter().map(|text| text.to_string()).collect();
        Arc::new(ChipDef::compile(spec).unwrap()).run_tests()
    }

    #[test]
    fn compiles_roles_and_delays() {
        let def = ChipDef::compile(nand_spec()).unwrap();
        assert_eq!(def.pin_count, 8);
        assert_eq!(def.width, 3);
        use PinRole::*;
        assert_eq!(
            def.roles,
            [Input, Input, Output, Gnd, Unused, Unused, Input, Vcc]
        );
        assert_eq!(
            def.watched,
            [true, true, false, true, false, false, true, true]
        );
        assert_eq!(def.outputs[0].delay, 5 * NS);
        assert_eq!(def.outputs[0].reads, [0, 1, 6]);
        assert_eq!(def.find_pin("3"), Some(2));
        assert_eq!(def.find_pin("y"), Some(2));
        assert_eq!(def.find_pin("9"), None);
        assert_eq!(def.find_pin("NC"), None);
        assert_eq!(def.test_count(), 7);
    }

    #[test]
    fn an_output_has_its_own_delay_or_the_chips_or_ten_nanoseconds() {
        let delay = |chip: Option<f64>, output: Option<f64>| {
            let mut spec = nand_spec();
            spec.delay_ns = chip;
            spec.outputs[0].delay_ns = output;
            ChipDef::compile(spec).unwrap().outputs[0].delay
        };
        assert_eq!(delay(Some(5.0), Some(30.0)), 30 * NS);
        assert_eq!(delay(None, Some(30.0)), 30 * NS);
        assert_eq!(delay(Some(5.0), None), 5 * NS);
        assert_eq!(delay(None, None), 10 * NS);
        // It is right to the picosecond, though in floating point 1000 times
        // 32.2 is a little more than 32200, and 1000 times 32.3 a little less
        // than 32300.
        assert_eq!(delay(Some(32.2), None), 32_200);
        assert_eq!(delay(Some(32.3), None), 32_300);
        // Nothing happens in no time at all: it takes a picosecond at least.
        assert_eq!(delay(Some(0.0), None), 1);
        assert_eq!(delay(Some(5.0), Some(0.0)), 1);
    }

    #[test]
    fn own_tests_pass_and_catch_a_wrong_spec() {
        let good = Arc::new(ChipDef::compile(nand_spec()).unwrap());
        assert_eq!(good.run_tests(), Vec::<String>::new());

        let mut wrong = nand_spec();
        wrong.outputs[0].expr = "A & B".to_string();
        let wrong = Arc::new(ChipDef::compile(wrong).unwrap());
        let failures = wrong.run_tests();
        assert_eq!(failures.len(), 5, "{failures:#?}");
        assert_eq!(
            failures[0],
            "truth table: vector 1 (\"000 1\"): Y is 0, expected 1"
        );
    }

    #[test]
    fn an_expected_output_is_one_state_and_a_dash_is_any() {
        // Every state that Y can be in, and OE_n, A and B that bring it about.
        // It makes no difference if X and Z are written small.
        for (inputs, state) in [
            ("011", '0'),
            ("000", '1'),
            ("0Z1", 'X'),
            ("0z1", 'X'),
            ("111", 'Z'),
        ] {
            for expected in ['0', '1', 'X', 'x', 'Z', 'z', '-'] {
                let vector = format!("{inputs} {expected}");
                let found = failures(nand_spec(), &[&vector]);
                let meant = expected.to_ascii_uppercase();
                assert_eq!(
                    found.is_empty(),
                    meant == state || meant == '-',
                    "whether {vector:?} passes while Y is {state}"
                );
                for failure in found {
                    let told = format!("Y is {state}, expected {meant}");
                    assert!(failure.ends_with(&told), "{failure}");
                }
            }
        }
    }

    #[test]
    fn a_vector_is_made_of_levels_and_nothing_else() {
        // An input can be 0, 1 or Z, and an expected output X or a dash as well.
        // Anything else is a slip of whoever wrote it, and must not pass for a
        // pin that is left alone or an output that does not matter.
        let accepted = |vector: &str| {
            let mut spec = nand_spec();
            spec.tests[0].vectors = vec![vector.into()];
            ChipDef::compile(spec).is_ok()
        };
        for c in '!'..='~' {
            let (input, output) = (format!("00{c} 1"), format!("000 {c}"));
            let valid = "01Zz".contains(c);
            assert_eq!(accepted(&input), valid, "whether {input:?} is accepted");
            let valid = "01ZzXx-".contains(c);
            assert_eq!(accepted(&output), valid, "whether {output:?} is accepted");
        }
    }

    #[test]
    fn an_output_that_may_or_may_not_be_driving_is_unknown() {
        // With an unknown enable it may be off, but it need not be.
        let mut spec = nand_spec();
        assert_eq!(
            failures(spec.clone(), &["111 Z", "Z11 X", "Z00 X"]),
            Vec::<String>::new()
        );
        // An open-drain output lets go for a 1; one that is unknown may just
        // as well be pulling low.
        spec.outputs[0].drive = DriveKind::OpenDrain;
        assert_eq!(
            failures(spec, &["011 0", "000 Z", "0Z0 Z", "0Z1 X"]),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_z_in_a_vector_leaves_the_pin_to_the_chip() {
        // One channel of a bus transceiver. DIR says which of its two sides
        // the chip drives; the test drives the other, and only that. A small z
        // is as good as a large one.
        let spec = parse_spec_toml(
            r#"
            name = "XCVR1"
            package = "DIP-8"
            pins = ["DIR", "A", "B", "GND", "NC", "NC", "NC", "VCC"]

            [power]
            vcc = "VCC"
            gnd = "GND"

            [[output]]
            pin = "B"
            expr = "A"
            enable = "DIR"

            [[output]]
            pin = "A"
            expr = "B"
            enable = "!DIR"

            [[test]]
            inputs = ["DIR", "A", "B"]
            outputs = ["A", "B"]
            vectors = ["10Z 00", "11z 11", "0Z0 00", "0z1 11"]
            "#,
        )
        .unwrap();
        let def = Arc::new(ChipDef::compile(spec).unwrap());
        assert_eq!(def.run_tests(), Vec::<String>::new());
        use PinRole::*;
        assert_eq!(
            def.roles,
            [Input, Bidir, Bidir, Gnd, Unused, Unused, Unused, Vcc]
        );
    }

    #[test]
    fn a_test_waits_until_the_last_output_has_settled() {
        // A delay line with three taps, each of which follows the pin of the
        // one before it: the first after 1 ns, the last after 201.
        let spec = parse_spec_toml(
            r#"
            name = "TAPS3"
            package = "DIP-8"
            pins = ["IN", "T1", "T2", "GND", "T3", "NC", "NC", "VCC"]
            delay_ns = 100

            [power]
            vcc = "VCC"
            gnd = "GND"

            [[output]]
            pin = "T1"
            expr = "IN"
            delay_ns = 1

            [[output]]
            pin = "T2"
            expr = "T1"

            [[output]]
            pin = "T3"
            expr = "T2"

            [[test]]
            inputs = ["IN"]
            outputs = ["T1", "T2", "T3"]
            vectors = ["0 000", "1 111", "0 000"]
            "#,
        )
        .unwrap();
        let def = Arc::new(ChipDef::compile(spec).unwrap());
        assert_eq!(def.run_tests(), Vec::<String>::new());
    }

    #[test]
    fn rejects_malformed_specs() {
        let broken = |edit: &dyn Fn(&mut ChipSpec)| {
            let mut spec = nand_spec();
            edit(&mut spec);
            let error = ChipDef::compile(spec).unwrap_err();
            assert_eq!(error.code, "bad_spec");
            error.message
        };
        assert!(broken(&|s| s.package = "QFN-8".into()).contains("unsupported package"));
        assert!(broken(&|s| s.package = "DIP-14".into()).contains("14 pins"));
        assert!(broken(&|s| s.pins[1] = "A".into()).contains("used twice"));
        assert!(broken(&|s| s.pins[1] = "7".into()).contains("bare number"));
        assert!(broken(&|s| s.outputs[0].expr = "A & Q".into()).contains("unknown pin"));
        assert!(broken(&|s| s.outputs[0].expr = "A & VCC".into()).contains("reads power pin"));
        assert!(broken(&|s| s.outputs[0].pin = "GND".into()).contains("power pin"));
        assert!(broken(&|s| s.outputs.push(s.outputs[0].clone())).contains("defined twice"));
        assert!(broken(&|s| s.tests[0].vectors[0] = "00 1".into()).contains("3 input"));
        assert!(broken(&|s| s.tests[0].vectors[0] = "002 1".into()).contains("0, 1 or Z"));
        assert!(broken(&|s| s.spec_version = 99).contains("not supported"));
        assert!(broken(&|s| s.name = "my chip".into()).contains("letters"));
        assert!(broken(&|s| s.delay_ns = Some(-1.0)).contains("out of range"));
    }

    #[test]
    fn part_numbers_are_letters_digits_dashes_and_underscores() {
        // The name of a chip is one, and so is every one of its aliases.
        let accepted = |name: &str, alias: &str| {
            let mut spec = nand_spec();
            spec.name = name.into();
            spec.aliases = vec!["7400".into(), alias.into()];
            ChipDef::compile(spec).is_ok()
        };
        for (text, valid) in [
            ("AT28C64B-15PU", true),
            ("my_nand", true),
            ("my nand", false),
            ("NAND/2", false),
            ("", false),
        ] {
            assert_eq!(accepted(text, "74LS00"), valid, "{text:?} as the name");
            assert_eq!(accepted("TEST00", text), valid, "{text:?} as an alias");
        }
    }

    #[test]
    fn whatever_a_pin_may_be_called_can_stand_in_an_expression() {
        // Letters, digits and `_` in any order, as long as it is no number.
        for name in ["a", "A1", "1A", "A_", "_A", "_1"] {
            let mut spec = nand_spec();
            spec.pins[0] = name.into();
            spec.outputs[0].expr = format!("!({name} & B)");
            spec.tests[0].inputs[1] = name.into();
            let def = ChipDef::compile(spec).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(Arc::new(def).run_tests(), Vec::<String>::new(), "{name}");
        }
    }

    fn counter_spec() -> ChipSpec {
        parse_spec_toml(
            r#"
            name = "DIV4"
            package = "DIP-8"
            pins = ["CLK", "CLR_n", "EN", "Q0", "GND", "Q1", "NC", "VCC"]

            [power]
            vcc = "VCC"
            gnd = "GND"

            [[register]]
            name = "b0"
            clock = "CLK"
            clear = "!CLR_n"
            enable = "EN"
            next = "!b0"

            [[register]]
            name = "b1"
            clock = "CLK"
            clear = "!CLR_n"
            enable = "EN"
            next = "b1 ^ b0"

            [[output]]
            pin = "Q0"
            expr = "b0"

            [[output]]
            pin = "Q1"
            expr = "b1"

            [[test]]
            name = "counts to three and wraps"
            inputs = ["CLR_n", "EN", "CLK"]
            outputs = ["Q1", "Q0"]
            vectors = [
                "010 00", "110 00", "111 01", "110 01", "111 10", "110 10", "111 11",
                "100 11", "101 11", "110 11", "111 00",
            ]
            "#,
        )
        .unwrap()
    }

    #[test]
    fn registers_compile_and_count() {
        let def = Arc::new(ChipDef::compile(counter_spec()).unwrap());
        assert_eq!(def.registers.len(), 2);
        assert_eq!(def.run_tests(), Vec::<String>::new());
        use PinRole::*;
        // Pins that only feed registers are inputs all the same.
        assert_eq!(
            def.roles,
            [Input, Input, Input, Output, Gnd, Output, Unused, Vcc]
        );
        // An output depends on every pin behind the register it shows.
        assert_eq!(def.outputs[0].reads, [0, 1, 2]);
        assert_eq!(
            def.watched,
            [true, true, true, false, true, false, false, true]
        );
    }

    #[test]
    fn rejects_malformed_registers() {
        let broken = |edit: &dyn Fn(&mut ChipSpec)| {
            let mut spec = counter_spec();
            edit(&mut spec);
            ChipDef::compile(spec).unwrap_err().message
        };
        assert!(broken(&|s| s.registers[0].name = "EN".into()).contains("same name as a pin"));
        assert!(broken(&|s| s.registers[1].name = "b0".into()).contains("used twice"));
        assert!(broken(&|s| s.registers[0].name = "9".into()).contains("bare number"));
        assert!(broken(&|s| s.registers[1].clock = "b0".into()).contains("may only read pins"));
        assert!(
            broken(&|s| s.registers[1].clear = Some("b0".into())).contains("may only read pins")
        );
        assert!(
            broken(&|s| s.registers[1].preset = Some("b0".into())).contains("may only read pins")
        );
        assert!(broken(&|s| s.registers[0].next = "nope".into()).contains("unknown pin"));
        assert!(broken(&|s| s.registers[0].clock = "VCC".into()).contains("reads power pin"));
        let text = "name = \"T\"\npackage = \"DIP-4\"\npins = [\"A\", \"B\", \"C\", \"D\"]\n\
                    [[register]]\nname = \"r\"\nclock = \"A\"\nnext = \"B\"\nreset = \"C\"\n";
        assert!(
            parse_spec_toml(text)
                .unwrap_err()
                .message
                .contains("unknown field `reset`")
        );
    }

    #[test]
    fn wherever_a_spec_names_a_pin_it_has_to_be_one_that_will_do() {
        // A spec with something in every place that can name a pin.
        let mut spec = counter_spec();
        spec.registers[0].preset = Some("0".into());
        spec.outputs[0].enable = Some("1".into());
        let good = serde_json::to_value(spec).unwrap();
        let signals = [
            "/register/0/clock",
            "/register/0/next",
            "/register/0/enable",
            "/register/0/clear",
            "/register/0/preset",
            "/output/0/pin",
            "/output/0/expr",
            "/output/0/enable",
            "/test/0/inputs/0",
        ];
        let refusal = |place: &str, name: &str| {
            let mut spec = good.clone();
            *spec.pointer_mut(place).unwrap() = name.into();
            let Err(error) = ChipDef::compile(serde_json::from_value(spec).unwrap()) else {
                panic!("{name} is accepted in {place}")
            };
            assert_eq!(error.code, "bad_spec");
            assert!(error.message.contains("DIV4"), "{}", error.message);
            error.message
        };
        // There can be several pins called NC, and nothing is connected to any
        // of them: it is as if they had no name.
        for place in signals
            .into_iter()
            .chain(["/test/0/outputs/0", "/power/vcc", "/power/gnd"])
        {
            for name in ["NC", "Q9"] {
                let message = refusal(place, name);
                assert!(message.contains(name), "{place}: {message}");
            }
        }
        // The supply is no signal, and it takes two pins.
        for place in signals.into_iter().chain(["/power/gnd"]) {
            let message = refusal(place, "VCC");
            assert!(message.contains("power"), "{place}: {message}");
        }
    }

    #[test]
    fn an_output_depends_on_the_pins_behind_any_number_of_registers() {
        // A ring of three bits, each with a clock of its own. Whatever is wrong
        // at one of these pins can come round to Q.
        let spec = parse_spec_toml(
            r#"
            name = "RING3"
            package = "DIP-8"
            pins = ["D", "C1", "C2", "GND", "C3", "Q", "NC", "VCC"]

            [power]
            vcc = "VCC"
            gnd = "GND"

            [[register]]
            name = "r1"
            clock = "C1"
            next = "r3 ^ D"

            [[register]]
            name = "r2"
            clock = "C2"
            next = "r1"

            [[register]]
            name = "r3"
            clock = "C3"
            next = "r2"

            [[output]]
            pin = "Q"
            expr = "r3"
            "#,
        )
        .unwrap();
        let def = ChipDef::compile(spec).unwrap();
        let reads = def.outputs[0].reads.iter().map(|&pin| def.pin_name(pin));
        let expected = BTreeSet::from(["D", "C1", "C2", "C3"]);
        assert_eq!(reads.collect::<BTreeSet<_>>(), expected);
    }

    #[test]
    fn a_vector_has_one_character_for_each_pin_of_the_test() {
        // Three inputs and two outputs. An output that is left out would not
        // be compared with anything, and nobody would know.
        for vector in ["01 00", "0100 00", "010 0", "010 000", "01000", "010 00 0"] {
            let mut spec = counter_spec();
            spec.tests[0].vectors = vec![vector.into()];
            let Err(error) = ChipDef::compile(spec) else {
                panic!("{vector:?} is accepted")
            };
            assert_eq!(error.code, "bad_spec");
            let named = format!("vector {vector:?}");
            assert!(error.message.contains(&named), "{}", error.message);
        }
    }

    #[test]
    fn unknown_keys_are_errors_not_silently_ignored() {
        let text = "name = \"T\"\npackage = \"DIP-8\"\npins = []\ndelay = 5\n";
        assert_eq!(parse_spec_toml(text).unwrap_err().code, "bad_spec");
    }

    #[test]
    fn a_misspelled_key_is_an_error_in_every_table() {
        let good = serde_json::to_value(counter_spec()).unwrap();
        for table in ["", "/power", "/register/0", "/output/0", "/test/0"] {
            let mut spec = good.clone();
            spec.pointer_mut(table).unwrap()["enabel"] = "EN".into();
            let read = serde_json::from_value::<ChipSpec>(spec);
            assert!(
                read.is_err_and(|e| e.to_string().contains("unknown field `enabel`")),
                "the key is let through in {table:?}"
            );
        }
    }

    #[test]
    fn a_spec_is_saved_with_all_that_is_in_it() {
        // Every key there is. One that is not used is left out of a file, and
        // that must not happen to any other.
        let written = json!({
            "spec_version": 1,
            "name": "Latch-1b_OD",
            "aliases": ["My_Latch", "LATCH-1"],
            "title": "One bit, open drain",
            "description": "Loads at the falling edge of CLK_n.",
            "package": "DIP-14W",
            "pins": ["D", "CLK_n", "EN", "SET", "CLR", "OE", "VSS",
                     "Q_n", "NC", "NC", "NC", "NC", "NC", "VDD"],
            "delay_ns": 7.5,
            "power": {"vcc": "VDD", "gnd": "VSS"},
            "register": [{"name": "bit", "clock": "!CLK_n", "next": "D",
                          "enable": "EN", "clear": "CLR", "preset": "SET"}],
            "output": [{"pin": "Q_n", "expr": "!bit", "enable": "OE",
                        "drive": "open_drain", "delay_ns": 12.5}],
            "test": [{"name": "set and clear",
                      "inputs": ["D", "CLK_n", "EN", "SET", "CLR", "OE"],
                      "outputs": ["Q_n"],
                      "vectors": ["010001 X", "010101 0", "010011 Z", "010100 Z"]}],
        });
        let def = ChipDef::compile(serde_json::from_value(written.clone()).unwrap()).unwrap();
        // A project keeps the specs of its own chips under their names, and
        // reads them back when it is opened.
        assert_eq!(def.name, "Latch-1b_OD");
        let chips = BTreeMap::from([(def.name.clone(), def.spec.clone())]);
        let saved = serde_json::to_value(chips).unwrap();
        for (key, value) in written.as_object().unwrap() {
            assert_eq!(saved["Latch-1b_OD"][key], *value, "{key}");
        }
        let library = Library::from_specs(&serde_json::from_value(saved).unwrap()).unwrap();
        let opened = library.get("Latch-1b_OD").unwrap();
        assert_eq!(opened.spec, def.spec);
        assert_eq!(opened.run_tests(), Vec::<String>::new());
    }

    #[test]
    fn packages() {
        assert_eq!(parse_package("DIP-14"), Ok((14, 3)));
        assert_eq!(parse_package("dip16"), Ok((16, 3)));
        assert_eq!(parse_package("PDIP-8"), Ok((8, 3)));
        assert_eq!(parse_package("DIP-28W"), Ok((28, 6)));
        for bad in [
            "DIP", "DIP-", "DIP-7", "DIP-2", "DIP-66", "SOIC-14", "DIP-+8", "DIP-1x",
        ] {
            assert!(parse_package(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_spec_names_every_pin_of_its_package_and_no_more() {
        let spec = |package: &str, pins: usize| ChipSpec {
            package: package.into(),
            pins: vec!["NC".into(); pins],
            power: None,
            outputs: Vec::new(),
            tests: Vec::new(),
            ..nand_spec()
        };
        // The smallest package there is, and the largest.
        for (package, pins) in [("DIP-4", 4), ("DIP-64W", 64)] {
            let def = ChipDef::compile(spec(package, pins)).unwrap();
            assert_eq!(def.pin_count, pins);
            for wrong in [pins - 1, pins + 1] {
                let Err(error) = ChipDef::compile(spec(package, wrong)) else {
                    panic!("{package} is accepted with {wrong} pins")
                };
                assert!(
                    error.message.contains(&format!("`pins` lists {wrong}")),
                    "{}",
                    error.message
                );
            }
        }
    }

    #[test]
    fn every_builtin_chip_passes_its_own_tests() {
        let library = Library::default();
        let mut count = 0;
        for (def, is_builtin) in library.iter() {
            assert!(is_builtin);
            assert!(def.test_count() > 0, "{} has no test vectors", def.name);
            assert_eq!(def.run_tests(), Vec::<String>::new(), "{}", def.name);
            assert!(
                def.vcc.is_some() && def.gnd.is_some(),
                "{} has no power pins",
                def.name
            );
            count += 1;
        }
        assert_eq!(count, BUILTIN_SPECS.len());
    }

    #[test]
    fn pin_names_that_differ_only_in_case_stay_distinct() {
        // The 74LS48 has BCD inputs A-D and segment outputs a-g.
        let library = Library::default();
        let decoder = library.get("7448").unwrap();
        assert_eq!(decoder.find_pin("A"), Some(6));
        assert_eq!(decoder.find_pin("a"), Some(12));
        assert_eq!(decoder.find_pin("lt_n"), Some(2));
    }

    #[test]
    fn lookup_ignores_case_and_knows_aliases() {
        let library = Library::default();
        assert_eq!(library.get("74hc00").unwrap().name, "74HC00");
        assert_eq!(library.get("7400").unwrap().name, "74HC00");
        assert_eq!(library.get(" 74LS04 ").unwrap().name, "74HC04");
        assert!(library.get("74HC999").is_none());
        assert_eq!(library.require("nope").unwrap_err().code, "unknown_chip");
    }

    #[test]
    fn aliases_are_found_in_any_case_too() {
        let mut library = Library::default();
        let mut spec = nand_spec();
        spec.aliases = vec!["MyNand".into()];
        library
            .insert(Arc::new(ChipDef::compile(spec).unwrap()))
            .unwrap();
        for (typed, name) in [
            ("74ls00", "74HC00"),
            ("74Hct161", "74HC161"),
            ("mynand", "TEST00"),
            ("MYNAND", "TEST00"),
        ] {
            let found = library.get(typed).map(|def| def.name.as_str());
            assert_eq!(found, Some(name), "{typed}");
        }
    }

    #[test]
    fn a_chip_comes_before_another_that_has_its_name_as_an_alias() {
        // The built-in 74HC00 can be called 7400 as well. A project can have a
        // chip for which it is the other way round, and nobody could place one
        // of the two if either were taken for the other.
        let mut library = Library::default();
        let mut spec = nand_spec();
        spec.name = "7400".into();
        spec.aliases = vec!["74HC00".into()];
        library
            .insert(Arc::new(ChipDef::compile(spec).unwrap()))
            .unwrap();
        assert_eq!(library.get("7400").unwrap().name, "7400");
        assert_eq!(library.get("74HC00").unwrap().name, "74HC00");
    }

    #[test]
    fn whoever_asks_for_an_unknown_chip_is_told_which_ones_there_are() {
        let mut library = Library::default();
        library
            .insert(Arc::new(ChipDef::compile(nand_spec()).unwrap()))
            .unwrap();
        let error = library.require("74HC999").unwrap_err();
        assert_eq!(error.code, "unknown_chip");
        // The built-in ones and the project's own, each of them set off from the
        // next, and the one that was asked for.
        let told: Vec<&str> = error
            .message
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .collect();
        let builtin = BUILTIN_SPECS.iter().map(|&(name, _)| name);
        for name in builtin.chain(["TEST00", "74HC999"]) {
            assert!(told.contains(&name), "no {name} in: {}", error.message);
        }
    }

    #[test]
    fn custom_chips_cannot_shadow_builtins() {
        let mut library = Library::default();
        let mut spec = nand_spec();
        library
            .insert(Arc::new(ChipDef::compile(spec.clone()).unwrap()))
            .unwrap();
        assert_eq!(library.get("test00").unwrap().name, "TEST00");
        spec.name = "74hc00".into();
        let error = library
            .insert(Arc::new(ChipDef::compile(spec).unwrap()))
            .unwrap_err();
        assert_eq!(error.code, "bad_spec");
    }
}
