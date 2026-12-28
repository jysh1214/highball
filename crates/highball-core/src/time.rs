//! Simulation time.
//!
//! Time is an unsigned count of picoseconds: fine enough for gate delays,
//! while a `u64` still spans about 213 days. It only ever advances when a
//! caller asks for it (`step`, `settle`); there is no wall clock in the core.

use std::fmt;

use serde::de::{self, Deserializer, Visitor};
use serde::{Deserialize, Serialize, Serializer};

use crate::error::{Result, bail, err};

pub type Time = u64;

pub const PS: Time = 1;
pub const NS: Time = 1_000;
pub const US: Time = 1_000_000;
pub const MS: Time = 1_000_000_000;
pub const SEC: Time = 1_000_000_000_000;

const UNITS: [(&str, Time); 5] = [("s", SEC), ("ms", MS), ("us", US), ("ns", NS), ("ps", PS)];

fn to_ps(ps: f64, text: &str) -> Result<Time> {
    if !ps.is_finite() || !(0.0..=1.8e19).contains(&ps) {
        bail!("bad_time", "time {text:?} is out of range");
    }
    Ok(ps.round() as Time)
}

fn split_unit(text: &str) -> (&str, &str) {
    let s = text.trim();
    let split = s.find(|c: char| c.is_alphabetic()).unwrap_or(s.len());
    (s[..split].trim(), s[split..].trim())
}

/// Parse a time with a unit: `"20ns"`, `"1.5us"`, `"3 ms"`, `"1s"`, `"500ps"`.
pub fn parse_time(text: &str) -> Result<Time> {
    let (number, unit) = split_unit(text);
    let scale = match unit {
        "s" => SEC,
        "ms" => MS,
        "us" | "µs" | "μs" => US,
        "ns" => NS,
        "ps" => PS,
        "" => bail!(
            "bad_time",
            "time {text:?} needs a unit (ps, ns, us, ms or s)"
        ),
        _ => bail!(
            "bad_time",
            "unknown unit in time {text:?} (use ps, ns, us, ms or s)"
        ),
    };
    let value: f64 = number
        .parse()
        .map_err(|_| err!("bad_time", "cannot parse time {text:?}"))?;
    to_ps(value * scale as f64, text)
}

/// Parse a frequency (`"1MHz"`, `"10 kHz"`, `"2Hz"`) into its period.
pub fn parse_frequency(text: &str) -> Result<Time> {
    let (number, unit) = split_unit(text);
    let scale = match unit.to_ascii_lowercase().as_str() {
        "hz" => 1.0,
        "khz" => 1e3,
        "mhz" => 1e6,
        "ghz" => 1e9,
        _ => bail!(
            "bad_time",
            "frequency {text:?} needs a unit (Hz, kHz, MHz or GHz)"
        ),
    };
    let value: f64 = number
        .parse()
        .map_err(|_| err!("bad_time", "cannot parse frequency {text:?}"))?;
    period_of_hz(value * scale, text)
}

/// Period of a frequency given in hertz.
pub fn period_of_hz(hz: f64, text: &str) -> Result<Time> {
    if !hz.is_finite() || hz <= 0.0 {
        bail!("bad_time", "frequency {text:?} must be positive");
    }
    to_ps(SEC as f64 / hz, text)
}

/// Exact, compact rendering: `"9ns"`, `"1.5us"`, `"0s"`.
pub fn format_time(t: Time) -> String {
    if t == 0 {
        return "0s".to_string();
    }
    for (name, unit) in UNITS {
        if t >= unit {
            let (whole, frac) = (t / unit, t % unit);
            if frac == 0 {
                return format!("{whole}{name}");
            }
            let digits = unit.ilog10() as usize;
            let mut fraction = format!("{frac:0digits$}");
            while fraction.ends_with('0') {
                fraction.pop();
            }
            return format!("{whole}.{fraction}{name}");
        }
    }
    unreachable!("PS is 1, so every non-zero time matches a unit")
}

/// A duration as written in the command protocol: a string with a unit
/// (`"20ns"`) or a bare number, which is taken as nanoseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dur(pub Time);

impl Serialize for Dur {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(&format_time(self.0))
    }
}

impl<'de> Deserialize<'de> for Dur {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Dur, D::Error> {
        struct DurVisitor;

        impl Visitor<'_> for DurVisitor {
            type Value = Dur;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a time such as \"20ns\", or a number of nanoseconds")
            }

            fn visit_str<E: de::Error>(self, v: &str) -> std::result::Result<Dur, E> {
                parse_time(v).map(Dur).map_err(|e| E::custom(e.message))
            }

            fn visit_u64<E: de::Error>(self, v: u64) -> std::result::Result<Dur, E> {
                v.checked_mul(NS)
                    .map(Dur)
                    .ok_or_else(|| E::custom("time is out of range"))
            }

            fn visit_i64<E: de::Error>(self, v: i64) -> std::result::Result<Dur, E> {
                let v = u64::try_from(v).map_err(|_| E::custom("time cannot be negative"))?;
                self.visit_u64(v)
            }

            fn visit_f64<E: de::Error>(self, v: f64) -> std::result::Result<Dur, E> {
                to_ps(v * NS as f64, &v.to_string())
                    .map(Dur)
                    .map_err(|e| E::custom(e.message))
            }
        }

        d.deserialize_any(DurVisitor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_times() {
        assert_eq!(parse_time("20ns").unwrap(), 20 * NS);
        assert_eq!(parse_time(" 1.5 us ").unwrap(), 1_500_000);
        assert_eq!(parse_time("3ms").unwrap(), 3 * MS);
        assert_eq!(parse_time("1s").unwrap(), SEC);
        assert_eq!(parse_time("500ps").unwrap(), 500);
        assert_eq!(parse_time("2µs").unwrap(), 2 * US);
        assert_eq!(parse_time("0ns").unwrap(), 0);
    }

    #[test]
    fn microseconds_are_written_with_a_u_or_either_mu() {
        // The micro sign and the Greek letter look the same, and which of
        // the two a keyboard gives is up to the keyboard.
        for unit in ["us", "\u{b5}s", "\u{3bc}s"] {
            let time = parse_time(&format!("5{unit}"));
            assert_eq!(time.unwrap(), 5 * US, "{}", unit.escape_unicode());
        }
    }

    #[test]
    fn rejects_bad_times() {
        for bad in ["20", "ns", "-1ns", "1 parsec", "", "1e400s"] {
            assert_eq!(parse_time(bad).unwrap_err().code, "bad_time", "{bad:?}");
        }
    }

    #[test]
    fn parses_frequencies() {
        assert_eq!(parse_frequency("1MHz").unwrap(), US);
        assert_eq!(parse_frequency("10 kHz").unwrap(), 100 * US);
        assert_eq!(parse_frequency("2Hz").unwrap(), SEC / 2);
        assert!(parse_frequency("0Hz").is_err());
        assert!(parse_frequency("5").is_err());
    }

    #[test]
    fn each_unit_of_frequency_has_its_period() {
        for (text, period) in [("1Hz", SEC), ("1kHz", MS), ("1MHz", US), ("1GHz", NS)] {
            assert_eq!(parse_frequency(text).unwrap(), period, "{text}");
        }
    }

    #[test]
    fn times_are_rounded_to_the_nearest_picosecond() {
        // Two thirds of a microsecond, and one third.
        assert_eq!(parse_frequency("1.5MHz").unwrap(), 666_667);
        assert_eq!(parse_frequency("3MHz").unwrap(), 333_333);
        // In binary, a thousand times 1.001 comes out just below 1001.
        assert_eq!(parse_time("1.001ns").unwrap(), 1_001);
    }

    #[test]
    fn formats_exactly() {
        assert_eq!(format_time(0), "0s");
        assert_eq!(format_time(9 * NS), "9ns");
        assert_eq!(format_time(1_500_000), "1.5us");
        assert_eq!(format_time(1_234_567), "1.234567us");
        assert_eq!(format_time(SEC), "1s");
        assert_eq!(format_time(7), "7ps");
        for t in [0, 1, 999, 1_000, 123_456_789, SEC + 1] {
            let text = format_time(t);
            assert_eq!(parse_time(&text).unwrap(), t, "{text}");
        }
    }

    #[test]
    fn protocol_duration() {
        let d: Dur = serde_json::from_str("\"20ns\"").unwrap();
        assert_eq!(d.0, 20 * NS);
        let d: Dur = serde_json::from_str("5").unwrap();
        assert_eq!(d.0, 5 * NS);
        let d: Dur = serde_json::from_str("0.5").unwrap();
        assert_eq!(d.0, 500);
        assert!(serde_json::from_str::<Dur>("-1").is_err());
        assert!(serde_json::from_str::<Dur>("\"fast\"").is_err());
        assert_eq!(serde_json::to_string(&Dur(1_500)).unwrap(), "\"1.5ns\"");
    }

    #[test]
    fn a_duration_beyond_the_end_of_time_is_refused() {
        // The number is in nanoseconds, and time is counted in picoseconds:
        // 64 bits of those are enough for about 213 days.
        const DAY: u64 = 24 * 60 * 60 * (SEC / NS);
        let d: Dur = serde_json::from_str(&(200 * DAY).to_string()).unwrap();
        assert_eq!(d.0, 200 * DAY * NS);
        let error = serde_json::from_str::<Dur>(&(220 * DAY).to_string()).unwrap_err();
        assert!(error.to_string().contains("out of range"), "{error}");
    }
}
