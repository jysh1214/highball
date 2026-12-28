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
use crate::project::{COMPUTER_PINS, COMPUTER_WIDTH, PI_PINS, PartSpec, Project, SCREEN_PINS};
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
            .filter_map(|element| match element {
                Element::Power { vcc, gnd, .. } => Some([*vcc, *gnd]),
                _ => None,
            })
            .flatten()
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
                let [x0, y0, x1, y1] = part.footprint.body();
                let (ax, ay) = turn_f((x0, y0), at.turns);
                let (bx, by) = turn_f((x1, y1), at.turns);
                let size = part.footprint.pad_size();
                // Pin 1 of a package with numbered pins has a square pad.
                let marked = matches!(
                    part.footprint,
                    Footprint::Dip { .. } | Footprint::Display | Footprint::Header { .. }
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
                json!({
                    "id": part.id,
                    "kind": part.kind,
                    "footprint": part.footprint.name(),
                    "x": mm(at.x as f64),
                    "y": mm(at.y as f64),
                    "rotation": 90 * at.turns as u32,
                    "body": {
                        "x": mm(at.x as f64 + ax.min(bx)),
                        "y": mm(at.y as f64 + ay.min(by)),
                        "width": mm((ax - bx).abs()),
                        "height": mm((ay - by).abs()),
                    },
                    "pads": pads,
                })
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
        let project: Project =
            serde_json::from_value(json!({ "schema_version": 1, "board": "half", "parts": parts }))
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
    fn ids_sort_the_way_people_count() {
        let mut ids = vec!["R10", "U2", "R2", "LED_Q", "R1", "A0", "led1"];
        ids.sort_by_key(|id| natural(id));
        assert_eq!(ids, ["A0", "led1", "LED_Q", "R1", "R2", "R10", "U2"]);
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
}
