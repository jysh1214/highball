//! Boolean expressions over pin names, evaluated in three-valued logic.
//!
//! Chip specs describe each combinational output with one of these, e.g.
//! `"!(1A & 1B)"`.
//!
//! Operators, loosest to tightest: `|` (or), `^` (xor), `&` (and), `!` or `~`
//! (not). Atoms are pin names, the constants `0` and `1`, or a parenthesised
//! expression. Pin names are made of letters, digits and `_`.

use crate::logic::Value;

#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Const(Value),
    /// Index into the chip's pin list (0-based).
    Pin(usize),
    Not(Box<Expr>),
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Xor(Box<Expr>, Box<Expr>),
}

impl Expr {
    /// Evaluate against the values read on each pin.
    pub fn eval(&self, pins: &[Value]) -> Value {
        match self {
            Expr::Const(v) => *v,
            Expr::Pin(i) => pins[*i],
            Expr::Not(a) => !a.eval(pins),
            Expr::And(a, b) => match a.eval(pins) {
                Value::Zero => Value::Zero,
                left => left.and(b.eval(pins)),
            },
            Expr::Or(a, b) => match a.eval(pins) {
                Value::One => Value::One,
                left => left.or(b.eval(pins)),
            },
            Expr::Xor(a, b) => a.eval(pins).xor(b.eval(pins)),
        }
    }

    /// Append every pin index this expression reads.
    pub fn collect_pins(&self, out: &mut Vec<usize>) {
        match self {
            Expr::Const(_) => {}
            Expr::Pin(i) => out.push(*i),
            Expr::Not(a) => a.collect_pins(out),
            Expr::And(a, b) | Expr::Or(a, b) | Expr::Xor(a, b) => {
                a.collect_pins(out);
                b.collect_pins(out);
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Not,
    And,
    Or,
    Xor,
    Open,
    Close,
    Name(String),
}

fn tokenize(src: &str) -> Result<Vec<Token>, String> {
    let mut tokens = Vec::new();
    let mut chars = src.chars().peekable();
    while let Some(&c) = chars.peek() {
        let token = match c {
            c if c.is_whitespace() => {
                chars.next();
                continue;
            }
            '!' | '~' => Token::Not,
            '&' => Token::And,
            '|' => Token::Or,
            '^' => Token::Xor,
            '(' => Token::Open,
            ')' => Token::Close,
            c if c.is_ascii_alphanumeric() || c == '_' => {
                let mut name = String::new();
                while let Some(&c) = chars.peek() {
                    if c.is_ascii_alphanumeric() || c == '_' {
                        name.push(c);
                        chars.next();
                    } else {
                        break;
                    }
                }
                tokens.push(Token::Name(name));
                continue;
            }
            other => return Err(format!("unexpected character {other:?}")),
        };
        chars.next();
        tokens.push(token);
    }
    Ok(tokens)
}

struct Parser<'a> {
    tokens: Vec<Token>,
    pos: usize,
    pin_index: &'a dyn Fn(&str) -> Option<usize>,
}

impl Parser<'_> {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn eat(&mut self, token: &Token) -> bool {
        if self.peek() == Some(token) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn or(&mut self) -> Result<Expr, String> {
        let mut left = self.xor()?;
        while self.eat(&Token::Or) {
            left = Expr::Or(Box::new(left), Box::new(self.xor()?));
        }
        Ok(left)
    }

    fn xor(&mut self) -> Result<Expr, String> {
        let mut left = self.and()?;
        while self.eat(&Token::Xor) {
            left = Expr::Xor(Box::new(left), Box::new(self.and()?));
        }
        Ok(left)
    }

    fn and(&mut self) -> Result<Expr, String> {
        let mut left = self.unary()?;
        while self.eat(&Token::And) {
            left = Expr::And(Box::new(left), Box::new(self.unary()?));
        }
        Ok(left)
    }

    fn unary(&mut self) -> Result<Expr, String> {
        if self.eat(&Token::Not) {
            return Ok(Expr::Not(Box::new(self.unary()?)));
        }
        match self.tokens.get(self.pos).cloned() {
            Some(Token::Open) => {
                self.pos += 1;
                let inner = self.or()?;
                if !self.eat(&Token::Close) {
                    return Err("missing ')'".to_string());
                }
                Ok(inner)
            }
            Some(Token::Name(name)) => {
                self.pos += 1;
                match name.as_str() {
                    "0" => Ok(Expr::Const(Value::Zero)),
                    "1" => Ok(Expr::Const(Value::One)),
                    _ => match (self.pin_index)(&name) {
                        Some(index) => Ok(Expr::Pin(index)),
                        None => Err(format!("unknown pin {name:?}")),
                    },
                }
            }
            Some(other) => Err(format!("unexpected {other:?}")),
            None => Err("unexpected end of expression".to_string()),
        }
    }
}

/// Parse `src`, resolving pin names through `pin_index`.
pub fn parse(src: &str, pin_index: &dyn Fn(&str) -> Option<usize>) -> Result<Expr, String> {
    let tokens = tokenize(src)?;
    let mut parser = Parser {
        tokens,
        pos: 0,
        pin_index,
    };
    let expr = parser.or()?;
    match parser.peek() {
        None => Ok(expr),
        Some(extra) => Err(format!("unexpected {extra:?} after the expression")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Value::*;

    fn pins(name: &str) -> Option<usize> {
        ["A", "B", "C", "1A", "OE_n"]
            .iter()
            .position(|p| *p == name)
    }

    fn eval(src: &str, values: &[Value]) -> Value {
        parse(src, &pins).unwrap().eval(values)
    }

    #[test]
    fn nand_truth_table() {
        let v = |a, b| eval("!(A & B)", &[a, b, Zero, Zero, Zero]);
        assert_eq!(v(Zero, Zero), One);
        assert_eq!(v(Zero, One), One);
        assert_eq!(v(One, Zero), One);
        assert_eq!(v(One, One), Zero);
    }

    #[test]
    fn precedence_matches_c() {
        // & binds tighter than ^, which binds tighter than |.
        let values = [One, Zero, One, Zero, Zero];
        assert_eq!(eval("A | B & C", &values), One);
        assert_eq!(eval("(A | B) & B", &values), Zero);
        assert_eq!(eval("A ^ B & C", &values), One);
        assert_eq!(eval("A ^ C | B", &values), Zero);
        assert_eq!(eval("!A | C", &values), One);
        assert_eq!(eval("~~A", &values), One);
    }

    #[test]
    fn precedence_holds_on_either_side_of_every_operator() {
        // What each one means, with the parentheses that it leaves out.
        type Meaning = fn(bool, bool, bool) -> bool;
        let cases: [(&str, Meaning); 9] = [
            ("A & B ^ C", |a, b, c| (a & b) ^ c),
            ("A ^ B & C", |a, b, c| a ^ (b & c)),
            ("A & B | C", |a, b, c| (a & b) | c),
            ("A | B & C", |a, b, c| a | (b & c)),
            ("A ^ B | C", |a, b, c| (a ^ b) | c),
            ("A | B ^ C", |a, b, c| a | (b ^ c)),
            // Any number of the same operator may stand in a row.
            ("A & B & C", |a, b, c| a & b & c),
            ("A ^ B ^ C", |a, b, c| a ^ b ^ c),
            ("A | B | C", |a, b, c| a | b | c),
        ];
        for (src, meaning) in cases {
            let expr = parse(src, &pins).unwrap_or_else(|e| panic!("{src}: {e}"));
            for n in 0..8 {
                let [a, b, c] = [1, 2, 4].map(|bit| n & bit != 0);
                let values = [a, b, c].map(Value::from_bool);
                let expected = Value::from_bool(meaning(a, b, c));
                assert_eq!(expr.eval(&values), expected, "{src} for {values:?}");
            }
        }
    }

    #[test]
    fn an_expression_may_run_over_several_lines() {
        // A long one is written as a multi-line string in the spec, and TOML
        // keeps its line breaks and indentation. They mean as little here as
        // blanks do.
        let spread = "\n    (A & !B)\r\n\t| (!A & B)\n";
        assert_eq!(
            parse(spread, &pins).unwrap(),
            parse("(A&!B)|(!A&B)", &pins).unwrap()
        );
    }

    #[test]
    fn unknown_inputs_only_matter_when_they_can() {
        assert_eq!(eval("A & B", &[Zero, X, Zero, Zero, Zero]), Zero);
        assert_eq!(eval("A & B", &[One, X, Zero, Zero, Zero]), X);
        assert_eq!(eval("A | B", &[One, X, Zero, Zero, Zero]), One);
        assert_eq!(eval("A ^ B", &[One, X, Zero, Zero, Zero]), X);
        assert_eq!(eval("!(A & B)", &[Zero, X, Zero, Zero, Zero]), One);
    }

    #[test]
    fn names_may_start_with_a_digit_and_constants_work() {
        assert_eq!(eval("1A & !OE_n", &[Zero, Zero, Zero, One, Zero]), One);
        assert_eq!(eval("1 & 1A", &[Zero, Zero, Zero, One, Zero]), One);
        assert_eq!(eval("0 | 1A", &[Zero, Zero, Zero, Zero, Zero]), Zero);
    }

    #[test]
    fn collects_pins() {
        let mut used = Vec::new();
        parse("A & (C | !A)", &pins)
            .unwrap()
            .collect_pins(&mut used);
        assert_eq!(used, vec![0, 2, 0]);
    }

    #[test]
    fn a_row_of_symbols_is_accepted_only_if_all_of_it_is_one_expression() {
        // `!A`, `(A)` and `A & A` can stand wherever `A` can. So a row of
        // symbols is an expression exactly if writing `A` for each of them,
        // over and over, comes down to a single `A`.
        let is_expression = |row: &str| {
            let mut rest = row.to_string();
            loop {
                let before = rest.len();
                for part in ["!A", "(A)", "A&A", "A^A", "A|A"] {
                    rest = rest.replace(part, "A");
                }
                if rest.len() == before {
                    return rest == "A";
                }
            }
        };
        // Every row of one to five symbols.
        let mut rows = vec![String::new()];
        for _ in 0..5 {
            rows = rows
                .iter()
                .flat_map(|row| {
                    "A!&^|()"
                        .chars()
                        .map(move |symbol| format!("{row}{symbol}"))
                })
                .collect();
            for row in &rows {
                let accepted = parse(row, &pins).is_ok();
                assert_eq!(accepted, is_expression(row), "whether {row:?} is accepted");
            }
        }
    }

    #[test]
    fn reports_errors() {
        for bad in ["", "A &", "(A", "A B", "A + B", "nope", "A & )", "!"] {
            assert!(parse(bad, &pins).is_err(), "{bad:?} should not parse");
        }
        assert_eq!(parse("Q", &pins).unwrap_err(), "unknown pin \"Q\"");
    }
}
