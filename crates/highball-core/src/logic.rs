//! Logic values with drive strength.
//!
//! The engine is digital, but a breadboard is full of resistors, buttons and
//! open-drain outputs, so a bare 0/1 is not enough. Every net carries a
//! [`Signal`]: a three-valued logic [`Value`] plus the [`Strength`] it is
//! driven with. When several sources meet on a net the strongest one wins,
//! and equally strong sources that disagree give `X`.

use serde::Serialize;

/// What an input pin reads from a net.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Value {
    Zero,
    One,
    /// Unknown: floating, contended, or derived from an unknown input.
    X,
}

impl Value {
    pub fn from_bool(b: bool) -> Value {
        if b { Value::One } else { Value::Zero }
    }

    pub fn and(self, other: Value) -> Value {
        match (self, other) {
            (Value::Zero, _) | (_, Value::Zero) => Value::Zero,
            (Value::One, Value::One) => Value::One,
            _ => Value::X,
        }
    }

    pub fn or(self, other: Value) -> Value {
        match (self, other) {
            (Value::One, _) | (_, Value::One) => Value::One,
            (Value::Zero, Value::Zero) => Value::Zero,
            _ => Value::X,
        }
    }

    pub fn xor(self, other: Value) -> Value {
        match (self, other) {
            (Value::X, _) | (_, Value::X) => Value::X,
            (a, b) => Value::from_bool(a != b),
        }
    }

    pub fn as_char(self) -> char {
        match self {
            Value::Zero => '0',
            Value::One => '1',
            Value::X => 'X',
        }
    }
}

impl std::ops::Not for Value {
    type Output = Value;

    fn not(self) -> Value {
        match self {
            Value::Zero => Value::One,
            Value::One => Value::Zero,
            Value::X => Value::X,
        }
    }
}

/// How hard a source drives a net. Ordered weakest to strongest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Strength {
    /// Nothing is driving.
    HighZ,
    /// Reached only through a resistor (pull-up, pull-down, series resistor).
    Weak,
    /// A push-pull chip output or an external signal driver.
    Strong,
    /// A power supply terminal.
    Supply,
}

impl Strength {
    pub fn name(self) -> &'static str {
        match self {
            Strength::HighZ => "high_z",
            Strength::Weak => "weak",
            Strength::Strong => "strong",
            Strength::Supply => "supply",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Signal {
    pub value: Value,
    pub strength: Strength,
}

impl Signal {
    /// The undriven signal. `value` is meaningless at `HighZ`, so it is kept
    /// at `X` to make equality canonical.
    pub const Z: Signal = Signal {
        value: Value::X,
        strength: Strength::HighZ,
    };

    pub fn new(value: Value, strength: Strength) -> Signal {
        if strength == Strength::HighZ {
            Signal::Z
        } else {
            Signal { value, strength }
        }
    }

    pub fn weak(value: Value) -> Signal {
        Signal {
            value,
            strength: Strength::Weak,
        }
    }

    pub fn strong(value: Value) -> Signal {
        Signal {
            value,
            strength: Strength::Strong,
        }
    }

    pub fn supply(value: Value) -> Signal {
        Signal {
            value,
            strength: Strength::Supply,
        }
    }

    /// Combine two sources on the same net.
    pub fn resolve(self, other: Signal) -> Signal {
        use std::cmp::Ordering::*;
        match self.strength.cmp(&other.strength) {
            Greater => self,
            Less => other,
            Equal if self.strength == Strength::HighZ => Signal::Z,
            Equal if self.value == other.value => self,
            Equal => Signal {
                value: Value::X,
                strength: self.strength,
            },
        }
    }

    pub fn is_z(self) -> bool {
        self.strength == Strength::HighZ
    }

    /// What an input connected to this net reads. A floating net reads `X`.
    pub fn read(self) -> Value {
        if self.is_z() { Value::X } else { self.value }
    }

    pub fn is_high(self) -> bool {
        !self.is_z() && self.value == Value::One
    }

    pub fn is_low(self) -> bool {
        !self.is_z() && self.value == Value::Zero
    }

    /// `'0'`, `'1'`, `'X'` or `'Z'`, ignoring strength.
    pub fn level(self) -> char {
        if self.is_z() {
            'Z'
        } else {
            self.value.as_char()
        }
    }

    /// IEEE 1164 style code: like [`Signal::level`], but weakly driven nets
    /// read `'L'`, `'H'` and `'W'`.
    pub fn code(self) -> char {
        match (self.strength, self.value) {
            (Strength::HighZ, _) => 'Z',
            (Strength::Weak, Value::Zero) => 'L',
            (Strength::Weak, Value::One) => 'H',
            (Strength::Weak, Value::X) => 'W',
            (_, v) => v.as_char(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Value::*;

    #[test]
    fn three_valued_logic() {
        assert_eq!(Zero.and(X), Zero);
        assert_eq!(One.and(X), X);
        assert_eq!(One.or(X), One);
        assert_eq!(Zero.or(X), X);
        assert_eq!(One.xor(X), X);
        assert_eq!(One.xor(Zero), One);
        assert_eq!(!X, X);
        assert_eq!(!One, Zero);
    }

    #[test]
    fn an_unknown_operand_matters_only_if_it_could_change_the_result() {
        // A row for each left operand, with a result for each right one: both
        // go through 0, 1 and X.
        let table = |operation: fn(Value, Value) -> Value| {
            [Zero, One, X].map(|a| {
                let row = [Zero, One, X].map(|b| operation(a, b).as_char());
                row.iter().collect::<String>()
            })
        };
        assert_eq!(table(Value::and), ["000", "01X", "0XX"], "and");
        assert_eq!(table(Value::or), ["01X", "111", "X1X"], "or");
        assert_eq!(table(Value::xor), ["01X", "10X", "XXX"], "xor");
    }

    #[test]
    fn an_undriven_signal_has_no_value_of_its_own() {
        // So any two nets that nothing drives compare equal.
        for value in [Zero, One, X] {
            assert_eq!(Signal::new(value, Strength::HighZ), Signal::Z);
            assert_eq!(Signal::new(value, Strength::Weak), Signal::weak(value));
        }
    }

    #[test]
    fn strongest_source_wins() {
        let pull_down = Signal::weak(Zero);
        let output = Signal::strong(One);
        assert_eq!(pull_down.resolve(output), output);
        assert_eq!(output.resolve(Signal::supply(Zero)), Signal::supply(Zero));
        assert_eq!(Signal::Z.resolve(pull_down), pull_down);
        assert_eq!(Signal::Z.resolve(Signal::Z), Signal::Z);
    }

    #[test]
    fn equal_strength_disagreement_is_unknown() {
        let fight = Signal::strong(One).resolve(Signal::strong(Zero));
        assert_eq!(fight, Signal::strong(X));
        assert_eq!(fight.level(), 'X');
        // An X at some strength still loses to anything stronger.
        assert_eq!(
            Signal::weak(X).resolve(Signal::strong(One)),
            Signal::strong(One)
        );
    }

    #[test]
    fn resolve_is_order_independent() {
        let all = [
            Signal::Z,
            Signal::weak(Zero),
            Signal::weak(One),
            Signal::strong(Zero),
            Signal::strong(One),
            Signal::strong(X),
            Signal::supply(One),
        ];
        for a in all {
            for b in all {
                assert_eq!(a.resolve(b), b.resolve(a));
                for c in all {
                    assert_eq!(a.resolve(b).resolve(c), a.resolve(b.resolve(c)));
                }
            }
        }
    }

    #[test]
    fn codes() {
        assert_eq!(Signal::Z.code(), 'Z');
        assert_eq!(Signal::weak(One).code(), 'H');
        assert_eq!(Signal::weak(Zero).code(), 'L');
        assert_eq!(Signal::strong(One).code(), '1');
        assert_eq!(Signal::weak(One).level(), '1');
        assert_eq!(Signal::Z.read(), X);
    }
}
