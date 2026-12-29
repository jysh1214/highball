//! Circuit boards: a printed circuit board laid out from a project.
//!
//! The breadboard is where a circuit is built and tried; this module draws
//! up the board it could be soldered onto. Nothing of the breadboard's
//! arrangement is carried over, only what is connected to what: the parts
//! become [footprints](footprint), are [placed](place) where the wiring
//! between them is shortest, and their nets are [routed](route) as copper
//! tracks on two layers.
//!
//! [`Input`] is everything a layout depends on, so two projects with the
//! same parts joined the same way get the same board, however their wires
//! run on the breadboard. [`generate`] is a pure function of it.

pub mod footprint;
mod place;
mod route;

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value as Json, json};

use crate::chip::Library;
use crate::error::Result;
use crate::netlist::{Element, NetId, Netlist};
use crate::project::{
    COMPUTER_PINS, COMPUTER_WIDTH, ComputerKind, ESP32_ANTENNA, ESP32_PINS, ESP32_WIDTH, PI_PINS,
    PartSpec, Project, SCREEN_PINS,
};
use footprint::{CELL_MM, Footprint, turn, turn_f};

/// Width of a signal track, in millimetres.
pub const TRACK_MM: f64 = 0.3;
/// Width of a track on a supply net.
pub const POWER_TRACK_MM: f64 = 0.5;
/// The least distance between the copper of two nets that the layout keeps.
pub const CLEARANCE_MM: f64 = 0.2;
pub const VIA_MM: f64 = 0.8;
pub const VIA_DRILL_MM: f64 = 0.4;

/// Arrangements tried at each spacing; the best one routed is kept.
const TRIES: u64 = 8;
/// Extra room around every part, in cells, tried in turn until all nets
/// can be routed.
const SPACINGS: [i32; 3] = [0, 1, 2];

#[derive(Clone, Debug, PartialEq)]
pub struct Pad {
    /// The pin's name (`"1Y"`, `"anode"`).
    pub name: String,
    /// Index into [`Input::nets`]; `None` if the pad joins no other pad.
    pub net: Option<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub id: String,
    /// The part kind as the project names it (`"chip"`, `"led"`, …).
    pub kind: &'static str,
    pub footprint: Footprint,
    /// In pad order: pad 1 first.
    pub pads: Vec<Pad>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Net {
    /// Each pad as (part index, pad index).
    pub pads: Vec<(usize, usize)>,
    /// A supply net gets wider tracks.
    pub power: bool,
}

/// What a board is laid out from: the parts, and which of their pads are
/// joined. Nets that join fewer than two pads are left out.
#[derive(Clone, Debug, PartialEq)]
pub struct Input {
    pub parts: Vec<Part>,
    pub nets: Vec<Net>,
}

/// Sort key that puts `R2` before `R10`.
fn natural(id: &str) -> (String, u64, String) {
    let digits = id.find(|c: char| c.is_ascii_digit()).unwrap_or(id.len());
    let number: String = id[digits..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    (
        id[..digits].to_ascii_uppercase(),
        number.parse().unwrap_or(u64::MAX),
        id.to_string(),
    )
}

impl Input {
    /// What the project's circuit needs on a board, and the project net
    /// behind each net of the input.
    ///
    /// Wires are not parts here: they, and the breadboard's strips, are
    /// what the tracks replace. Parts and nets are put in an order that
    /// does not depend on how the project lists them.
    pub fn from_project(
        project: &Project,
        library: &Library,
        netlist: &Netlist,
    ) -> Result<(Input, Vec<NetId>)> {
        let mut found: Vec<(Part, Vec<NetId>)> = Vec::new();
        for part in &project.parts {
            let footprint = match &part.spec {
                PartSpec::Wire { .. } => continue,
                PartSpec::Chip { chip, .. } => {
                    let def = library.require(chip)?;
                    Footprint::Dip {
                        pins: def.pin_count,
                        width: def.width,
                    }
                }
                PartSpec::SevenSegment { .. } => Footprint::Display,
                PartSpec::Resistor { .. } => Footprint::Resistor,
                PartSpec::Led { .. } => Footprint::Led,
                PartSpec::Button { .. } | PartSpec::Switch { .. } => Footprint::Switch,
                PartSpec::Power { .. } => Footprint::Terminal,
                // The module goes in a socket; the screen plugs into a
                // header, being off the board.
                PartSpec::Computer { .. } => Footprint::Dip {
                    pins: COMPUTER_PINS.len(),
                    width: COMPUTER_WIDTH,
                },
                // A Pi is beside the board: its ribbon plugs into a header
                // of two rows.
                PartSpec::RaspberryPi { .. } => Footprint::Header2 {
                    pins: PI_PINS.len(),
                },
                // An ESP32 comes on a board of its own, which plugs into
                // two rows of sockets, as far apart as its headers are.
                PartSpec::Esp32 { .. } => Footprint::Sockets {
                    pins: ESP32_PINS.len(),
                    width: ESP32_WIDTH,
                    antenna: ESP32_ANTENNA,
                },
                PartSpec::Screen { .. } => Footprint::Header {
                    pins: SCREEN_PINS.len(),
                },
            };
            let placed = part.placed(project.board, library)?;
            let nets = placed
                .pins
                .iter()
                .map(|pin| netlist.net_of_hole(project, pin.hole))
                .collect();
            let pads = placed
                .pins
                .iter()
                .map(|pin| Pad {
                    name: pin.name.clone(),
                    net: None,
                })
                .collect();
            found.push((
                Part {
                    id: part.id.clone(),
                    kind: part.spec.kind(),
                    footprint,
                    pads,
                },
                nets,
            ));
        }
        found.sort_by_cached_key(|(part, _)| natural(&part.id));

        let mut pads_on: BTreeMap<NetId, usize> = BTreeMap::new();
        for (_, nets) in &found {
            for &net in nets {
                *pads_on.entry(net).or_default() += 1;
            }
        }
        let supplies: BTreeSet<NetId> = netlist
            .elements
            .iter()
            .flat_map(|element| match element {
                Element::Power { vcc, gnd, .. } => vec![*vcc, *gnd],
                // What an ESP32's own supply holds is a supply net as well.
                Element::Computer {
                    kind: kind @ ComputerKind::Esp32,
                    pins,
                    ..
                } => {
                    let (high, ground) = kind.supply();
                    high.iter().chain(ground).map(|&pin| pins[pin]).collect()
                }
                _ => Vec::new(),
            })
            .collect();

        let mut local: BTreeMap<NetId, usize> = BTreeMap::new();
        let mut nets: Vec<Net> = Vec::new();
        let mut behind: Vec<NetId> = Vec::new();
        let mut parts = Vec::with_capacity(found.len());
        for (index, (mut part, part_nets)) in found.into_iter().enumerate() {
            for (pad, net) in part_nets.into_iter().enumerate() {
                if pads_on[&net] < 2 {
                    continue;
                }
                let slot = *local.entry(net).or_insert_with(|| {
                    nets.push(Net {
                        pads: Vec::new(),
                        power: supplies.contains(&net),
                    });
                    behind.push(net);
                    nets.len() - 1
                });
                nets[slot].pads.push((index, pad));
                part.pads[pad].net = Some(slot);
            }
            parts.push(part);
        }
        Ok((Input { parts, nets }, behind))
    }
}

/// Where a part sits: the grid point of its footprint's origin, and how
/// many quarter turns clockwise it has been given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub x: i32,
    pub y: i32,
    pub turns: u8,
}

/// A run of track: a line through `points`, which are in half cells (so
/// that the cut corners land on whole numbers).
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub net: usize,
    /// 0 is the top layer, 1 the bottom.
    pub layer: u8,
    pub points: Vec<(i32, i32)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Via {
    pub net: usize,
    pub x: i32,
    pub y: i32,
}

/// A connection the router found no way for.
#[derive(Clone, Debug, PartialEq)]
pub struct Unrouted {
    pub net: usize,
    /// (part index, pad index) on each side.
    pub from: (usize, usize),
    pub to: (usize, usize),
}

/// A finished board. Lengths are in grid cells unless said otherwise.
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub cols: i32,
    pub rows: i32,
    /// One per part of the input, in the same order.
    pub placements: Vec<Placement>,
    pub tracks: Vec<Track>,
    pub vias: Vec<Via>,
    pub unrouted: Vec<Unrouted>,
}

impl Layout {
    /// Grid point of a pad.
    pub fn pad(&self, input: &Input, part: usize, pad: usize) -> (i32, i32) {
        let at = self.placements[part];
        let (dx, dy) = turn(input.parts[part].footprint.pads()[pad], at.turns);
        (at.x + dx, at.y + dy)
    }

    /// Steps of track, counting a cut corner as the two half steps it
    /// replaces: what the router paid for.
    fn steps(&self) -> i32 {
        self.tracks
            .iter()
            .flat_map(|track| track.points.windows(2))
            .map(|pair| ((pair[1].0 - pair[0].0).abs() + (pair[1].1 - pair[0].1).abs()) / 2)
            .sum()
    }

    /// Smaller is better: first everything connected, then little copper,
    /// few vias and a small board.
    fn score(&self) -> (usize, i32) {
        (
            self.unrouted.len(),
            self.steps() + 10 * self.vias.len() as i32 + 2 * (self.cols + self.rows),
        )
    }
}

/// The routing problem a placement poses, and which pad of the problem
/// each (part, pad) is.
fn problem(input: &Input, placed: &place::Placed) -> (route::Problem, Vec<(usize, usize)>) {
    let mut pads = Vec::new();
    let mut who = Vec::new();
    let mut nets = vec![Vec::new(); input.nets.len()];
    for (index, part) in input.parts.iter().enumerate() {
        let at = placed.at[index];
        let large = part.footprint.pad_size() == footprint::LARGE_PAD;
        for (pad, &local) in part.footprint.pads().iter().enumerate() {
            let (dx, dy) = turn(local, at.turns);
            let net = part.pads[pad].net;
            if let Some(net) = net {
                nets[net].push(pads.len());
            }
            pads.push(route::PadSite {
                x: at.x + dx,
                y: at.y + dy,
                net,
                large,
            });
            who.push((index, pad));
        }
    }
    let problem = route::Problem {
        cols: placed.cols,
        rows: placed.rows,
        pads,
        nets,
    };
    (problem, who)
}

/// The copper of one net on one layer as lines, each from one pad, via,
/// junction or loose end to the next, with the corners cut at 45°.
///
/// A cut corner comes nearer to the grid point inside the bend than the
/// square corner did. That is fine next to a track, but too near the corner
/// of a square pad, so a bend round another net's pad (`foreign`) is left
/// square.
fn lines(
    grid: &route::Grid,
    route: &route::Route,
    layer: u8,
    stops: &BTreeSet<u32>,
    foreign: &BTreeSet<(i32, i32)>,
) -> Vec<Vec<(i32, i32)>> {
    let mut next: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for edge in route.edges.iter().filter(|edge| edge.layer == layer) {
        next.entry(edge.a).or_default().push(edge.b);
        next.entry(edge.b).or_default().push(edge.a);
    }
    let stop = |point: u32| stops.contains(&point) || next[&point].len() != 2;
    let mut walked: BTreeSet<(u32, u32)> = BTreeSet::new();
    let mut chains: Vec<Vec<u32>> = Vec::new();
    let walk = |from: u32, toward: u32, walked: &mut BTreeSet<(u32, u32)>| {
        let mut chain = vec![from, toward];
        walked.insert((from.min(toward), from.max(toward)));
        let (mut before, mut at) = (from, toward);
        while !stop(at) && at != from {
            let onward = next[&at].iter().copied().find(|&other| other != before);
            let Some(onward) = onward else { break };
            walked.insert((at.min(onward), at.max(onward)));
            chain.push(onward);
            (before, at) = (at, onward);
        }
        chain
    };
    for (&point, others) in &next {
        if !stop(point) {
            continue;
        }
        for &other in others {
            if !walked.contains(&(point.min(other), point.max(other))) {
                chains.push(walk(point, other, &mut walked));
            }
        }
    }
    // What is left is closed loops with nothing on them.
    for (&point, others) in &next {
        let other = others[0];
        if !walked.contains(&(point.min(other), point.max(other))) {
            chains.push(walk(point, other, &mut walked));
        }
    }

    chains
        .into_iter()
        .map(|chain| {
            let at: Vec<(i32, i32)> = chain
                .iter()
                .map(|&point| {
                    let (x, y) = grid.xy(point);
                    (2 * x, 2 * y)
                })
                .collect();
            let mut line = vec![at[0]];
            for index in 1..at.len() - 1 {
                let (here, back, on) = (at[index], at[index - 1], at[index + 1]);
                let arriving = ((here.0 - back.0) / 2, (here.1 - back.1) / 2);
                let leaving = ((on.0 - here.0) / 2, (on.1 - here.1) / 2);
                if arriving == leaving {
                    continue;
                }
                let inside = (
                    (here.0 - 2 * arriving.0 + 2 * leaving.0) / 2,
                    (here.1 - 2 * arriving.1 + 2 * leaving.1) / 2,
                );
                if foreign.contains(&inside) {
                    line.push(here);
                } else {
                    // Cut the corner, from half a step before to half a step after.
                    line.push((here.0 - arriving.0, here.1 - arriving.1));
                    line.push((here.0 + leaving.0, here.1 + leaving.1));
                }
            }
            line.push(at[at.len() - 1]);
            // Two cut corners in a row share a point and make one diagonal.
            let mut tidy: Vec<(i32, i32)> = Vec::new();
            for point in line {
                if tidy.last() == Some(&point) {
                    continue;
                }
                if let [.., a, b] = tidy[..] {
                    let straight = (b.0 - a.0) * (point.1 - b.1) == (b.1 - a.1) * (point.0 - b.0);
                    let onward = (b.0 - a.0) * (point.0 - b.0) + (b.1 - a.1) * (point.1 - b.1) > 0;
                    if straight && onward {
                        tidy.pop();
                    }
                }
                tidy.push(point);
            }
            tidy
        })
        .collect()
}

fn assemble(
    placed: place::Placed,
    problem: &route::Problem,
    who: &[(usize, usize)],
    routing: route::Routing,
) -> Layout {
    let grid = route::Grid::new(problem);
    let mut tracks = Vec::new();
    let mut vias = Vec::new();
    for (net, route) in routing.routes.iter().enumerate() {
        let mut stops: BTreeSet<u32> = route.vias.iter().copied().collect();
        for &pad in &problem.nets[net] {
            stops.insert(grid.point(problem.pads[pad].x, problem.pads[pad].y));
        }
        let foreign: BTreeSet<(i32, i32)> = problem
            .pads
            .iter()
            .filter(|pad| pad.net != Some(net))
            .map(|pad| (pad.x, pad.y))
            .collect();
        for layer in [route::TOP, route::BOTTOM] {
            for points in lines(&grid, route, layer, &stops, &foreign) {
                tracks.push(Track { net, layer, points });
            }
        }
        for &via in &route.vias {
            let (x, y) = grid.xy(via);
            vias.push(Via { net, x, y });
        }
    }
    let unrouted = routing
        .unrouted
        .iter()
        .map(|&(net, from, to)| Unrouted {
            net,
            from: who[from],
            to: who[to],
        })
        .collect();
    Layout {
        cols: placed.cols,
        rows: placed.rows,
        placements: placed.at,
        tracks,
        vias,
        unrouted,
    }
}

/// Lay out a board: place the parts, route the nets.
///
/// Several arrangements are tried and the one that routes best is kept. If
/// none routes completely, the parts are given more room and it is tried
/// again; what still cannot be connected is listed in
/// [`Layout::unrouted`].
pub fn generate(input: &Input) -> Layout {
    let mut best: Option<Layout> = None;
    for gap in SPACINGS {
        for seed in 0..TRIES {
            let placed = place::place(input, gap, seed);
            let (problem, who) = problem(input, &placed);
            let routing = route::route(&problem);
            let layout = assemble(placed, &problem, &who, routing);
            if best
                .as_ref()
                .is_none_or(|kept| layout.score() < kept.score())
            {
                best = Some(layout);
            }
        }
        if best.as_ref().is_some_and(|kept| kept.unrouted.is_empty()) {
            break;
        }
    }
    best.expect("at least one arrangement is tried")
}

/// Cells to millimetres, without the noise of binary fractions.
fn mm(cells: f64) -> f64 {
    (cells * CELL_MM * 1000.0).round() / 1000.0
}

impl Layout {
    /// The board for front ends, in millimetres from its top left corner
    /// (y points down). `names` gives the name of each net of the input.
    pub fn to_json(&self, input: &Input, names: &[String]) -> Json {
        let name = |net: usize| {
            names
                .get(net)
                .cloned()
                .unwrap_or_else(|| format!("net{net}"))
        };
        let width_of = |net: usize| {
            if input.nets[net].power {
                POWER_TRACK_MM
            } else {
                TRACK_MM
            }
        };
        let pad_json = |part: usize, pad: usize| {
            let (x, y) = self.pad(input, part, pad);
            json!({
                "part": input.parts[part].id,
                "n": pad + 1,
                "name": input.parts[part].pads[pad].name,
                "x": mm(x as f64),
                "y": mm(y as f64),
            })
        };

        let parts: Vec<Json> = input
            .parts
            .iter()
            .enumerate()
            .map(|(index, part)| {
                let at = self.placements[index];
                let outline = |[x0, y0, x1, y1]: [f64; 4]| {
                    let (ax, ay) = turn_f((x0, y0), at.turns);
                    let (bx, by) = turn_f((x1, y1), at.turns);
                    json!({
                        "x": mm(at.x as f64 + ax.min(bx)),
                        "y": mm(at.y as f64 + ay.min(by)),
                        "width": mm((ax - bx).abs()),
                        "height": mm((ay - by).abs()),
                    })
                };
                let size = part.footprint.pad_size();
                // Pin 1 of a package with numbered pins has a square pad.
                let marked = matches!(
                    part.footprint,
                    Footprint::Dip { .. }
                        | Footprint::Display
                        | Footprint::Header { .. }
                        | Footprint::Sockets { .. }
                );
                let pads: Vec<Json> = (0..part.pads.len())
                    .map(|pad| {
                        let (x, y) = self.pad(input, index, pad);
                        json!({
                            "n": pad + 1,
                            "name": part.pads[pad].name,
                            "x": mm(x as f64),
                            "y": mm(y as f64),
                            "net": part.pads[pad].net.map(name),
                            "shape": if pad == 0 && marked { "square" } else { "round" },
                            "size": size.diameter,
                            "drill": size.drill,
                        })
                    })
                    .collect();
                let mut entry = json!({
                    "id": part.id,
                    "kind": part.kind,
                    "footprint": part.footprint.name(),
                    "x": mm(at.x as f64),
                    "y": mm(at.y as f64),
                    "rotation": 90 * at.turns as u32,
                    "body": outline(part.footprint.body()),
                    "pads": pads,
                });
                // What hangs over the end of the body, for the one that has it.
                if let Some(antenna) = part.footprint.antenna() {
                    entry["antenna"] = outline(antenna);
                }
                entry
            })
            .collect();

        let length = |track: &Track| -> f64 {
            track
                .points
                .windows(2)
                .map(|pair| {
                    let (dx, dy) = (pair[1].0 - pair[0].0, pair[1].1 - pair[0].1);
                    ((dx * dx + dy * dy) as f64).sqrt() * CELL_MM / 2.0
                })
                .sum()
        };
        let tenth = |value: f64| (value * 10.0).round() / 10.0;
        let nets: Vec<Json> = input
            .nets
            .iter()
            .enumerate()
            .map(|(index, net)| {
                let copper: f64 = self
                    .tracks
                    .iter()
                    .filter(|track| track.net == index)
                    .map(length)
                    .sum();
                let pads: Vec<Json> = net
                    .pads
                    .iter()
                    .map(|&(part, pad)| {
                        json!({
                            "part": input.parts[part].id,
                            "n": pad + 1,
                            "name": input.parts[part].pads[pad].name,
                        })
                    })
                    .collect();
                json!({
                    "name": name(index),
                    "power": net.power,
                    "pads": pads,
                    "length": tenth(copper),
                    "vias": self.vias.iter().filter(|via| via.net == index).count(),
                    "routed": !self.unrouted.iter().any(|gap| gap.net == index),
                })
            })
            .collect();

        let tracks: Vec<Json> = self
            .tracks
            .iter()
            .map(|track| {
                let points: Vec<Json> = track
                    .points
                    .iter()
                    .map(|&(x, y)| json!([mm(x as f64 / 2.0), mm(y as f64 / 2.0)]))
                    .collect();
                json!({
                    "net": name(track.net),
                    "layer": if track.layer == route::TOP { "top" } else { "bottom" },
                    "width": width_of(track.net),
                    "points": points,
                })
            })
            .collect();
        let vias: Vec<Json> = self
            .vias
            .iter()
            .map(|via| {
                json!({
                    "net": name(via.net),
                    "x": mm(via.x as f64),
                    "y": mm(via.y as f64),
                    "size": VIA_MM,
                    "drill": VIA_DRILL_MM,
                })
            })
            .collect();
        let unrouted: Vec<Json> = self
            .unrouted
            .iter()
            .map(|gap| {
                json!({
                    "net": name(gap.net),
                    "from": pad_json(gap.from.0, gap.from.1),
                    "to": pad_json(gap.to.0, gap.to.1),
                })
            })
            .collect();

        let (width, height) = (mm(self.cols as f64), mm(self.rows as f64));
        let copper: f64 = self.tracks.iter().map(length).sum();
        json!({
            "units": "mm",
            "width": width,
            "height": height,
            "grid": CELL_MM,
            "layers": ["top", "bottom"],
            "rules": {
                "track": TRACK_MM,
                "power_track": POWER_TRACK_MM,
                "clearance": CLEARANCE_MM,
                "via": VIA_MM,
                "via_drill": VIA_DRILL_MM,
            },
            "parts": parts,
            "nets": nets,
            "tracks": tracks,
            "vias": vias,
            "unrouted": unrouted,
            "stats": {
                "parts": input.parts.len(),
                "nets": input.nets.len(),
                "track_length": tenth(copper),
                "vias": self.vias.len(),
                "unrouted": self.unrouted.len(),
                "area": tenth(width * height),
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::UnionFind;

    /// One NAND gate: a button and a pull-down on its inputs, an LED with a
    /// series resistor on its output.
    fn gate() -> Json {
        json!([
            {"id": "PWR1", "kind": "power", "vcc": "T+1", "gnd": "T-1"},
            {"id": "U1", "kind": "chip", "chip": "74HC00", "at": "F10"},
            {"id": "W1", "kind": "wire", "from": "A10", "to": "T+8"},
            {"id": "W2", "kind": "wire", "from": "J16", "to": "T-12"},
            {"id": "SW1", "kind": "button", "a": "T+10", "b": "J10"},
            {"id": "R1", "kind": "resistor", "a": "I10", "b": "T-10", "ohms": 10000},
            {"id": "W3", "kind": "wire", "from": "G10", "to": "G11"},
            {"id": "R2", "kind": "resistor", "a": "J12", "b": "J20", "ohms": 330},
            {"id": "LED1", "kind": "led", "anode": "I20", "cathode": "T-15"},
        ])
    }

    fn input(parts: Json) -> (Input, Vec<String>) {
        input_on("half", parts)
    }

    fn input_on(board: &str, parts: Json) -> (Input, Vec<String>) {
        let project: Project =
            serde_json::from_value(json!({ "schema_version": 1, "board": board, "parts": parts }))
                .unwrap();
        let library = Library::default();
        project.validate(&library).unwrap();
        let netlist = Netlist::compile(&project, &library).unwrap();
        let (input, behind) = Input::from_project(&project, &library, &netlist).unwrap();
        let names = behind
            .iter()
            .map(|&net| netlist.nets[net].name.clone())
            .collect();
        (input, names)
    }

    /// One arrangement with its nets routed: what `generate` makes several
    /// of, to choose from.
    fn arrangement(input: &Input, gap: i32, seed: u64) -> Layout {
        let placed = place::place(input, gap, seed);
        let (problem, who) = problem(input, &placed);
        let routing = route::route(&problem);
        assemble(placed, &problem, &who, routing)
    }

    /// More wiring than there is room for with the parts right beside each
    /// other. In each of two rows of sixteen pins, the first eight are joined
    /// to the other eight, so that fourteen connections have to get past the
    /// pins in the middle. The board is nine cells across then, and of the
    /// eight points of the grid in line with those pins, six are free: on two
    /// layers, there is room for twelve.
    fn crowded() -> Input {
        let row = |index: usize| Part {
            id: format!("J{}", index + 1),
            kind: "test",
            footprint: Footprint::Header { pins: 16 },
            pads: (0..16)
                .map(|pin| Pad {
                    name: (pin + 1).to_string(),
                    net: Some(8 * index + pin % 8),
                })
                .collect(),
        };
        Input {
            parts: vec![row(0), row(1)],
            nets: (0..16)
                .map(|net| Net {
                    pads: vec![(net / 8, net % 8), (net / 8, net % 8 + 8)],
                    power: false,
                })
                .collect(),
        }
    }

    /// Whether the copper joins every net's pads and keeps the nets apart,
    /// judged on the half-cell lattice the tracks are drawn on.
    fn sound(input: &Input, layout: &Layout) -> std::result::Result<(), String> {
        let mut index: BTreeMap<(u8, i32, i32), usize> = BTreeMap::new();
        let mut owner: Vec<usize> = Vec::new();
        let mut links: Vec<(usize, usize)> = Vec::new();
        let mut at = |net: usize, key: (u8, i32, i32)| -> std::result::Result<usize, String> {
            let next = index.len();
            let slot = *index.entry(key).or_insert(next);
            if slot == owner.len() {
                owner.push(net);
            } else if owner[slot] != net {
                return Err(format!("nets {} and {net} meet at {key:?}", owner[slot]));
            }
            Ok(slot)
        };
        for track in &layout.tracks {
            for pair in track.points.windows(2) {
                let (dx, dy) = (pair[1].0 - pair[0].0, pair[1].1 - pair[0].1);
                let steps = dx.abs().max(dy.abs());
                if steps == 0 || (dx != 0 && dy != 0 && dx.abs() != dy.abs()) {
                    return Err(format!("a track runs from {:?} to {:?}", pair[0], pair[1]));
                }
                let mut before = None;
                for step in 0..=steps {
                    let x = pair[0].0 + dx / steps * step;
                    let y = pair[0].1 + dy / steps * step;
                    if x <= 0 || y <= 0 || x >= 2 * layout.cols || y >= 2 * layout.rows {
                        return Err(format!("a track leaves the board at ({x}, {y})"));
                    }
                    let here = at(track.net, (track.layer, x, y))?;
                    if let Some(before) = before {
                        links.push((before, here));
                    }
                    before = Some(here);
                }
            }
        }
        for via in &layout.vias {
            let top = at(via.net, (0, 2 * via.x, 2 * via.y))?;
            let bottom = at(via.net, (1, 2 * via.x, 2 * via.y))?;
            links.push((top, bottom));
        }
        let mut pads: Vec<Vec<usize>> = vec![Vec::new(); input.nets.len()];
        let mut lone = input.nets.len();
        for (part, spec) in input.parts.iter().enumerate() {
            for (pad, described) in spec.pads.iter().enumerate() {
                let (x, y) = layout.pad(input, part, pad);
                // A pad that joins nothing must not be touched by anything.
                let net = described.net.unwrap_or_else(|| {
                    lone += 1;
                    lone
                });
                let top = at(net, (0, 2 * x, 2 * y))?;
                let bottom = at(net, (1, 2 * x, 2 * y))?;
                links.push((top, bottom));
                if let Some(net) = described.net {
                    pads[net].push(top);
                }
            }
        }
        let mut joined = UnionFind::new(index.len());
        for (a, b) in links {
            joined.union(a, b);
        }
        for (net, pads) in pads.iter().enumerate() {
            if pads
                .iter()
                .any(|&pad| joined.find(pad) != joined.find(pads[0]))
            {
                return Err(format!("net {net} is not all joined"));
            }
        }
        Ok(())
    }

    #[test]
    fn parts_become_footprints_and_wiring_becomes_nets() {
        let (input, names) = input(gate());
        let ids: Vec<&str> = input.parts.iter().map(|part| part.id.as_str()).collect();
        assert_eq!(
            ids,
            ["LED1", "PWR1", "R1", "R2", "SW1", "U1"],
            "no wires, in order of id"
        );
        assert_eq!(input.parts[0].footprint, Footprint::Led);
        assert_eq!(input.parts[1].footprint, Footprint::Terminal);
        assert_eq!(input.parts[4].footprint, Footprint::Switch);
        assert_eq!(
            input.parts[5].footprint,
            Footprint::Dip { pins: 14, width: 3 }
        );
        assert_eq!(input.parts[5].kind, "chip");
        assert_eq!(input.parts[5].pads[2].name, "1Y");

        // LED to resistor, ground, supply, the gate's inputs, its output.
        assert_eq!(input.nets.len(), 5);
        assert_eq!(names[1], "GND");
        assert_eq!(names[2], "VCC");
        let power: Vec<bool> = input.nets.iter().map(|net| net.power).collect();
        assert_eq!(power, [false, true, true, false, false]);
        // Ground: the LED's cathode, the supply, the pull-down, the chip.
        assert_eq!(input.nets[1].pads, [(0, 1), (1, 1), (2, 1), (5, 6)]);
        // Both inputs of the gate, the button and the pull-down.
        assert_eq!(input.nets[3].pads, [(2, 0), (4, 1), (5, 0), (5, 1)]);
        assert_eq!(input.parts[5].pads[13].net, Some(2), "pin 14 is on VCC");
        assert_eq!(
            input.parts[5].pads[3].net, None,
            "an unused pin joins nothing"
        );
    }

    #[test]
    fn the_same_circuit_wired_another_way_is_the_same_input() {
        // Other holes of the same strips, and the parts listed backwards.
        let mut other = json!([
            {"id": "LED1", "kind": "led", "anode": "H20", "cathode": "T-22"},
            {"id": "R2", "kind": "resistor", "a": "G12", "b": "F20", "ohms": 330},
            {"id": "W9", "kind": "wire", "from": "H11", "to": "H10"},
            {"id": "R1", "kind": "resistor", "a": "G10", "b": "T-3", "ohms": 10000},
            {"id": "SW1", "kind": "button", "a": "T+25", "b": "I10"},
            {"id": "W2", "kind": "wire", "from": "G16", "to": "T-5"},
            {"id": "W1", "kind": "wire", "from": "C10", "to": "T+2"},
            {"id": "U1", "kind": "chip", "chip": "74HC00", "at": "F10"},
            {"id": "PWR1", "kind": "power", "vcc": "T+11", "gnd": "T-11"},
        ]);
        assert_eq!(input(other.clone()).0, input(gate()).0);

        // Without the wire between the gate's two inputs it is another circuit.
        other.as_array_mut().unwrap().remove(2);
        assert_ne!(input(other).0, input(gate()).0);
    }

    #[test]
    fn every_kind_of_part_gets_its_footprint() {
        // One of each on a full-size board. An ESP32 is on a board of its
        // own: it wants nineteen columns, and the others have left one.
        let boards = [
            json!({
                "board": "full",
                "parts": [
                    {"id": "PI1", "kind": "raspberry_pi", "at": "G1"},
                    {"id": "CPU1", "kind": "computer", "at": "G21"},
                    {"id": "DS1", "kind": "seven_segment", "at": "G31"},
                    {"id": "U1", "kind": "chip", "chip": "74LS48", "at": "F36"},
                    {"id": "U2", "kind": "chip", "chip": "WIDE", "at": "G44"},
                    {"id": "SCR1", "kind": "screen", "at": "A56"},
                    {"id": "R1", "kind": "resistor", "a": "A59", "b": "J59"},
                    {"id": "LED1", "kind": "led", "anode": "A60", "cathode": "J60"},
                    {"id": "SW1", "kind": "button", "a": "A61", "b": "J61"},
                    {"id": "SW2", "kind": "switch", "a": "A62", "b": "J62"},
                    {"id": "PWR1", "kind": "power", "vcc": "T+1", "gnd": "T-1"},
                ],
                "chips": {"WIDE": {"name": "WIDE", "package": "DIP-24W", "pins": vec!["NC"; 24]}},
            }),
            json!({"board": "half", "parts": [{"id": "ESP1", "kind": "esp32", "at": "I3"}]}),
        ];
        let mut parts: Vec<Json> = Vec::new();
        for board in boards {
            let project: Project = serde_json::from_value(board).unwrap();
            let library = Library::from_specs(&project.chips).unwrap();
            project.validate(&library).unwrap();
            let netlist = Netlist::compile(&project, &library).unwrap();
            let (input, _) = Input::from_project(&project, &library, &netlist).unwrap();
            let board = arrangement(&input, 0, 0).to_json(&input, &[]);
            parts.extend(board["parts"].as_array().unwrap().iter().cloned());
        }
        parts.sort_by_key(|part| natural(part["id"].as_str().unwrap()));

        // The name of each footprint, and how far it is in millimetres from
        // pad 1 to the pad that faces it: across a package, or at the other
        // end of a part.
        let expected = [
            ("CPU1", "DIP-20W", 20, 15.24),
            ("DS1", "7SEG-0.56in", 10, 15.24),
            ("ESP1", "socket-2x19-25.4mm", 38, 25.4),
            ("LED1", "LED-5mm", 2, 2.54),
            ("PI1", "header-2x20", 2, 2.54),
            ("PWR1", "terminal-2x5.08mm", 2, 5.08),
            ("R1", "R-axial-10.16mm", 2, 10.16),
            ("SCR1", "header-1x3", 3, 5.08),
            ("SW1", "SW-6mm", 2, 5.08),
            ("SW2", "SW-6mm", 2, 5.08),
            ("U1", "DIP-16", 16, 7.62),
            ("U2", "DIP-24W", 24, 15.24),
        ];
        assert_eq!(parts.len(), expected.len());
        for (part, (id, footprint, facing, distance)) in parts.iter().zip(expected) {
            assert_eq!(part["id"], id);
            assert_eq!(part["footprint"], footprint, "{id}");
            let pads = part["pads"].as_array().unwrap();
            let apart = |axis: &str| {
                (pads[facing - 1][axis].as_f64().unwrap() - pads[0][axis].as_f64().unwrap()).abs()
            };
            let across = apart("x") + apart("y");
            assert!((across - distance).abs() < 1e-9, "{id}: {across} mm");
            // The wires that go into a screw terminal need a thicker pin.
            let (size, drill) = if id == "PWR1" { (2.4, 1.2) } else { (1.6, 0.8) };
            for pad in pads {
                assert_eq!(pad["size"], size, "{id}");
                assert_eq!(pad["drill"], drill, "{id}");
            }
            // Where the pins of a package are numbered, a square pad says
            // which is pin 1.
            if ["CPU1", "DS1", "ESP1", "SCR1", "U1", "U2"].contains(&id) {
                assert_eq!(pads[0]["shape"], "square", "{id}");
                assert!(pads[1..].iter().all(|pad| pad["shape"] == "round"), "{id}");
            }
        }
    }

    #[test]
    fn a_package_is_the_same_way_round_on_the_circuit_board_as_on_the_breadboard() {
        // Of a package whose pins count round it, as a chip's do: seen from
        // above, the way from pin 1 to pin 2 and the way from pin 1 to the
        // last pin, which faces it. Which side of the first the second is on
        // is the same however the package is turned, and is not the same in
        // a mirror: a board that had it otherwise would take the part only
        // from below.
        let side = |one: (f64, f64), two: (f64, f64), last: (f64, f64)| {
            let (along, across) = (
                (two.0 - one.0, two.1 - one.1),
                (last.0 - one.0, last.1 - one.1),
            );
            let cross = along.0 * across.1 - along.1 * across.0;
            assert!(cross != 0.0, "pins 1 and 2 and the last one are in a line");
            cross > 0.0
        };
        let wide = json!({"WIDE": {"name": "WIDE", "package": "DIP-8W", "pins": vec!["NC"; 8]}});
        for part in [
            json!({"id": "X1", "kind": "chip", "chip": "74HC00", "at": "F10"}),
            json!({"id": "X1", "kind": "chip", "chip": "74HC00", "at": "E20"}),
            json!({"id": "X1", "kind": "chip", "chip": "WIDE", "at": "H10"}),
            json!({"id": "X1", "kind": "seven_segment", "at": "G10"}),
            json!({"id": "X1", "kind": "seven_segment", "at": "D20"}),
            json!({"id": "X1", "kind": "computer", "at": "G3"}),
            json!({"id": "X1", "kind": "computer", "at": "C12"}),
            json!({"id": "X1", "kind": "esp32", "at": "I3"}),
            json!({"id": "X1", "kind": "esp32", "at": "J12"}),
            json!({"id": "X1", "kind": "esp32", "at": "A21"}),
            json!({"id": "X1", "kind": "esp32", "at": "B30"}),
        ] {
            let project: Project =
                serde_json::from_value(json!({"parts": [part], "chips": wide})).unwrap();
            let library = Library::from_specs(&project.chips).unwrap();
            let netlist = Netlist::compile(&project, &library).unwrap();
            let (input, _) = Input::from_project(&project, &library, &netlist).unwrap();
            let last = input.parts[0].pads.len() - 1;

            let placed = project.parts[0].placed(project.board, &library).unwrap();
            let hole = |pin: usize| {
                let (x, y) = placed.pins[pin].hole.pos(project.board);
                (f64::from(x), f64::from(y))
            };
            let on_the_breadboard = side(hole(0), hole(1), hole(last));
            // A board may turn the part any way it likes.
            let footprint = input.parts[0].footprint;
            let pads = footprint.pads();
            for &turns in footprint.turns() {
                let pad = |pad: usize| {
                    let (x, y) = turn(pads[pad], turns);
                    (f64::from(x), f64::from(y))
                };
                assert_eq!(
                    side(pad(0), pad(1), pad(last)),
                    on_the_breadboard,
                    "{part}, turned {turns} times"
                );
            }
        }
    }

    #[test]
    fn the_supply_of_an_esp32_makes_supply_nets_on_the_circuit_board() {
        // An LED from its 3.3 V to its ground and one from its 5 V to another
        // of its grounds, each with a resistor, and a third on GPIO2. The
        // wires go under the board, to the pins in row A.
        let (input, names) = input(json!([
            {"id": "ESP1", "kind": "esp32", "at": "I3"},
            {"id": "R1", "kind": "resistor", "a": "J3", "b": "J23"},
            {"id": "LED1", "kind": "led", "anode": "I23", "cathode": "J16"},
            {"id": "R2", "kind": "resistor", "a": "J21", "b": "J25"},
            {"id": "LED2", "kind": "led", "anode": "I25", "cathode": "I27"},
            {"id": "W1", "kind": "wire", "from": "J27", "to": "B9"},
            {"id": "R3", "kind": "resistor", "a": "A23", "b": "A29"},
            {"id": "LED3", "kind": "led", "anode": "B29", "cathode": "A27"},
            {"id": "W2", "kind": "wire", "from": "B23", "to": "B17"},
            {"id": "W3", "kind": "wire", "from": "B27", "to": "B3"},
        ]));
        let mut kinds: Vec<(&str, bool)> = names
            .iter()
            .zip(&input.nets)
            .map(|(name, net)| (name.trim_end_matches(char::is_numeric), net.power))
            .collect();
        kinds.sort();
        // Three grounds and two supplies, each with a pin of the ESP32 and
        // one other on it; and the nets between a resistor and its LED, and
        // from GPIO2 to its resistor.
        assert_eq!(
            kinds,
            [
                ("GND", true),
                ("GND", true),
                ("GND", true),
                ("N", false),
                ("N", false),
                ("N", false),
                ("N", false),
                ("VCC", true),
                ("VCC", true),
            ]
        );
        // On a supply net the tracks are the wide ones.
        let layout = generate(&input);
        let board = layout.to_json(&input, &names);
        assert_eq!(board["stats"]["unrouted"], 0);
        for track in board["tracks"].as_array().unwrap() {
            let name = track["net"].as_str().unwrap();
            let supply = name.starts_with("VCC") || name.starts_with("GND");
            let width = if supply { POWER_TRACK_MM } else { TRACK_MM };
            assert_eq!(track["width"], width, "{name}");
        }
    }

    #[test]
    fn nothing_is_put_where_the_antenna_of_an_esp32_is() {
        // A box as [left, top, right, bottom], in millimetres.
        type Box = [f64; 4];
        let outline = |part: &Json, key: &str| -> Box {
            let [x, y, width, height] =
                ["x", "y", "width", "height"].map(|side| part[key][side].as_f64().unwrap());
            [x, y, x + width, y + height]
        };
        // Where the antenna is by Espressif's drawing, from the middles of
        // the pads: it begins at the end of the board, 1.27 mm beyond pins 1
        // and 38, ends 6.04 mm further out, and is 18 mm wide in the middle
        // between the two.
        let antenna = |esp32: &Json| -> Box {
            let pad = |number: usize| {
                let pad = &esp32["pads"][number - 1];
                ["x", "y"].map(|axis| pad[axis].as_f64().unwrap())
            };
            let (first, last, facing) = (pad(1), pad(19), pad(38));
            let corner = |out: f64, aside: f64| {
                [0, 1].map(|axis| {
                    let along = (first[axis] - last[axis]) / (18.0 * 2.54);
                    let across = (facing[axis] - first[axis]) / 25.4;
                    (first[axis] + facing[axis]) / 2.0 + along * out + across * aside
                })
            };
            let (a, b) = (corner(1.27, -9.0), corner(1.27 + 6.04, 9.0));
            [
                a[0].min(b[0]),
                a[1].min(b[1]),
                a[0].max(b[0]),
                a[1].max(b[1]),
            ]
        };
        let overlap = |a: Box, b: Box| {
            let apart = 1e-6;
            a[0] < b[2] - apart && b[0] < a[2] - apart && a[1] < b[3] - apart && b[1] < a[3] - apart
        };

        // An LED on GPIO22 and one on GPIO23, which are pins right beside the
        // antenna, and a button on GPIO35.
        let one = json!([
            {"id": "ESP1", "kind": "esp32", "at": "I1"},
            {"id": "R1", "kind": "resistor", "a": "A21", "b": "F21"},
            {"id": "LED1", "kind": "led", "anode": "J21", "cathode": "J22"},
            {"id": "R2", "kind": "resistor", "a": "A23", "b": "F23"},
            {"id": "LED2", "kind": "led", "anode": "J23", "cathode": "J24"},
            {"id": "SW1", "kind": "button", "a": "A26", "b": "J26"},
            {"id": "W1", "kind": "wire", "from": "B3", "to": "B21"},
            {"id": "W2", "kind": "wire", "from": "B2", "to": "B23"},
            {"id": "W3", "kind": "wire", "from": "J6", "to": "B26"},
            {"id": "W4", "kind": "wire", "from": "J14", "to": "I22"},
            {"id": "W5", "kind": "wire", "from": "H22", "to": "I24"},
            {"id": "W6", "kind": "wire", "from": "H24", "to": "I26"},
        ]);
        // Three ESP32s, the second joined to the first and to the third:
        // GPIO22 to GPIO22, GPIO21 to GPIO21, ground to ground. Without the
        // third there are two.
        let mut three = json!([
            {"id": "ESP1", "kind": "esp32", "at": "I1"},
            {"id": "ESP2", "kind": "esp32", "at": "I23"},
            {"id": "W1", "kind": "wire", "from": "B3", "to": "B25"},
            {"id": "W2", "kind": "wire", "from": "B6", "to": "B28"},
            {"id": "W3", "kind": "wire", "from": "J14", "to": "J36"},
            {"id": "ESP3", "kind": "esp32", "at": "J45"},
            {"id": "W4", "kind": "wire", "from": "C25", "to": "A47"},
            {"id": "W5", "kind": "wire", "from": "C28", "to": "A50"},
            {"id": "W6", "kind": "wire", "from": "H36", "to": "I58"},
        ]);
        let all_three = three.clone();
        three.as_array_mut().unwrap().truncate(5);
        for (parts, esp32s) in [(one, 1), (three, 2), (all_three, 3)] {
            let (input, _) = input_on("full", parts);
            for seed in 0..TRIES {
                let board = arrangement(&input, 0, seed).to_json(&input, &[]);
                let parts = board["parts"].as_array().unwrap();
                let mut seen = 0;
                for (index, esp32) in parts.iter().enumerate() {
                    if esp32["kind"] != "esp32" {
                        assert!(esp32.get("antenna").is_none(), "{esp32}");
                        continue;
                    }
                    seen += 1;
                    let taken = antenna(esp32);
                    // It is given with the part, for whoever draws it.
                    for (given, drawn) in outline(esp32, "antenna").into_iter().zip(taken) {
                        assert!((given - drawn).abs() < 0.01, "{given} for {drawn}");
                    }
                    // It is on the board, as the parts are.
                    let edge = [&board["width"], &board["height"]].map(|side| side.as_f64());
                    let edge = [0.0, 0.0, edge[0].unwrap(), edge[1].unwrap()];
                    assert!(taken[0] > edge[0] && taken[1] > edge[1], "{taken:?}");
                    assert!(taken[2] < edge[2] && taken[3] < edge[3], "{taken:?}");
                    for (other, part) in parts.iter().enumerate() {
                        if other == index {
                            continue;
                        }
                        let what = format!(
                            "{} and the antenna of {}, seed {seed}",
                            part["id"], esp32["id"]
                        );
                        assert!(!overlap(taken, outline(part, "body")), "{what}");
                        if part["kind"] == "esp32" {
                            assert!(!overlap(taken, antenna(part)), "{what}");
                        }
                        for pad in part["pads"].as_array().unwrap() {
                            let at = ["x", "y"].map(|axis| pad[axis].as_f64().unwrap());
                            assert!(!overlap(taken, [at[0], at[1], at[0], at[1]]), "{what}");
                        }
                    }
                }
                assert_eq!(seen, esp32s);
            }
        }
    }

    #[test]
    fn ids_sort_the_way_people_count() {
        let mut ids = vec!["R10", "U2", "R2", "LED_Q", "R1", "A0", "led1"];
        ids.sort_by_key(|id| natural(id));
        assert_eq!(ids, ["A0", "led1", "LED_Q", "R1", "R2", "R10", "U2"]);
    }

    #[test]
    fn parts_are_listed_the_way_people_count() {
        let resistors = [10, 2, 11, 1, 9].map(|n| {
            json!({"id": format!("R{n}"), "kind": "resistor", "a": format!("A{n}"), "b": format!("J{n}")})
        });
        let (input, _) = input(json!(resistors));
        let ids: Vec<&str> = input.parts.iter().map(|part| part.id.as_str()).collect();
        assert_eq!(ids, ["R1", "R2", "R9", "R10", "R11"]);
    }

    #[test]
    fn a_board_is_laid_out_completely_and_the_same_way_every_time() {
        let (input, _) = input(gate());
        let layout = generate(&input);
        assert_eq!(layout.unrouted, []);
        assert_eq!(sound(&input, &layout), Ok(()));
        assert_eq!(layout.placements.len(), 6);
        assert!(
            layout.cols < 60 && layout.rows < 60,
            "a small circuit makes a small board"
        );
        assert_eq!(generate(&input), layout);
    }

    #[test]
    fn a_board_is_judged_by_its_connections_first_then_by_track_vias_and_size() {
        let board = Layout {
            cols: 30,
            rows: 20,
            placements: Vec::new(),
            tracks: vec![Track {
                net: 0,
                layer: route::BOTTOM,
                points: vec![(4, 4), (44, 4)],
            }],
            vias: vec![Via { net: 0, x: 2, y: 2 }],
            unrouted: Vec::new(),
        };
        let mut longer = board.clone();
        longer.tracks[0].points[1] = (46, 4);
        let mut with_another_via = board.clone();
        with_another_via.vias.push(Via {
            net: 0,
            x: 22,
            y: 2,
        });
        let mut larger = board.clone();
        larger.rows += 1;
        // A missing connection weighs more than any copper that is saved.
        let mut incomplete = board.clone();
        incomplete.tracks.clear();
        incomplete.vias.clear();
        incomplete.unrouted.push(Unrouted {
            net: 0,
            from: (0, 0),
            to: (1, 0),
        });
        for worse in [longer, with_another_via, larger, incomplete] {
            assert!(board.score() < worse.score(), "{worse:?}");
        }

        // Lying on its side, the same board is as good.
        let mut turned = board.clone();
        (turned.cols, turned.rows) = (board.rows, board.cols);
        turned.tracks[0].points = vec![(4, 4), (4, 44)];
        assert_eq!(turned.score(), board.score());
    }

    #[test]
    fn the_best_of_eight_arrangements_is_kept() {
        let (input, _) = input(gate());
        let scores: Vec<_> = (0..8)
            .map(|seed| arrangement(&input, 0, seed).score())
            .collect();
        let kept = generate(&input).score();
        assert_eq!(Some(&kept), scores.iter().min(), "of {scores:?}");
    }

    #[test]
    fn parts_are_given_more_room_until_the_wiring_fits() {
        let input = crowded();
        let layout = generate(&input);
        assert_eq!(layout.unrouted, []);
        assert_eq!(sound(&input, &layout), Ok(()));
    }

    #[test]
    fn an_empty_project_gives_an_empty_board() {
        let (input, names) = input(json!([]));
        let layout = generate(&input);
        assert!(layout.placements.is_empty() && layout.tracks.is_empty());
        let board = layout.to_json(&input, &names);
        assert_eq!(board["stats"]["parts"], 0);
        assert!(board["width"].as_f64().unwrap() > 0.0);
    }

    #[test]
    fn corners_are_cut_except_round_another_nets_pad() {
        let problem = route::Problem {
            cols: 8,
            rows: 8,
            pads: Vec::new(),
            nets: Vec::new(),
        };
        let grid = route::Grid::new(&problem);
        // Two steps right, then two steps down.
        let steps = [
            ((2, 2), (3, 2)),
            ((3, 2), (4, 2)),
            ((4, 2), (4, 3)),
            ((4, 3), (4, 4)),
        ];
        let route = route::Route {
            edges: steps
                .iter()
                .map(|&((ax, ay), (bx, by))| route::Edge {
                    layer: route::BOTTOM,
                    a: grid.point(ax, ay),
                    b: grid.point(bx, by),
                })
                .collect(),
            vias: Vec::new(),
        };
        let no_stops: BTreeSet<u32> = BTreeSet::new();
        let no_pads: BTreeSet<(i32, i32)> = BTreeSet::new();
        let cut = lines(&grid, &route, route::BOTTOM, &no_stops, &no_pads);
        assert_eq!(cut, [vec![(4, 4), (7, 4), (8, 5), (8, 8)]]);
        assert!(lines(&grid, &route, route::TOP, &no_stops, &no_pads).is_empty());

        // A pad of another net inside the bend: the corner stays square.
        let inside: BTreeSet<(i32, i32)> = [(3, 3)].into();
        let square = lines(&grid, &route, route::BOTTOM, &no_stops, &inside);
        assert_eq!(square, [vec![(4, 4), (8, 4), (8, 8)]]);

        // A via half way along splits the line there, and nothing is cut.
        let via: BTreeSet<u32> = [grid.point(4, 2)].into();
        let split = lines(&grid, &route, route::BOTTOM, &via, &no_pads);
        assert_eq!(split, [vec![(4, 4), (8, 4)], vec![(8, 4), (8, 8)]]);
    }

    #[test]
    fn a_bend_stays_square_round_any_pad_but_the_nets_own() {
        // A track of net 0 goes along two sides of a pad, round one of its
        // four corners. Cut, the bend would come nearer to that corner than
        // two nets may; a pin that is not connected is copper as well.
        for (dx, dy) in [(1, 1), (1, -1), (-1, 1), (-1, -1)] {
            for (owner, square) in [(Some(0), false), (Some(1), true), (None, true)] {
                let mut nets = vec![Vec::new(); 2];
                if let Some(net) = owner {
                    nets[net].push(0);
                }
                let problem = route::Problem {
                    cols: 12,
                    rows: 12,
                    pads: vec![route::PadSite {
                        x: 6,
                        y: 6,
                        net: owner,
                        large: false,
                    }],
                    nets,
                };
                let grid = route::Grid::new(&problem);
                let path = [(-dx, dy), (0, dy), (dx, dy), (dx, 0), (dx, -dy)]
                    .map(|(x, y)| grid.point(6 + x, 6 + y));
                let track = route::Route {
                    edges: path
                        .windows(2)
                        .map(|step| route::Edge {
                            layer: route::BOTTOM,
                            a: step[0],
                            b: step[1],
                        })
                        .collect(),
                    vias: Vec::new(),
                };
                let placed = place::Placed {
                    at: Vec::new(),
                    cols: 12,
                    rows: 12,
                };
                let routing = route::Routing {
                    routes: vec![track, route::Route::default()],
                    unrouted: Vec::new(),
                };
                let layout = assemble(placed, &problem, &[(0, 0)], routing);
                let points = &layout.tracks[0].points;
                assert_eq!(
                    points.contains(&(2 * (6 + dx), 2 * (6 + dy))),
                    square,
                    "round corner ({dx}, {dy}) of a pad of net {owner:?}: {points:?}"
                );
            }
        }
    }

    #[test]
    fn a_net_is_drawn_from_one_pad_via_or_junction_to_the_next() {
        // On the solder side from the first pad to a via, on to the second pad
        // and up to the third. On the component side from the via to a junction,
        // and from there to the fourth pad and, down some stairs, to the fifth.
        let pads = [(2, 2), (8, 5), (8, 2), (2, 7), (8, 9)];
        let ways = [
            (route::BOTTOM, vec![(2, 2), (5, 2), (5, 5), (8, 5), (8, 2)]),
            (route::TOP, vec![(5, 5), (5, 8), (6, 8), (6, 9), (8, 9)]),
            (route::TOP, vec![(5, 7), (2, 7)]),
        ];
        let problem = route::Problem {
            cols: 10,
            rows: 11,
            pads: pads
                .map(|(x, y)| route::PadSite {
                    x,
                    y,
                    net: Some(0),
                    large: false,
                })
                .to_vec(),
            nets: vec![(0..pads.len()).collect()],
        };
        let grid = route::Grid::new(&problem);
        let mut edges = Vec::new();
        for (layer, corners) in &ways {
            for leg in corners.windows(2) {
                let ((mut x, mut y), end) = (leg[0], leg[1]);
                while (x, y) != end {
                    let from = grid.point(x, y);
                    x += (end.0 - x).signum();
                    y += (end.1 - y).signum();
                    let to = grid.point(x, y);
                    edges.push(route::Edge {
                        layer: *layer,
                        a: from.min(to),
                        b: from.max(to),
                    });
                }
            }
        }
        let routing = route::Routing {
            routes: vec![route::Route {
                edges,
                vias: vec![grid.point(5, 5)],
            }],
            unrouted: Vec::new(),
        };
        let placed = place::Placed {
            at: Vec::new(),
            cols: 10,
            rows: 11,
        };
        let layout = assemble(placed, &problem, &[], routing);
        assert_eq!(layout.vias, [Via { net: 0, x: 5, y: 5 }]);
        // Neither the order of the lines nor their direction matters.
        let mut drawn: Vec<(u8, Vec<(i32, i32)>)> = Vec::new();
        for mut track in layout.tracks {
            if track.points.first() > track.points.last() {
                track.points.reverse();
            }
            drawn.push((track.layer, track.points));
        }
        drawn.sort();
        // In half cells. A corner is cut, and the stairs make one diagonal, but
        // at the via and at the second pad the bend is where two lines meet.
        assert_eq!(
            drawn,
            [
                (route::TOP, vec![(4, 14), (10, 14)]),
                (route::TOP, vec![(10, 10), (10, 14)]),
                (route::TOP, vec![(10, 14), (10, 15), (13, 18), (16, 18)]),
                (route::BOTTOM, vec![(4, 4), (9, 4), (10, 5), (10, 10)]),
                (route::BOTTOM, vec![(10, 10), (16, 10)]),
                (route::BOTTOM, vec![(16, 4), (16, 10)]),
            ]
        );
    }

    #[test]
    fn the_board_is_described_in_millimetres() {
        let (input, names) = input(gate());
        let layout = generate(&input);
        let board = layout.to_json(&input, &names);
        assert_eq!(board["units"], "mm");
        assert_eq!(board["width"], mm(layout.cols as f64));
        assert_eq!(board["stats"]["unrouted"], 0);
        assert_eq!(board["stats"]["parts"], 6);
        assert_eq!(board["rules"]["clearance"], CLEARANCE_MM);

        let chip = &board["parts"][5];
        assert_eq!(chip["id"], "U1");
        assert_eq!(chip["footprint"], "DIP-14");
        assert!([0, 90, 180, 270].contains(&chip["rotation"].as_u64().unwrap()));
        let pads = chip["pads"].as_array().unwrap();
        assert_eq!(pads.len(), 14);
        assert_eq!(pads[0]["shape"], "square");
        assert_eq!(pads[1]["shape"], "round");
        assert_eq!(pads[13]["net"], "VCC");
        assert_eq!(pads[3]["net"], Json::Null);
        // Pin 1 and pin 14 face each other across the package, 0.3" apart.
        let across = (pads[0]["x"].as_f64().unwrap() - pads[13]["x"].as_f64().unwrap()).abs()
            + (pads[0]["y"].as_f64().unwrap() - pads[13]["y"].as_f64().unwrap()).abs();
        assert!((across - 7.62).abs() < 1e-9);

        let ground = &board["nets"][1];
        assert_eq!(ground["name"], "GND");
        assert_eq!(ground["power"], true);
        assert_eq!(ground["routed"], true);
        assert_eq!(ground["pads"].as_array().unwrap().len(), 4);
        assert!(ground["length"].as_f64().unwrap() > 0.0);
        for track in board["tracks"].as_array().unwrap() {
            let power = ["VCC", "GND"].contains(&track["net"].as_str().unwrap());
            assert_eq!(
                track["width"],
                if power { POWER_TRACK_MM } else { TRACK_MM }
            );
            assert!(["top", "bottom"].contains(&track["layer"].as_str().unwrap()));
            assert!(track["points"].as_array().unwrap().len() >= 2);
        }
    }

    #[test]
    fn a_layout_comes_out_as_the_documentation_describes_a_board() {
        let (input, _) = input(json!([
            {"id": "PWR1", "kind": "power", "vcc": "T+1", "gnd": "T-1"},
            {"id": "R1", "kind": "resistor", "a": "J10", "b": "T-10"},
            {"id": "U1", "kind": "chip", "chip": "74LS48", "at": "F10"},
            {"id": "W1", "kind": "wire", "from": "J17", "to": "T-17"},
        ]));
        let names = ["GND", "N4"].map(String::from);
        // The numbers of the example in docs/pcb.md, put back into cells of
        // 1.27 mm; the points of a track are in halves of one.
        let at = |x, y| Placement { x, y, turns: 0 };
        let via = |net, x, y| Via { net, x, y };
        let layout = Layout {
            cols: 43,
            rows: 26,
            placements: vec![at(6, 14), at(6, 20), at(22, 6)],
            tracks: vec![
                Track {
                    net: 0,
                    layer: route::BOTTOM,
                    points: vec![(14, 20), (24, 20), (25, 21)],
                },
                Track {
                    net: 1,
                    layer: route::TOP,
                    points: vec![(34, 26), (34, 18)],
                },
            ],
            vias: vec![via(1, 17, 13), via(1, 17, 9), via(0, 7, 10)],
            unrouted: Vec::new(),
        };
        let mut board = layout.to_json(&input, &names);
        assert_eq!(board["units"], "mm");
        assert_eq!(board["width"], 54.61);
        assert_eq!(board["height"], 33.02);
        assert_eq!(board["grid"], 1.27);
        assert_eq!(board["layers"], json!(["top", "bottom"]));
        assert_eq!(
            board["rules"],
            json!({"track": 0.3, "power_track": 0.5, "clearance": 0.2,
                   "via": 0.8, "via_drill": 0.4})
        );
        let mut chip = board["parts"][2].take();
        assert_eq!(
            chip["pads"].take()[0],
            json!({"n": 1, "name": "B", "x": 27.94, "y": 7.62, "net": "N4",
                   "shape": "square", "size": 1.6, "drill": 0.8})
        );
        assert_eq!(
            chip,
            json!({"id": "U1", "kind": "chip", "footprint": "DIP-16",
                   "x": 27.94, "y": 7.62, "rotation": 0, "pads": null,
                   "body": {"x": 29.21, "y": 6.35, "width": 5.08, "height": 20.32}})
        );
        assert_eq!(
            board["tracks"],
            json!([
                {"net": "GND", "layer": "bottom", "width": 0.5,
                 "points": [[8.89, 12.7], [15.24, 12.7], [15.875, 13.335]]},
                {"net": "N4", "layer": "top", "width": 0.3,
                 "points": [[21.59, 16.51], [21.59, 11.43]]},
            ])
        );
        assert_eq!(
            board["vias"],
            json!([
                {"net": "N4", "x": 21.59, "y": 16.51, "size": 0.8, "drill": 0.4},
                {"net": "N4", "x": 21.59, "y": 11.43, "size": 0.8, "drill": 0.4},
                {"net": "GND", "x": 8.89, "y": 12.7, "size": 0.8, "drill": 0.4},
            ])
        );

        // What is said of a net is about its own copper: 6.35 mm of ground
        // and a diagonal of 0.9 mm, and four cells of the other.
        assert_eq!(
            board["nets"],
            json!([
                {"name": "GND", "power": true, "length": 7.2, "vias": 1, "routed": true,
                 "pads": [{"part": "PWR1", "n": 2, "name": "gnd"},
                          {"part": "R1", "n": 2, "name": "b"},
                          {"part": "U1", "n": 8, "name": "GND"}]},
                {"name": "N4", "power": false, "length": 5.1, "vias": 2, "routed": true,
                 "pads": [{"part": "R1", "n": 1, "name": "a"}, {"part": "U1", "n": 1, "name": "B"}]},
            ])
        );
        assert_eq!(board["unrouted"], json!([]));
        assert_eq!(
            board["stats"],
            json!({"parts": 3, "nets": 2, "track_length": 12.3, "vias": 3,
                   "unrouted": 0, "area": 1803.2})
        );
    }

    #[test]
    fn a_part_is_turned_clockwise_with_its_pins_and_its_outline() {
        let (input, _) = input(json!([
            {"id": "U1", "kind": "chip", "chip": "74LS48", "at": "F10"},
        ]));
        // Upright, pin 2 is 2.54 mm below pin 1 and pin 16 is 7.62 mm to the
        // right of it. The outline is the one in docs/pcb.md: 5.08 mm wide and
        // 20.32 mm high, its corner 1.27 mm to the right of pin 1 and as much
        // above it. Pin 1 stays where it is, at (38.1, 38.1).
        let expected = [
            ((38.1, 40.64), (45.72, 38.1), (39.37, 36.83, 5.08, 20.32)),
            ((35.56, 38.1), (38.1, 45.72), (19.05, 39.37, 20.32, 5.08)),
            ((38.1, 35.56), (30.48, 38.1), (31.75, 19.05, 5.08, 20.32)),
            ((40.64, 38.1), (38.1, 30.48), (36.83, 31.75, 20.32, 5.08)),
        ];
        for (turns, (pin_2, pin_16, (x, y, width, height))) in (0..).zip(expected) {
            let layout = Layout {
                cols: 60,
                rows: 60,
                placements: vec![Placement {
                    x: 30,
                    y: 30,
                    turns,
                }],
                tracks: Vec::new(),
                vias: Vec::new(),
                unrouted: Vec::new(),
            };
            let chip = &layout.to_json(&input, &[])["parts"][0];
            let degrees = 90 * u32::from(turns);
            assert_eq!(chip["rotation"], degrees);
            let pins = [1, 2, 16].map(|pin| {
                let pad = &chip["pads"][pin - 1];
                (pad["x"].as_f64().unwrap(), pad["y"].as_f64().unwrap())
            });
            assert_eq!(pins, [(38.1, 38.1), pin_2, pin_16], "at {degrees} degrees");
            assert_eq!(
                chip["body"],
                json!({"x": x, "y": y, "width": width, "height": height}),
                "at {degrees} degrees"
            );
        }
    }

    #[test]
    fn a_connection_that_finds_no_way_is_reported_with_the_pads_at_its_ends() {
        let input = crowded();
        let layout = arrangement(&input, 0, 0);
        assert!(layout.unrouted.len() >= 2, "fourteen went through twelve");
        for gap in &layout.unrouted {
            let mut ends = [gap.from, gap.to];
            ends.sort();
            assert_eq!(input.nets[gap.net].pads, ends);
        }

        // Front ends get those pads by name, and where they are.
        let names: Vec<String> = (1..=input.nets.len()).map(|n| format!("N{n}")).collect();
        let board = layout.to_json(&input, &names);
        let parts = board["parts"].as_array().unwrap();
        let unrouted = board["unrouted"].as_array().unwrap();
        assert_eq!(unrouted.len(), layout.unrouted.len());
        assert_eq!(board["stats"]["unrouted"], unrouted.len());
        for gap in unrouted {
            for end in [&gap["from"], &gap["to"]] {
                let part = parts.iter().find(|part| part["id"] == end["part"]).unwrap();
                let pad = &part["pads"][end["n"].as_u64().unwrap() as usize - 1];
                assert_eq!(pad["net"], gap["net"]);
                for key in ["name", "x", "y"] {
                    assert_eq!(end[key], pad[key]);
                }
            }
        }
        // Nets that did get through are not blamed for the others.
        let open: BTreeSet<&str> = unrouted
            .iter()
            .map(|gap| gap["net"].as_str().unwrap())
            .collect();
        assert!(open.len() < input.nets.len());
        for net in board["nets"].as_array().unwrap() {
            let name = net["name"].as_str().unwrap();
            assert_eq!(net["routed"], !open.contains(name), "{name}");
        }
    }
}
