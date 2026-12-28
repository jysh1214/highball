//! Footprints: the copper and outline each kind of part needs on a circuit
//! board.
//!
//! Every part is through-hole and sits on a 0.1" lattice, as the parts
//! themselves do. Lengths here are in grid cells of 0.05" (1.27 mm), so pads
//! always land on even coordinates. That leaves every odd row and column of
//! the grid free for tracks to pass between pads, whatever is placed where.
//!
//! A footprint is described unturned, with pad 1 at the origin where that is
//! the convention; a placement turns it in quarter turns.

/// One grid cell, in millimetres (0.05").
pub const CELL_MM: f64 = 1.27;

/// A rectangle on the grid, by its edges (`x1 > x0`, `y1 > y0`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl Rect {
    pub fn new(x0: i32, y0: i32, x1: i32, y1: i32) -> Rect {
        Rect {
            x0: x0.min(x1),
            y0: y0.min(y1),
            x1: x0.max(x1),
            y1: y0.max(y1),
        }
    }

    /// Whether the two share any area. Touching edges do not count: two
    /// resistors may lie 0.1" apart.
    pub fn overlaps(&self, other: &Rect) -> bool {
        self.x0 < other.x1 && other.x0 < self.x1 && self.y0 < other.y1 && other.y0 < self.y1
    }

    pub fn shifted(&self, dx: i32, dy: i32) -> Rect {
        Rect {
            x0: self.x0 + dx,
            y0: self.y0 + dy,
            x1: self.x1 + dx,
            y1: self.y1 + dy,
        }
    }

    pub fn grown(&self, by: i32) -> Rect {
        Rect {
            x0: self.x0 - by,
            y0: self.y0 - by,
            x1: self.x1 + by,
            y1: self.y1 + by,
        }
    }

    pub fn turned(&self, turns: u8) -> Rect {
        let (ax, ay) = turn((self.x0, self.y0), turns);
        let (bx, by) = turn((self.x1, self.y1), turns);
        Rect::new(ax, ay, bx, by)
    }
}

/// Turn a point about the origin by `turns` quarter turns, clockwise as seen
/// on screen (y points down).
pub fn turn((x, y): (i32, i32), turns: u8) -> (i32, i32) {
    match turns % 4 {
        0 => (x, y),
        1 => (-y, x),
        2 => (-x, -y),
        _ => (y, -x),
    }
}

/// The same, for a point that is not on the grid.
pub fn turn_f((x, y): (f64, f64), turns: u8) -> (f64, f64) {
    match turns % 4 {
        0 => (x, y),
        1 => (-y, x),
        2 => (-x, -y),
        _ => (y, -x),
    }
}

/// Diameter and drill of a pad, in millimetres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PadSize {
    pub diameter: f64,
    pub drill: f64,
}

/// The pad of a chip leg, a resistor lead and the like.
pub const PAD: PadSize = PadSize {
    diameter: 1.6,
    drill: 0.8,
};
/// The larger pad of a screw terminal.
pub const LARGE_PAD: PadSize = PadSize {
    diameter: 2.4,
    drill: 1.2,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Footprint {
    /// A DIP package: `pins` legs in two rows, `width` tenths of an inch
    /// apart. Unturned, pin 1 is top left and the pins count down the left
    /// row and back up the right one.
    Dip { pins: usize, width: u8 },
    /// A one-digit 0.56" seven-segment display, upright: pins 1 to 5 along
    /// the bottom from the left, 6 to 10 along the top from the right.
    Display,
    /// An axial resistor lying flat, its leads 0.4" apart.
    Resistor,
    /// A 5 mm LED. Pad 1 is the anode.
    Led,
    /// A 6 mm push button or switch with two legs 0.2" apart.
    Switch,
    /// A two-way screw terminal for the supply, 0.2" pitch. Pad 1 is +.
    Terminal,
    /// A single row of `pins` header pins, 0.1" apart: where something that
    /// is not on the board plugs in.
    Header { pins: usize },
    /// A header of two rows, `pins` in all, 0.1" apart either way. Pins
    /// count across the rows: 1 and 2 face each other.
    Header2 { pins: usize },
}

impl Footprint {
    pub fn name(&self) -> String {
        match self {
            Footprint::Dip { pins, width: 3 } => format!("DIP-{pins}"),
            Footprint::Dip { pins, .. } => format!("DIP-{pins}W"),
            Footprint::Display => "7SEG-0.56in".to_string(),
            Footprint::Resistor => "R-axial-10.16mm".to_string(),
            Footprint::Led => "LED-5mm".to_string(),
            Footprint::Switch => "SW-6mm".to_string(),
            Footprint::Terminal => "terminal-2x5.08mm".to_string(),
            Footprint::Header { pins } => format!("header-1x{pins}"),
            Footprint::Header2 { pins } => format!("header-2x{}", pins / 2),
        }
    }

    /// Pad positions, pad 1 first.
    pub fn pads(&self) -> Vec<(i32, i32)> {
        match *self {
            Footprint::Dip { pins, width } => {
                let per_side = (pins / 2) as i32;
                let across = 2 * width as i32;
                let left = (0..per_side).map(|i| (0, 2 * i));
                let right = (0..per_side).map(|i| (across, 2 * (per_side - 1 - i)));
                left.chain(right).collect()
            }
            Footprint::Display => {
                let bottom = (0..5).map(|i| (2 * i, 12));
                let top = (0..5).map(|i| (2 * (4 - i), 0));
                bottom.chain(top).collect()
            }
            Footprint::Resistor => vec![(0, 0), (8, 0)],
            Footprint::Led => vec![(0, 0), (2, 0)],
            Footprint::Switch | Footprint::Terminal => vec![(0, 0), (4, 0)],
            Footprint::Header { pins } => (0..pins as i32).map(|i| (2 * i, 0)).collect(),
            Footprint::Header2 { pins } => (0..pins as i32)
                .map(|i| (2 * (i / 2), 2 * (i % 2)))
                .collect(),
        }
    }

    pub fn pad_size(&self) -> PadSize {
        match self {
            Footprint::Terminal => LARGE_PAD,
            _ => PAD,
        }
    }

    /// The room the part needs: nothing else is placed inside it.
    pub fn courtyard(&self) -> Rect {
        match *self {
            Footprint::Dip { pins, width } => {
                let last = 2 * (pins as i32 / 2 - 1);
                Rect::new(-1, -2, 2 * width as i32 + 1, last + 2)
            }
            Footprint::Display => Rect::new(-2, -2, 10, 14),
            Footprint::Resistor => Rect::new(-1, -1, 9, 1),
            Footprint::Led => Rect::new(-2, -3, 4, 3),
            Footprint::Switch => Rect::new(-1, -3, 5, 3),
            Footprint::Terminal => Rect::new(-3, -4, 7, 4),
            Footprint::Header { pins } => Rect::new(-1, -1, 2 * pins as i32 - 1, 1),
            Footprint::Header2 { pins } => Rect::new(-1, -1, pins as i32 - 1, 3),
        }
    }

    /// The outline of the body, as drawn on the silk-screen: `[x0, y0, x1,
    /// y1]`, in cells but not necessarily on the grid. For an LED it is the
    /// box around the round case.
    pub fn body(&self) -> [f64; 4] {
        match *self {
            Footprint::Dip { pins, width } => {
                let last = 2.0 * (pins as f64 / 2.0 - 1.0);
                [1.0, -1.0, 2.0 * width as f64 - 1.0, last + 1.0]
            }
            Footprint::Display => [-1.0, -1.5, 9.0, 13.5],
            Footprint::Resistor => [1.5, -0.9, 6.5, 0.9],
            Footprint::Led => [-1.3, -2.3, 3.3, 2.3],
            Footprint::Switch => [-0.4, -2.4, 4.4, 2.4],
            Footprint::Terminal => [-2.0, -3.0, 6.0, 3.0],
            Footprint::Header { pins } => [-1.0, -1.0, 2.0 * pins as f64 - 1.0, 1.0],
            Footprint::Header2 { pins } => [-1.0, -1.0, pins as f64 - 1.0, 3.0],
        }
    }

    /// The quarter turns the part may be placed at. A display has to stay
    /// upright to be read.
    pub fn turns(&self) -> &'static [u8] {
        match self {
            Footprint::Display => &[0],
            _ => &[0, 1, 2, 3],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Footprint; 10] = [
        Footprint::Dip { pins: 8, width: 3 },
        Footprint::Dip { pins: 14, width: 3 },
        Footprint::Dip { pins: 28, width: 6 },
        Footprint::Display,
        Footprint::Resistor,
        Footprint::Led,
        Footprint::Switch,
        Footprint::Terminal,
        Footprint::Header { pins: 3 },
        Footprint::Header2 { pins: 40 },
    ];

    #[test]
    fn a_dip_counts_down_one_side_and_up_the_other() {
        let pads = Footprint::Dip { pins: 14, width: 3 }.pads();
        assert_eq!(pads.len(), 14);
        assert_eq!(pads[0], (0, 0));
        assert_eq!(pads[6], (0, 12));
        assert_eq!(pads[7], (6, 12));
        assert_eq!(pads[13], (6, 0));
        assert_eq!(Footprint::Dip { pins: 14, width: 3 }.name(), "DIP-14");
        assert_eq!(Footprint::Dip { pins: 28, width: 6 }.name(), "DIP-28W");
    }

    #[test]
    fn a_display_has_pin_1_bottom_left_and_pin_10_top_left() {
        let pads = Footprint::Display.pads();
        assert_eq!(pads.len(), 10);
        assert_eq!(pads[0], (0, 12));
        assert_eq!(pads[4], (8, 12));
        assert_eq!(pads[5], (8, 0));
        assert_eq!(pads[9], (0, 0));
    }

    #[test]
    fn a_two_row_header_counts_across_its_rows() {
        // As on a Raspberry Pi: 1 and 2 face each other, 3 and 4 come next,
        // and 39 and 40 are at the far end.
        let header = Footprint::Header2 { pins: 40 };
        assert_eq!(header.name(), "header-2x20");
        let pads = header.pads();
        assert_eq!(pads.len(), 40);
        let (one, two) = (pads[0], pads[1]);
        assert_eq!((two.0 - one.0, (two.1 - one.1).abs()), (0, 2));
        for (index, &pad) in pads.iter().enumerate() {
            let row = if index % 2 == 0 { one } else { two };
            let along = 2 * (index as i32 / 2);
            assert_eq!(pad, (row.0 + along, row.1), "pin {}", index + 1);
        }
    }

    #[test]
    fn outline_and_courtyard_are_centred_on_the_pads() {
        // These parts are all symmetrical: as much of the case, and as much
        // of the room it needs, is beyond the last pin as beyond the first.
        for footprint in ALL {
            let pads = footprint.pads();
            let twice_the_middle = |along: fn(&(i32, i32)) -> i32| {
                pads.iter().map(along).min().unwrap() + pads.iter().map(along).max().unwrap()
            };
            let middle = (twice_the_middle(|pad| pad.0), twice_the_middle(|pad| pad.1));
            let yard = footprint.courtyard();
            assert_eq!(
                (yard.x0 + yard.x1, yard.y0 + yard.y1),
                middle,
                "{footprint:?}: {yard:?}"
            );
            let [x0, y0, x1, y1] = footprint.body();
            assert!(
                (x0 + x1 - middle.0 as f64).abs() < 1e-9
                    && (y0 + y1 - middle.1 as f64).abs() < 1e-9,
                "{footprint:?}: the outline {:?} is off centre",
                footprint.body()
            );
        }
    }

    #[test]
    fn pads_stay_on_the_even_lattice_and_inside_the_courtyard_at_every_turn() {
        for footprint in ALL {
            let pads = footprint.pads();
            let distinct: std::collections::BTreeSet<_> = pads.iter().collect();
            assert_eq!(distinct.len(), pads.len(), "{footprint:?}");
            for &turns in footprint.turns() {
                let yard = footprint.courtyard().turned(turns);
                for &pad in &pads {
                    let (x, y) = turn(pad, turns);
                    assert!(
                        x % 2 == 0 && y % 2 == 0,
                        "{footprint:?} pad off the lattice"
                    );
                    assert!(
                        yard.x0 < x && x < yard.x1 && yard.y0 < y && y < yard.y1,
                        "{footprint:?} turned {turns}: pad {pad:?} outside {yard:?}"
                    );
                }
                let [x0, y0, x1, y1] = footprint.body();
                let (ax, ay) = turn_f((x0, y0), turns);
                let (bx, by) = turn_f((x1, y1), turns);
                assert!(ax.min(bx) >= yard.x0 as f64 && ax.max(bx) <= yard.x1 as f64);
                assert!(ay.min(by) >= yard.y0 as f64 && ay.max(by) <= yard.y1 as f64);
            }
        }
    }

    #[test]
    fn four_quarter_turns_come_back_round() {
        let mut point = (3, -5);
        for _ in 0..4 {
            point = turn(point, 1);
        }
        assert_eq!(point, (3, -5));
        assert_eq!(
            turn((1, 0), 1),
            (0, 1),
            "clockwise on a screen where y points down"
        );
        assert_eq!(turn((2, 4), 2), turn(turn((2, 4), 1), 1));
        let yard = Rect::new(-1, -2, 7, 14).turned(1);
        assert_eq!(yard, Rect::new(-14, -1, 2, 7));
    }

    #[test]
    fn touching_courtyards_do_not_overlap() {
        let a = Rect::new(0, 0, 4, 2);
        assert!(!a.overlaps(&a.shifted(4, 0)));
        assert!(!a.overlaps(&a.shifted(0, 2)));
        assert!(a.overlaps(&a.shifted(3, 1)));
        assert!(a.overlaps(&a.grown(1).shifted(4, 0)));
    }
}
