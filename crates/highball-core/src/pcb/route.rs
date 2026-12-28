//! Routing: copper tracks that join the pads of every net, on two layers.
//!
//! Tracks run along a grid of 0.05" (1.27 mm), the pads sit on its even
//! points, and a track moves one grid step at a time, straight or round a
//! corner. With the pad and track sizes in [`super`], that grid is its own
//! design rule check: two different nets never share a grid point of a
//! layer, and that alone keeps their copper far enough apart. The few cases
//! where it would not (next to a large pad, a via next to a pad) are marked
//! on the grid before routing starts.
//!
//! A net with several pads is grown as a tree: from the pad nearest its
//! middle, the nearest pad not yet reached is connected to whatever copper
//! the net already has, by the cheapest path (A*). A path pays for its
//! length, for corners, for running on the top layer and, dearly, for a
//! via; a through-hole pad joins both layers for free.
//!
//! All nets are routed together by negotiation (the PathFinder scheme): in
//! the first rounds nets may cross, paying for it, and every round the
//! price of a contested point goes up and stays up, until each net has
//! found a way that nobody else wants. What cannot be untangled that way is
//! routed once more with the other nets as solid obstacles, and a
//! connection that still finds no way is reported, not drawn.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap};

use crate::util::UnionFind;

pub(crate) const TOP: u8 = 0;
pub(crate) const BOTTOM: u8 = 1;

/// Cost of one grid step.
const STEP: u32 = 100;
/// Extra per step on the top layer: tracks prefer the solder side.
const TOP_EXTRA: u32 = 10;
const BEND: u32 = 60;
const VIA: u32 = 900;
/// What a contested point costs more, per round it stays contested.
const HISTORY: u32 = 40;
/// Rounds of negotiation before the remaining conflicts are forced.
const ROUNDS: usize = 30;

const NONE: u32 = u32::MAX;
const DX: [i32; 4] = [1, 0, -1, 0];
const DY: [i32; 4] = [0, 1, 0, -1];
/// "No direction yet": a path starts, or has just changed layer.
const STILL: usize = 4;

#[derive(Clone, Debug)]
pub(crate) struct PadSite {
    pub x: i32,
    pub y: i32,
    /// Index into [`Problem::nets`]; `None` for a pad that joins nothing.
    pub net: Option<usize>,
    /// A large pad keeps other nets off the grid points next to it.
    pub large: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct Problem {
    /// Size of the board in cells; grid points run from 0 to these.
    pub cols: i32,
    pub rows: i32,
    pub pads: Vec<PadSite>,
    /// The pads (indices into `pads`) of each net.
    pub nets: Vec<Vec<usize>>,
}

/// One grid step of track.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Edge {
    pub layer: u8,
    pub a: u32,
    pub b: u32,
}

/// The copper of one net: its steps of track, and the points with a via.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Route {
    pub edges: Vec<Edge>,
    pub vias: Vec<u32>,
}

#[derive(Clone, Debug)]
pub(crate) struct Routing {
    pub routes: Vec<Route>,
    /// Connections that could not be made: net, and a pad on each side.
    pub unrouted: Vec<(usize, usize, usize)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Site {
    Free,
    /// The board's edge, or a point two different large pads keep clear.
    Blocked,
    /// A pad of this net (or of nothing else, for a lone pad).
    Pad(u32),
    /// Next to a large pad of this net: no other net may come this close.
    Near(u32),
}

#[derive(Clone, Copy)]
struct Mode {
    /// How much sharing a point with another net multiplies its cost,
    /// in percent per net.
    sharing: u32,
    /// Other nets' copper is an obstacle.
    solid: bool,
    /// Count the price contested points have built up.
    history: bool,
}

pub(crate) struct Grid {
    width: i32,
    /// Points per layer.
    count: usize,
    site: Vec<Site>,
    large: Vec<bool>,
}

impl Grid {
    pub(crate) fn new(problem: &Problem) -> Grid {
        let width = problem.cols + 1;
        let height = problem.rows + 1;
        let count = (width * height) as usize;
        let mut site = vec![Site::Free; count];
        let mut large = vec![false; count];
        for y in 0..height {
            for x in 0..width {
                if x == 0 || y == 0 || x == problem.cols || y == problem.rows {
                    site[(y * width + x) as usize] = Site::Blocked;
                }
            }
        }
        let owner = |index: usize, pad: &PadSite| match pad.net {
            Some(net) => net as u32,
            None => (problem.nets.len() + index) as u32,
        };
        for (index, pad) in problem.pads.iter().enumerate() {
            let point = (pad.y * width + pad.x) as usize;
            site[point] = Site::Pad(owner(index, pad));
            large[point] = pad.large;
        }
        for (index, pad) in problem.pads.iter().enumerate() {
            if !pad.large {
                continue;
            }
            let who = owner(index, pad);
            for way in 0..4 {
                let point = ((pad.y + DY[way]) * width + pad.x + DX[way]) as usize;
                site[point] = match site[point] {
                    Site::Free => Site::Near(who),
                    Site::Near(other) if other != who => Site::Blocked,
                    same => same,
                };
            }
        }
        Grid {
            width,
            count,
            site,
            large,
        }
    }

    pub(crate) fn point(&self, x: i32, y: i32) -> u32 {
        (y * self.width + x) as u32
    }

    pub(crate) fn xy(&self, point: u32) -> (i32, i32) {
        (point as i32 % self.width, point as i32 / self.width)
    }

    fn open_to(&self, net: usize, point: usize) -> bool {
        match self.site[point] {
            Site::Free => true,
            Site::Blocked => false,
            Site::Pad(owner) | Site::Near(owner) => owner == net as u32,
        }
    }

    fn is_pad_of(&self, net: usize, point: usize) -> bool {
        self.site[point] == Site::Pad(net as u32)
    }

    /// A via needs more room than a track: not on or beside a pad of
    /// another net, and not diagonally next to a large one.
    fn via_fits(&self, net: usize, point: usize) -> bool {
        if self.site[point] != Site::Free {
            return false;
        }
        let (x, y) = self.xy(point as u32);
        for way in 0..4 {
            let beside = self.point(x + DX[way], y + DY[way]) as usize;
            if matches!(self.site[beside], Site::Pad(owner) if owner != net as u32) {
                return false;
            }
            let corner = self.point(
                x + DX[way] + DX[(way + 1) % 4],
                y + DY[way] + DY[(way + 1) % 4],
            ) as usize;
            if self.large[corner]
                && matches!(self.site[corner], Site::Pad(owner) if owner != net as u32)
            {
                return false;
            }
        }
        true
    }
}

struct Router<'a> {
    problem: &'a Problem,
    grid: Grid,
    /// How many nets have copper on each point of each layer.
    users: Vec<u16>,
    /// The points each net has copper on: a flag per point, and a list.
    mine: Vec<Vec<bool>>,
    claimed: Vec<Vec<u32>>,
    history: Vec<u32>,
    routes: Vec<Route>,
    /// Pads each net did not reach.
    missed: Vec<Vec<usize>>,
    // Scratch space for the search, reused from one path to the next.
    best: Vec<u32>,
    came: Vec<u32>,
    seen: Vec<u32>,
    stamp: u32,
}

impl<'a> Router<'a> {
    fn new(problem: &'a Problem) -> Router<'a> {
        let grid = Grid::new(problem);
        let slots = 2 * grid.count;
        Router {
            problem,
            users: vec![0; slots],
            mine: vec![vec![false; slots]; problem.nets.len()],
            claimed: vec![Vec::new(); problem.nets.len()],
            history: vec![0; slots],
            routes: vec![Route::default(); problem.nets.len()],
            missed: vec![Vec::new(); problem.nets.len()],
            best: vec![0; slots * 5],
            came: vec![NONE; slots * 5],
            seen: vec![0; slots * 5],
            stamp: 0,
            grid,
        }
    }

    fn slot(&self, layer: u8, point: u32) -> usize {
        layer as usize * self.grid.count + point as usize
    }

    fn claim(&mut self, net: usize, layer: u8, point: u32) {
        let slot = self.slot(layer, point);
        if !self.mine[net][slot] {
            self.mine[net][slot] = true;
            self.users[slot] += 1;
            self.claimed[net].push(slot as u32);
        }
    }

    fn rip_up(&mut self, net: usize) {
        for slot in std::mem::take(&mut self.claimed[net]) {
            self.mine[net][slot as usize] = false;
            self.users[slot as usize] -= 1;
        }
        self.routes[net] = Route::default();
        self.missed[net].clear();
    }

    fn pad_point(&self, pad: usize) -> u32 {
        let site = &self.problem.pads[pad];
        self.grid.point(site.x, site.y)
    }

    /// Route one net from nothing: a tree over its pads.
    fn route(&mut self, net: usize, mode: Mode) {
        let pads = self.problem.nets[net].clone();
        let points: Vec<(i32, i32)> = pads
            .iter()
            .map(|&pad| (self.problem.pads[pad].x, self.problem.pads[pad].y))
            .collect();
        let apart = |a: (i32, i32), b: (i32, i32)| (a.0 - b.0).abs() + (a.1 - b.1).abs();

        // Start at the pad nearest the middle of the net.
        let count = points.len() as i32;
        let middle = (
            points.iter().map(|p| p.0).sum::<i32>() / count,
            points.iter().map(|p| p.1).sum::<i32>() / count,
        );
        let start = (0..points.len())
            .min_by_key(|&index| (apart(points[index], middle), index))
            .expect("a net has pads");
        let mut tree: Vec<(u8, u32)> = Vec::new();
        let first = self.pad_point(pads[start]);
        for layer in [TOP, BOTTOM] {
            self.claim(net, layer, first);
            tree.push((layer, first));
        }

        let mut waiting: Vec<usize> = (0..points.len()).filter(|&index| index != start).collect();
        while !waiting.is_empty() {
            // The pad nearest to the copper laid so far.
            let (position, _) = waiting
                .iter()
                .enumerate()
                .map(|(position, &index)| {
                    let nearest = tree
                        .iter()
                        .map(|&(_, point)| apart(self.grid.xy(point), points[index]))
                        .min()
                        .unwrap_or(0);
                    (position, (nearest, index))
                })
                .min_by_key(|&(_, key)| key)
                .expect("there is a pad waiting");
            let index = waiting.remove(position);
            let target = self.pad_point(pads[index]);
            match self.search(net, &tree, target, mode) {
                Some(path) => self.lay(net, &path, &mut tree),
                None => self.missed[net].push(pads[index]),
            }
        }
        self.routes[net].edges.sort();
        self.routes[net].edges.dedup();
        self.routes[net].vias.sort();
        self.routes[net].vias.dedup();
    }

    fn state(&self, layer: u8, point: u32, way: usize) -> u32 {
        (self.slot(layer, point) * 5 + way) as u32
    }

    fn unpack(&self, state: u32) -> (u8, u32, usize) {
        let slot = state as usize / 5;
        (
            (slot / self.grid.count) as u8,
            (slot % self.grid.count) as u32,
            state as usize % 5,
        )
    }

    /// The cheapest path from the net's copper so far to `target`, as the
    /// states it passes through.
    fn search(
        &mut self,
        net: usize,
        tree: &[(u8, u32)],
        target: u32,
        mode: Mode,
    ) -> Option<Vec<u32>> {
        self.stamp += 1;
        let stamp = self.stamp;
        let (tx, ty) = self.grid.xy(target);
        let grid_width = self.grid.width;
        let ahead = move |point: u32| {
            let (x, y) = (point as i32 % grid_width, point as i32 / grid_width);
            ((x - tx).abs() + (y - ty).abs()) as u32 * STEP
        };
        let mut heap: BinaryHeap<Reverse<(u32, u32, u32)>> = BinaryHeap::new();
        for &(layer, point) in tree {
            let state = self.state(layer, point, STILL);
            self.seen[state as usize] = stamp;
            self.best[state as usize] = 0;
            self.came[state as usize] = NONE;
            heap.push(Reverse((ahead(point), NONE, state)));
        }

        while let Some(Reverse((_, behind, state))) = heap.pop() {
            let so_far = NONE - behind;
            if self.best[state as usize] != so_far {
                continue; // a cheaper way here was found since
            }
            let (layer, point, way) = self.unpack(state);
            if point == target {
                let mut path = vec![state];
                let mut at = state;
                while self.came[at as usize] != NONE {
                    at = self.came[at as usize];
                    path.push(at);
                }
                path.reverse();
                return Some(path);
            }

            let mut relax = |router: &mut Router, next: u32, cost: u32, point: u32| {
                let reached = so_far + cost;
                let slot = next as usize;
                if router.seen[slot] != stamp || reached < router.best[slot] {
                    router.seen[slot] = stamp;
                    router.best[slot] = reached;
                    router.came[slot] = state;
                    heap.push(Reverse((reached + ahead(point), NONE - reached, next)));
                }
            };

            let (x, y) = self.grid.xy(point);
            for turn in 0..4 {
                if way != STILL && turn == (way + 2) % 4 {
                    continue; // no doubling back
                }
                let next = self.grid.point(x + DX[turn], y + DY[turn]);
                if !self.grid.open_to(net, next as usize) {
                    continue;
                }
                let slot = self.slot(layer, next);
                let others = (self.users[slot] - self.mine[net][slot] as u16) as u32;
                if mode.solid && others > 0 {
                    continue;
                }
                let mut cost = STEP + if layer == TOP { TOP_EXTRA } else { 0 };
                if mode.history {
                    cost += self.history[slot];
                }
                cost = cost * (100 + mode.sharing * others) / 100;
                if way != STILL && turn != way {
                    cost += BEND;
                }
                let next_state = self.state(layer, next, turn);
                relax(self, next_state, cost, next);
            }

            // To the other layer: through the net's own pad for nothing,
            // or by a via.
            let other = 1 - layer;
            let other_state = self.state(other, point, STILL);
            if self.grid.is_pad_of(net, point as usize) {
                relax(self, other_state, 0, point);
            } else if self.grid.via_fits(net, point as usize) {
                let slot = self.slot(other, point);
                let others = (self.users[slot] - self.mine[net][slot] as u16) as u32;
                if !(mode.solid && others > 0) {
                    let mut cost = VIA;
                    if mode.history {
                        cost += self.history[slot];
                    }
                    relax(
                        self,
                        other_state,
                        cost * (100 + mode.sharing * others) / 100,
                        point,
                    );
                }
            }
        }
        None
    }

    /// Turn a path into copper and add it to the net's tree.
    fn lay(&mut self, net: usize, path: &[u32], tree: &mut Vec<(u8, u32)>) {
        for pair in path.windows(2) {
            let (from_layer, from, _) = self.unpack(pair[0]);
            let (layer, point, _) = self.unpack(pair[1]);
            if layer == from_layer {
                self.routes[net].edges.push(Edge {
                    layer,
                    a: from.min(point),
                    b: from.max(point),
                });
            } else if !self.grid.is_pad_of(net, point as usize) {
                self.routes[net].vias.push(point);
            }
            self.claim(net, layer, point);
            tree.push((layer, point));
        }
        // The pad just reached joins both layers.
        if let Some(&last) = path.last() {
            let (layer, point, _) = self.unpack(last);
            self.claim(net, 1 - layer, point);
            tree.push((1 - layer, point));
        }
    }

    /// Points that more than one net has copper on.
    fn contested(&self) -> Vec<usize> {
        (0..self.users.len())
            .filter(|&slot| self.users[slot] > 1)
            .collect()
    }

    fn weight(&self, net: usize) -> u32 {
        let route = &self.routes[net];
        let top = route.edges.iter().filter(|edge| edge.layer == TOP).count() as u32;
        route.edges.len() as u32 * STEP + top * TOP_EXTRA + route.vias.len() as u32 * VIA
    }

    fn run(&mut self) {
        let count = self.problem.nets.len();
        // Short nets first: they have the least room to give way.
        let mut order: Vec<usize> = (0..count).collect();
        let reach = |net: usize| {
            let pads = &self.problem.nets[net];
            let xs = pads.iter().map(|&pad| self.problem.pads[pad].x);
            let ys = pads.iter().map(|&pad| self.problem.pads[pad].y);
            (xs.clone().max().unwrap_or(0) - xs.min().unwrap_or(0))
                + (ys.clone().max().unwrap_or(0) - ys.min().unwrap_or(0))
        };
        order.sort_by_key(|&net| (reach(net), net));

        let mut sharing = 50;
        for _ in 0..ROUNDS {
            let mode = Mode {
                sharing,
                solid: false,
                history: true,
            };
            for &net in &order {
                self.rip_up(net);
                self.route(net, mode);
            }
            let contested = self.contested();
            if contested.is_empty() {
                break;
            }
            for slot in contested {
                self.history[slot] += HISTORY * (self.users[slot] as u32 - 1);
            }
            sharing = (sharing * 3 / 2).min(5000);
        }

        // Whatever still crosses is routed again, one net at a time, with
        // everything else in the way.
        let solid = Mode {
            sharing: 0,
            solid: true,
            history: false,
        };
        let contested = self.contested();
        if !contested.is_empty() {
            let tangled: Vec<usize> = order
                .iter()
                .copied()
                .filter(|&net| contested.iter().any(|&slot| self.mine[net][slot]))
                .collect();
            for &net in &tangled {
                self.rip_up(net);
            }
            for &net in &tangled {
                self.route(net, solid);
            }
        }

        // Tidy up: with everyone else settled, each net takes the best way
        // that is left, if that is better than what the haggling gave it.
        for _ in 0..2 {
            for &net in &order {
                let before = (self.missed[net].len(), self.weight(net));
                let kept = (
                    self.routes[net].clone(),
                    self.missed[net].clone(),
                    self.claimed[net].clone(),
                );
                self.rip_up(net);
                self.route(net, solid);
                if (self.missed[net].len(), self.weight(net)) > before {
                    self.rip_up(net);
                    let (route, missed, claimed) = kept;
                    for slot in &claimed {
                        self.mine[net][*slot as usize] = true;
                        self.users[*slot as usize] += 1;
                    }
                    self.routes[net] = route;
                    self.missed[net] = missed;
                    self.claimed[net] = claimed;
                }
            }
        }
    }
}

/// Which pads of a net its copper joins: a group number for each pad.
fn groups(grid: &Grid, problem: &Problem, net: usize, route: &Route) -> Vec<usize> {
    let mut index: BTreeMap<(u8, u32), usize> = BTreeMap::new();
    let mut id = |layer: u8, point: u32| {
        let next = index.len();
        *index.entry((layer, point)).or_insert(next)
    };
    let mut links: Vec<(usize, usize)> = Vec::new();
    for edge in &route.edges {
        links.push((id(edge.layer, edge.a), id(edge.layer, edge.b)));
    }
    for &via in &route.vias {
        links.push((id(TOP, via), id(BOTTOM, via)));
    }
    let pads: Vec<usize> = problem.nets[net]
        .iter()
        .map(|&pad| {
            let point = grid.point(problem.pads[pad].x, problem.pads[pad].y);
            let (top, bottom) = (id(TOP, point), id(BOTTOM, point));
            links.push((top, bottom));
            top
        })
        .collect();
    let mut joined = UnionFind::new(index.len());
    for (a, b) in links {
        joined.union(a, b);
    }
    pads.into_iter().map(|pad| joined.find(pad)).collect()
}

/// The connections a net is still missing: enough of them to join its
/// groups of pads, each between the two nearest pads.
fn missing(
    grid: &Grid,
    problem: &Problem,
    net: usize,
    route: &Route,
) -> Vec<(usize, usize, usize)> {
    let pads = &problem.nets[net];
    let group = groups(grid, problem, net, route);
    let mut reached: Vec<bool> = group.iter().map(|&g| g == group[0]).collect();
    let apart = |a: usize, b: usize| {
        let (a, b) = (&problem.pads[pads[a]], &problem.pads[pads[b]]);
        (a.x - b.x).abs() + (a.y - b.y).abs()
    };
    let mut out = Vec::new();
    loop {
        let mut nearest: Option<(i32, usize, usize)> = None;
        for far in (0..pads.len()).filter(|&far| !reached[far]) {
            for near in (0..pads.len()).filter(|&near| reached[near]) {
                let candidate = (apart(near, far), near, far);
                if nearest.is_none_or(|best| candidate < best) {
                    nearest = Some(candidate);
                }
            }
        }
        let Some((_, near, far)) = nearest else { break };
        out.push((net, pads[near], pads[far]));
        let joined = group[far];
        for other in 0..pads.len() {
            if group[other] == joined {
                reached[other] = true;
            }
        }
    }
    out
}

/// Route every net of the problem.
pub(crate) fn route(problem: &Problem) -> Routing {
    let mut router = Router::new(problem);
    router.run();
    let mut unrouted = Vec::new();
    for net in 0..problem.nets.len() {
        unrouted.extend(missing(&router.grid, problem, net, &router.routes[net]));
    }
    Routing {
        routes: router.routes,
        unrouted,
    }
}

/// Check a routing against the rules of the grid; returns what is wrong
/// with it. Used by the tests, on every board they route.
#[cfg(test)]
pub(crate) fn audit(problem: &Problem, routing: &Routing) -> Vec<String> {
    let grid = Grid::new(problem);
    let mut wrong = Vec::new();
    let mut taken: BTreeMap<(u8, u32), usize> = BTreeMap::new();
    let mut take = |wrong: &mut Vec<String>, net: usize, layer: u8, point: u32| {
        if !grid.open_to(net, point as usize) {
            wrong.push(format!(
                "net {net} runs over {:?}, which is not its to use",
                grid.xy(point)
            ));
        }
        if let Some(&other) = taken.get(&(layer, point)) {
            if other != net {
                wrong.push(format!(
                    "nets {other} and {net} meet at {:?} on layer {layer}",
                    grid.xy(point)
                ));
            }
        }
        taken.insert((layer, point), net);
    };
    for (net, route) in routing.routes.iter().enumerate() {
        for edge in &route.edges {
            let (a, b) = (grid.xy(edge.a), grid.xy(edge.b));
            if (a.0 - b.0).abs() + (a.1 - b.1).abs() != 1 || edge.layer > 1 {
                wrong.push(format!("net {net}: {a:?} to {b:?} is not one grid step"));
            }
            take(&mut wrong, net, edge.layer, edge.a);
            take(&mut wrong, net, edge.layer, edge.b);
        }
        for &via in &route.vias {
            if !grid.via_fits(net, via as usize) {
                wrong.push(format!(
                    "net {net}: no room for a via at {:?}",
                    grid.xy(via)
                ));
            }
            take(&mut wrong, net, TOP, via);
            take(&mut wrong, net, BOTTOM, via);
        }
    }
    for net in 0..problem.nets.len() {
        let apart = missing(&grid, problem, net, &routing.routes[net]);
        let reported: Vec<_> = routing
            .unrouted
            .iter()
            .filter(|entry| entry.0 == net)
            .cloned()
            .collect();
        if apart != reported {
            wrong.push(format!(
                "net {net}: missing {apart:?} but reported {reported:?}"
            ));
        }
    }
    wrong
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::pcb::footprint::{CELL_MM, LARGE_PAD, PAD};
    use crate::pcb::{CLEARANCE_MM, VIA_MM};

    fn pad(x: i32, y: i32, net: Option<usize>) -> PadSite {
        PadSite {
            x,
            y,
            net,
            large: false,
        }
    }

    fn problem(cols: i32, rows: i32, pads: Vec<PadSite>) -> Problem {
        let nets = pads
            .iter()
            .filter_map(|pad| pad.net)
            .max()
            .map_or(0, |last| last + 1);
        let nets = (0..nets)
            .map(|net| {
                (0..pads.len())
                    .filter(|&index| pads[index].net == Some(net))
                    .collect()
            })
            .collect();
        Problem {
            cols,
            rows,
            pads,
            nets,
        }
    }

    fn routed(problem: &Problem) -> Routing {
        let routing = route(problem);
        assert_eq!(audit(problem, &routing), Vec::<String>::new());
        routing
    }

    /// The board in a picture, turned and mirrored in all eight ways: the
    /// search tries directions in a fixed order, and what holds for a board
    /// must not depend on that. A digit is a pad of that net and `#` a pad
    /// that joins nothing; the frame is the edge of the board, where no track
    /// may run. Pads are numbered as they are read, from the top left.
    fn every_way_round(picture: &str) -> Vec<Problem> {
        let rows: Vec<&str> = picture.lines().map(str::trim).collect();
        let mut pads = Vec::new();
        for (y, row) in rows.iter().enumerate() {
            for (x, mark) in row.chars().enumerate() {
                let net = mark.to_digit(10).map(|net| net as usize);
                if net.is_some() || mark == '#' {
                    pads.push(pad(x as i32, y as i32, net));
                }
            }
        }
        let drawn = problem(rows[0].len() as i32 - 1, rows.len() as i32 - 1, pads);
        (0..8)
            .map(|way| {
                let mut turned = drawn.clone();
                if way & 4 != 0 {
                    std::mem::swap(&mut turned.cols, &mut turned.rows);
                }
                for pad in &mut turned.pads {
                    if way & 4 != 0 {
                        std::mem::swap(&mut pad.x, &mut pad.y);
                    }
                    if way & 2 != 0 {
                        pad.x = turned.cols - pad.x;
                    }
                    if way & 1 != 0 {
                        pad.y = turned.rows - pad.y;
                    }
                }
                turned
            })
            .collect()
    }

    /// How many steps of track each net has.
    fn steps(routing: &Routing) -> Vec<usize> {
        let routes = routing.routes.iter();
        routes.map(|route| route.edges.len()).collect()
    }

    /// What the copper of a net costs, corners aside. Worked out here, because
    /// `Router::weight` is what the router itself goes by when it tidies up.
    fn price(route: &Route) -> u32 {
        let top = route.edges.iter().filter(|edge| edge.layer == TOP).count() as u32;
        let vias = route.vias.len() as u32;
        STEP * route.edges.len() as u32 + TOP_EXTRA * top + VIA * vias
    }

    #[test]
    fn two_pads_are_joined_by_the_straight_line_between_them() {
        let problem = problem(12, 8, vec![pad(2, 4, Some(0)), pad(10, 4, Some(0))]);
        let routing = routed(&problem);
        let route = &routing.routes[0];
        assert_eq!(route.edges.len(), 8);
        assert!(route.vias.is_empty());
        assert!(
            route.edges.iter().all(|edge| edge.layer == BOTTOM),
            "the solder side is preferred"
        );
        assert!(routing.unrouted.is_empty());
    }

    #[test]
    fn a_net_with_several_pads_is_one_tree() {
        let problem = problem(
            16,
            12,
            vec![
                pad(2, 2, Some(0)),
                pad(14, 2, Some(0)),
                pad(8, 10, Some(0)),
                pad(8, 2, Some(0)),
            ],
        );
        let routing = routed(&problem);
        // 12 steps along the top row and 8 down to the fourth pad.
        assert_eq!(routing.routes[0].edges.len(), 20);
        assert!(routing.unrouted.is_empty());
    }

    #[test]
    fn a_pad_is_joined_to_the_nearest_copper_of_its_net() {
        // The free point at (4, 2) is next to three pads of net 1. It is
        // three steps from the fourth, and one more to each of the others.
        for problem in every_way_round(
            "+-----+
             |.101.|
             |....1|
             |0..1.|
             +-----+",
        ) {
            let routing = routed(&problem);
            assert_eq!(routing.unrouted, []);
            assert_eq!(steps(&routing), [4, 6]);
        }
    }

    #[test]
    fn nets_that_must_cross_use_both_layers() {
        // A plus sign: one net left to right, the other top to bottom.
        let problem = problem(
            12,
            12,
            vec![
                pad(2, 6, Some(0)),
                pad(10, 6, Some(0)),
                pad(6, 2, Some(1)),
                pad(6, 10, Some(1)),
            ],
        );
        let routing = routed(&problem);
        assert!(routing.unrouted.is_empty());
        let layers = |net: usize| {
            let mut layers: Vec<u8> = routing.routes[net]
                .edges
                .iter()
                .map(|edge| edge.layer)
                .collect();
            layers.dedup();
            layers
        };
        // Each stays on one layer, and they are not the same one; a
        // through-hole pad needs no via to start on either side.
        assert_eq!((layers(0).len(), layers(1).len()), (1, 1));
        assert_ne!(layers(0), layers(1));
        assert!(routing.routes.iter().all(|route| route.vias.is_empty()));
        assert_eq!(
            routing.routes[0].edges.len() + routing.routes[1].edges.len(),
            16
        );
    }

    #[test]
    fn a_track_has_no_needless_corner_and_no_needless_via() {
        // The two nets have to cross, and there is a side of the board for
        // each. A track with a single corner would run over a pad of the
        // other net, so it takes two. Long as the way is, to stay on the
        // component side all along is cheaper than a via.
        for problem in every_way_round(
            "+-----------------------+
             |.0...................1.|
             |.......................|
             |.......................|
             |.......................|
             |.1...................0.|
             +-----------------------+",
        ) {
            let routing = routed(&problem);
            assert_eq!(routing.unrouted, []);
            assert_eq!(steps(&routing), [24, 24]);
            for route in &routing.routes {
                assert!(route.vias.is_empty());
                // Where a step across meets one up or down.
                let ends = |across: bool| -> BTreeSet<u32> {
                    let edges = route.edges.iter();
                    edges
                        .filter(|edge| (edge.b - edge.a == 1) == across)
                        .flat_map(|edge| [edge.a, edge.b])
                        .collect()
                };
                assert_eq!(ends(true).intersection(&ends(false)).count(), 2);
            }
        }
    }

    #[test]
    fn three_nets_that_all_cross_each_other_need_one_via() {
        // Going round the edge, the pads come in the order 1 2 0 1 2 0, so
        // every net has to cross both others. The board has two sides only:
        // one of the nets has to change over, and none has to leave its
        // shortest way for that.
        for problem in every_way_round(
            "+-----+
             |1#.#2|
             |.....|
             |0...0|
             |.....|
             |2#.#1|
             +-----+",
        ) {
            let routing = routed(&problem);
            assert_eq!(routing.unrouted, []);
            assert_eq!(steps(&routing), [4, 8, 8]);
            let vias = routing.routes.iter().map(|route| route.vias.len());
            assert_eq!(vias.sum::<usize>(), 1);
        }
    }

    #[test]
    fn a_net_changes_sides_at_a_pad_of_its_own_without_a_via() {
        // Any two of these nets are in each other's way if they run on the same
        // side of the board, so one of the three has to be on both. Net 1 can
        // have that for nothing: its pad in the corner joins the two sides.
        for problem in every_way_round(
            "+---+
             |0..|
             |1..|
             |.2.|
             |0..|
             |1..|
             |.21|
             +---+",
        ) {
            let routing = routed(&problem);
            assert_eq!(routing.unrouted, []);
            for (net, route) in routing.routes.iter().enumerate() {
                assert!(route.vias.is_empty(), "net {net} has a via");
            }
        }
    }

    #[test]
    fn tracks_pass_between_pads_but_never_over_one() {
        // A row of foreign pads 0.1" apart across the way: the track
        // threads between two of them.
        let mut pads = vec![pad(2, 6, Some(0)), pad(18, 6, Some(0))];
        for y in [2, 4, 6, 8, 10] {
            pads.push(pad(10, y, None));
        }
        let problem = problem(20, 12, pads);
        let routing = routed(&problem);
        assert!(routing.unrouted.is_empty());
        let grid = Grid::new(&problem);
        let crossing: Vec<i32> = routing.routes[0]
            .edges
            .iter()
            .flat_map(|edge| [grid.xy(edge.a), grid.xy(edge.b)])
            .filter(|&(x, _)| x == 10)
            .map(|(_, y)| y)
            .collect();
        assert!(
            !crossing.is_empty() && crossing.iter().all(|y| y % 2 == 1),
            "{crossing:?}"
        );
    }

    #[test]
    fn a_walled_in_pad_is_reported_not_drawn() {
        // The second pad sits in a ring of pads that belong to nothing:
        // there is no gap to get through on either layer.
        let mut pads = vec![pad(2, 6, Some(0)), pad(12, 6, Some(0))];
        for (dx, dy) in [
            (-1, -1),
            (0, -1),
            (1, -1),
            (-1, 0),
            (1, 0),
            (-1, 1),
            (0, 1),
            (1, 1),
        ] {
            pads.push(pad(12 + dx, 6 + dy, None));
        }
        let problem = problem(16, 12, pads);
        let routing = routed(&problem);
        assert_eq!(routing.unrouted, vec![(0, 0, 1)]);
        assert!(routing.routes[0].edges.is_empty());
    }

    #[test]
    fn every_pad_out_of_reach_leaves_one_connection_open() {
        // Two pads of net 0, numbers 1 and 11 on the board, are shut in by
        // the edge and by pads that join nothing. All the others are joined,
        // and each of the two is reported once, with the pad nearest to it.
        for problem in every_way_round(
            "+---------------+
             |.#0#..........0|
             |..#..0..0......|
             |............#..|
             |....1...1..#0#.|
             +---------------+",
        ) {
            let routing = routed(&problem);
            // Neither the order of the list matters nor which end is named first.
            let mut open: Vec<_> = routing
                .unrouted
                .iter()
                .map(|&(net, a, b)| (net, a.min(b), a.max(b)))
                .collect();
            open.sort();
            assert_eq!(open, [(0, 1, 5), (0, 3, 11)]);
            assert_eq!(steps(&routing), [10, 4]);
        }
    }

    #[test]
    fn other_nets_keep_clear_of_a_large_pad() {
        // The large pad sits right on the straight line of net 0.
        let mut pads = vec![pad(2, 6, Some(0)), pad(14, 6, Some(0))];
        pads.push(PadSite {
            x: 8,
            y: 6,
            net: None,
            large: true,
        });
        let problem = problem(16, 12, pads);
        let routing = routed(&problem);
        assert!(routing.unrouted.is_empty());
        let grid = Grid::new(&problem);
        for edge in &routing.routes[0].edges {
            for point in [edge.a, edge.b] {
                let (x, y) = grid.xy(point);
                assert!(
                    (x - 8).abs() + (y - 6).abs() > 1,
                    "too close to the large pad at ({x}, {y})"
                );
            }
        }
        // Going round costs four steps more than the straight line.
        assert_eq!(routing.routes[0].edges.len(), 16);
    }

    #[test]
    fn a_via_fits_where_its_copper_is_clear_of_another_nets_pad() {
        for (size, large) in [(PAD, false), (LARGE_PAD, true)] {
            let mut pads = vec![pad(4, 4, Some(0))];
            pads[0].large = large;
            let grid = Grid::new(&problem(8, 8, pads));
            for x in 1..8 {
                for y in 1..8 {
                    let apart = f64::from(x - 4).hypot(f64::from(y - 4)) * CELL_MM;
                    let gap = apart - (size.diameter + VIA_MM) / 2.0;
                    assert_eq!(
                        grid.via_fits(1, grid.point(x, y) as usize),
                        gap >= CLEARANCE_MM,
                        "a via at ({x}, {y}), {gap:.3} mm from a pad of {} mm at (4, 4)",
                        size.diameter
                    );
                }
            }
        }
        // A pad of its own net may be right beside it.
        let grid = Grid::new(&problem(8, 8, vec![pad(4, 4, Some(0))]));
        assert!(grid.via_fits(0, grid.point(5, 4) as usize));
    }

    #[test]
    fn a_crowded_board_is_untangled() {
        // Eight nets between two columns of pads, in opposite orders: every
        // one of them crosses every other.
        let mut pads = Vec::new();
        for net in 0..8 {
            pads.push(pad(4, 4 + 2 * net as i32, Some(net)));
            pads.push(pad(24, 18 - 2 * net as i32, Some(net)));
        }
        let problem = problem(28, 22, pads);
        let routing = routed(&problem);
        assert!(routing.unrouted.is_empty(), "{:?}", routing.unrouted);
        let again = route(&problem);
        assert_eq!(again.routes, routing.routes, "routing is deterministic");
    }

    #[test]
    fn a_net_leaves_the_way_that_another_one_needs() {
        // Net 0 has to cross both others, so these share the other side of
        // the board. There is room for them only if net 1 takes the upper of
        // the two free rows and net 2 the lower one, though for either of
        // them the way by the other row is as short and has a corner less.
        for problem in every_way_round(
            "+----+
             |.10.|
             |2...|
             |...1|
             |.02.|
             +----+",
        ) {
            let routing = routed(&problem);
            assert_eq!(routing.unrouted, []);
            assert_eq!(steps(&routing), [4, 4, 4]);
        }
    }

    #[test]
    fn every_net_ends_up_on_the_best_way_that_is_left() {
        // The nets are in each other's way here. Whatever they settle on, none
        // is to be left with something worse than it could have: taken off the
        // finished board and routed again, with the copper of the others in the
        // way, it must not come out cheaper.
        for picture in [
            "+------+
             |....0.|
             |......|
             |1.....|
             |.0....|
             |....1.|
             |.....0|
             +------+",
            // Net 1 has a via at first, until there is a way without one.
            "+--------+
             |........|
             |..0#...2|
             |1.....1.|
             |....20..|
             +--------+",
            // Net 1 goes round the others at first, on the component side, and
            // a short cut with a via is a little better than that.
            "+------+
             |1.0...|
             |......|
             |2...2.|
             |......|
             |0.....|
             |1.....|
             +------+",
        ] {
            for problem in every_way_round(picture) {
                let routing = routed(&problem);
                assert_eq!(routing.unrouted, []);
                for net in 0..problem.nets.len() {
                    let mut router = Router::new(&problem);
                    router.run();
                    router.rip_up(net);
                    let solid = Mode {
                        sharing: 0,
                        solid: true,
                        history: false,
                    };
                    router.route(net, solid);
                    let settled = price(&routing.routes[net]);
                    let again = price(&router.routes[net]);
                    assert!(
                        settled <= again,
                        "net {net} was left with a way that costs {settled}, where one for {again} was free"
                    );
                }
            }
        }
    }

    #[test]
    fn the_router_knows_where_the_copper_of_every_net_is() {
        // It goes by its own notes of what is taken. In the tidying up, each of
        // these boards has a net for which nothing as good is found as what it
        // had, so that the old way is put back. On the second board that net
        // has a pad that it cannot reach.
        for picture in [
            "+-------+
             |.2.3..0|
             |0.....1|
             |1.2...3|
             +-------+",
            "+-------+
             |.....02|
             |...02.0|
             |.....1.|
             |...2...|
             |......2|
             |1......|
             +-------+",
        ] {
            for problem in every_way_round(picture) {
                let mut router = Router::new(&problem);
                router.run();
                let mut users = vec![0; router.users.len()];
                for (net, route) in router.routes.iter().enumerate() {
                    let missed = &router.missed[net];
                    let open = missing(&router.grid, &problem, net, route);
                    assert_eq!(missed.len(), open.len(), "net {net} misses {missed:?}");

                    // Track has copper on the side that it is on; vias, and the
                    // pads that were reached, have it on both.
                    let mut copper: BTreeSet<usize> = BTreeSet::new();
                    for edge in &route.edges {
                        copper.extend([edge.a, edge.b].map(|point| router.slot(edge.layer, point)));
                    }
                    let reached = problem.nets[net].iter().filter(|pad| !missed.contains(pad));
                    let holes = reached.map(|&pad| router.pad_point(pad));
                    for point in holes.chain(route.vias.iter().copied()) {
                        copper.extend([TOP, BOTTOM].map(|layer| router.slot(layer, point)));
                    }

                    let copper = Vec::from_iter(copper);
                    let flagged = (0..users.len()).filter(|&slot| router.mine[net][slot]);
                    assert_eq!(Vec::from_iter(flagged), copper, "flagged for net {net}");
                    let listed = router.claimed[net].iter().map(|&slot| slot as usize);
                    let mut listed = Vec::from_iter(listed);
                    listed.sort();
                    assert_eq!(listed, copper, "listed for net {net}");
                    for slot in copper {
                        users[slot] += 1;
                    }
                }
                assert_eq!(router.users, users, "how many nets are where");
            }
        }
    }

    #[test]
    fn a_gap_too_narrow_for_all_leaves_only_one_net_behind() {
        // Three nets want through a gap in a wall of pads that has room for
        // one track on either side of the board. One of them has to stay
        // behind; everything else can be joined.
        for (open, picture) in [
            // The two that get through have a side of the board each. In both
            // halves another net has to cross the two of them, by a via.
            (
                1,
                "+-----------+
                 |0.3..#..4.0|
                 |.....#.....|
                 |1.........1|
                 |.....#.....|
                 |2.3..#..4.2|
                 +-----------+",
            ),
            // Two such walls, which have nothing to do with each other.
            (
                2,
                "+-----------+
                 |.0...#...0.|
                 |.....#.....|
                 |.1.......1.|
                 |.....#.....|
                 |.2...#...2.|
                 |###########|
                 |.3...#...3.|
                 |.....#.....|
                 |.4.......4.|
                 |.....#.....|
                 |.5...#...5.|
                 +-----------+",
            ),
            // Net 0 has two pads on the near side of the wall. They are
            // joined to each other whichever net stays behind.
            (
                1,
                "+------+
                 |0.....|
                 |...1..|
                 |..20..|
                 |......|
                 |###.##|
                 |....02|
                 |1.....|
                 +------+",
            ),
        ] {
            for problem in every_way_round(picture) {
                let routing = routed(&problem);
                assert_eq!(routing.unrouted.len(), open, "{:?}", routing.unrouted);
            }
        }
    }
}
