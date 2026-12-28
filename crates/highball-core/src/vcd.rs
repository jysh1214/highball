//! Value Change Dump export, so recorded probes open in GTKWave, Surfer and
//! friends.

use std::fmt::Write;

use crate::logic::Signal;
use crate::sim::Probe;
use crate::time::Time;

/// VCD identifier codes are short strings of printable ASCII.
fn ident(mut index: usize) -> String {
    const FIRST: u8 = b'!';
    const COUNT: usize = 94;
    let mut code = String::new();
    loop {
        code.push((FIRST + (index % COUNT) as u8) as char);
        index /= COUNT;
        if index == 0 {
            return code;
        }
        index -= 1;
    }
}

/// Signal names may not contain whitespace; other punctuation confuses some
/// viewers, so keep it to the safe set.
fn sanitize(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "_".to_string()
    } else {
        cleaned
    }
}

fn level(signal: Signal) -> char {
    match signal.level() {
        '0' => '0',
        '1' => '1',
        'Z' => 'z',
        _ => 'x',
    }
}

/// Render recorded probes as a VCD document. The timescale is 1 ps, the
/// simulator's own resolution. `end` is the current simulation time.
pub fn write(probes: &[Probe], end: Time) -> String {
    let mut out = String::new();
    out.push_str("$version highball $end\n$timescale 1ps $end\n$scope module board $end\n");
    for (i, probe) in probes.iter().enumerate() {
        let _ = writeln!(
            out,
            "$var wire 1 {} {} $end",
            ident(i),
            sanitize(&probe.name)
        );
    }
    out.push_str("$upscope $end\n$enddefinitions $end\n");

    let mut changes: Vec<(Time, usize, Signal)> = probes
        .iter()
        .enumerate()
        .flat_map(|(i, probe)| {
            probe
                .changes
                .iter()
                .map(move |(time, signal)| (*time, i, *signal))
        })
        .collect();
    changes.sort_by_key(|(time, i, _)| (*time, *i));

    let mut current = None;
    for (time, i, signal) in changes {
        if current != Some(time) {
            let _ = writeln!(out, "#{time}");
            current = Some(time);
        }
        let _ = writeln!(out, "{}{}", level(signal), ident(i));
    }
    if current.is_none_or(|time| time < end) {
        let _ = writeln!(out, "#{end}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::logic::Value;

    #[test]
    fn identifiers_are_unique_and_printable() {
        assert_eq!(ident(0), "!");
        assert_eq!(ident(93), "~");
        assert_eq!(ident(94), "!!");
        let all: std::collections::BTreeSet<String> = (0..10_000).map(ident).collect();
        assert_eq!(all.len(), 10_000);
        assert!(
            all.iter()
                .all(|code| code.bytes().all(|b| (b'!'..=b'~').contains(&b)))
        );
    }

    #[test]
    fn writes_a_well_formed_dump() {
        let probes = [
            Probe {
                name: "U1.1Y".into(),
                key: "E7".into(),
                net: 0,
                changes: vec![(0, Signal::Z), (9000, Signal::strong(Value::One))],
            },
            Probe {
                name: "clk".into(),
                key: "A1".into(),
                net: 1,
                changes: vec![
                    (0, Signal::strong(Value::Zero)),
                    (5000, Signal::weak(Value::X)),
                ],
            },
        ];
        let text = write(&probes, 20_000);
        assert_eq!(
            text,
            "$version highball $end\n$timescale 1ps $end\n$scope module board $end\n\
             $var wire 1 ! U1_1Y $end\n$var wire 1 \" clk $end\n\
             $upscope $end\n$enddefinitions $end\n\
             #0\nz!\n0\"\n#5000\nx\"\n#9000\n1!\n#20000\n"
        );
    }

    #[test]
    fn signal_names_are_kept_to_ascii_letters_digits_and_underscores() {
        for (name, written) in [
            ("Clk_2", "Clk_2"),
            ("U1.1Y", "U1_1Y"),
            ("my clock", "my_clock"),
            ("clé", "cl_"),
            ("", "_"),
        ] {
            let probe = Probe {
                name: name.into(),
                key: "A1".into(),
                net: 0,
                changes: Vec::new(),
            };
            let text = write(&[probe], 0);
            assert!(
                text.contains(&format!("$var wire 1 ! {written} $end\n")),
                "{name:?} should be written as {written}:\n{text}"
            );
        }
    }

    #[test]
    fn an_empty_trace_is_still_valid() {
        assert!(write(&[], 0).ends_with("$enddefinitions $end\n#0\n"));
    }
}
