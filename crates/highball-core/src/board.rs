//! Breadboard geometry and built-in connectivity.
//!
//! A board is a grid of holes on a 0.1" pitch. Terminal holes are addressed
//! the way the silk-screen on a real board does it: row letter A–J plus
//! column number (`"A1"`, `"J30"`). Under the plastic, rows A–E of a column
//! are one metal strip and rows F–J are another; the centre channel between
//! E and F is what a DIP chip straddles. Four power rails run the length of
//! the board: `"T+"` and `"T-"` along the top, `"B+"` and `"B-"` along the
//! bottom, with holes counted from 1 (`"T+1"`).
//!
//! Everything here is static: it depends only on the board size, never on
//! what has been plugged in.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use serde_json::{Value as Json, json};

use crate::error::{Error, Result, bail, err};

pub const ROW_LETTERS: [char; 10] = ['A', 'B', 'C', 'D', 'E', 'F', 'G', 'H', 'I', 'J'];

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum BoardKind {
    /// 400 tie points: 30 columns and 25-hole rails.
    #[default]
    Half,
    /// 830 tie points: 63 columns and 50-hole rails.
    Full,
}

impl BoardKind {
    pub fn name(self) -> &'static str {
        match self {
            BoardKind::Half => "half",
            BoardKind::Full => "full",
        }
    }

    pub fn cols(self) -> u16 {
        match self {
            BoardKind::Half => 30,
            BoardKind::Full => 63,
        }
    }

    pub fn rail_holes(self) -> u16 {
        match self {
            BoardKind::Half => 25,
            BoardKind::Full => 50,
        }
    }

    /// Two terminal strips per column, plus the four rails.
    pub fn strip_count(self) -> usize {
        2 * self.cols() as usize + Rail::ALL.len()
    }

    pub fn contains(self, hole: Hole) -> bool {
        match hole {
            Hole::Term { row, col } => row < 10 && (1..=self.cols()).contains(&col),
            Hole::Rail { idx, .. } => (1..=self.rail_holes()).contains(&idx),
        }
    }

    pub fn check(self, hole: Hole) -> Result<Hole> {
        if self.contains(hole) {
            Ok(hole)
        } else {
            Err(err!(
                "bad_hole",
                "hole {hole} does not exist on a {}-size board",
                self.name()
            ))
        }
    }

    /// Every hole, in reading order (top rails, A–J, bottom rails).
    pub fn holes(self) -> Vec<Hole> {
        let rail = |rail| (1..=self.rail_holes()).map(move |idx| Hole::Rail { rail, idx });
        let mut holes = Vec::new();
        holes.extend(rail(Rail::TopPlus));
        holes.extend(rail(Rail::TopMinus));
        for row in 0..10 {
            holes.extend((1..=self.cols()).map(|col| Hole::Term { row, col }));
        }
        holes.extend(rail(Rail::BottomPlus));
        holes.extend(rail(Rail::BottomMinus));
        holes
    }

    pub fn strips(self) -> impl Iterator<Item = Strip> {
        (0..self.strip_count()).map(move |i| Strip::from_index(i, self))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Rail {
    TopPlus,
    TopMinus,
    BottomPlus,
    BottomMinus,
}

impl Rail {
    pub const ALL: [Rail; 4] = [
        Rail::TopPlus,
        Rail::TopMinus,
        Rail::BottomPlus,
        Rail::BottomMinus,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Rail::TopPlus => "T+",
            Rail::TopMinus => "T-",
            Rail::BottomPlus => "B+",
            Rail::BottomMinus => "B-",
        }
    }

    pub fn from_label(text: &str) -> Option<Rail> {
        let text = text.trim().to_ascii_uppercase();
        Rail::ALL.into_iter().find(|rail| rail.label() == text)
    }

    pub fn is_plus(self) -> bool {
        matches!(self, Rail::TopPlus | Rail::BottomPlus)
    }

    fn index(self) -> usize {
        self as usize
    }

    /// Grid row of the rail, in hole pitches from the top of the board.
    fn y(self) -> i32 {
        match self {
            Rail::TopPlus => 0,
            Rail::TopMinus => 1,
            Rail::BottomPlus => 16,
            Rail::BottomMinus => 17,
        }
    }
}

/// Grid row of a terminal row (0–9 = A–J), in hole pitches. E and F end up
/// three pitches apart, which is the centre channel a 0.3" DIP straddles.
pub fn row_y(row: u8) -> i32 {
    if row < 5 {
        3 + row as i32
    } else {
        5 + row as i32
    }
}

fn y_row(y: i32) -> Option<u8> {
    match y {
        3..=7 => Some((y - 3) as u8),
        10..=14 => Some((y - 5) as u8),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Hole {
    /// Terminal-strip hole. `row` 0–9 is A–J; `col` counts from 1.
    Term { row: u8, col: u16 },
    /// Power-rail hole, counted from 1 at the left end.
    Rail { rail: Rail, idx: u16 },
}

impl Hole {
    /// The metal strip this hole belongs to.
    pub fn strip(self) -> Strip {
        match self {
            Hole::Term { row, col } if row < 5 => Strip::Top(col),
            Hole::Term { col, .. } => Strip::Bottom(col),
            Hole::Rail { rail, .. } => Strip::Rail(rail),
        }
    }

    /// Position in hole pitches; the origin is hole T+… column 1 level, i.e.
    /// x counts columns from 0 and y counts rows from the top rail.
    ///
    /// Rail holes come in groups of five with a gap between groups, and the
    /// whole run is centred over the terminal columns, as on a real board.
    pub fn pos(self, board: BoardKind) -> (f32, f32) {
        match self {
            Hole::Term { row, col } => ((col - 1) as f32, row_y(row) as f32),
            Hole::Rail { rail, idx } => {
                let groups = board.rail_holes() / 5;
                let span = (board.rail_holes() - 1 + groups - 1) as f32;
                let offset = ((board.cols() - 1) as f32 - span) / 2.0;
                let k = idx - 1;
                (offset + (k + k / 5) as f32, rail.y() as f32)
            }
        }
    }
}

fn parse_index(digits: &str) -> Option<u16> {
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok().filter(|n| *n > 0)
}

impl FromStr for Hole {
    type Err = Error;

    fn from_str(text: &str) -> Result<Hole> {
        let s = text.trim().to_ascii_uppercase();
        let bad = || {
            err!(
                "bad_hole",
                "{text:?} is not a hole address (expected e.g. \"A5\", \"J30\", \"T+3\" or \"B-12\")"
            )
        };
        if let Some(rail) = s.get(..2).and_then(Rail::from_label) {
            let idx = parse_index(&s[2..]).ok_or_else(bad)?;
            return Ok(Hole::Rail { rail, idx });
        }
        let row = match s.bytes().next() {
            Some(c @ b'A'..=b'J') => c - b'A',
            _ => return Err(bad()),
        };
        let col = parse_index(&s[1..]).ok_or_else(bad)?;
        Ok(Hole::Term { row, col })
    }
}

impl fmt::Display for Hole {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Hole::Term { row, col } => write!(f, "{}{col}", ROW_LETTERS[*row as usize]),
            Hole::Rail { rail, idx } => write!(f, "{}{idx}", rail.label()),
        }
    }
}

impl TryFrom<String> for Hole {
    type Error = Error;

    fn try_from(text: String) -> Result<Hole> {
        text.parse()
    }
}

impl From<Hole> for String {
    fn from(hole: Hole) -> String {
        hole.to_string()
    }
}

/// A group of holes joined by metal inside the board.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Strip {
    /// Rows A–E of a column.
    Top(u16),
    /// Rows F–J of a column.
    Bottom(u16),
    Rail(Rail),
}

impl Strip {
    pub fn index(self, board: BoardKind) -> usize {
        let cols = board.cols() as usize;
        match self {
            Strip::Top(col) => col as usize - 1,
            Strip::Bottom(col) => cols + col as usize - 1,
            Strip::Rail(rail) => 2 * cols + rail.index(),
        }
    }

    pub fn from_index(index: usize, board: BoardKind) -> Strip {
        let cols = board.cols() as usize;
        if index < cols {
            Strip::Top(index as u16 + 1)
        } else if index < 2 * cols {
            Strip::Bottom((index - cols) as u16 + 1)
        } else {
            Strip::Rail(Rail::ALL[index - 2 * cols])
        }
    }

    /// `"A5:E5"`, `"F5:J5"`, or the rail label.
    pub fn label(self) -> String {
        match self {
            Strip::Top(col) => format!("A{col}:E{col}"),
            Strip::Bottom(col) => format!("F{col}:J{col}"),
            Strip::Rail(rail) => rail.label().to_string(),
        }
    }

    pub fn holes(self, board: BoardKind) -> Vec<Hole> {
        match self {
            Strip::Top(col) => (0..5).map(|row| Hole::Term { row, col }).collect(),
            Strip::Bottom(col) => (5..10).map(|row| Hole::Term { row, col }).collect(),
            Strip::Rail(rail) => (1..=board.rail_holes())
                .map(|idx| Hole::Rail { rail, idx })
                .collect(),
        }
    }
}

/// Where a DIP package lands on the board.
#[derive(Clone, Debug, PartialEq)]
pub struct Footprint {
    /// Hole of each pin; index 0 is pin 1.
    pub pins: Vec<Hole>,
    /// Holes under the body, between its two rows of pins (only wide
    /// packages cover any).
    pub covered: Vec<Hole>,
}

/// The row that faces `row` across the centre channel, `width` hole pitches
/// away, if there is a row of holes there.
fn facing_row(row: u8, width: u8) -> Option<u8> {
    let lower = row >= 5;
    let y = row_y(row);
    let other = if lower {
        y - width as i32
    } else {
        y + width as i32
    };
    y_row(other).filter(|other| (*other >= 5) != lower)
}

/// Where pin 1 of a package `width` pitches wide can go, as a refusal says
/// it: the rows of the lower block from which the package reaches a row of
/// the upper one, and those of the upper block, where it is turned around.
fn where_pin_1_goes(width: u8) -> String {
    let rows = |lower: bool| {
        let rows: Vec<String> = (0..10)
            .filter(|row| (*row >= 5) == lower && facing_row(*row, width).is_some())
            .map(|row| ROW_LETTERS[row as usize].to_string())
            .collect();
        match rows.split_last() {
            Some((last, rest)) if !rest.is_empty() => format!("{} or {last}", rest.join(", ")),
            _ => rows.concat(),
        }
    };
    match (rows(true), rows(false)) {
        (lower, upper) if lower.is_empty() || upper.is_empty() => String::new(),
        (lower, upper) => {
            format!(" (put pin 1 in row {lower}, or in row {upper} to turn it around)")
        }
    }
}

/// Work out the footprint of a DIP whose pin 1 sits in `pin1`.
///
/// `width` is the row spacing in hole pitches (3 for a 0.3" package, 6 for a
/// 0.6" one). The package must straddle the centre channel. With pin 1 in the
/// lower block (F–J) the notch points left and pins count rightwards; with
/// pin 1 in the upper block the chip is turned 180° and pins count leftwards.
pub fn dip_footprint(
    board: BoardKind,
    pin1: Hole,
    pin_count: usize,
    width: u8,
) -> Result<Footprint> {
    two_row_footprint(board, pin1, pin_count, width, None)
}

/// [`dip_footprint`] for something that stands on two rows of pins as a DIP
/// does and is not one: a board 1.0" wide, say. `what` is how a refusal
/// calls it (`"an ESP32"`).
pub fn board_footprint(
    board: BoardKind,
    pin1: Hole,
    pin_count: usize,
    width: u8,
    what: &str,
) -> Result<Footprint> {
    two_row_footprint(board, pin1, pin_count, width, Some(what))
}

/// Where two rows of pins land, and why they do not: in the words for a
/// DIP, or for what is `named`.
fn two_row_footprint(
    board: BoardKind,
    pin1: Hole,
    pin_count: usize,
    width: u8,
    named: Option<&str>,
) -> Result<Footprint> {
    let Hole::Term { row, col } = board.check(pin1)? else {
        match named {
            None => bail!(
                "bad_placement",
                "a DIP chip cannot sit on a power rail (pin 1 at {pin1})"
            ),
            Some(what) => bail!(
                "bad_placement",
                "{what} cannot sit on a power rail (pin 1 at {pin1})"
            ),
        }
    };
    let per_side = (pin_count / 2) as i32;
    let lower = row >= 5;
    let y1 = row_y(row);
    let row2 = match (facing_row(row, width), named) {
        (Some(other), _) => other,
        (None, None) => bail!(
            "bad_placement",
            "a DIP with pin 1 at {pin1} would not straddle the centre channel{}",
            if width == 3 {
                " (put pin 1 in row F, or in row E to turn the chip around)"
            } else {
                ""
            }
        ),
        // It may well straddle the channel, and still have its other row
        // of pins where there are no holes.
        (None, Some(what)) => bail!(
            "bad_placement",
            "{what} with pin 1 at {pin1} does not fit across the board: its two rows of pins \
             are {width} holes apart{}",
            where_pin_1_goes(width)
        ),
    };
    let y2 = row_y(row2);
    let dir: i32 = if lower { 1 } else { -1 };
    let x1 = col as i32 - 1;
    let x_last = x1 + dir * (per_side - 1);
    if x_last < 0 || x_last >= board.cols() as i32 {
        match named {
            None => bail!(
                "bad_placement",
                "a {pin_count}-pin DIP with pin 1 at {pin1} runs off the board"
            ),
            Some(what) => bail!(
                "bad_placement",
                "{what} with pin 1 at {pin1} runs off the board: it is {per_side} holes long"
            ),
        }
    }
    let column = |x: i32| (x + 1) as u16;

    let mut pins = Vec::with_capacity(pin_count);
    for i in 0..per_side {
        pins.push(Hole::Term {
            row,
            col: column(x1 + dir * i),
        });
    }
    for i in 0..per_side {
        pins.push(Hole::Term {
            row: row2,
            col: column(x_last - dir * i),
        });
    }

    let mut covered = Vec::new();
    for y in (y1.min(y2) + 1)..y1.max(y2) {
        if let Some(under) = y_row(y) {
            for i in 0..per_side {
                covered.push(Hole::Term {
                    row: under,
                    col: column(x1 + dir * i),
                });
            }
        }
    }
    Ok(Footprint { pins, covered })
}

/// The antenna of a board that stands on two rows of pins: it reaches out
/// beyond the end of the board where pin 1 is, in the middle of the board's
/// width. In hundredths of a millimetre.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Antenna {
    /// How far it reaches beyond the end of the board.
    pub reach: u32,
    pub width: u32,
}

/// From one hole to the next, in hundredths of a millimetre.
const PITCH: u32 = 254;
/// How wide the opening of a hole is, in hundredths of a millimetre.
const OPENING: u32 = 100;

/// The holes under the `antenna` of a board that stands on `pins`, which
/// count round it as a DIP's do. The board ends half a pitch beyond pin 1.
///
/// A hole that the antenna is over only a part of is under it as well.
pub fn antenna_holes(board: BoardKind, pins: &[Hole], antenna: Antenna) -> Vec<Hole> {
    let [first, second, .., last] = pins else {
        return Vec::new();
    };
    let pitches = |hundredths: u32| hundredths as f32 / PITCH as f32;
    let ((x1, y1), (x2, _), (_, facing)) = (first.pos(board), second.pos(board), last.pos(board));
    // From pin 1 away from the others, and across from the middle between
    // the two rows.
    let outwards = x1 - x2;
    let middle = (y1 + facing) / 2.0;
    let (tip, side) = (0.5 + pitches(antenna.reach), pitches(antenna.width) / 2.0);
    let half_a_hole = pitches(OPENING) / 2.0;
    let mut holes = board.holes();
    holes.retain(|hole| {
        let (x, y) = hole.pos(board);
        let beyond = (x - x1) * outwards;
        beyond > 0.0 && beyond - half_a_hole < tip && (y - middle).abs() - half_a_hole < side
    });
    holes
}

/// Where a single row of `pin_count` pins lands when pin 1 sits in `pin1`:
/// the holes to its right in the same row, one strip each.
pub fn header_footprint(board: BoardKind, pin1: Hole, pin_count: usize) -> Result<Vec<Hole>> {
    let Hole::Term { row, col } = board.check(pin1)? else {
        bail!(
            "bad_placement",
            "a row of pins cannot go on a power rail (pin 1 at {pin1}): every pin there would \
             be joined to the next"
        );
    };
    let last = col as usize + pin_count - 1;
    if last > board.cols() as usize {
        bail!(
            "bad_placement",
            "a row of {pin_count} pins with pin 1 at {pin1} runs off the board"
        );
    }
    Ok((0..pin_count as u16)
        .map(|i| Hole::Term { row, col: col + i })
        .collect())
}

/// Static geometry for front ends: every hole with its position and strip.
pub fn layout(board: BoardKind) -> Json {
    let holes: Vec<Json> = board
        .holes()
        .into_iter()
        .map(|hole| {
            let (x, y) = hole.pos(board);
            json!({ "id": hole.to_string(), "x": x, "y": y, "strip": hole.strip().label() })
        })
        .collect();
    let strips: Vec<Json> = board
        .strips()
        .map(|strip| {
            let members: Vec<String> = strip.holes(board).iter().map(Hole::to_string).collect();
            json!({ "id": strip.label(), "holes": members })
        })
        .collect();
    json!({
        "board": board.name(),
        "cols": board.cols(),
        "rail_holes": board.rail_holes(),
        "rows": ROW_LETTERS.iter().collect::<String>(),
        "extent": { "x_min": 0, "x_max": board.cols() - 1, "y_min": 0, "y_max": Rail::BottomMinus.y() },
        "holes": holes,
        "strips": strips,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::*;

    fn hole(text: &str) -> Hole {
        text.parse().unwrap()
    }

    #[test]
    fn hole_addresses_round_trip() {
        for board in [BoardKind::Half, BoardKind::Full] {
            let holes = board.holes();
            let expected = 10 * board.cols() as usize + 4 * board.rail_holes() as usize;
            assert_eq!(holes.len(), expected);
            for h in holes {
                assert_eq!(hole(&h.to_string()), h);
                assert!(board.contains(h));
            }
        }
        assert_eq!(BoardKind::Half.holes().len(), 400);
        assert_eq!(BoardKind::Full.holes().len(), 830);
    }

    #[test]
    fn parses_leniently_but_not_sloppily() {
        assert_eq!(hole("a5"), Hole::Term { row: 0, col: 5 });
        assert_eq!(hole(" j30 "), Hole::Term { row: 9, col: 30 });
        assert_eq!(
            hole("t+3"),
            Hole::Rail {
                rail: Rail::TopPlus,
                idx: 3
            }
        );
        assert_eq!(
            hole("B-12"),
            Hole::Rail {
                rail: Rail::BottomMinus,
                idx: 12
            }
        );
        // "B5" is row B, not the bottom rail.
        assert_eq!(hole("B5"), Hole::Term { row: 1, col: 5 });
        for bad in [
            "", "A", "A0", "K5", "5A", "A+5", "T+", "T+0", "T5x", "A5.1", "AA5",
        ] {
            assert_eq!(bad.parse::<Hole>().unwrap_err().code, "bad_hole", "{bad:?}");
        }
    }

    #[test]
    fn board_bounds() {
        assert!(BoardKind::Half.contains(hole("J30")));
        assert!(!BoardKind::Half.contains(hole("A31")));
        assert!(BoardKind::Full.contains(hole("A63")));
        assert!(!BoardKind::Half.contains(hole("T+26")));
        assert_eq!(
            BoardKind::Half.check(hole("A31")).unwrap_err().code,
            "bad_hole"
        );
    }

    #[test]
    fn strips_follow_the_metal() {
        assert_eq!(hole("A5").strip(), hole("E5").strip());
        assert_ne!(hole("E5").strip(), hole("F5").strip());
        assert_eq!(hole("F5").strip(), hole("J5").strip());
        assert_ne!(hole("A5").strip(), hole("A6").strip());
        assert_eq!(hole("T+1").strip(), hole("T+25").strip());
        assert_ne!(hole("T+1").strip(), hole("T-1").strip());
        assert_eq!(hole("C7").strip().label(), "A7:E7");
        assert_eq!(hole("H7").strip().label(), "F7:J7");
        assert_eq!(hole("B-9").strip().label(), "B-");
    }

    #[test]
    fn strip_indices_are_a_bijection() {
        for board in [BoardKind::Half, BoardKind::Full] {
            let mut seen = vec![0usize; board.strip_count()];
            for h in board.holes() {
                let index = h.strip().index(board);
                assert_eq!(Strip::from_index(index, board), h.strip());
                seen[index] += 1;
            }
            let rails = Rail::ALL.len();
            assert!(seen[..seen.len() - rails].iter().all(|&n| n == 5));
            assert!(
                seen[seen.len() - rails..]
                    .iter()
                    .all(|&n| n == board.rail_holes() as usize)
            );
        }
    }

    #[test]
    fn geometry() {
        let b = BoardKind::Half;
        assert_eq!(hole("A1").pos(b), (0.0, 3.0));
        assert_eq!(hole("E30").pos(b), (29.0, 7.0));
        assert_eq!(hole("F1").pos(b), (0.0, 10.0));
        assert_eq!(hole("J1").pos(b), (0.0, 14.0));
        // Rails: groups of five, centred over the 30 columns.
        assert_eq!(hole("T+1").pos(b), (0.5, 0.0));
        assert_eq!(hole("T+5").pos(b), (4.5, 0.0));
        assert_eq!(hole("T+6").pos(b), (6.5, 0.0));
        assert_eq!(hole("T-25").pos(b), (28.5, 1.0));
        assert_eq!(hole("B+1").pos(b), (0.5, 16.0));
        assert_eq!(hole("B-1").pos(b), (0.5, 17.0));
        assert_eq!(hole("T+1").pos(BoardKind::Full), (2.0, 0.0));
        assert_eq!(hole("T+50").pos(BoardKind::Full), (60.0, 0.0));
    }

    #[test]
    fn dip14_straddles_the_channel() {
        let fp = dip_footprint(BoardKind::Half, hole("F5"), 14, 3).unwrap();
        let names: Vec<String> = fp.pins.iter().map(Hole::to_string).collect();
        assert_eq!(
            names,
            [
                "F5", "F6", "F7", "F8", "F9", "F10", "F11", "E11", "E10", "E9", "E8", "E7", "E6",
                "E5"
            ]
        );
        assert!(fp.covered.is_empty());
    }

    #[test]
    fn dip_can_be_turned_around() {
        let fp = dip_footprint(BoardKind::Half, hole("E11"), 14, 3).unwrap();
        let names: Vec<String> = fp.pins.iter().map(Hole::to_string).collect();
        assert_eq!(
            names,
            [
                "E11", "E10", "E9", "E8", "E7", "E6", "E5", "F5", "F6", "F7", "F8", "F9", "F10",
                "F11"
            ]
        );
    }

    #[test]
    fn wide_dip_covers_the_holes_under_it() {
        // 0.6" package with pin 1 in row H: the other row is D.
        let fp = dip_footprint(BoardKind::Half, hole("H3"), 8, 6).unwrap();
        let names: Vec<String> = fp.pins.iter().map(Hole::to_string).collect();
        assert_eq!(names, ["H3", "H4", "H5", "H6", "D6", "D5", "D4", "D3"]);
        let covered: Vec<String> = fp.covered.iter().map(Hole::to_string).collect();
        assert_eq!(
            covered,
            [
                "E3", "E4", "E5", "E6", "F3", "F4", "F5", "F6", "G3", "G4", "G5", "G6"
            ]
        );
    }

    #[test]
    fn a_wide_dip_turned_around_in_its_place_covers_the_same_holes() {
        // Pin 1 is then at the other end of the other row: D6, not H3.
        let [one_way, turned] = ["H3", "D6"].map(|pin1| {
            let fp = dip_footprint(BoardKind::Half, hole(pin1), 8, 6).unwrap();
            [fp.pins, fp.covered].map(|holes| {
                let mut names: Vec<String> = holes.iter().map(Hole::to_string).collect();
                names.sort();
                names
            })
        });
        assert_eq!(turned, one_way);
    }

    #[test]
    fn dip_placement_errors() {
        let b = BoardKind::Half;
        // Not straddling the channel.
        assert_eq!(
            dip_footprint(b, hole("A5"), 14, 3).unwrap_err().code,
            "bad_placement"
        );
        assert_eq!(
            dip_footprint(b, hole("G5"), 14, 3).unwrap_err().code,
            "bad_placement"
        );
        // Off the right edge, and off the left edge when turned around.
        assert_eq!(
            dip_footprint(b, hole("F25"), 14, 3).unwrap_err().code,
            "bad_placement"
        );
        assert_eq!(
            dip_footprint(b, hole("E6"), 14, 3).unwrap_err().code,
            "bad_placement"
        );
        assert!(dip_footprint(b, hole("F24"), 14, 3).is_ok());
        assert!(dip_footprint(b, hole("E7"), 14, 3).is_ok());
        // Rails and off-board holes.
        assert_eq!(
            dip_footprint(b, hole("T+1"), 14, 3).unwrap_err().code,
            "bad_placement"
        );
        assert_eq!(
            dip_footprint(b, hole("F40"), 14, 3).unwrap_err().code,
            "bad_hole"
        );
    }

    #[test]
    fn a_dip_goes_in_every_row_from_which_it_reaches_across_the_channel() {
        // Rows E and F are 0.3" apart and all others 0.1": a narrow package fits
        // only there, and a wide one always covers three rows of holes. What is
        // 1.0" wide reaches from the two outer rows of a block to the two outer
        // rows of the other, and covers seven.
        for (width, expected) in [
            (3, vec!["E to F", "F to E"]),
            (
                6,
                vec![
                    "B to F over CDE",
                    "C to G over DEF",
                    "D to H over EFG",
                    "E to I over FGH",
                    "F to B over CDE",
                    "G to C over DEF",
                    "H to D over EFG",
                    "I to E over FGH",
                ],
            ),
            (
                10,
                vec![
                    "A to I over BCDEFGH",
                    "B to J over CDEFGHI",
                    "I to A over BCDEFGH",
                    "J to B over CDEFGHI",
                ],
            ),
        ] {
            let rows = |holes: &[Hole]| {
                let letters = holes.iter().map(|hole| hole.to_string().remove(0));
                String::from_iter(BTreeSet::from_iter(letters))
            };
            let mut places = Vec::new();
            for row in ROW_LETTERS {
                let pin1 = hole(&format!("{row}10"));
                let Ok(fp) = dip_footprint(BoardKind::Half, pin1, 8, width) else {
                    continue;
                };
                let mut place = format!("{row} to {}", rows(&fp.pins[4..]));
                if !fp.covered.is_empty() {
                    place += &format!(" over {}", rows(&fp.covered));
                }
                places.push(place);
            }
            assert_eq!(places, expected, "for a package {width} tenths wide");
        }
    }

    #[test]
    fn a_refusal_names_the_hole_as_the_board_does() {
        let told = |refusal: Error, code: &str, name: &str| {
            assert_eq!(refusal.code, code, "{name}: {}", refusal.message);
            assert!(
                refusal.message.contains(name),
                "{name}: {}",
                refusal.message
            );
        };
        // Holes that are not there, whatever was to go into them.
        for (board, names) in [
            (BoardKind::Half, ["A31", "J63", "T+26", "B-50"]),
            (BoardKind::Full, ["A64", "J99", "T+51", "B-51"]),
        ] {
            for name in names {
                let hole = hole(name);
                told(board.check(hole).unwrap_err(), "bad_hole", name);
                let dip = dip_footprint(board, hole, 14, 3);
                told(dip.unwrap_err(), "bad_hole", name);
                let header = header_footprint(board, hole, 3);
                told(header.unwrap_err(), "bad_hole", name);
            }
        }
        // Holes that are there, but in which a chip or a row of pins cannot go:
        // on a rail, not across the channel, too near the end of the board.
        for name in ["T+7", "B-1", "C5", "G5", "F25", "E6"] {
            let refusal = dip_footprint(BoardKind::Half, hole(name), 14, 3).unwrap_err();
            told(refusal, "bad_placement", name);
        }
        for name in ["T-7", "B+25", "A29", "J30"] {
            let refusal = header_footprint(BoardKind::Half, hole(name), 3).unwrap_err();
            told(refusal, "bad_placement", name);
        }
    }

    #[test]
    fn a_board_on_two_rows_of_pins_lands_as_a_dip_does_and_is_refused_as_what_it_is() {
        // Nineteen pins a row, and the rows 1.0" apart.
        let place = |board, pin1: &str| board_footprint(board, hole(pin1), 38, 10, "an ESP32");
        for pin1 in ["I3", "J12", "A21", "B30"] {
            assert_eq!(
                place(BoardKind::Half, pin1),
                dip_footprint(BoardKind::Half, hole(pin1), 38, 10),
                "pin 1 at {pin1}"
            );
        }
        // With pin 1 in the lower block the pins count to the right, and back
        // along the other row; in the upper block it is turned around.
        let fp = place(BoardKind::Half, "I3").unwrap();
        assert_eq!(
            [fp.pins[0], fp.pins[18], fp.pins[19], fp.pins[37]],
            ["I3", "I21", "A21", "A3"].map(hole)
        );
        assert_eq!(fp.covered.len(), 7 * 19);
        let fp = place(BoardKind::Half, "B30").unwrap();
        assert_eq!(
            [fp.pins[0], fp.pins[18], fp.pins[19], fp.pins[37]],
            ["B30", "B12", "J12", "J30"].map(hole)
        );

        // It needs nineteen columns, counted from pin 1 in the direction of
        // its row.
        for (board, pin1, fits) in [
            (BoardKind::Half, "I12", true),
            (BoardKind::Half, "I13", false),
            (BoardKind::Half, "A19", true),
            (BoardKind::Half, "A18", false),
            (BoardKind::Full, "J45", true),
            (BoardKind::Full, "J46", false),
            (BoardKind::Full, "B19", true),
            (BoardKind::Full, "B18", false),
        ] {
            let placed = place(board, pin1);
            assert_eq!(placed.is_ok(), fits, "pin 1 at {pin1}");
            if let Err(refusal) = placed {
                assert_eq!(refusal.code, "bad_placement");
                assert_eq!(
                    refusal.message,
                    format!(
                        "an ESP32 with pin 1 at {pin1} runs off the board: it is 19 holes long"
                    )
                );
            }
        }
        // From any other row its second row of pins would be on a rail, or
        // between the rails and the holes: the refusal says where it does go.
        for row in ["C", "D", "E", "F", "G", "H"] {
            let refusal = place(BoardKind::Half, &format!("{row}10")).unwrap_err();
            assert_eq!(refusal.code, "bad_placement", "row {row}");
            assert_eq!(
                refusal.message,
                format!(
                    "an ESP32 with pin 1 at {row}10 does not fit across the board: its two rows \
                     of pins are 10 holes apart (put pin 1 in row I or J, or in row A or B to \
                     turn it around)"
                )
            );
        }
        let refusal = place(BoardKind::Half, "T-4").unwrap_err();
        assert_eq!(refusal.code, "bad_placement");
        assert_eq!(
            refusal.message,
            "an ESP32 cannot sit on a power rail (pin 1 at T-4)"
        );
        assert_eq!(place(BoardKind::Half, "I31").unwrap_err().code, "bad_hole");

        // A chip is still refused as a chip.
        let refusal = dip_footprint(BoardKind::Half, hole("G10"), 38, 10).unwrap_err();
        assert_eq!(
            refusal.message,
            "a DIP with pin 1 at G10 would not straddle the centre channel"
        );
    }

    #[test]
    fn an_antenna_is_over_the_holes_beyond_pin_1_that_it_reaches_any_part_of() {
        // The rows and columns of the holes under an antenna `reach` beyond
        // the board and `width` across, for pin 1 of 38 in `pin1`.
        let under = |board, pin1: &str, (reach, width): (u32, u32)| {
            let pins = board_footprint(board, hole(pin1), 38, 10, "an ESP32").unwrap();
            let holes = antenna_holes(board, &pins.pins, Antenna { reach, width });
            let (mut rows, mut columns) = (BTreeSet::new(), BTreeSet::new());
            for hole in &holes {
                let Hole::Term { row, col } = *hole else {
                    panic!("{pin1}: {hole} is on a rail");
                };
                rows.insert(ROW_LETTERS[row as usize]);
                columns.insert(col);
            }
            // All of them, and each of them once.
            assert_eq!(holes.len(), rows.len() * columns.len(), "{pin1}");
            assert!(holes.iter().all(|hole| board.contains(*hole)), "{pin1}");
            let distinct: BTreeSet<&Hole> = holes.iter().collect();
            assert_eq!(distinct.len(), holes.len(), "{pin1}");
            (
                rows.into_iter().collect::<String>(),
                columns.into_iter().collect::<Vec<u16>>(),
            )
        };
        let found = |rows: &str, columns: &[u16]| (rows.to_string(), columns.to_vec());

        // The antenna of an ESP32-DevKitC: 6.04 mm beyond the board, which
        // is 7.31 mm from pin 1, so that it is over the edge of the holes
        // 7.62 mm away; and 9 mm to either side of the middle, where the
        // third row is 7.62 mm away and the fourth 10.16 mm.
        let esp32 = (604, 1800);
        for (board, pin1, rows, columns) in [
            // Pins in rows I and A, then in J and B: to the left of pin 1.
            (BoardKind::Half, "I4", "CDEFG", &[1, 2, 3][..]),
            (BoardKind::Half, "J12", "DEFGH", &[9, 10, 11]),
            // Turned round, to the right of it.
            (BoardKind::Half, "A21", "CDEFG", &[22, 23, 24]),
            (BoardKind::Full, "B60", "DEFGH", &[61, 62, 63]),
            // As much of it as there are holes under.
            (BoardKind::Half, "I3", "CDEFG", &[1, 2]),
            (BoardKind::Half, "J2", "DEFGH", &[1]),
            (BoardKind::Half, "I1", "", &[]),
            (BoardKind::Half, "A28", "CDEFG", &[29, 30]),
            (BoardKind::Half, "B30", "", &[]),
            (BoardKind::Full, "A62", "CDEFG", &[63]),
        ] {
            assert_eq!(under(board, pin1, esp32), found(rows, columns), "{pin1}");
        }

        // A hole is 1 mm across, and any part of that counts: from 7.12 mm
        // on for the third one, along the board and across it.
        let at_i9 = |antenna| under(BoardKind::Half, "I9", antenna);
        assert_eq!(at_i9((584, 1422)), found("DEF", &[7, 8]));
        assert_eq!(at_i9((587, 1422)), found("DEF", &[6, 7, 8]));
        assert_eq!(at_i9((584, 1426)), found("CDEFG", &[7, 8]));
        assert_eq!(at_i9((587, 1426)), found("CDEFG", &[6, 7, 8]));
    }

    #[test]
    fn a_layout_has_everything_that_a_board_is_drawn_from() {
        for (board, name, cols, rail_holes) in [
            (BoardKind::Half, "half", 30, 25),
            (BoardKind::Full, "full", 63, 50),
        ] {
            let mut layout = layout(board);
            // Ten holes in every column, and four rails.
            let holes = layout["holes"].as_array().unwrap();
            assert_eq!(holes.len(), 10 * cols + 4 * rail_holes);
            let mut members: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
            for entry in holes {
                let id = entry["id"].as_str().unwrap();
                let (x, y) = hole(id).pos(board);
                let strip = hole(id).strip().label();
                assert_eq!(*entry, json!({"id": id, "x": x, "y": y, "strip": strip}));
                members.entry(strip).or_default().insert(id.to_string());
            }
            // A strip lists the holes that are on it.
            for strip in layout["strips"].as_array().unwrap() {
                let id = strip["id"].as_str().unwrap();
                let listed = serde_json::from_value(strip["holes"].clone()).unwrap();
                assert_eq!(members.remove(id), Some(listed), "{id}");
            }
            assert!(members.is_empty(), "no such strips: {members:?}");

            // Around all of it are the first and the last column, and the rails
            // at the top and the bottom.
            layout
                .as_object_mut()
                .unwrap()
                .retain(|key, _| key != "holes" && key != "strips");
            let expected = json!({
                "board": name,
                "cols": cols,
                "rail_holes": rail_holes,
                "rows": "ABCDEFGHIJ",
                "extent": {"x_min": 0, "x_max": cols - 1, "y_min": 0, "y_max": 17},
            });
            assert_eq!(layout, expected);
        }
    }

    #[test]
    fn layout_lists_every_hole_once() {
        let layout = layout(BoardKind::Half);
        assert_eq!(layout["holes"].as_array().unwrap().len(), 400);
        assert_eq!(layout["strips"].as_array().unwrap().len(), 64);
        assert_eq!(layout["holes"][0]["id"], "T+1");
        assert_eq!(layout["holes"][0]["x"], 0.5);
        assert_eq!(layout["holes"][0]["strip"], "T+");
    }
}
