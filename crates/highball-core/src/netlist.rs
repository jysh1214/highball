//! The netlist: what the simulator actually runs.
//!
//! Compiling a project turns the physical picture (leads in holes) into the
//! logical one (pins on nets). Holes on one metal strip are already joined;
//! every jumper wire joins two strips; each resulting group is a net. The
//! simulator only ever sees this, so it knows nothing about breadboards, and
//! another editor (a schematic, say) could feed it the same structure.

use std::sync::Arc;

use crate::board::{Hole, Strip};
use crate::chip::{ChipDef, Library};
use crate::error::Result;
use crate::project::{ComputerKind, PartSpec, Project};
use crate::util::UnionFind;

pub type NetId = usize;

/// The segments of a seven-segment display, in the order used everywhere:
/// `a` is the top bar, then clockwise to `f`, `g` is the middle bar and `dp`
/// the decimal point.
pub const SEGMENTS: [&str; 8] = ["a", "b", "c", "d", "e", "f", "g", "dp"];

/// A component pin, for reports.
#[derive(Clone, Debug, PartialEq)]
pub struct PinRef {
    pub part: String,
    pub number: usize,
    pub name: String,
    pub is_chip: bool,
}

impl PinRef {
    /// `"U1.3 (1Y)"` for chips, `"R1.a"` for everything else.
    pub fn label(&self) -> String {
        if self.is_chip {
            format!("{}.{} ({})", self.part, self.number, self.name)
        } else {
            format!("{}.{}", self.part, self.name)
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Net {
    pub name: String,
    /// Board strips that make up this net (empty for synthetic netlists).
    pub strips: Vec<Strip>,
    /// Component pins on the net. Wire ends are not listed.
    pub pins: Vec<PinRef>,
    /// Everything plugged into the net's holes, wire ends included.
    pub leads: usize,
}

#[derive(Clone, Debug)]
pub enum Element {
    Chip {
        id: String,
        def: Arc<ChipDef>,
        nets: Vec<NetId>,
    },
    Power {
        id: String,
        vcc: NetId,
        gnd: NetId,
    },
    Resistor {
        id: String,
        a: NetId,
        b: NetId,
    },
    Led {
        id: String,
        anode: NetId,
        cathode: NetId,
    },
    /// A seven-segment display, common cathode. `segments` are the anode
    /// nets in the order of [`SEGMENTS`]; the two `commons` are one cathode.
    Display {
        id: String,
        segments: [NetId; 8],
        commons: [NetId; 2],
    },
    /// A push button (`momentary`) or toggle switch. `closed` is the position
    /// the project records; a push button is always recorded open.
    Switch {
        id: String,
        a: NetId,
        b: NetId,
        closed: bool,
        momentary: bool,
    },
    /// A computer: the module, a Raspberry Pi or an ESP32. `pins` are the
    /// nets of its pins, in the order of [`ComputerKind::pins`]. What its
    /// pins do is not decided here: something outside the simulation runs
    /// its processor.
    Computer {
        id: String,
        kind: ComputerKind,
        pins: Vec<NetId>,
    },
    /// A screen: it shows the picture of the computer whose video output
    /// reaches `input`.
    Screen {
        id: String,
        vcc: NetId,
        gnd: NetId,
        input: NetId,
    },
}

impl Element {
    pub fn id(&self) -> &str {
        match self {
            Element::Chip { id, .. }
            | Element::Power { id, .. }
            | Element::Resistor { id, .. }
            | Element::Led { id, .. }
            | Element::Display { id, .. }
            | Element::Switch { id, .. }
            | Element::Computer { id, .. }
            | Element::Screen { id, .. } => id,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Netlist {
    pub nets: Vec<Net>,
    pub elements: Vec<Element>,
    /// Net of every board strip, by strip index (empty for synthetic netlists).
    pub strip_net: Vec<NetId>,
}

impl Netlist {
    /// Derive the netlist of a (valid) project.
    ///
    /// Nets are numbered in a canonical order, by their lowest strip, so the
    /// same board always compiles to the same netlist.
    pub fn compile(project: &Project, library: &Library) -> Result<Netlist> {
        let board = project.board;
        let strip_count = board.strip_count();

        let mut joined = UnionFind::new(strip_count);
        for part in &project.parts {
            if let PartSpec::Wire { from, to, .. } = &part.spec {
                joined.union(from.strip().index(board), to.strip().index(board));
            }
        }

        let mut nets: Vec<Net> = Vec::new();
        let mut net_of_root: Vec<Option<NetId>> = vec![None; strip_count];
        let mut strip_net = vec![0; strip_count];
        for (strip, slot) in strip_net.iter_mut().enumerate() {
            let root = joined.find(strip);
            let net = *net_of_root[root].get_or_insert_with(|| {
                nets.push(Net::default());
                nets.len() - 1
            });
            *slot = net;
            nets[net].strips.push(Strip::from_index(strip, board));
        }
        let net_of = |hole: Hole| strip_net[hole.strip().index(board)];

        let mut elements = Vec::new();
        let mut supply_nets: Vec<(NetId, bool)> = Vec::new();
        for part in &project.parts {
            let placed = part.placed(board, library)?;
            let is_wire = matches!(part.spec, PartSpec::Wire { .. });
            // Parts whose pins are numbered, and are called by number.
            let is_chip =
                matches!(part.spec, PartSpec::Chip { .. }) || part.spec.computer().is_some();
            for pin in &placed.pins {
                let net = &mut nets[net_of(pin.hole)];
                net.leads += 1;
                if !is_wire {
                    net.pins.push(PinRef {
                        part: part.id.clone(),
                        number: pin.number,
                        name: pin.name.clone(),
                        is_chip,
                    });
                }
            }
            let id = part.id.clone();
            match &part.spec {
                PartSpec::Wire { .. } => {}
                PartSpec::Resistor { a, b, .. } => {
                    elements.push(Element::Resistor {
                        id,
                        a: net_of(*a),
                        b: net_of(*b),
                    });
                }
                PartSpec::Led { anode, cathode, .. } => {
                    elements.push(Element::Led {
                        id,
                        anode: net_of(*anode),
                        cathode: net_of(*cathode),
                    });
                }
                PartSpec::Button { a, b } => {
                    elements.push(Element::Switch {
                        id,
                        a: net_of(*a),
                        b: net_of(*b),
                        closed: false,
                        momentary: true,
                    });
                }
                PartSpec::Switch { a, b, closed } => {
                    elements.push(Element::Switch {
                        id,
                        a: net_of(*a),
                        b: net_of(*b),
                        closed: *closed,
                        momentary: false,
                    });
                }
                PartSpec::Power { vcc, gnd, .. } => {
                    supply_nets.push((net_of(*vcc), true));
                    supply_nets.push((net_of(*gnd), false));
                    elements.push(Element::Power {
                        id,
                        vcc: net_of(*vcc),
                        gnd: net_of(*gnd),
                    });
                }
                PartSpec::SevenSegment { .. } => {
                    let net = |name: &str| {
                        let pin = placed.pins.iter().find(|pin| pin.name == name);
                        net_of(pin.expect("a display has every one of its pins").hole)
                    };
                    elements.push(Element::Display {
                        id,
                        segments: SEGMENTS.map(net),
                        commons: [net("com"), net("com2")],
                    });
                }
                PartSpec::Chip { chip, .. } => {
                    let def = Arc::clone(library.require(chip)?);
                    let nets = placed.pins.iter().map(|pin| net_of(pin.hole)).collect();
                    elements.push(Element::Chip { id, def, nets });
                }
                PartSpec::Computer { .. }
                | PartSpec::RaspberryPi { .. }
                | PartSpec::Esp32 { .. } => {
                    let (kind, ..) = part.spec.computer().expect("just matched");
                    let pins: Vec<NetId> = placed.pins.iter().map(|pin| net_of(pin.hole)).collect();
                    // A Pi has a supply of its own, and brings it along. So
                    // has an ESP32.
                    let (high, ground) = kind.supply();
                    supply_nets.extend(high.iter().map(|&pin| (pins[pin], true)));
                    supply_nets.extend(ground.iter().map(|&pin| (pins[pin], false)));
                    elements.push(Element::Computer { id, kind, pins });
                }
                PartSpec::Screen { .. } => {
                    let net = |name: &str| {
                        let pin = placed.pins.iter().find(|pin| pin.name == name);
                        net_of(pin.expect("a screen has every one of its pins").hole)
                    };
                    elements.push(Element::Screen {
                        id,
                        vcc: net("VCC"),
                        gnd: net("GND"),
                        input: net("IN"),
                    });
                }
            }
        }

        // Names: supply nets are VCC/GND, other used nets are N1, N2, …, and
        // an empty strip is simply called by its label.
        let (mut vcc_count, mut gnd_count, mut signal_count) = (0, 0, 0);
        let numbered = |base: &str, count: &mut usize| {
            *count += 1;
            if *count == 1 {
                base.to_string()
            } else {
                format!("{base}{count}")
            }
        };
        for (id, net) in nets.iter_mut().enumerate() {
            net.name = if supply_nets.contains(&(id, true)) {
                numbered("VCC", &mut vcc_count)
            } else if supply_nets.contains(&(id, false)) {
                numbered("GND", &mut gnd_count)
            } else if net.leads > 0 {
                signal_count += 1;
                format!("N{signal_count}")
            } else {
                net.strips[0].label()
            };
        }

        Ok(Netlist {
            nets,
            elements,
            strip_net,
        })
    }

    /// A chip on its own with an ideal supply: one net per pin, named after
    /// it and numbered like the pins. Used to run a spec's test vectors.
    pub fn for_chip(def: &Arc<ChipDef>) -> Netlist {
        let nets = (0..def.pin_count)
            .map(|i| Net {
                name: def.pin_name(i).to_string(),
                leads: 1,
                ..Net::default()
            })
            .collect();
        let mut elements = vec![Element::Chip {
            id: "DUT".to_string(),
            def: Arc::clone(def),
            nets: (0..def.pin_count).collect(),
        }];
        if let (Some(vcc), Some(gnd)) = (def.vcc, def.gnd) {
            elements.push(Element::Power {
                id: "SUPPLY".to_string(),
                vcc,
                gnd,
            });
        }
        Netlist {
            nets,
            elements,
            strip_net: Vec::new(),
        }
    }

    pub fn net_of_hole(&self, project: &Project, hole: Hole) -> NetId {
        self.strip_net[hole.strip().index(project.board)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn compile(parts: serde_json::Value) -> (Project, Netlist) {
        let project: Project =
            serde_json::from_value(json!({ "schema_version": 1, "board": "half", "parts": parts }))
                .unwrap();
        let library = Library::default();
        project.validate(&library).unwrap();
        let netlist = Netlist::compile(&project, &library).unwrap();
        (project, netlist)
    }

    fn net<'a>(project: &Project, netlist: &'a Netlist, hole: &str) -> &'a Net {
        &netlist.nets[netlist.net_of_hole(project, hole.parse().unwrap())]
    }

    #[test]
    fn an_empty_board_has_one_net_per_strip() {
        let (project, netlist) = compile(json!([]));
        assert_eq!(netlist.nets.len(), 64);
        assert!(netlist.elements.is_empty());
        assert_eq!(net(&project, &netlist, "C7").name, "A7:E7");
        assert_eq!(net(&project, &netlist, "T+9").name, "T+");
    }

    #[test]
    fn wires_merge_strips_into_nets() {
        let (project, netlist) = compile(json!([
            {"id": "W1", "kind": "wire", "from": "A5", "to": "A9"},
            {"id": "W2", "kind": "wire", "from": "B9", "to": "J20"},
        ]));
        assert_eq!(netlist.nets.len(), 62);
        let merged = net(&project, &netlist, "E5");
        assert_eq!(merged.name, "N1");
        assert_eq!(merged.leads, 4);
        assert!(merged.pins.is_empty());
        let labels: Vec<String> = merged.strips.iter().map(|s| s.label()).collect();
        assert_eq!(labels, ["A5:E5", "A9:E9", "F20:J20"]);
        assert_eq!(
            netlist.net_of_hole(&project, "C5".parse().unwrap()),
            netlist.net_of_hole(&project, "H20".parse().unwrap())
        );
        // The other half of column 5 is a different net.
        assert_eq!(net(&project, &netlist, "F5").name, "F5:J5");
    }

    #[test]
    fn supply_nets_are_named() {
        let (project, netlist) = compile(json!([
            {"id": "PWR1", "kind": "power", "vcc": "T+1", "gnd": "T-1"},
            {"id": "W1", "kind": "wire", "from": "T+2", "to": "B+2"},
            {"id": "U1", "kind": "chip", "chip": "74HC00", "at": "F5"},
            {"id": "W2", "kind": "wire", "from": "A5", "to": "T+3"},
            {"id": "W3", "kind": "wire", "from": "J11", "to": "B-3"},
        ]));
        let vcc = net(&project, &netlist, "E5");
        assert_eq!(vcc.name, "VCC");
        let pins: Vec<String> = vcc.pins.iter().map(PinRef::label).collect();
        assert_eq!(pins, ["PWR1.vcc", "U1.14 (VCC)"]);
        assert_eq!(net(&project, &netlist, "B+20").name, "VCC");
        assert_eq!(net(&project, &netlist, "T-9").name, "GND");
        // U1's GND pin is wired to the bottom rail, which nothing powers, so
        // it is an ordinary signal net: the 13th one in strip order.
        let floating_ground = net(&project, &netlist, "F11");
        assert_eq!(floating_ground.name, "N13");
        assert_eq!(net(&project, &netlist, "B-1").name, "N13");
        assert_eq!(netlist.elements.len(), 2);
    }

    #[test]
    fn a_raspberry_pi_brings_supply_nets_and_numbered_pins() {
        let (_, netlist) = compile(json!([{"id": "PI1", "kind": "raspberry_pi", "at": "G5"}]));
        let Element::Computer { kind, pins, .. } = &netlist.elements[0] else {
            panic!()
        };
        for (i, name) in kind.pins().iter().enumerate() {
            let net = &netlist.nets[pins[i]];
            // There are several nets of each kind, told apart by a number.
            let expected = if name.starts_with("3V3") || name.starts_with("5V") {
                "VCC"
            } else if name.starts_with("GND") {
                "GND"
            } else {
                "N"
            };
            let base = net.name.trim_end_matches(|c: char| c.is_ascii_digit());
            assert_eq!(base, expected, "the net of {name}");
            assert_eq!(net.pins[0].label(), format!("PI1.{} ({name})", i + 1));
        }
    }

    #[test]
    fn an_esp32_brings_supply_nets_and_numbered_pins() {
        let (_, netlist) = compile(json!([{"id": "ESP1", "kind": "esp32", "at": "I3"}]));
        let Element::Computer { kind, pins, .. } = &netlist.elements[0] else {
            panic!()
        };
        assert_eq!(*kind, ComputerKind::Esp32);
        let mut supplies = Vec::new();
        for (i, name) in kind.pins().iter().enumerate() {
            let net = &netlist.nets[pins[i]];
            assert_eq!(net.pins[0].label(), format!("ESP1.{} ({name})", i + 1));
            if !net.name.starts_with('N') {
                supplies.push((*name, net.name.as_str()));
            }
        }
        // Its two supply pins and its three grounds, each on a strip of its
        // own, which are numbered in the order of the strips. The enable pin
        // is a signal like any other.
        assert_eq!(
            supplies,
            [
                ("3V3", "VCC"),
                ("GND", "GND3"),
                ("5V", "VCC2"),
                ("GND_32", "GND2"),
                ("GND_38", "GND")
            ]
        );
    }

    #[test]
    fn a_wire_under_an_esp32_joins_the_pin_whose_strip_it_is_on() {
        // GPIO2 is in A17 and GPIO13 in I17: under the board there are four
        // holes on the strip of the one and three on that of the other.
        let (project, netlist) = compile(json!([
            {"id": "ESP1", "kind": "esp32", "at": "I3"},
            {"id": "W1", "kind": "wire", "from": "E17", "to": "T+1"},
            {"id": "W2", "kind": "wire", "from": "F17", "to": "B-1"},
        ]));
        for (rail, pin) in [("T+1", "ESP1.24 (GPIO2)"), ("B-1", "ESP1.15 (GPIO13)")] {
            let net = net(&project, &netlist, rail);
            let pins: Vec<String> = net.pins.iter().map(PinRef::label).collect();
            assert_eq!(pins, [pin], "on the net of {rail}");
            assert_eq!(net.leads, 3, "the pin and both ends of the wire");
        }
    }

    #[test]
    fn chip_pins_map_to_nets_in_pin_order() {
        let (project, netlist) =
            compile(json!([{"id": "U1", "kind": "chip", "chip": "74HC00", "at": "F5"}]));
        let Element::Chip { nets, def, .. } = &netlist.elements[0] else {
            panic!()
        };
        assert_eq!(nets.len(), 14);
        assert_eq!(
            nets[0],
            netlist.net_of_hole(&project, "J5".parse().unwrap())
        );
        assert_eq!(
            nets[13],
            netlist.net_of_hole(&project, "A5".parse().unwrap())
        );
        assert_eq!(def.name, "74HC00");
        assert_eq!(net(&project, &netlist, "F5").pins[0].label(), "U1.1 (1A)");
    }

    #[test]
    fn compilation_is_canonical() {
        // The same wiring entered in a different order gives the same nets.
        let a = compile(json!([
            {"id": "W1", "kind": "wire", "from": "A5", "to": "A9"},
            {"id": "W2", "kind": "wire", "from": "B9", "to": "J20"},
        ]))
        .1;
        let b = compile(json!([
            {"id": "W2", "kind": "wire", "from": "J20", "to": "B9"},
            {"id": "W1", "kind": "wire", "from": "A9", "to": "A5"},
        ]))
        .1;
        assert_eq!(a.strip_net, b.strip_net);
        let names = |n: &Netlist| {
            n.nets
                .iter()
                .map(|net| net.name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(&a), names(&b));
    }

    #[test]
    fn standalone_chip_netlist() {
        let library = Library::default();
        let def = library.get("74HC00").unwrap();
        let netlist = Netlist::for_chip(def);
        assert_eq!(netlist.nets.len(), 14);
        assert_eq!(netlist.nets[2].name, "1Y");
        assert_eq!(netlist.elements.len(), 2);
    }
}
