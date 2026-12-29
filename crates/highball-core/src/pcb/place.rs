//! Placement: where each part goes on the circuit board.
//!
//! The parts are arranged by simulated annealing. A placement is scored by
//! the wire it would take to join every net (the length of a spanning tree
//! over the net's pads, measured along the grid) plus the size of the box
//! around everything, so that short connections and a small board pull the
//! same way. Starting from the parts packed in rows, the search slides,
//! turns and swaps them, at first accepting changes for the worse and less
//! and less as it cools; it ends with a plain descent to the nearest minimum.
//!
//! Parts never overlap, at any point of the search: a move that would put
//! one courtyard on another is simply not made. Origins stay on even grid
//! coordinates, which keeps every pad on the 0.1" lattice.
//!
//! The result is good, not provably best: this is a heuristic, and it is
//! deterministic (the same circuit and seed always give the same board).

use super::footprint::{Rect, turn};
use super::{Input, Placement};

/// Cells kept clear between the courtyards and the edge of the board.
pub(crate) const EDGE: i32 = 2;
/// What one cell of board width or height costs, in cells of wire.
const BOX_WEIGHT: f64 = 2.0;
/// Cooling: the temperature is multiplied by this after each round.
const COOLING: f64 = 0.93;
/// The search stops when the temperature has fallen to this fraction.
const FROZEN: f64 = 0.002;
/// Moves tried per part in each round.
const MOVES_PER_PART: usize = 100;

/// A small deterministic random number generator (xorshift64*).
pub(crate) struct Rng(u64);

impl Rng {
    pub(crate) fn new(seed: u64) -> Rng {
        Rng((seed.wrapping_add(1)).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// A number in `0..n`.
    pub(crate) fn below(&mut self, n: usize) -> usize {
        ((self.next() >> 33) as usize) % n.max(1)
    }

    /// A number in `0.0..1.0`.
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// An even number in `-reach..=reach`.
    fn even_step(&mut self, reach: i32) -> i32 {
        let half = (reach / 2).max(1);
        (self.below(2 * half as usize + 1) as i32 - half) * 2
    }
}

/// A footprint at each of its quarter turns.
struct Shape {
    turns: &'static [u8],
    /// Courtyards, grown by the spacing asked for.
    yard: [Rect; 4],
    pads: [Vec<(i32, i32)>; 4],
}

/// The parts on the board, and what the arrangement costs.
struct Board<'a> {
    input: &'a Input,
    shapes: Vec<Shape>,
    at: Vec<Placement>,
    /// Nets that have a pad on each part.
    nets_of: Vec<Vec<usize>>,
    /// Spanning-tree length of each net, as placed.
    net_wire: Vec<i32>,
    wire: i32,
    /// Width plus height of the box around all courtyards.
    spread: i32,
    /// Scratch space for the spanning trees.
    points: Vec<(i32, i32)>,
    nearest: Vec<i32>,
}

fn round_even(value: i32) -> i32 {
    value.div_euclid(2) * 2
}

impl<'a> Board<'a> {
    fn new(input: &'a Input, gap: i32) -> Board<'a> {
        let shapes: Vec<Shape> = input
            .parts
            .iter()
            .map(|part| {
                let yard = part.footprint.courtyard().grown(gap);
                let pads = part.footprint.pads();
                Shape {
                    turns: part.footprint.turns(),
                    yard: [0, 1, 2, 3].map(|turns| yard.turned(turns)),
                    pads: [0, 1, 2, 3]
                        .map(|turns| pads.iter().map(|&pad| turn(pad, turns)).collect()),
                }
            })
            .collect();
        let mut nets_of = vec![Vec::new(); input.parts.len()];
        for (net, spec) in input.nets.iter().enumerate() {
            for &(part, _) in &spec.pads {
                if !nets_of[part].contains(&net) {
                    nets_of[part].push(net);
                }
            }
        }
        let mut board = Board {
            input,
            at: Vec::new(),
            nets_of,
            net_wire: vec![0; input.nets.len()],
            wire: 0,
            spread: 0,
            points: Vec::new(),
            nearest: Vec::new(),
            shapes,
        };
        board.pack_in_rows();
        for net in 0..input.nets.len() {
            board.net_wire[net] = board.span(net);
        }
        board.wire = board.net_wire.iter().sum();
        board.spread = board.measure_spread();
        board
    }

    /// The starting arrangement: the parts side by side in rows of roughly
    /// equal length, like words on a page.
    fn pack_in_rows(&mut self) {
        let area: i64 = self
            .shapes
            .iter()
            .map(|shape| {
                let yard = shape.yard[0];
                ((yard.x1 - yard.x0) * (yard.y1 - yard.y0)) as i64
            })
            .sum();
        let line = ((area as f64 * 1.5).sqrt() as i32).max(1);
        let (mut x, mut y, mut tallest) = (0, 0, 0);
        self.at.clear();
        for shape in &self.shapes {
            let yard = shape.yard[0];
            let width = yard.x1 - yard.x0;
            if x > 0 && x + width > line {
                x = 0;
                y += tallest + (tallest & 1);
                tallest = 0;
            }
            // Origins on even coordinates, the courtyard at or past (x, y).
            let origin_x = x - yard.x0 + ((x - yard.x0) & 1);
            let origin_y = y - yard.y0 + ((y - yard.y0) & 1);
            self.at.push(Placement {
                x: origin_x,
                y: origin_y,
                turns: 0,
            });
            x = origin_x + yard.x1;
            tallest = tallest.max(origin_y + yard.y1 - y);
        }
    }

    fn yard_at(&self, part: usize, at: Placement) -> Rect {
        self.shapes[part].yard[at.turns as usize].shifted(at.x, at.y)
    }

    fn yard(&self, part: usize) -> Rect {
        self.yard_at(part, self.at[part])
    }

    /// Length of a spanning tree over a net's pads, by Prim's algorithm
    /// with distances measured along the grid.
    fn span(&mut self, net: usize) -> i32 {
        self.points.clear();
        for &(part, pad) in &self.input.nets[net].pads {
            let at = self.at[part];
            let (dx, dy) = self.shapes[part].pads[at.turns as usize][pad];
            self.points.push((at.x + dx, at.y + dy));
        }
        let count = self.points.len();
        if count == 2 {
            let (a, b) = (self.points[0], self.points[1]);
            return (a.0 - b.0).abs() + (a.1 - b.1).abs();
        }
        self.nearest.clear();
        self.nearest.resize(count, i32::MAX);
        let mut total = 0;
        let mut current = 0;
        self.nearest[0] = -1; // in the tree
        for _ in 1..count {
            let from = self.points[current];
            let mut best = usize::MAX;
            for other in 0..count {
                if self.nearest[other] < 0 {
                    continue;
                }
                let to = self.points[other];
                let distance = (from.0 - to.0).abs() + (from.1 - to.1).abs();
                if distance < self.nearest[other] {
                    self.nearest[other] = distance;
                }
                if best == usize::MAX || self.nearest[other] < self.nearest[best] {
                    best = other;
                }
            }
            total += self.nearest[best];
            self.nearest[best] = -1;
            current = best;
        }
        total
    }

    fn measure_spread(&self) -> i32 {
        let Some(first) = (!self.at.is_empty()).then(|| self.yard(0)) else {
            return 0;
        };
        let mut all = first;
        for part in 1..self.at.len() {
            let yard = self.yard(part);
            all.x0 = all.x0.min(yard.x0);
            all.y0 = all.y0.min(yard.y0);
            all.x1 = all.x1.max(yard.x1);
            all.y1 = all.y1.max(yard.y1);
        }
        (all.x1 - all.x0) + (all.y1 - all.y0)
    }

    fn cost(&self) -> f64 {
        self.wire as f64 + BOX_WEIGHT * self.spread as f64
    }

    /// Make the changes if no courtyard ends up on another and the result
    /// is acceptable at this temperature. Returns the change in cost if the
    /// changes were made.
    fn attempt(
        &mut self,
        changes: &[(usize, Placement)],
        temperature: f64,
        rng: &mut Rng,
    ) -> Option<f64> {
        // Legal?
        for (index, &(part, at)) in changes.iter().enumerate() {
            let yard = self.yard_at(part, at);
            for other in 0..self.at.len() {
                if other == part {
                    continue;
                }
                let theirs = match changes.iter().position(|&(moved, _)| moved == other) {
                    Some(position) if position < index => continue, // checked from the other side
                    Some(position) => self.yard_at(other, changes[position].1),
                    None => self.yard(other),
                };
                if yard.overlaps(&theirs) {
                    return None;
                }
            }
        }

        let before = self.cost();
        let old: Vec<Placement> = changes.iter().map(|&(part, _)| self.at[part]).collect();
        for &(part, at) in changes {
            self.at[part] = at;
        }
        let mut touched: Vec<(usize, i32)> = Vec::new();
        for &(part, _) in changes {
            for index in 0..self.nets_of[part].len() {
                let net = self.nets_of[part][index];
                if !touched.iter().any(|&(seen, _)| seen == net) {
                    touched.push((net, self.net_wire[net]));
                    let wire = self.span(net);
                    self.wire += wire - self.net_wire[net];
                    self.net_wire[net] = wire;
                }
            }
        }
        let old_spread = self.spread;
        self.spread = self.measure_spread();

        // When frozen, only a real improvement counts: a part that could
        // slide for free stays where it is.
        let change = self.cost() - before;
        let accept = change < 0.0
            || (temperature > 0.0 && (change == 0.0 || rng.unit() < (-change / temperature).exp()));
        if accept {
            return Some(change);
        }
        for (&(part, _), &at) in changes.iter().zip(&old) {
            self.at[part] = at;
        }
        for (net, wire) in touched {
            self.wire += wire - self.net_wire[net];
            self.net_wire[net] = wire;
        }
        self.spread = old_spread;
        None
    }

    /// Where a part's origin has to go for its courtyard, at `turns`, to be
    /// centred on the point `(cx2 / 2, cy2 / 2)`.
    fn centred(&self, part: usize, turns: u8, (cx2, cy2): (i32, i32)) -> Placement {
        let yard = self.shapes[part].yard[turns as usize];
        Placement {
            x: round_even((cx2 - yard.x0 - yard.x1) / 2),
            y: round_even((cy2 - yard.y0 - yard.y1) / 2),
            turns,
        }
    }

    fn centre2(&self, part: usize) -> (i32, i32) {
        let yard = self.yard(part);
        (yard.x0 + yard.x1, yard.y0 + yard.y1)
    }

    /// A random change: slide a part, turn it, or swap two.
    fn propose(&self, reach: i32, rng: &mut Rng) -> Vec<(usize, Placement)> {
        let count = self.at.len();
        let part = rng.below(count);
        let at = self.at[part];
        let kind = rng.below(10);
        let options = self.shapes[part].turns;
        if kind >= 8 && count > 1 {
            let mut other = rng.below(count - 1);
            if other >= part {
                other += 1;
            }
            return vec![
                (part, self.centred(part, at.turns, self.centre2(other))),
                (
                    other,
                    self.centred(other, self.at[other].turns, self.centre2(part)),
                ),
            ];
        }
        if kind >= 6 && options.len() > 1 {
            let mut turns = options[rng.below(options.len() - 1)];
            if turns >= at.turns {
                turns = options[options.iter().position(|&t| t == turns).unwrap() + 1];
            }
            let mut turned = self.centred(part, turns, self.centre2(part));
            turned.x += rng.even_step(2);
            turned.y += rng.even_step(2);
            return vec![(part, turned)];
        }
        let (dx, dy) = (rng.even_step(reach), rng.even_step(reach));
        vec![(
            part,
            Placement {
                x: at.x + dx,
                y: at.y + dy,
                turns: at.turns,
            },
        )]
    }

    fn anneal(&mut self, rng: &mut Rng) {
        let count = self.at.len();
        if count < 2 {
            return;
        }
        let wide = self.spread.max(8);

        // Start hot enough that a typical change for the worse is taken
        // more often than not. Each sample is made and then taken back.
        let mut sample = 0.0;
        let mut samples = 0;
        for _ in 0..40 * count {
            let changes = self.propose(wide, rng);
            let back: Vec<(usize, Placement)> = changes
                .iter()
                .map(|&(part, _)| (part, self.at[part]))
                .collect();
            if let Some(change) = self.attempt(&changes, f64::INFINITY, rng) {
                sample += change.abs();
                samples += 1;
                self.attempt(&back, f64::INFINITY, rng);
            }
        }
        let start = (sample / samples.max(1) as f64).max(1.0);

        let mut temperature = start;
        while temperature > start * FROZEN {
            let reach = ((temperature / start) * wide as f64) as i32;
            for _ in 0..MOVES_PER_PART * count {
                let changes = self.propose(reach.max(2), rng);
                self.attempt(&changes, temperature, rng);
            }
            temperature *= COOLING;
        }
    }

    /// Downhill only: try every small slide and every turn of every part
    /// until none of them helps.
    fn descend(&mut self, rng: &mut Rng) {
        for _ in 0..12 {
            let mut improved = false;
            for part in 0..self.at.len() {
                let options = self.shapes[part].turns;
                for &turns in options {
                    for dy in [0, -2, 2, -4, 4] {
                        for dx in [0, -2, 2, -4, 4] {
                            let at = self.at[part];
                            let mut next = if turns == at.turns {
                                at
                            } else {
                                self.centred(part, turns, self.centre2(part))
                            };
                            next.x += dx;
                            next.y += dy;
                            if next == at {
                                continue;
                            }
                            if let Some(change) = self.attempt(&[(part, next)], 0.0, rng) {
                                improved |= change < 0.0;
                            }
                        }
                    }
                }
            }
            if !improved {
                break;
            }
        }
    }
}

/// A finished arrangement: the placements, moved so that the board's corner
/// is the origin, and the size of the board in cells.
pub(crate) struct Placed {
    pub at: Vec<Placement>,
    pub cols: i32,
    pub rows: i32,
}

/// Arrange the parts. `gap` is extra room, in cells, kept around every
/// courtyard; `seed` picks one of the many arrangements the search can find.
pub(crate) fn place(input: &Input, gap: i32, seed: u64) -> Placed {
    let mut board = Board::new(input, gap);
    let mut rng = Rng::new(seed);
    board.anneal(&mut rng);
    board.descend(&mut rng);

    if board.at.is_empty() {
        return Placed {
            at: Vec::new(),
            cols: 16,
            rows: 12,
        };
    }
    // Courtyards as the parts need them, without the extra spacing.
    let yards: Vec<Rect> = (0..board.at.len())
        .map(|part| board.yard(part).grown(-gap))
        .collect();
    let left = yards.iter().map(|yard| yard.x0).min().unwrap_or(0);
    let top = yards.iter().map(|yard| yard.y0).min().unwrap_or(0);
    // An even shift keeps the pads on the lattice.
    let (dx, dy) = (round_even(EDGE - left + 1), round_even(EDGE - top + 1));
    let right = yards.iter().map(|yard| yard.x1).max().unwrap_or(0);
    let bottom = yards.iter().map(|yard| yard.y1).max().unwrap_or(0);
    Placed {
        at: board
            .at
            .iter()
            .map(|at| Placement {
                x: at.x + dx,
                y: at.y + dy,
                turns: at.turns,
            })
            .collect(),
        cols: right + dx + EDGE,
        rows: bottom + dy + EDGE,
    }
}

#[cfg(test)]
mod tests {
    use super::super::footprint::Footprint;
    use super::super::{Net, Pad, Part};
    use super::*;
    use crate::project::ESP32_ANTENNA;

    fn part(id: &str, footprint: Footprint, nets: &[Option<usize>]) -> Part {
        Part {
            id: id.to_string(),
            kind: "test",
            footprint,
            pads: nets
                .iter()
                .enumerate()
                .map(|(index, &net)| Pad {
                    name: (index + 1).to_string(),
                    net,
                })
                .collect(),
        }
    }

    /// A chip, with a resistor and an LED hanging off one of its pins.
    fn sample() -> Input {
        let mut chip_nets = vec![None; 14];
        chip_nets[2] = Some(0);
        chip_nets[6] = Some(2);
        let parts = vec![
            part("U1", Footprint::Dip { pins: 14, width: 3 }, &chip_nets),
            part("R1", Footprint::Resistor, &[Some(0), Some(1)]),
            part("LED1", Footprint::Led, &[Some(1), Some(2)]),
            part("DS1", Footprint::Display, &[None; 10]),
        ];
        let nets = vec![
            Net {
                pads: vec![(0, 2), (1, 0)],
                power: false,
            },
            Net {
                pads: vec![(1, 1), (2, 0)],
                power: false,
            },
            Net {
                pads: vec![(0, 6), (2, 1)],
                power: true,
            },
        ];
        Input { parts, nets }
    }

    fn yards(input: &Input, placed: &Placed) -> Vec<Rect> {
        input
            .parts
            .iter()
            .zip(&placed.at)
            .map(|(part, at)| {
                part.footprint
                    .courtyard()
                    .turned(at.turns)
                    .shifted(at.x, at.y)
            })
            .collect()
    }

    fn placement(x: i32, y: i32, turns: u8) -> Placement {
        Placement { x, y, turns }
    }

    /// Resistors, each of them joined to the next.
    fn chain(count: usize) -> Input {
        Input {
            parts: (0..count)
                .map(|i| {
                    let nets = [i.checked_sub(1), (i + 1 < count).then_some(i)];
                    part(&format!("R{i}"), Footprint::Resistor, &nets)
                })
                .collect(),
            nets: (1..count)
                .map(|i| Net {
                    pads: vec![(i - 1, 1), (i, 0)],
                    power: false,
                })
                .collect(),
        }
    }

    /// What an arrangement costs, worked out from where its pads and
    /// courtyards are. Every net has to be one of two pads.
    fn cost(input: &Input, placed: &Placed) -> f64 {
        let pad = |(part, pad): (usize, usize)| {
            let at = placed.at[part];
            let (dx, dy) = turn(input.parts[part].footprint.pads()[pad], at.turns);
            (at.x + dx, at.y + dy)
        };
        let mut wire = 0;
        for net in &input.nets {
            assert_eq!(net.pads.len(), 2);
            let (a, b) = (pad(net.pads[0]), pad(net.pads[1]));
            wire += (a.0 - b.0).abs() + (a.1 - b.1).abs();
        }
        let yards = yards(input, placed);
        let width = yards.iter().map(|yard| yard.x1).max().unwrap()
            - yards.iter().map(|yard| yard.x0).min().unwrap();
        let height = yards.iter().map(|yard| yard.y1).max().unwrap()
            - yards.iter().map(|yard| yard.y0).min().unwrap();
        wire as f64 + BOX_WEIGHT * (width + height) as f64
    }

    #[test]
    fn parts_do_not_overlap_and_stay_on_the_board_and_the_lattice() {
        let input = sample();
        for (gap, seed) in [(0, 0), (0, 7), (2, 1)] {
            let placed = place(&input, gap, seed);
            let yards = yards(&input, &placed);
            for (index, yard) in yards.iter().enumerate() {
                assert!(
                    yard.x0 >= EDGE && yard.y0 >= EDGE,
                    "{yard:?} hangs over the edge"
                );
                assert!(yard.x1 <= placed.cols - EDGE && yard.y1 <= placed.rows - EDGE);
                for other in &yards[index + 1..] {
                    assert!(
                        !yard.grown(gap).overlaps(other),
                        "{yard:?} and {other:?} are closer than {gap}"
                    );
                }
            }
            for at in &placed.at {
                assert!(at.x % 2 == 0 && at.y % 2 == 0);
            }
            assert_eq!(placed.at[3].turns, 0, "a display stays upright");
        }
    }

    #[test]
    fn the_board_ends_right_outside_the_outermost_parts() {
        let chip = Input {
            parts: vec![part(
                "U1",
                Footprint::Dip { pins: 14, width: 3 },
                &[None; 14],
            )],
            nets: Vec::new(),
        };
        // Extra room between the parts is no reason for a wider edge.
        for (input, gap) in [(&chip, 0), (&sample(), 0), (&sample(), 1), (&sample(), 2)] {
            let placed = place(input, gap, 0);
            let yards = yards(input, &placed);
            let left = yards.iter().map(|yard| yard.x0).min().unwrap();
            let top = yards.iter().map(|yard| yard.y0).min().unwrap();
            let right = yards.iter().map(|yard| yard.x1).max().unwrap();
            let bottom = yards.iter().map(|yard| yard.y1).max().unwrap();
            assert_eq!((placed.cols - right, placed.rows - bottom), (EDGE, EDGE));
            // On the other two sides it can take one cell more to keep the
            // pads on the lattice.
            for side in [left, top] {
                assert!(
                    side == EDGE || side == EDGE + 1,
                    "{side} cells are left empty with a gap of {gap}"
                );
            }
        }
    }

    #[test]
    fn the_same_seed_gives_the_same_board() {
        let input = sample();
        let (a, b) = (place(&input, 0, 3), place(&input, 0, 3));
        assert_eq!(a.at, b.at);
        assert_eq!((a.cols, a.rows), (b.cols, b.rows));
    }

    #[test]
    fn connected_parts_end_up_next_to_each_other() {
        let input = sample();
        let placed = place(&input, 0, 0);
        let pad = |part: usize, pad: usize| {
            let at = placed.at[part];
            let (dx, dy) = turn(input.parts[part].footprint.pads()[pad], at.turns);
            (at.x + dx, at.y + dy)
        };
        let apart = |a: (i32, i32), b: (i32, i32)| (a.0 - b.0).abs() + (a.1 - b.1).abs();
        // Three two-pad nets: none of them needs more than a few cells.
        assert!(apart(pad(0, 2), pad(1, 0)) <= 8, "{:?}", placed.at);
        assert!(apart(pad(1, 1), pad(2, 0)) <= 8, "{:?}", placed.at);
        assert!(apart(pad(0, 6), pad(2, 1)) <= 10, "{:?}", placed.at);
    }

    #[test]
    fn two_parts_are_arranged_about_as_well_as_can_be() {
        let two = |a: Footprint, b: Footprint, joined: &[(usize, usize)]| {
            let nets_a: Vec<Option<usize>> = (0..a.pads().len())
                .map(|pad| joined.iter().position(|pair| pair.0 == pad))
                .collect();
            let nets_b: Vec<Option<usize>> = (0..b.pads().len())
                .map(|pad| joined.iter().position(|pair| pair.1 == pad))
                .collect();
            Input {
                parts: vec![part("A", a, &nets_a), part("B", b, &nets_b)],
                nets: joined
                    .iter()
                    .map(|&(a, b)| Net {
                        pads: vec![(0, a), (1, b)],
                        power: false,
                    })
                    .collect(),
            }
        };
        // Only the wish for a small board keeps two parts together that
        // nothing joins.
        let strangers = two(Footprint::Resistor, Footprint::Resistor, &[]);
        // Pin 10 is at a corner of the display, and the way round to it can
        // lead over arrangements that are worse.
        let display_and_resistor = two(Footprint::Display, Footprint::Resistor, &[(9, 0)]);
        // The outputs a to g of a 74LS48, and the segments that they light.
        let decoder_and_display = two(
            Footprint::Dip { pins: 16, width: 3 },
            Footprint::Display,
            &[(12, 6), (11, 5), (10, 3), (9, 1), (8, 0), (14, 8), (13, 9)],
        );
        for input in [strangers, display_and_resistor, decoder_and_display] {
            // With two parts everything can be tried: the first stays where
            // it is, and the second goes all the way round it.
            let mut best = f64::INFINITY;
            for &turns_a in input.parts[0].footprint.turns() {
                for &turns_b in input.parts[1].footprint.turns() {
                    for x in (-40..=40).step_by(2) {
                        for y in (-40..=40).step_by(2) {
                            let tried = Placed {
                                at: vec![placement(0, 0, turns_a), placement(x, y, turns_b)],
                                cols: 0,
                                rows: 0,
                            };
                            let yards = yards(&input, &tried);
                            if !yards[0].overlaps(&yards[1]) {
                                best = best.min(cost(&input, &tried));
                            }
                        }
                    }
                }
            }
            // The search has as many goes at it as for a real board.
            let found = (0..8)
                .map(|seed| cost(&input, &place(&input, 0, seed)))
                .fold(f64::INFINITY, f64::min);
            assert!(
                found <= 1.1 * best,
                "{:?} and {:?}: found {found}, but there is {best}",
                input.parts[0].footprint,
                input.parts[1].footprint
            );
        }
    }

    #[test]
    fn the_search_starts_with_the_parts_close_together_but_not_on_each_other() {
        // A move does not put a part on another one or off the lattice. That
        // is of use only if none of them is there to begin with.
        let kinds = [
            Footprint::Dip { pins: 14, width: 3 },
            Footprint::Dip { pins: 28, width: 6 },
            Footprint::Display,
            Footprint::Resistor,
            Footprint::Led,
            Footprint::Switch,
            Footprint::Terminal,
            Footprint::Header { pins: 3 },
            Footprint::Header2 { pins: 40 },
            Footprint::Sockets {
                pins: 38,
                width: 10,
                antenna: ESP32_ANTENNA,
            },
        ];
        let parts = (0..4 * kinds.len()).map(|i| part(&format!("P{i}"), kinds[i / 4], &[]));
        let input = Input {
            parts: parts.collect(),
            nets: Vec::new(),
        };
        for gap in [0, 1, 2] {
            let board = Board::new(&input, gap);
            let yards: Vec<Rect> = (0..board.at.len()).map(|part| board.yard(part)).collect();
            for (index, yard) in yards.iter().enumerate() {
                for other in &yards[index + 1..] {
                    assert!(!yard.overlaps(other), "{yard:?} is on {other:?}");
                }
            }
            for at in &board.at {
                assert!(at.x % 2 == 0 && at.y % 2 == 0, "{at:?} is off the lattice");
            }

            // A box that they all fit in is no smaller than their courtyards
            // together, so that its width and height come to at least twice
            // the root of that area.
            let area: i32 = yards
                .iter()
                .map(|yard| (yard.x1 - yard.x0) * (yard.y1 - yard.y0))
                .sum();
            let least = 2.0 * f64::from(area).sqrt();
            assert!(
                f64::from(board.spread) < 2.0 * least,
                "width and height come to {}, where {least:.0} is the least there can be",
                board.spread
            );
        }
    }

    #[test]
    fn the_descent_goes_on_until_no_small_change_helps() {
        for input in [sample(), chain(8)] {
            let mut board = Board::new(&input, 0);
            let mut rng = Rng::new(0);
            board.descend(&mut rng);
            // Each part by itself, at every turn it can have and a step to every
            // side: at a temperature of 0 only an improvement would be made.
            for part in 0..board.at.len() {
                for &turns in board.shapes[part].turns {
                    let turned = board.centred(part, turns, board.centre2(part));
                    for (dx, dy) in [(0, 0), (2, 0), (0, 2), (-2, 0), (0, -2)] {
                        let next = placement(turned.x + dx, turned.y + dy, turns);
                        let change = board.attempt(&[(part, next)], 0.0, &mut rng);
                        assert_eq!(change, None, "part {part} is better off at {next:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_long_chain_is_folded_into_a_small_board() {
        let count = 32;
        let input = chain(count);
        // Nothing can beat this: the leads of two parts are at least two
        // cells apart, and a box is no smaller than the courtyards in it, of
        // 10 by 2 cells each, which makes its width and height together at
        // least twice the root of their area.
        let area = (20 * count) as f64;
        let bound = 2.0 * (count - 1) as f64 + BOX_WEIGHT * 2.0 * area.sqrt();
        // The search is to find something good, not the best there is, and
        // once in a while it is out of luck. But it has eight goes at a board,
        // and one of them should come to less than twice that.
        let found = (0..8)
            .map(|seed| cost(&input, &place(&input, 0, seed)))
            .fold(f64::INFINITY, f64::min);
        assert!(
            found < 2.0 * bound,
            "found {found}, where {bound:.0} is the least there can be"
        );
    }

    #[test]
    fn an_empty_board_and_a_single_part_are_fine() {
        let empty = Input {
            parts: Vec::new(),
            nets: Vec::new(),
        };
        let placed = place(&empty, 0, 0);
        assert!(placed.at.is_empty() && placed.cols > 0 && placed.rows > 0);

        let one = Input {
            parts: vec![part("R1", Footprint::Resistor, &[None, None])],
            nets: Vec::new(),
        };
        let placed = place(&one, 0, 0);
        assert_eq!(placed.at.len(), 1);
        let yard = yards(&one, &placed)[0];
        assert_eq!((yard.x0 >= EDGE, yard.y0 >= EDGE), (true, true));
    }

    #[test]
    fn the_spanning_tree_is_measured_along_the_grid() {
        // Three resistors in a row on one net: pads 0, 10 and 20 cells along.
        let parts = vec![
            part("R1", Footprint::Resistor, &[Some(0), None]),
            part("R2", Footprint::Resistor, &[Some(0), None]),
            part("R3", Footprint::Resistor, &[Some(0), None]),
        ];
        let input = Input {
            parts,
            nets: vec![Net {
                pads: vec![(0, 0), (1, 0), (2, 0)],
                power: false,
            }],
        };
        let mut board = Board::new(&input, 0);
        board.at = vec![
            Placement {
                x: 0,
                y: 0,
                turns: 0,
            },
            Placement {
                x: 10,
                y: 0,
                turns: 0,
            },
            Placement {
                x: 20,
                y: 4,
                turns: 0,
            },
        ];
        assert_eq!(board.span(0), 10 + 14);
    }

    #[test]
    fn a_part_slides_turns_on_the_spot_or_changes_places_with_another() {
        let input = sample();
        let mut board = Board::new(&input, 0);
        // Far to the right, so that no part is as far down as it is across, and
        // taking the one for the other shows.
        for at in &mut board.at {
            at.x += 60;
        }
        // From the middle of one courtyard to the middle of another.
        let apart = |a: Rect, b: Rect| {
            let (dx, dy) = (a.x0 + a.x1 - b.x0 - b.x1, a.y0 + a.y1 - b.y0 - b.y1);
            dx.abs().max(dy.abs()) as f64 / 2.0
        };
        let mut rng = Rng::new(0);
        let (mut slides, mut turns, mut swaps) = (0, 0, 0);
        for _ in 0..500 {
            let changes = board.propose(6, &mut rng);
            // Each part that is to move: from where to where.
            let moves: Vec<(Rect, Rect)> = changes
                .iter()
                .map(|&(part, to)| (board.yard(part), board.yard_at(part, to)))
                .collect();
            match (&changes[..], &moves[..]) {
                (&[(part, to)], &[(from, onto)]) if to.turns == board.at[part].turns => {
                    slides += 1;
                    assert!(apart(from, onto) <= 6.0, "{from:?} to {onto:?}");
                }
                // Up to two cells are for getting back onto the lattice, and
                // two more for a nudge.
                (&[_], &[(from, onto)]) => {
                    turns += 1;
                    assert!(apart(from, onto) <= 4.0, "{from:?} to {onto:?}");
                }
                (&[_, _], &[(from_a, onto_a), (from_b, onto_b)]) => {
                    swaps += 1;
                    assert!(apart(from_b, onto_a) <= 2.0, "{from_b:?} to {onto_a:?}");
                    assert!(apart(from_a, onto_b) <= 2.0, "{from_a:?} to {onto_b:?}");
                }
                _ => panic!("{changes:?}"),
            }
        }
        assert!(slides > 0 && turns > 0 && swaps > 0);
    }

    #[test]
    fn a_refused_change_leaves_no_trace_and_a_made_one_is_accounted_for() {
        let input = sample();
        let mut board = Board::new(&input, 0);
        let mut rng = Rng::new(0);
        let (mut made, mut refused) = (0, 0);
        for _ in 0..500 {
            let (at, cost) = (board.at.clone(), board.cost());
            let changes = board.propose(10, &mut rng);
            match board.attempt(&changes, 10.0, &mut rng) {
                Some(change) => {
                    made += 1;
                    assert!((board.cost() - cost - change).abs() < 1e-9);
                }
                None => {
                    refused += 1;
                    assert_eq!((&board.at, board.cost()), (&at, cost));
                }
            }
            // The sums that are kept up to date are what measuring everything
            // again gives.
            let wire: i32 = (0..input.nets.len()).map(|net| board.span(net)).sum();
            assert_eq!((board.wire, board.spread), (wire, board.measure_spread()));
        }
        assert!(made > 0 && refused > 0);
    }
}
