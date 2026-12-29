//! The project: what has been built on the board.
//!
//! This is the document that gets saved, loaded, diffed and undone. It is
//! purely physical: which part sits in which holes. Connectivity is never
//! stored; it is derived by [`crate::netlist`]. The JSON form is meant to be
//! read and written by people and agents as well as by the UI, so ids are
//! short and human (`U1`, `R2`, `W3`) and every field is checked on the way
//! in: an unknown key is an error, not something to ignore.

use std::collections::{BTreeMap, BTreeSet};
use std::{fmt, io};

use serde::de::{self, Deserializer};
use serde::{Deserialize, Serialize, Serializer};
use serde_json::{Map, Value as Json};

use crate::board::{
    Antenna, BoardKind, Hole, antenna_holes, board_footprint, dip_footprint, header_footprint,
};
use crate::chip::{ChipSpec, Library};
use crate::error::{Error, Result, bail, err};

pub const SCHEMA_VERSION: u32 = 1;

pub const WIRE_COLORS: [&str; 10] = [
    "red", "black", "yellow", "green", "blue", "orange", "white", "purple", "brown", "gray",
];
pub const LED_COLORS: [&str; 6] = ["red", "green", "yellow", "blue", "white", "orange"];

fn default_schema_version() -> u32 {
    SCHEMA_VERSION
}

fn default_wire_color() -> String {
    "green".to_string()
}

fn default_led_color() -> String {
    "red".to_string()
}

fn default_ohms() -> f64 {
    1000.0
}

fn default_volts() -> f64 {
    5.0
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Write whole numbers without a trailing `.0` (`330`, not `330.0`).
fn tidy_number<S: Serializer>(value: &f64, s: S) -> std::result::Result<S::Ok, S::Error> {
    if value.fract() == 0.0 && (0.0..9e15).contains(value) {
        s.serialize_u64(*value as u64)
    } else {
        s.serialize_f64(*value)
    }
}

/// JSON on a single line, but with a space after every `:` and `,`.
struct OneLine;

impl serde_json::ser::Formatter for OneLine {
    fn begin_array_value<W: ?Sized + io::Write>(
        &mut self,
        w: &mut W,
        first: bool,
    ) -> io::Result<()> {
        if first { Ok(()) } else { w.write_all(b", ") }
    }

    fn begin_object_key<W: ?Sized + io::Write>(
        &mut self,
        w: &mut W,
        first: bool,
    ) -> io::Result<()> {
        if first { Ok(()) } else { w.write_all(b", ") }
    }

    fn begin_object_value<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        w.write_all(b": ")
    }
}

fn one_line<T: Serialize>(value: &T) -> String {
    let mut buffer = Vec::new();
    let mut serializer = serde_json::Serializer::with_formatter(&mut buffer, OneLine);
    value
        .serialize(&mut serializer)
        .expect("project data always serializes");
    String::from_utf8(buffer).expect("serde_json writes UTF-8")
}

/// What has been flashed into a computer: the files it boots from.
///
/// These are names of files, not their contents: a kernel is tens of
/// megabytes, and a project file is meant to be read. A name that is not
/// absolute is looked for next to the project file. Reading them is the
/// business of whoever runs the processor (see the `highball-cosim` crate);
/// this crate only keeps the names.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Firmware {
    /// The program the processor starts in, an ELF file: a bare-metal
    /// program, or (in the computer module) the boot firmware, OpenSBI,
    /// that starts a kernel.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub elf: String,
    /// A kernel image: for the module's boot firmware to start, or for a
    /// Raspberry Pi to start in.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub kernel: String,
    /// The device tree the kernel is given. A Raspberry Pi's; the computer
    /// module makes its own.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub dtb: String,
    /// The kernel's initial file system.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub initrd: String,
    /// The kernel's command line.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub bootargs: String,
    /// The image of an SD card, in a Raspberry Pi's slot.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sd: String,
    /// The image of an ESP32's flash, as ESP-IDF, Arduino or MicroPython
    /// make it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub image: String,
}

impl Firmware {
    /// Nothing has been flashed: the computer has nothing to run.
    pub fn is_blank(&self) -> bool {
        *self == Firmware::default()
    }

    /// The names of the files it names, with what each is.
    pub fn files(&self) -> [(&'static str, &str); 6] {
        [
            ("elf", &self.elf),
            ("kernel", &self.kernel),
            ("dtb", &self.dtb),
            ("initrd", &self.initrd),
            ("sd", &self.sd),
            ("image", &self.image),
        ]
    }

    /// The same names, to be changed: every text of it that names a file.
    pub fn files_mut(&mut self) -> [&mut String; 6] {
        [
            &mut self.elf,
            &mut self.kernel,
            &mut self.dtb,
            &mut self.initrd,
            &mut self.sd,
            &mut self.image,
        ]
    }

    fn check(&self, computer: ComputerKind) -> Result<()> {
        if self.is_blank() {
            return Ok(());
        }
        // The image of a flash chip is for the one computer that has one.
        if !self.image.is_empty() {
            match computer {
                ComputerKind::Module => bail!(
                    "bad_part",
                    "the computer module has no flash chip to start from: \"image\" is for an \
                     ESP32"
                ),
                ComputerKind::Pi4 => bail!(
                    "bad_part",
                    "a Raspberry Pi has no flash chip to start from: \"image\" is for an ESP32 \
                     (the image of a Pi's card is its \"sd\")"
                ),
                ComputerKind::Esp32 => {}
            }
        }
        match computer {
            ComputerKind::Module => {
                if self.elf.is_empty() {
                    bail!(
                        "bad_part",
                        "firmware needs an \"elf\" to start in: a kernel, an initrd and boot \
                         arguments are for the boot firmware to use"
                    );
                }
                if !self.dtb.is_empty() || !self.sd.is_empty() {
                    bail!(
                        "bad_part",
                        "the computer module makes its own device tree and has no card slot: \
                         \"dtb\" and \"sd\" are for a Raspberry Pi"
                    );
                }
            }
            ComputerKind::Pi4 => match (self.elf.is_empty(), self.kernel.is_empty()) {
                (true, true) => bail!(
                    "bad_part",
                    "a Raspberry Pi needs something to start in: a \"kernel\", or an \"elf\" \
                     (a program with no system under it)"
                ),
                (false, false) => bail!(
                    "bad_part",
                    "a Raspberry Pi starts in a \"kernel\" or in an \"elf\", not in both"
                ),
                (true, false) if self.dtb.is_empty() => bail!(
                    "bad_part",
                    "a kernel on a Raspberry Pi needs the Pi's device tree: name it as \"dtb\""
                ),
                _ => {}
            },
            ComputerKind::Esp32 => {
                // Every field there is: with one more, this has to say
                // whether it is an ESP32's.
                let Firmware {
                    elf,
                    kernel,
                    dtb,
                    initrd,
                    bootargs,
                    sd,
                    image,
                } = self;
                let others = [
                    ("kernel", kernel),
                    ("dtb", dtb),
                    ("initrd", initrd),
                    ("bootargs", bootargs),
                    ("sd", sd),
                ];
                if let Some((what, _)) = others.iter().find(|(_, text)| !text.is_empty()) {
                    bail!(
                        "bad_part",
                        "an ESP32 has no kernel to start and no card slot: it takes an \"image\" \
                         (of its flash, as ESP-IDF, Arduino or MicroPython make it) or an \"elf\" \
                         (a program with nothing under it), and has no use for \"{what}\""
                    );
                }
                if !image.is_empty() && !elf.is_empty() {
                    bail!(
                        "bad_part",
                        "an ESP32 starts in an \"image\" or in an \"elf\", not in both"
                    );
                }
            }
        }
        for (what, text) in self
            .files()
            .into_iter()
            .chain([("bootargs", &*self.bootargs)])
        {
            if text.chars().any(char::is_control) {
                bail!(
                    "bad_part",
                    "firmware {what} {text:?} has a control character in it"
                );
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub board: BoardKind,
    #[serde(default)]
    pub parts: Vec<Part>,
    /// Custom chip specs, embedded so the file is self-contained.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub chips: BTreeMap<String, ChipSpec>,
}

/// One thing plugged into the board, wires included.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Part {
    pub id: String,
    #[serde(flatten)]
    pub spec: PartSpec,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PartSpec {
    /// A jumper wire between two holes.
    Wire {
        from: Hole,
        to: Hole,
        #[serde(default = "default_wire_color")]
        color: String,
    },
    Resistor {
        a: Hole,
        b: Hole,
        #[serde(default = "default_ohms", serialize_with = "tidy_number")]
        ohms: f64,
    },
    Led {
        anode: Hole,
        cathode: Hole,
        #[serde(default = "default_led_color")]
        color: String,
    },
    /// Momentary push button: closed only while it is held.
    Button { a: Hole, b: Hole },
    /// Toggle switch: stays where it was put.
    Switch {
        a: Hole,
        b: Hole,
        #[serde(default, skip_serializing_if = "is_false")]
        closed: bool,
    },
    /// A DC supply with its two leads plugged into the board.
    Power {
        vcc: Hole,
        gnd: Hole,
        #[serde(default = "default_volts", serialize_with = "tidy_number")]
        volts: f64,
    },
    /// A DIP chip. `at` is the hole of pin 1.
    Chip { chip: String, at: Hole },
    /// A one-digit seven-segment LED display, common cathode. `at` is the
    /// hole of pin 1; the package sits like a wide DIP.
    SevenSegment {
        at: Hole,
        #[serde(default = "default_led_color")]
        color: String,
    },
    /// A single-board computer: a 64-bit RISC-V processor with sixteen
    /// general-purpose pins and a video output, on a module that sits like a
    /// wide DIP. `at` is the hole of pin 1. What it runs is its `firmware`.
    Computer {
        at: Hole,
        #[serde(default, skip_serializing_if = "Firmware::is_blank")]
        firmware: Firmware,
    },
    /// A Raspberry Pi 4 Model B, by the forty pins of its header, brought
    /// onto the board two rows wide. `at` is the hole of pin 1. The Pi
    /// itself is beside the board, with a supply of its own.
    RaspberryPi {
        at: Hole,
        #[serde(default, skip_serializing_if = "Firmware::is_blank")]
        firmware: Firmware,
    },
    /// An ESP32-DevKitC V4: an ESP32 on its development board, which stands
    /// on the thirty-eight pins of its two headers, 1.0" apart. `at` is the
    /// hole of pin 1. It is fed through its USB socket, not from the board.
    Esp32 {
        at: Hole,
        #[serde(default, skip_serializing_if = "Firmware::is_blank")]
        firmware: Firmware,
    },
    /// A screen for a computer's video output. Its three pins stand in one
    /// row, `at` being the hole of pin 1; the panel itself hangs off the edge
    /// of the board.
    Screen { at: Hole },
}

/// Pin names of the seven-segment display, pin 1 first: the usual pinout of
/// a 0.56" single digit. Both `com` pins are the common cathode.
pub const DISPLAY_PINS: [&str; 10] = ["e", "d", "com", "c", "dp", "b", "a", "com2", "f", "g"];
/// Row spacing of the display package, in hole pitches (0.6").
pub const DISPLAY_WIDTH: u8 = 6;

/// Pin names of the computer module, pin 1 first. Sixteen general-purpose
/// pins, the video output, and a reset input that is pulled high inside the
/// module: tie it low to hold the processor in reset.
pub const COMPUTER_PINS: [&str; 20] = [
    "GP0", "GP1", "GP2", "GP3", "GP4", "GP5", "GP6", "GP7", "VIDEO", "GND", "GP8", "GP9", "GP10",
    "GP11", "GP12", "GP13", "GP14", "GP15", "RST", "VCC",
];
/// Row spacing of the computer module, in hole pitches (0.6").
pub const COMPUTER_WIDTH: u8 = 6;
/// How many general-purpose pins the computer has: `GP0` up to `GP15`.
pub const COMPUTER_GPIOS: usize = 16;
/// Where the other pins are in [`COMPUTER_PINS`].
pub const COMPUTER_VIDEO: usize = 8;
pub const COMPUTER_GND: usize = 9;
pub const COMPUTER_RST: usize = 18;
pub const COMPUTER_VCC: usize = 19;

/// The place of general-purpose pin `line` (`GP0` is line 0) in
/// [`COMPUTER_PINS`].
pub const fn computer_gpio_pin(line: usize) -> usize {
    if line < 8 { line } else { line + 2 }
}

/// A Raspberry Pi's header, pin 1 first, numbered as the Pi numbers them:
/// odd pins in one row, even pins in the other. A general-purpose pin is
/// called by its GPIO number, which is not its pin number. The power and
/// ground pins that there are several of have their pin number after the
/// first: `GND` is pin 6, `GND_9` pin 9.
pub const PI_PINS: [&str; 40] = [
    "3V3", "5V", "GPIO2", "5V_4", "GPIO3", "GND", "GPIO4", "GPIO14", "GND_9", "GPIO15", "GPIO17",
    "GPIO18", "GPIO27", "GND_14", "GPIO22", "GPIO23", "3V3_17", "GPIO24", "GPIO10", "GND_20",
    "GPIO9", "GPIO25", "GPIO11", "GPIO8", "GND_25", "GPIO7", "GPIO0", "GPIO1", "GPIO5", "GND_30",
    "GPIO6", "GPIO12", "GPIO13", "GND_34", "GPIO19", "GPIO16", "GPIO26", "GPIO20", "GND_39",
    "GPIO21",
];
/// Row spacing of the Pi's pins on the board, in hole pitches (0.6").
pub const PI_WIDTH: u8 = 6;
/// Where `GPIO0` to `GPIO27` are in [`PI_PINS`].
const PI_LINES: [usize; 28] = [
    26, 27, 2, 4, 6, 28, 30, 25, 23, 20, 18, 22, 31, 32, 7, 9, 35, 10, 11, 34, 37, 39, 14, 15, 17,
    21, 36, 12,
];
/// The pins of [`PI_PINS`] that the Pi's own supply holds high (3.3 V and
/// 5 V), and those it holds at ground.
pub const PI_HIGH: [usize; 4] = [0, 1, 3, 16];
pub const PI_GROUND: [usize; 8] = [5, 8, 13, 19, 24, 29, 33, 38];

/// The pins of an ESP32-DevKitC V4, pin 1 first, numbered round the board
/// as a chip's are: 1 to 19 are its header J2 from the antenna end, 20 to 38
/// its header J3 from the USB end, so that 1 and 38 face each other. A
/// general-purpose pin is called by its GPIO number, and the grounds that
/// come after the first have their pin number, as on a Raspberry Pi. `D2`,
/// `D3`, `CMD`, `CLK`, `D0` and `D1` are the six positions that this board
/// connects to nothing: its module keeps those pads for its own flash.
pub const ESP32_PINS: [&str; 38] = [
    "3V3", "EN", "GPIO36", "GPIO39", "GPIO34", "GPIO35", "GPIO32", "GPIO33", "GPIO25", "GPIO26",
    "GPIO27", "GPIO14", "GPIO12", "GND", "GPIO13", "D2", "D3", "CMD", "5V", "CLK", "D0", "D1",
    "GPIO15", "GPIO2", "GPIO0", "GPIO4", "GPIO16", "GPIO17", "GPIO5", "GPIO18", "GPIO19", "GND_32",
    "GPIO21", "GPIO3", "GPIO1", "GPIO22", "GPIO23", "GND_38",
];
/// What is printed on the board beside each pin of [`ESP32_PINS`].
pub const ESP32_LABELS: [&str; 38] = [
    "3V3", "EN", "VP", "VN", "34", "35", "32", "33", "25", "26", "27", "14", "12", "GND", "13",
    "D2", "D3", "CMD", "5V", "CLK", "D0", "D1", "15", "2", "0", "4", "16", "17", "5", "18", "19",
    "GND", "21", "RX", "TX", "22", "23", "GND",
];
/// Row spacing of the board's two headers, in hole pitches (1.0").
pub const ESP32_WIDTH: u8 = 10;
/// Its module's antenna, which hangs over the end of the board at pin 1:
/// 6.04 mm beyond it, and 18 mm wide, as Espressif draws the board.
pub const ESP32_ANTENNA: Antenna = Antenna {
    reach: 604,
    width: 1800,
};
/// Where `GPIO0` to `GPIO39` are in [`ESP32_PINS`], as the names there say:
/// fourteen of them are not on the headers, and have no pin.
const ESP32_LINES: [Option<usize>; 40] = {
    let mut lines = [None; 40];
    let mut pin = 0;
    while pin < ESP32_PINS.len() {
        if let [b'G', b'P', b'I', b'O', digits @ ..] = ESP32_PINS[pin].as_bytes() {
            let (mut line, mut digit) = (0, 0);
            while digit < digits.len() {
                line = 10 * line + (digits[digit] - b'0') as usize;
                digit += 1;
            }
            lines[line] = Some(pin);
        }
        pin += 1;
    }
    lines
};
/// The enable pin in [`ESP32_PINS`]: pulled high on the board, and held
/// low to keep the ESP32 in reset.
pub const ESP32_EN: usize = 1;
/// The pins of [`ESP32_PINS`] that the board's own supply holds high (3.3 V
/// and 5 V), and those it holds at ground.
pub const ESP32_HIGH: [usize; 2] = [0, 18];
pub const ESP32_GROUND: [usize; 3] = [13, 31, 37];
/// The six positions of [`ESP32_PINS`] that are connected to nothing.
pub const ESP32_UNCONNECTED: [usize; 6] = [15, 16, 17, 19, 20, 21];

/// A push button on the board that a computer comes on: for as long as it
/// is held, a pin of the computer is at the board's own ground.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OwnButton {
    /// What a command calls it.
    pub name: &'static str,
    /// What is printed beside it.
    pub label: &'static str,
    /// The pin, by its place among the pins of the computer.
    pub pin: usize,
}

/// The two buttons of the ESP32's board, beside its USB socket. EN is on the
/// enable pin, and so holds the ESP32 in reset. Boot is on `GPIO0`: what is
/// on that pin as the ESP32 starts says whether it starts what is in its
/// flash, and from then on it is a pin like any other.
pub const ESP32_BUTTONS: [OwnButton; 2] = [
    OwnButton {
        name: "en",
        label: "EN",
        pin: ESP32_EN,
    },
    OwnButton {
        name: "boot",
        label: "Boot",
        pin: 24,
    },
];

/// The computers there are to put on a board.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComputerKind {
    /// The computer module: 64-bit RISC-V, sixteen pins, powered from the
    /// board.
    Module,
    /// A Raspberry Pi 4 Model B.
    Pi4,
    /// An ESP32-DevKitC V4, carrying an ESP32-WROOM-32E.
    Esp32,
}

impl ComputerKind {
    /// Its pins by name, pin 1 first.
    pub fn pins(self) -> &'static [&'static str] {
        match self {
            ComputerKind::Module => &COMPUTER_PINS,
            ComputerKind::Pi4 => &PI_PINS,
            ComputerKind::Esp32 => &ESP32_PINS,
        }
    }

    /// The row spacing of its pins, in hole pitches.
    pub fn width(self) -> u8 {
        match self {
            ComputerKind::Module => COMPUTER_WIDTH,
            ComputerKind::Pi4 => PI_WIDTH,
            ComputerKind::Esp32 => ESP32_WIDTH,
        }
    }

    /// How many general-purpose lines its processor has, counted from 0:
    /// `GP0` or `GPIO0` is line 0. An ESP32 numbers its own up to `GPIO39`,
    /// and not every number has a pin (see [`ComputerKind::line_pin`]).
    pub fn lines(self) -> usize {
        match self {
            ComputerKind::Module => COMPUTER_GPIOS,
            ComputerKind::Pi4 => PI_LINES.len(),
            ComputerKind::Esp32 => ESP32_LINES.len(),
        }
    }

    /// The place among its pins of general-purpose line `line`, if that
    /// line has a pin.
    pub fn line_pin(self, line: usize) -> Option<usize> {
        match self {
            ComputerKind::Module => (line < COMPUTER_GPIOS).then(|| computer_gpio_pin(line)),
            ComputerKind::Pi4 => PI_LINES.get(line).copied(),
            ComputerKind::Esp32 => ESP32_LINES.get(line).copied().flatten(),
        }
    }

    /// Whether its pins count across the two rows, as a header's do (1 and
    /// 2 face each other), and not around them as a chip's.
    pub fn counts_across(self) -> bool {
        match self {
            ComputerKind::Module | ComputerKind::Esp32 => false,
            ComputerKind::Pi4 => true,
        }
    }

    /// The pins that a supply of its own holds high, and those it holds at
    /// ground. The module has none: it is powered from the board.
    pub fn supply(self) -> (&'static [usize], &'static [usize]) {
        match self {
            ComputerKind::Module => (&[], &[]),
            ComputerKind::Pi4 => (&PI_HIGH, &PI_GROUND),
            ComputerKind::Esp32 => (&ESP32_HIGH, &ESP32_GROUND),
        }
    }

    /// The push buttons that are on its own board.
    pub fn buttons(self) -> &'static [OwnButton] {
        match self {
            ComputerKind::Module | ComputerKind::Pi4 => &[],
            ComputerKind::Esp32 => &ESP32_BUTTONS,
        }
    }

    /// What it is called in a message.
    pub fn noun(self) -> &'static str {
        match self {
            ComputerKind::Module => "computer",
            ComputerKind::Pi4 => "Raspberry Pi",
            ComputerKind::Esp32 => "ESP32",
        }
    }
}

/// Pin names of the screen, pin 1 first.
pub const SCREEN_PINS: [&str; 3] = ["VCC", "GND", "IN"];
/// The picture a screen shows, in pixels.
pub const SCREEN_SIZE: (u32, u32) = (640, 480);

/// The kinds accepted by `place`, in palette order.
pub const KINDS: [&str; 12] = [
    "power",
    "chip",
    "computer",
    "raspberry_pi",
    "esp32",
    "screen",
    "resistor",
    "led",
    "seven_segment",
    "button",
    "switch",
    "wire",
];

impl PartSpec {
    pub fn kind(&self) -> &'static str {
        match self {
            PartSpec::Wire { .. } => "wire",
            PartSpec::Resistor { .. } => "resistor",
            PartSpec::Led { .. } => "led",
            PartSpec::Button { .. } => "button",
            PartSpec::Switch { .. } => "switch",
            PartSpec::Power { .. } => "power",
            PartSpec::Chip { .. } => "chip",
            PartSpec::SevenSegment { .. } => "seven_segment",
            PartSpec::Computer { .. } => "computer",
            PartSpec::RaspberryPi { .. } => "raspberry_pi",
            PartSpec::Esp32 { .. } => "esp32",
            PartSpec::Screen { .. } => "screen",
        }
    }

    /// If this is a computer of some kind: which, where pin 1 is, and what
    /// it runs.
    pub fn computer(&self) -> Option<(ComputerKind, Hole, &Firmware)> {
        match self {
            PartSpec::Computer { at, firmware } => Some((ComputerKind::Module, *at, firmware)),
            PartSpec::RaspberryPi { at, firmware } => Some((ComputerKind::Pi4, *at, firmware)),
            PartSpec::Esp32 { at, firmware } => Some((ComputerKind::Esp32, *at, firmware)),
            PartSpec::Wire { .. }
            | PartSpec::Resistor { .. }
            | PartSpec::Led { .. }
            | PartSpec::Button { .. }
            | PartSpec::Switch { .. }
            | PartSpec::Power { .. }
            | PartSpec::Chip { .. }
            | PartSpec::SevenSegment { .. }
            | PartSpec::Screen { .. } => None,
        }
    }

    /// The firmware of a computer, to be changed.
    pub fn firmware_mut(&mut self) -> Option<&mut Firmware> {
        match self {
            PartSpec::Computer { firmware, .. }
            | PartSpec::RaspberryPi { firmware, .. }
            | PartSpec::Esp32 { firmware, .. } => Some(firmware),
            _ => None,
        }
    }

    /// Prefix of automatically assigned ids.
    pub fn id_prefix(&self) -> &'static str {
        match self {
            PartSpec::Wire { .. } => "W",
            PartSpec::Resistor { .. } => "R",
            PartSpec::Led { .. } => "LED",
            PartSpec::Button { .. } | PartSpec::Switch { .. } => "SW",
            PartSpec::Power { .. } => "PWR",
            PartSpec::Chip { .. } => "U",
            PartSpec::SevenSegment { .. } => "DS",
            PartSpec::Computer { .. } => "CPU",
            PartSpec::RaspberryPi { .. } => "PI",
            PartSpec::Esp32 { .. } => "ESP",
            PartSpec::Screen { .. } => "SCR",
        }
    }

    /// Names and holes of a two-lead part; `None` for a part with a fixed
    /// shape (a chip, a display, a computer, a screen).
    pub fn leads(&self) -> Option<[(&'static str, Hole); 2]> {
        match self {
            PartSpec::Wire { from, to, .. } => Some([("from", *from), ("to", *to)]),
            PartSpec::Resistor { a, b, .. }
            | PartSpec::Button { a, b }
            | PartSpec::Switch { a, b, .. } => Some([("a", *a), ("b", *b)]),
            PartSpec::Led { anode, cathode, .. } => {
                Some([("anode", *anode), ("cathode", *cathode)])
            }
            PartSpec::Power { vcc, gnd, .. } => Some([("vcc", *vcc), ("gnd", *gnd)]),
            PartSpec::Chip { .. }
            | PartSpec::SevenSegment { .. }
            | PartSpec::Computer { .. }
            | PartSpec::RaspberryPi { .. }
            | PartSpec::Esp32 { .. }
            | PartSpec::Screen { .. } => None,
        }
    }

    fn check_params(&self) -> Result<()> {
        match self {
            PartSpec::Wire { color, .. } if !WIRE_COLORS.contains(&color.as_str()) => {
                bail!(
                    "bad_part",
                    "wire color {color:?} is not one of {}",
                    WIRE_COLORS.join(", ")
                )
            }
            PartSpec::Led { color, .. } | PartSpec::SevenSegment { color, .. }
                if !LED_COLORS.contains(&color.as_str()) =>
            {
                bail!(
                    "bad_part",
                    "LED color {color:?} is not one of {}",
                    LED_COLORS.join(", ")
                )
            }
            PartSpec::Resistor { ohms, .. } if !(ohms.is_finite() && *ohms > 0.0) => {
                bail!(
                    "bad_part",
                    "resistance must be a positive number of ohms, not {ohms}"
                )
            }
            PartSpec::Power { volts, .. } if !(volts.is_finite() && *volts > 0.0) => {
                bail!("bad_part", "supply voltage must be positive, not {volts}")
            }
            PartSpec::Computer { firmware, .. } => firmware.check(ComputerKind::Module),
            PartSpec::RaspberryPi { firmware, .. } => firmware.check(ComputerKind::Pi4),
            PartSpec::Esp32 { firmware, .. } => firmware.check(ComputerKind::Esp32),
            _ => Ok(()),
        }
    }

    pub fn from_map(map: Map<String, Json>) -> Result<PartSpec> {
        serde_json::from_value(Json::Object(map)).map_err(|e| err!("bad_part", "{e}"))
    }

    pub fn to_map(&self) -> Map<String, Json> {
        match serde_json::to_value(self) {
            Ok(Json::Object(map)) => map,
            _ => unreachable!("a part always serializes to an object"),
        }
    }
}

impl Part {
    pub fn from_map(mut map: Map<String, Json>) -> Result<Part> {
        let id = match map.remove("id") {
            Some(Json::String(id)) => id,
            Some(_) => bail!("bad_part", "a part's \"id\" must be a string"),
            None => bail!("bad_part", "part is missing its \"id\""),
        };
        let spec = PartSpec::from_map(map).map_err(|e| e.prefixed(&id))?;
        Ok(Part { id, spec })
    }

    /// Where every pin of this part lands.
    pub fn placed(&self, board: BoardKind, library: &Library) -> Result<Placed> {
        self.place_on(board, library)
            .map_err(|e| e.prefixed(&self.id))
    }

    fn place_on(&self, board: BoardKind, library: &Library) -> Result<Placed> {
        if let PartSpec::Chip { chip, at } = &self.spec {
            let def = library.require(chip)?;
            let footprint = dip_footprint(board, *at, def.pin_count, def.width)?;
            let pins = footprint
                .pins
                .into_iter()
                .enumerate()
                .map(|(i, hole)| Pin {
                    number: i + 1,
                    name: def.pin_name(i).to_string(),
                    hole,
                })
                .collect();
            return Ok(Placed {
                pins,
                blocked: footprint.covered,
                wire_only: Vec::new(),
            });
        }
        if let PartSpec::SevenSegment { at, .. } = &self.spec {
            let footprint = dip_footprint(board, *at, DISPLAY_PINS.len(), DISPLAY_WIDTH)?;
            let pins = footprint
                .pins
                .into_iter()
                .zip(DISPLAY_PINS)
                .enumerate()
                .map(|(i, (hole, name))| Pin {
                    number: i + 1,
                    name: name.to_string(),
                    hole,
                })
                .collect();
            return Ok(Placed {
                pins,
                blocked: footprint.covered,
                wire_only: Vec::new(),
            });
        }
        if let Some((computer, at, _)) = self.spec.computer() {
            let names = computer.pins();
            let footprint = match computer {
                ComputerKind::Module | ComputerKind::Pi4 => {
                    dip_footprint(board, at, names.len(), computer.width())?
                }
                // It sits as a DIP does, but is none, and is not refused as one.
                ComputerKind::Esp32 => {
                    board_footprint(board, at, names.len(), computer.width(), "an ESP32")?
                }
            };
            // A chip's pins count along one row and back along the other;
            // a header's count across, the odd ones in the row of pin 1.
            let hole = |i: usize| match computer.counts_across() {
                true if i % 2 == 0 => footprint.pins[i / 2],
                true => footprint.pins[names.len() - 1 - i / 2],
                false => footprint.pins[i],
            };
            let pins = names
                .iter()
                .enumerate()
                .map(|(i, name)| Pin {
                    number: i + 1,
                    name: name.to_string(),
                    hole: hole(i),
                })
                .collect();
            let (blocked, wire_only) = match computer {
                ComputerKind::Module | ComputerKind::Pi4 => (footprint.covered, Vec::new()),
                // An ESP32's board stands on its two rows of pins, clear of
                // the breadboard: a wire can be run under it, and under its
                // antenna.
                ComputerKind::Esp32 => {
                    let antenna = antenna_holes(board, &footprint.pins, ESP32_ANTENNA);
                    let under = |over: Over| move |hole: Hole| (hole, over);
                    let holes = footprint.covered.into_iter().map(under(Over::Board));
                    let beyond = antenna.into_iter().map(under(Over::Antenna));
                    (Vec::new(), holes.chain(beyond).collect())
                }
            };
            return Ok(Placed {
                pins,
                blocked,
                wire_only,
            });
        }
        if let PartSpec::Screen { at } = &self.spec {
            let holes = header_footprint(board, *at, SCREEN_PINS.len())?;
            let pins = holes
                .into_iter()
                .zip(SCREEN_PINS)
                .enumerate()
                .map(|(i, (hole, name))| Pin {
                    number: i + 1,
                    name: name.to_string(),
                    hole,
                })
                .collect();
            return Ok(Placed {
                pins,
                blocked: Vec::new(),
                wire_only: Vec::new(),
            });
        }
        let mut placed = Placed::default();
        let leads = self
            .spec
            .leads()
            .expect("every part without a fixed shape has two leads");
        for (i, (name, hole)) in leads.into_iter().enumerate() {
            board.check(hole)?;
            placed.pins.push(Pin {
                number: i + 1,
                name: name.to_string(),
                hole,
            });
        }
        Ok(placed)
    }
}

impl<'de> Deserialize<'de> for Part {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Part, D::Error> {
        let map = Map::<String, Json>::deserialize(d)?;
        Part::from_map(map).map_err(|e| de::Error::custom(e.message))
    }
}

impl Error {
    /// Say which part an error is about.
    fn prefixed(self, id: &str) -> Error {
        Error::new(self.code, format!("{id}: {}", self.message))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pin {
    /// 1-based pin number.
    pub number: usize,
    pub name: String,
    pub hole: Hole,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Placed {
    pub pins: Vec<Pin>,
    /// Holes covered by the part's body.
    pub blocked: Vec<Hole>,
    /// Holes under the part that still take the end of a wire, and nothing
    /// else, and what of it they are under: the board of an ESP32, or its
    /// antenna.
    pub wire_only: Vec<(Hole, Over)>,
}

/// What of a part is over a hole and leaves room for the end of a wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Over {
    Board,
    Antenna,
}

impl fmt::Display for Over {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Over::Board => "board",
            Over::Antenna => "antenna",
        })
    }
}

/// Which holes are in use.
#[derive(Clone, Debug, Default)]
pub struct Occupancy {
    /// Hole → (part id, pin name) of the lead plugged into it.
    pub leads: BTreeMap<Hole, (String, String)>,
    /// Hole → id of the chip whose body covers it.
    pub blocked: BTreeMap<Hole, String>,
    /// Hole → id of the part whose board or antenna is over it, with room
    /// under it for the end of a wire and for nothing else.
    pub wire_only: BTreeMap<Hole, (String, Over)>,
}

impl Occupancy {
    /// Whether the end of a wire could go in this hole: nothing is plugged
    /// into it, and no body covers it.
    pub fn is_free(&self, hole: Hole) -> bool {
        !self.leads.contains_key(&hole) && !self.blocked.contains_key(&hole)
    }

    /// Whether the hole is free and out in the open, with no board over
    /// it: a lead of any part could go in it.
    pub fn is_open(&self, hole: Hole) -> bool {
        self.is_free(hole) && !self.wire_only.contains_key(&hole)
    }
}

fn check_id(id: &str) -> Result<()> {
    let mut bytes = id.bytes();
    let ok = id.len() <= 32
        && bytes.next().is_some_and(|b| b.is_ascii_alphabetic())
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_');
    if !ok {
        bail!(
            "bad_id",
            "{id:?} is not a valid part id (a letter, then letters, digits or '_')"
        );
    }
    Ok(())
}

impl Project {
    pub fn new(board: BoardKind) -> Project {
        Project {
            schema_version: SCHEMA_VERSION,
            board,
            parts: Vec::new(),
            chips: BTreeMap::new(),
        }
    }

    /// The project as the text of a file: ordinary JSON, laid out with one
    /// part per line so that it reads, and diffs, like a parts list.
    pub fn to_file_text(&self) -> String {
        let mut text = format!(
            "{{\n  \"schema_version\": {},\n  \"board\": {}",
            self.schema_version,
            one_line(&self.board)
        );
        text.push_str(",\n  \"parts\": [");
        for (i, part) in self.parts.iter().enumerate() {
            text.push_str(if i == 0 { "\n    " } else { ",\n    " });
            text.push_str(&one_line(part));
        }
        text.push_str(if self.parts.is_empty() { "]" } else { "\n  ]" });
        if !self.chips.is_empty() {
            text.push_str(",\n  \"chips\": {");
            for (i, (name, spec)) in self.chips.iter().enumerate() {
                let body = serde_json::to_string_pretty(spec).expect("chip specs always serialize");
                text.push_str(if i == 0 { "\n    " } else { ",\n    " });
                text.push_str(&one_line(name));
                text.push_str(": ");
                text.push_str(&body.replace('\n', "\n    "));
            }
            text.push_str("\n  }");
        }
        text.push_str("\n}\n");
        text
    }

    /// Find a part by id. Ids are matched exactly first, then ignoring case.
    pub fn find(&self, id: &str) -> Option<&Part> {
        let id = id.trim();
        self.parts.iter().find(|part| part.id == id).or_else(|| {
            self.parts
                .iter()
                .find(|part| part.id.eq_ignore_ascii_case(id))
        })
    }

    pub fn require(&self, id: &str) -> Result<&Part> {
        self.find(id)
            .ok_or_else(|| err!("unknown_part", "there is no part called {id:?}"))
    }

    pub fn position(&self, id: &str) -> Result<usize> {
        let canonical = &self.require(id)?.id;
        Ok(self
            .parts
            .iter()
            .position(|part| part.id == *canonical)
            .expect("part was just found"))
    }

    /// The lowest unused id with this prefix: `R1`, `R2`, …
    pub fn next_id(&self, prefix: &str) -> String {
        (1..)
            .map(|n| format!("{prefix}{n}"))
            .find(|id| {
                !self
                    .parts
                    .iter()
                    .any(|part| part.id.eq_ignore_ascii_case(id))
            })
            .expect("there is always a free number")
    }

    /// Check the whole project and report which holes are taken.
    ///
    /// The physical rules: every lead goes in a hole that exists, a hole
    /// takes one lead, nothing can be plugged in under a chip body, and
    /// nothing but a wire under the board of an ESP32 or its antenna, of
    /// which no two are over one hole.
    pub fn validate(&self, library: &Library) -> Result<Occupancy> {
        self.validate_for(library, None)
    }

    /// [`Project::validate`], for checking an edit. `subject` is the part
    /// that was just placed or moved: a collision is then reported as that
    /// part's problem, whichever of the two comes first in the list.
    pub fn validate_for(&self, library: &Library, subject: Option<&str>) -> Result<Occupancy> {
        // "X.pin cannot go in H: Y.pin is already there", told about whichever
        // of the two parts is the subject.
        let occupied = |hole: Hole, new: (&str, &str), old: (&str, &str)| {
            let (mover, stays) = if subject == Some(old.0) {
                (old, new)
            } else {
                (new, old)
            };
            err!(
                "hole_occupied",
                "{}.{} cannot go in {hole}: {}.{} is already there",
                mover.0,
                mover.1,
                stays.0,
                stays.1
            )
        };
        // A lead and a chip body want the same hole.
        let blocked = |hole: Hole, lead: (&str, &str), chip: &str| {
            if subject == Some(chip) {
                err!(
                    "hole_blocked",
                    "{chip} would cover hole {hole}, where {}.{} is plugged in",
                    lead.0,
                    lead.1
                )
            } else {
                err!(
                    "hole_blocked",
                    "{}.{} cannot go in {hole}: that hole is under {chip}",
                    lead.0,
                    lead.1
                )
            }
        };
        // A lead that is no wire's wants a hole under a board, or its
        // antenna, that only a wire fits under. When neither of the two is
        // the subject, it is the later one in the list that does not fit:
        // `board_is_later` says which that is.
        let wire_only = |hole: Hole,
                         lead: (&str, &str),
                         (board, over): (&str, Over),
                         board_is_later: bool| {
            let board_moved = match subject {
                Some(subject) if subject == board => true,
                Some(subject) if subject == lead.0 => false,
                _ => board_is_later,
            };
            if board_moved {
                err!(
                    "hole_blocked",
                    "{board} would cover hole {hole}, where {}.{} is plugged in: only the end of \
                     a wire fits under its {over}",
                    lead.0,
                    lead.1
                )
            } else {
                err!(
                    "hole_blocked",
                    "{}.{} cannot go in {hole}: that hole is under the {over} of {board}, where \
                     only the end of a wire fits",
                    lead.0,
                    lead.1
                )
            }
        };
        // Two boards want to be over the same hole, one of them with its
        // antenna. Told about whichever of the two is the subject, as two
        // leads in one hole are.
        let both_over = |hole: Hole, new: (&str, Over), old: (&str, Over)| {
            let (mover, stays) = if subject == Some(old.0) {
                (old, new)
            } else {
                (new, old)
            };
            err!(
                "hole_blocked",
                "{} would cover hole {hole} with its {}, and that hole is under the {} of {}: the \
                 antenna of an ESP32 reaches over the three columns beyond its pin 1",
                mover.0,
                mover.1,
                stays.1,
                stays.0
            )
        };
        if self.schema_version != SCHEMA_VERSION {
            bail!(
                "bad_project",
                "schema_version {} is not supported (this build reads version {SCHEMA_VERSION})",
                self.schema_version
            );
        }
        let mut occupancy = Occupancy::default();
        let mut seen = BTreeSet::new();
        // The wires so far, by id.
        let mut wires = BTreeSet::new();
        for part in &self.parts {
            check_id(&part.id)?;
            if !seen.insert(part.id.to_ascii_lowercase()) {
                bail!("duplicate_id", "there are two parts called {}", part.id);
            }
            part.spec.check_params().map_err(|e| e.prefixed(&part.id))?;
            let placed = part.placed(self.board, library)?;
            let is_wire = matches!(part.spec, PartSpec::Wire { .. });
            if is_wire {
                wires.insert(part.id.as_str());
            }
            for pin in &placed.pins {
                let (id, name, hole) = (&part.id, &pin.name, pin.hole);
                if let Some(owner) = occupancy.blocked.get(&hole) {
                    return Err(blocked(hole, (id, name), owner));
                }
                if let Some((owner, over)) = occupancy.wire_only.get(&hole).filter(|_| !is_wire) {
                    return Err(wire_only(hole, (id, name), (owner, *over), false));
                }
                if let Some((other, other_pin)) = occupancy.leads.get(&hole) {
                    if other == id {
                        bail!(
                            "bad_placement",
                            "{id}: {other_pin} and {name} are both in hole {hole}"
                        );
                    }
                    return Err(occupied(hole, (id, name), (other, other_pin)));
                }
                occupancy.leads.insert(hole, (id.clone(), name.clone()));
            }
            for hole in placed.blocked {
                if let Some((other, other_pin)) = occupancy.leads.get(&hole) {
                    return Err(blocked(hole, (other, other_pin), &part.id));
                }
                occupancy.blocked.insert(hole, part.id.clone());
            }
            for (hole, over) in placed.wire_only {
                // The end of a wire that is there already stays where it is.
                let lead = occupancy.leads.get(&hole);
                if let Some((other, other_pin)) =
                    lead.filter(|(other, _)| !wires.contains(&**other))
                {
                    return Err(wire_only(hole, (other, other_pin), (&part.id, over), true));
                }
                if let Some((other, theirs)) = occupancy.wire_only.get(&hole) {
                    return Err(both_over(hole, (&part.id, over), (other, *theirs)));
                }
                occupancy.wire_only.insert(hole, (part.id.clone(), over));
            }
        }
        Ok(occupancy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn part(value: Json) -> Part {
        serde_json::from_value(value).unwrap()
    }

    fn project(parts: Json) -> Project {
        serde_json::from_value(json!({ "schema_version": 1, "board": "half", "parts": parts }))
            .unwrap()
    }

    fn code(parts: Json) -> &'static str {
        project(parts)
            .validate(&Library::default())
            .unwrap_err()
            .code
    }

    /// The code of what is wrong with a board that has only this part on it.
    fn refused(part: Json) -> Option<&'static str> {
        let checked = project(json!([part])).validate(&Library::default());
        checked.err().map(|e| e.code)
    }

    /// A chip of one's own: what goes into A comes out of Y.
    fn buffer(name: &str, package: &str) -> ChipSpec {
        crate::chip::parse_spec_toml(&format!(
            "name = \"{name}\"\npackage = \"{package}\"\npins = [\"A\", \"NC\", \"NC\", \"Y\"]\n\
             [[output]]\npin = \"Y\"\nexpr = \"A\"\n"
        ))
        .unwrap()
    }

    #[test]
    fn parts_round_trip_through_tidy_json() {
        let cases = [
            json!({"id": "W1", "kind": "wire", "from": "A5", "to": "T+3", "color": "red"}),
            json!({"id": "R1", "kind": "resistor", "a": "A5", "b": "A9", "ohms": 330}),
            json!({"id": "R2", "kind": "resistor", "a": "B5", "b": "B9", "ohms": 4.7}),
            json!({"id": "LED1", "kind": "led", "anode": "C1", "cathode": "C2", "color": "green"}),
            json!({"id": "SW1", "kind": "button", "a": "D1", "b": "D3"}),
            json!({"id": "SW2", "kind": "switch", "a": "D5", "b": "D7", "closed": true}),
            json!({"id": "PWR1", "kind": "power", "vcc": "T+1", "gnd": "T-1", "volts": 5}),
            json!({"id": "U1", "kind": "chip", "chip": "74HC00", "at": "F10"}),
            json!({"id": "ESP1", "kind": "esp32", "at": "I3"}),
            json!({"id": "ESP2", "kind": "esp32", "at": "B30", "firmware": {"image": "flash.bin"}}),
        ];
        for case in cases {
            let parsed = part(case.clone());
            assert_eq!(serde_json::to_value(&parsed).unwrap(), case);
        }
        let text = serde_json::to_string(&part(
            json!({"id": "R1", "kind": "resistor", "a": "a5", "b": "A9"}),
        ))
        .unwrap();
        assert_eq!(
            text,
            r#"{"id":"R1","kind":"resistor","a":"A5","b":"A9","ohms":1000}"#
        );
    }

    #[test]
    fn typos_are_errors() {
        let bad = |value: Json| {
            serde_json::from_value::<Part>(value)
                .unwrap_err()
                .to_string()
        };
        assert!(
            bad(json!({"id": "R1", "kind": "resistor", "a": "A5", "b": "A9", "ohm": 220}))
                .contains("unknown field `ohm`")
        );
        assert!(
            bad(json!({"id": "R1", "kind": "resister", "a": "A5", "b": "A9"}))
                .contains("unknown variant")
        );
        assert!(
            bad(json!({"id": "R1", "kind": "resistor", "a": "A5"})).contains("missing field `b`")
        );
        assert!(
            bad(json!({"kind": "resistor", "a": "A5", "b": "A9"})).contains("missing its \"id\"")
        );
        assert!(
            bad(json!({"id": "R1", "kind": "resistor", "a": "Z5", "b": "A9"}))
                .contains("not a hole address")
        );
        assert!(
            serde_json::from_value::<Project>(json!({"schema_version": 1, "bord": "half"}))
                .is_err()
        );
    }

    #[test]
    fn chip_pins_follow_the_footprint() {
        let library = Library::default();
        let placed = part(json!({"id": "U1", "kind": "chip", "chip": "7400", "at": "F5"}))
            .placed(BoardKind::Half, &library)
            .unwrap();
        assert_eq!(placed.pins.len(), 14);
        assert_eq!(
            placed.pins[0],
            Pin {
                number: 1,
                name: "1A".into(),
                hole: "F5".parse().unwrap()
            }
        );
        assert_eq!(placed.pins[13].name, "VCC");
        assert_eq!(placed.pins[13].hole.to_string(), "E5");
        assert_eq!(placed.pins[6].name, "GND");
        assert_eq!(placed.pins[6].hole.to_string(), "F11");
    }

    #[test]
    fn a_chip_in_a_wide_package_covers_the_rows_between_its_pins() {
        let wide = BTreeMap::from([("BUF".to_string(), buffer("BUF", "DIP-4W"))]);
        let placed = part(json!({"id": "U1", "kind": "chip", "chip": "BUF", "at": "H3"}))
            .placed(BoardKind::Half, &Library::from_specs(&wide).unwrap())
            .unwrap();
        // 0.6" from row H, across the channel, is row D.
        let pins: Vec<String> = placed.pins.iter().map(|p| p.hole.to_string()).collect();
        assert_eq!(pins, ["H3", "H4", "D4", "D3"]);
        let covered: BTreeSet<String> = placed.blocked.iter().map(Hole::to_string).collect();
        assert_eq!(
            covered,
            BTreeSet::from(["E3", "E4", "F3", "F4", "G3", "G4"].map(String::from))
        );
    }

    #[test]
    fn a_valid_project_reports_occupancy() {
        let p = project(json!([
            {"id": "U1", "kind": "chip", "chip": "74HC00", "at": "F5"},
            {"id": "W1", "kind": "wire", "from": "A5", "to": "T+3"},
        ]));
        let occupancy = p.validate(&Library::default()).unwrap();
        assert_eq!(occupancy.leads.len(), 16);
        assert!(!occupancy.is_free("E5".parse().unwrap()));
        assert!(occupancy.is_free("D5".parse().unwrap()));
        assert_eq!(
            occupancy.leads[&"A5".parse::<Hole>().unwrap()],
            ("W1".into(), "from".into())
        );
    }

    #[test]
    fn physical_rules_are_enforced() {
        // One lead per hole.
        assert_eq!(
            code(json!([
                {"id": "R1", "kind": "resistor", "a": "A5", "b": "A9"},
                {"id": "W1", "kind": "wire", "from": "A5", "to": "T+3"},
            ])),
            "hole_occupied"
        );
        // A chip pin is a lead too.
        assert_eq!(
            code(json!([
                {"id": "U1", "kind": "chip", "chip": "74HC00", "at": "F5"},
                {"id": "W1", "kind": "wire", "from": "E5", "to": "T+3"},
            ])),
            "hole_occupied"
        );
        // Both ends of a part in one hole.
        assert_eq!(
            code(json!([{"id": "R1", "kind": "resistor", "a": "A5", "b": "A5"}])),
            "bad_placement"
        );
        // Holes must exist on this board.
        assert_eq!(
            code(json!([{"id": "R1", "kind": "resistor", "a": "A31", "b": "A5"}])),
            "bad_hole"
        );
        // Chips must straddle the channel.
        assert_eq!(
            code(json!([{"id": "U1", "kind": "chip", "chip": "74HC00", "at": "A5"}])),
            "bad_placement"
        );
        assert_eq!(
            code(json!([{"id": "U1", "kind": "chip", "chip": "74HC999", "at": "F5"}])),
            "unknown_chip"
        );
    }

    #[test]
    fn collisions_are_reported_about_the_part_being_edited() {
        let p = project(json!([
            {"id": "U1", "kind": "chip", "chip": "74HC00", "at": "F5"},
            {"id": "R1", "kind": "resistor", "a": "F5", "b": "A1"},
        ]));
        let library = Library::default();
        let about = |subject| p.validate_for(&library, subject).unwrap_err().message;
        // By default the later part in the list is the one that does not fit.
        assert_eq!(about(None), "R1.a cannot go in F5: U1.1A is already there");
        assert_eq!(
            about(Some("R1")),
            "R1.a cannot go in F5: U1.1A is already there"
        );
        // But if it was the chip that just moved, say so.
        assert_eq!(
            about(Some("U1")),
            "U1.1A cannot go in F5: R1.a is already there"
        );
    }

    #[test]
    fn ids_and_parameters_are_checked() {
        assert_eq!(
            code(json!([
                {"id": "R1", "kind": "resistor", "a": "A5", "b": "A9"},
                {"id": "r1", "kind": "resistor", "a": "B5", "b": "B9"},
            ])),
            "duplicate_id"
        );
        assert_eq!(
            code(json!([{"id": "1R", "kind": "resistor", "a": "A5", "b": "A9"}])),
            "bad_id"
        );
        assert_eq!(
            code(json!([{"id": "U1.3", "kind": "resistor", "a": "A5", "b": "A9"}])),
            "bad_id"
        );
        assert_eq!(
            code(json!([{"id": "R1", "kind": "resistor", "a": "A5", "b": "A9", "ohms": 0}])),
            "bad_part"
        );
        assert_eq!(
            code(json!([{"id": "W1", "kind": "wire", "from": "A5", "to": "A9", "color": "mauve"}])),
            "bad_part"
        );
        assert_eq!(
            code(
                json!([{"id": "L1", "kind": "led", "anode": "A5", "cathode": "A9", "color": "black"}])
            ),
            "bad_part"
        );
        let mut p = project(json!([]));
        p.schema_version = 2;
        assert_eq!(
            p.validate(&Library::default()).unwrap_err().code,
            "bad_project"
        );
    }

    #[test]
    fn an_id_is_a_letter_and_then_letters_digits_or_underscores() {
        let resistor = |id: &str| json!({"id": id, "kind": "resistor", "a": "A5", "b": "A9"});
        // The last of these has 32 characters, as many as an id may have.
        for good in ["R", "r1", "Pull_up", "DATA_BUS_TERMINATION_RESISTOR_03"] {
            assert_eq!(refused(resistor(good)), None, "{good}");
        }
        for bad in ["", "_R1", "R-1", "R 1"] {
            assert_eq!(refused(resistor(bad)), Some("bad_id"), "{bad:?}");
        }
    }

    #[test]
    fn a_supply_has_a_positive_voltage() {
        for (volts, expected) in [
            (3.3, None),
            (12.0, None),
            (0.0, Some("bad_part")),
            (-5.0, Some("bad_part")),
        ] {
            let supply =
                json!({"id": "PWR1", "kind": "power", "vcc": "T+1", "gnd": "T-1", "volts": volts});
            assert_eq!(refused(supply), expected, "{volts} V");
        }
    }

    #[test]
    fn a_display_comes_in_the_colors_that_an_led_comes_in() {
        for (color, expected) in [
            ("red", None),
            ("green", None),
            ("yellow", None),
            ("blue", None),
            ("white", None),
            ("orange", None),
            ("black", Some("bad_part")),
            ("mauve", Some("bad_part")),
        ] {
            let led =
                json!({"id": "L1", "kind": "led", "anode": "A1", "cathode": "A2", "color": color});
            let display = json!({"id": "DS1", "kind": "seven_segment", "at": "H5", "color": color});
            assert_eq!(refused(led), expected, "an LED in {color}");
            assert_eq!(refused(display), expected, "a display in {color}");
        }
    }

    #[test]
    fn a_control_character_is_refused_in_every_text_of_a_firmware() {
        let module = json!({"id": "CPU1", "kind": "computer", "at": "G3", "firmware": {
            "elf": "fw_jump.elf", "kernel": "Image", "initrd": "rootfs.cpio", "bootargs": "quiet"
        }});
        let pi = json!({"id": "PI1", "kind": "raspberry_pi", "at": "G5", "firmware": {
            "kernel": "Image", "dtb": "pi4.dtb", "initrd": "rootfs.cpio", "bootargs": "quiet", "sd": "card.img"
        }});
        let esp32 = json!({"id": "ESP1", "kind": "esp32", "at": "I3", "firmware": {
            "image": "flash.bin"
        }});
        let bare_esp32 = json!({"id": "ESP1", "kind": "esp32", "at": "I3", "firmware": {
            "elf": "blink.elf"
        }});
        let check = |computer: &Json| project(json!([computer])).validate(&Library::default());
        for computer in [module, pi, esp32, bare_esp32] {
            assert!(check(&computer).is_ok(), "{computer}");
            for field in computer["firmware"].as_object().unwrap().keys() {
                let mut computer = computer.clone();
                computer["firmware"][field] = json!("one\ntwo");
                let Err(error) = check(&computer) else {
                    panic!("a line break in {field} went unnoticed");
                };
                assert_eq!(error.code, "bad_part", "{field}");
                // The message says which of them it is.
                assert!(error.message.contains(field), "{field}: {error}");
            }
        }
    }

    #[test]
    fn an_esp32_stands_on_two_rows_of_pins_ten_holes_apart() {
        let library = Library::default();
        let placed = part(json!({"id": "ESP1", "kind": "esp32", "at": "I3"}))
            .placed(BoardKind::Half, &library)
            .unwrap();
        // Round the board as round a chip: header J2 along the row of pin 1,
        // header J3 back along the other one.
        let at = |number: usize| {
            let pin = &placed.pins[number - 1];
            assert_eq!(pin.number, number);
            (pin.name.as_str(), pin.hole.to_string())
        };
        assert_eq!(placed.pins.len(), 38);
        assert_eq!(at(1), ("3V3", "I3".to_string()));
        assert_eq!(at(2), ("EN", "I4".to_string()));
        assert_eq!(at(19), ("5V", "I21".to_string()));
        assert_eq!(at(20), ("CLK", "A21".to_string()));
        assert_eq!(at(25), ("GPIO0", "A16".to_string()));
        assert_eq!(at(38), ("GND_38", "A3".to_string()));
        // Its board covers nothing for good: the seven rows between its pins
        // are left to wires, and so are the five in the middle for as far as
        // its antenna reaches beyond pin 1.
        assert!(placed.blocked.is_empty());
        let under = |over: Over| -> BTreeSet<Hole> {
            let holes = placed.wire_only.iter().filter(|(_, what)| *what == over);
            holes.map(|(hole, _)| *hole).collect()
        };
        let block = |rows: &str, columns: std::ops::RangeInclusive<u16>| -> BTreeSet<Hole> {
            rows.chars()
                .flat_map(|row| columns.clone().map(move |column| format!("{row}{column}")))
                .map(|name| name.parse().unwrap())
                .collect()
        };
        assert_eq!(under(Over::Board), block("BCDEFGH", 3..=21));
        assert_eq!(under(Over::Antenna), block("CDEFG", 1..=2));
        assert_eq!(placed.wire_only.len(), 7 * 19 + 5 * 2);

        // A module that sits on the board covers its holes as a chip does.
        let module = part(json!({"id": "CPU1", "kind": "computer", "at": "G3"}))
            .placed(BoardKind::Half, &library)
            .unwrap();
        assert_eq!(module.blocked.len(), 3 * 10);
        assert!(module.wire_only.is_empty());
    }

    #[test]
    fn every_pin_of_an_esp32_is_printed_as_it_is_named_but_for_the_gpio_numbers() {
        assert_eq!(ESP32_PINS.len(), ESP32_LABELS.len());
        for (name, label) in ESP32_PINS.iter().zip(ESP32_LABELS) {
            // The board prints a bare number for a general-purpose pin, and
            // what they are for beside four of them. A ground is a ground
            // wherever it is.
            let expected = match *name {
                "GPIO36" => "VP",
                "GPIO39" => "VN",
                "GPIO1" => "TX",
                "GPIO3" => "RX",
                name => {
                    let unnumbered = name.split('_').next().unwrap();
                    unnumbered.strip_prefix("GPIO").unwrap_or(unnumbered)
                }
            };
            assert_eq!(label, expected, "{name}");
        }
        // No two pins have one name, so that each can be called by its own.
        let names: BTreeSet<&str> = ESP32_PINS.into_iter().collect();
        assert_eq!(names.len(), ESP32_PINS.len());
    }

    #[test]
    fn the_lines_of_an_esp32_are_its_gpio_numbers_and_not_all_of_them_have_a_pin() {
        let kind = ComputerKind::Esp32;
        assert_eq!(kind.lines(), 40);
        let mut on_the_headers = Vec::new();
        for line in 0..kind.lines() {
            let name = format!("GPIO{line}");
            let named = ESP32_PINS.iter().position(|pin| *pin == name);
            assert_eq!(kind.line_pin(line), named, "{name}");
            on_the_headers.extend(named.map(|_| line));
        }
        assert_eq!(
            on_the_headers,
            [
                0, 1, 2, 3, 4, 5, 12, 13, 14, 15, 16, 17, 18, 19, 21, 22, 23, 25, 26, 27, 32, 33,
                34, 35, 36, 39
            ]
        );
        // Beyond the last one there is none, for any computer.
        for kind in [ComputerKind::Module, ComputerKind::Pi4, ComputerKind::Esp32] {
            assert!(kind.line_pin(kind.lines() - 1).is_some(), "{kind:?}");
            assert_eq!(kind.line_pin(kind.lines()), None, "{kind:?}");
        }
        // Every pin is one thing: a line, a supply pin, the enable pin, or a
        // position that is connected to nothing.
        let (high, ground) = kind.supply();
        let mut pins: Vec<usize> = (0..kind.lines())
            .filter_map(|line| kind.line_pin(line))
            .chain(high.iter().chain(ground).copied())
            .chain([ESP32_EN])
            .chain(ESP32_UNCONNECTED)
            .collect();
        pins.sort();
        assert_eq!(pins, (0..ESP32_PINS.len()).collect::<Vec<_>>());
        let named = |pins: &[usize]| pins.iter().map(|&pin| ESP32_PINS[pin]).collect::<Vec<_>>();
        assert_eq!(named(high), ["3V3", "5V"]);
        assert_eq!(named(ground), ["GND", "GND_32", "GND_38"]);
        assert_eq!(named(&[ESP32_EN]), ["EN"]);
        assert_eq!(
            named(&ESP32_UNCONNECTED),
            ["D2", "D3", "CMD", "CLK", "D0", "D1"]
        );
    }

    #[test]
    fn the_buttons_of_an_esp32_are_on_its_enable_pin_and_on_gpio0() {
        // As Espressif's schematic of the board has them, with what is
        // printed beside them. No other computer brings any.
        let buttons = ComputerKind::Esp32.buttons();
        let named: Vec<_> = buttons
            .iter()
            .map(|button| (button.name, button.label, ESP32_PINS[button.pin]))
            .collect();
        assert_eq!(named, [("en", "EN", "EN"), ("boot", "Boot", "GPIO0")]);
        for kind in [ComputerKind::Module, ComputerKind::Pi4] {
            assert!(kind.buttons().is_empty(), "{kind:?}");
        }
    }

    #[test]
    fn a_wire_goes_under_an_esp32_whichever_of_the_two_was_there_first() {
        // One end of it under the board, the other under the antenna.
        let esp32 = json!({"id": "ESP1", "kind": "esp32", "at": "I3"});
        let wire = json!({"id": "W1", "kind": "wire", "from": "C5", "to": "D2"});
        let hole = |name: &str| name.parse::<Hole>().unwrap();
        for parts in [json!([esp32, wire]), json!([wire, esp32])] {
            let occupancy = project(parts.clone())
                .validate(&Library::default())
                .unwrap_or_else(|e| panic!("{parts}: {e}"));
            assert_eq!(occupancy.wire_only.len(), 7 * 19 + 5 * 2);
            assert!(occupancy.blocked.is_empty());
            for (end, taken, beside, over) in [
                ("from", "C5", "C6", Over::Board),
                ("to", "D2", "D1", Over::Antenna),
            ] {
                assert_eq!(occupancy.wire_only[&hole(taken)], ("ESP1".into(), over));
                // The end of the wire has its hole, under the board. The hole
                // beside it takes another wire, and only that.
                assert_eq!(occupancy.leads[&hole(taken)], ("W1".into(), end.into()));
                assert!(!occupancy.is_free(hole(taken)));
                assert!(occupancy.is_free(hole(beside)) && !occupancy.is_open(hole(beside)));
            }
            // Beside the two of them a hole is as free as on an empty board.
            for open in ["J5", "C22", "B2", "H1"] {
                let open = hole(open);
                assert!(occupancy.is_free(open) && occupancy.is_open(open), "{open}");
            }
        }
        // But two wires do not share a hole there either.
        let second = json!({"id": "W2", "kind": "wire", "from": "T-3", "to": "C5"});
        assert_eq!(code(json!([esp32, wire, second])), "hole_occupied");
        assert_eq!(code(json!([wire, second, esp32])), "hole_occupied");
    }

    #[test]
    fn nothing_but_a_wire_goes_under_an_esp32_and_the_refusal_says_so() {
        let esp32 = json!({"id": "ESP1", "kind": "esp32", "at": "I3"});
        let library = Library::default();
        for (hole, lead, board) in [
            (
                "C5",
                "R1.a cannot go in C5: that hole is under the board of ESP1, where only the end \
                 of a wire fits",
                "ESP1 would cover hole C5, where R1.a is plugged in: only the end of a wire fits \
                 under its board",
            ),
            (
                "D2",
                "R1.a cannot go in D2: that hole is under the antenna of ESP1, where only the \
                 end of a wire fits",
                "ESP1 would cover hole D2, where R1.a is plugged in: only the end of a wire fits \
                 under its antenna",
            ),
        ] {
            let resistor = json!({"id": "R1", "kind": "resistor", "a": hole, "b": "A25"});
            // Told about the one that was placed or moved, or else about the
            // later of the two.
            for (parts, about_neither) in [
                (json!([esp32, resistor]), lead),
                (json!([resistor, esp32]), board),
            ] {
                let p = project(parts);
                for (subject, expected) in [
                    (None, about_neither),
                    (Some("R1"), lead),
                    (Some("ESP1"), board),
                ] {
                    let refusal = p.validate_for(&library, subject).unwrap_err();
                    assert_eq!(refusal.code, "hole_blocked");
                    assert_eq!(refusal.message, expected, "about {subject:?}");
                }
            }
        }

        // A lead of whatever kind, and a pin of whatever package.
        let small = [buffer("NARROW", "DIP-4"), buffer("WIDE", "DIP-4W")];
        let small = small.map(|spec| (spec.name.clone(), spec));
        let library = Library::from_specs(&small.into()).unwrap();
        for other in [
            json!({"id": "X1", "kind": "resistor", "a": "A25", "b": "B3"}),
            json!({"id": "X1", "kind": "led", "anode": "E21", "cathode": "A25"}),
            json!({"id": "X1", "kind": "button", "a": "F3", "b": "A25"}),
            json!({"id": "X1", "kind": "switch", "a": "A25", "b": "H21"}),
            json!({"id": "X1", "kind": "power", "vcc": "D10", "gnd": "T-1"}),
            json!({"id": "X1", "kind": "chip", "chip": "74HC00", "at": "F5"}),
            json!({"id": "X1", "kind": "chip", "chip": "74HC00", "at": "F18"}),
            json!({"id": "X1", "kind": "seven_segment", "at": "H18"}),
            json!({"id": "X1", "kind": "computer", "at": "G20"}),
            json!({"id": "X1", "kind": "screen", "at": "G20"}),
            json!({"id": "X1", "kind": "esp32", "at": "J12"}),
            // Under the antenna, in each of its rows.
            json!({"id": "X1", "kind": "resistor", "a": "A25", "b": "C1"}),
            json!({"id": "X1", "kind": "led", "anode": "G2", "cathode": "A25"}),
            json!({"id": "X1", "kind": "button", "a": "D1", "b": "A25"}),
            json!({"id": "X1", "kind": "power", "vcc": "E2", "gnd": "T-1"}),
            // A chip that is under it has a pin there, however wide it is.
            json!({"id": "X1", "kind": "chip", "chip": "NARROW", "at": "F1"}),
            json!({"id": "X1", "kind": "chip", "chip": "WIDE", "at": "F1"}),
            json!({"id": "X1", "kind": "chip", "chip": "WIDE", "at": "G1"}),
            json!({"id": "X1", "kind": "chip", "chip": "WIDE", "at": "H1"}),
            json!({"id": "X1", "kind": "chip", "chip": "WIDE", "at": "I1"}),
        ] {
            for parts in [json!([esp32, other]), json!([other, esp32])] {
                let Err(refusal) = project(parts.clone()).validate(&library) else {
                    panic!("{parts} is taken as it is");
                };
                assert_eq!(refusal.code, "hole_blocked", "{parts}");
                assert!(
                    refusal.message.contains("only the end of a wire fits"),
                    "{parts}: {refusal}"
                );
            }
        }
        // Beside it, and in the one row that it leaves free, they all fit.
        for other in [
            json!({"id": "X1", "kind": "resistor", "a": "J3", "b": "J21"}),
            json!({"id": "X1", "kind": "chip", "chip": "74HC00", "at": "F22"}),
            json!({"id": "X1", "kind": "screen", "at": "J19"}),
        ] {
            assert_eq!(refused(other.clone()), None, "{other}");
            let parts = json!([esp32, other]);
            assert!(project(parts.clone()).validate(&library).is_ok(), "{parts}");
        }
    }

    #[test]
    fn a_hole_is_under_one_esp32_at_most_and_the_refusal_says_what_is_in_the_way() {
        // Where ESP1 and ESP2 are on a full-size board, and which hole both
        // of them would be over, with what: nothing, if there is room for
        // the antennas. The board is over nineteen columns from pin 1 on,
        // and the antenna over three on the other side of it.
        let (board, antenna) = ("board", "antenna");
        for (one, two, wanted) in [
            // Both the same way round: three free columns between them, in
            // whichever rows their pins are.
            ("I3", "I25", None),
            ("I3", "I24", Some(("C21", board, antenna))),
            ("I3", "I22", Some(("C19", board, antenna))),
            ("I3", "J25", None),
            ("I3", "J24", Some(("D21", board, antenna))),
            ("J3", "I25", None),
            ("J3", "I24", Some(("C21", board, antenna))),
            ("A21", "A43", None),
            ("A21", "A42", Some(("C24", antenna, board))),
            ("B21", "A42", Some(("D24", antenna, board))),
            // USB socket to USB socket: there is no antenna between them.
            ("I3", "A40", None),
            ("J3", "A40", None),
            // Antenna to antenna: there are two.
            ("A21", "I28", None),
            ("A21", "I27", Some(("C24", antenna, antenna))),
            ("A21", "J27", Some(("D24", antenna, antenna))),
            ("A21", "I25", Some(("C22", antenna, antenna))),
        ] {
            let esp32 = |id: &str, at: &str| json!({"id": id, "kind": "esp32", "at": at});
            let (one, two) = (esp32("ESP1", one), esp32("ESP2", two));
            for parts in [json!([one, two]), json!([two, one])] {
                let p: Project =
                    serde_json::from_value(json!({"board": "full", "parts": parts})).unwrap();
                let checked = |subject| p.validate_for(&Library::default(), subject);
                let Some((hole, of_one, of_two)) = wanted else {
                    for subject in [None, Some("ESP1"), Some("ESP2")] {
                        checked(subject).unwrap_or_else(|e| panic!("{parts}: {e}"));
                    }
                    continue;
                };
                // Told about the one that was placed or moved, or else about
                // the later of the two.
                let about = |mover: (&str, &str), stays: (&str, &str)| {
                    format!(
                        "{} would cover hole {hole} with its {}, and that hole is under the {} of \
                         {}: the antenna of an ESP32 reaches over the three columns beyond its \
                         pin 1",
                        mover.0, mover.1, stays.1, stays.0
                    )
                };
                let about_one = about(("ESP1", of_one), ("ESP2", of_two));
                let about_two = about(("ESP2", of_two), ("ESP1", of_one));
                let later = if parts[1] == one {
                    &about_one
                } else {
                    &about_two
                };
                for (subject, expected) in [
                    (None, later),
                    (Some("ESP1"), &about_one),
                    (Some("ESP2"), &about_two),
                ] {
                    let refusal = checked(subject).unwrap_err();
                    assert_eq!(refusal.code, "hole_blocked", "{parts}");
                    assert_eq!(refusal.message, *expected, "{parts} about {subject:?}");
                }
            }
        }
    }

    #[test]
    fn a_project_is_of_this_schema_version_or_does_not_say() {
        for (file, expected) in [
            (json!({"parts": []}), None),
            (json!({"schema_version": 1, "parts": []}), None),
            (
                json!({"schema_version": 2, "parts": []}),
                Some("bad_project"),
            ),
            // An older one is not guessed at either.
            (
                json!({"schema_version": 0, "parts": []}),
                Some("bad_project"),
            ),
        ] {
            let p: Project = serde_json::from_value(file.clone()).unwrap();
            let checked = p.validate(&Library::default());
            assert_eq!(checked.err().map(|e| e.code), expected, "{file}");
        }
    }

    #[test]
    fn errors_name_the_part() {
        let message = project(json!([{"id": "U7", "kind": "chip", "chip": "74HC00", "at": "A5"}]))
            .validate(&Library::default())
            .unwrap_err()
            .message;
        assert!(message.starts_with("U7: "), "{message}");
    }

    #[test]
    fn file_text_is_one_part_per_line_and_reads_back() {
        let mut p = project(json!([
            {"id": "PWR1", "kind": "power", "vcc": "T+1", "gnd": "T-1"},
            {"id": "R1", "kind": "resistor", "a": "A5", "b": "A9", "ohms": 330},
        ]));
        assert_eq!(
            p.to_file_text(),
            r#"{
  "schema_version": 1,
  "board": "half",
  "parts": [
    {"id": "PWR1", "kind": "power", "vcc": "T+1", "gnd": "T-1", "volts": 5},
    {"id": "R1", "kind": "resistor", "a": "A5", "b": "A9", "ohms": 330}
  ]
}
"#
        );
        assert_eq!(
            serde_json::from_str::<Project>(&p.to_file_text()).unwrap(),
            p
        );

        let spec = crate::chip::parse_spec_toml(
            "name = \"BUF\"\npackage = \"DIP-4\"\npins = [\"A\", \"NC\", \"NC\", \"Y\"]\n\
             [[output]]\npin = \"Y\"\nexpr = \"A\"\n",
        )
        .unwrap();
        p.chips.insert("BUF".into(), spec);
        p.parts.clear();
        let text = p.to_file_text();
        assert!(text.starts_with("{\n  \"schema_version\": 1,\n  \"board\": \"half\",\n  \"parts\": [],\n  \"chips\": {\n    \"BUF\": {\n      \"spec_version\": 1,"), "{text}");
        assert_eq!(serde_json::from_str::<Project>(&text).unwrap(), p);
    }

    #[test]
    fn file_text_with_several_custom_chips_reads_back() {
        let mut p = project(json!([]));
        for name in ["BUF1", "BUF2", "BUF3"] {
            p.chips.insert(name.into(), buffer(name, "DIP-4"));
        }
        let text = p.to_file_text();
        assert_eq!(serde_json::from_str::<Project>(&text).unwrap(), p, "{text}");
    }

    #[test]
    fn next_id_fills_gaps() {
        let p = project(json!([
            {"id": "R1", "kind": "resistor", "a": "A5", "b": "A9"},
            {"id": "R3", "kind": "resistor", "a": "B5", "b": "B9"},
        ]));
        assert_eq!(p.next_id("R"), "R2");
        assert_eq!(p.next_id("W"), "W1");
        assert_eq!(p.find("r3").unwrap().id, "R3");
        assert_eq!(p.require("R9").unwrap_err().code, "unknown_part");
    }

    #[test]
    fn ids_are_the_same_whatever_their_case() {
        let p = project(json!([
            {"id": "Lamp", "kind": "led", "anode": "A1", "cathode": "A2"},
            {"id": "r1", "kind": "resistor", "a": "A5", "b": "A9"},
        ]));
        for id in ["Lamp", "lamp", "LAMP"] {
            assert_eq!(p.require(id).unwrap().id, "Lamp");
        }
        // So "R1" is taken, and is not given out a second time.
        assert_eq!(p.next_id("R"), "R2");
    }
}
