//! End-to-end tests of the command protocol: everything here goes through
//! `Session::execute`, exactly as a UI or an agent would.

use std::collections::{BTreeMap, BTreeSet};

use highball_core::Session;
use serde_json::{Value as Json, json};

fn ok(session: &mut Session, request: Json) -> Json {
    match session.execute(request.clone()) {
        Ok(result) => result,
        Err(e) => panic!("{request} failed: {e}"),
    }
}

fn fails(session: &mut Session, request: Json) -> &'static str {
    match session.execute(request.clone()) {
        Ok(result) => panic!("{request} should have failed, but returned {result}"),
        Err(e) => e.code,
    }
}

fn run(session: &mut Session, requests: &[Json]) {
    for request in requests {
        ok(session, request.clone());
    }
}

fn part(session: &mut Session, id: &str) -> Json {
    let state = ok(session, json!({"cmd": "state"}));
    let parts = state["parts"].as_array().unwrap();
    parts
        .iter()
        .find(|part| part["id"] == id)
        .unwrap_or_else(|| panic!("no part {id}"))
        .clone()
}

fn lit(session: &mut Session, id: &str) -> bool {
    part(session, id)["state"]["lit"].as_bool().unwrap()
}

fn level(session: &mut Session, target: &str) -> String {
    ok(session, json!({"cmd": "read", "target": target}))["level"]
        .as_str()
        .unwrap()
        .to_string()
}

fn codes(session: &mut Session) -> Vec<String> {
    let diagnostics = ok(session, json!({"cmd": "diagnostics"}));
    diagnostics
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["code"].as_str().unwrap().to_string())
        .collect()
}

/// Compare two long answers piece by piece, so that a failure names the place
/// where they differ: in a printout of both nobody would find it.
fn assert_same(got: &Json, expected: &Json, place: &str) {
    match (got, expected) {
        (Json::Object(got), Json::Object(expected)) => {
            let fields: BTreeSet<&String> = got.keys().collect();
            assert_eq!(fields, expected.keys().collect(), "the fields of {place}");
            for (field, expected) in expected {
                assert_same(&got[field], expected, &format!("{place}.{field}"));
            }
        }
        (Json::Array(got), Json::Array(expected)) if got.len() == expected.len() => {
            for (i, (got, expected)) in got.iter().zip(expected).enumerate() {
                assert_same(got, expected, &format!("{place}[{i}]"));
            }
        }
        _ => assert_eq!(got, expected, "{place}"),
    }
}

/// The test circuit: one NAND gate of a 74HC00. Each input has a push button
/// to VCC and a pull-down resistor; the output drives an LED through a series
/// resistor. The LED is on unless both buttons are held. (The circuit of
/// `examples/nand_led/nand_led.py`, except that the example uses toggle switches and
/// spreads the parts out so that none of them hides another on screen.)
fn demo_commands() -> Vec<Json> {
    vec![
        json!({"cmd": "place", "kind": "power", "vcc": "T+1", "gnd": "T-1"}),
        json!({"cmd": "connect", "a": "T+", "b": "B+"}),
        json!({"cmd": "connect", "a": "T-", "b": "B-"}),
        json!({"cmd": "place", "kind": "74HC00", "at": "F10"}),
        json!({"cmd": "connect", "a": "U1.VCC", "b": "T+"}),
        json!({"cmd": "connect", "a": "U1.GND", "b": "B-"}),
        json!({"cmd": "place", "kind": "button", "a": "B+8", "b": "J10"}),
        json!({"cmd": "place", "kind": "resistor", "a": "I10", "b": "B-8", "ohms": 10000}),
        json!({"cmd": "place", "kind": "button", "a": "B+10", "b": "J11"}),
        json!({"cmd": "place", "kind": "resistor", "a": "I11", "b": "B-10", "ohms": 10000}),
        json!({"cmd": "place", "kind": "resistor", "a": "J12", "b": "J20", "ohms": 330}),
        json!({"cmd": "place", "kind": "led", "anode": "I20", "cathode": "B-17"}),
    ]
}

fn demo() -> Session {
    let mut session = Session::default();
    run(&mut session, &demo_commands());
    session
}

#[test]
fn nand_gate_with_buttons_and_led() {
    let mut s = demo();
    ok(&mut s, json!({"cmd": "settle"}));

    // Both inputs pulled low: the NAND output is high and the LED is on.
    assert_eq!(level(&mut s, "U1.1A"), "0");
    assert_eq!(level(&mut s, "U1.1Y"), "1");
    assert!(lit(&mut s, "LED1"));

    ok(&mut s, json!({"cmd": "press", "id": "SW1"}));
    ok(&mut s, json!({"cmd": "settle"}));
    assert_eq!(level(&mut s, "U1.1A"), "1");
    assert!(lit(&mut s, "LED1"));

    // Second button: the input changes at once, the output 9 ns later.
    ok(&mut s, json!({"cmd": "press", "id": "SW2"}));
    assert_eq!(level(&mut s, "U1.1B"), "1");
    assert!(lit(&mut s, "LED1"));
    ok(&mut s, json!({"cmd": "step", "duration": "8ns"}));
    assert!(lit(&mut s, "LED1"));
    ok(&mut s, json!({"cmd": "step", "duration": "1ns"}));
    assert!(!lit(&mut s, "LED1"));
    assert_eq!(level(&mut s, "U1.1Y"), "0");

    ok(&mut s, json!({"cmd": "release", "id": "SW1"}));
    ok(&mut s, json!({"cmd": "settle"}));
    assert!(lit(&mut s, "LED1"));

    // Nothing is wrong with this board; the three spare gates get a note.
    assert_eq!(codes(&mut s), ["unused_input"]);
}

#[test]
fn readings_carry_strength_and_net() {
    let mut s = demo();
    ok(&mut s, json!({"cmd": "settle"}));
    let pulled_down = ok(&mut s, json!({"cmd": "read", "target": "U1.1A"}));
    assert_eq!(
        pulled_down,
        json!({"target": "U1.1A", "hole": "F10", "net": "N7", "level": "0", "strength": "weak", "code": "L"})
    );
    let rail = ok(&mut s, json!({"cmd": "read", "target": "B+"}));
    assert_eq!(rail["net"], "VCC");
    assert_eq!(rail["strength"], "supply");
    // Pin numbers, pin names and holes are interchangeable.
    let several = ok(
        &mut s,
        json!({"cmd": "read", "targets": ["U1.3", "u1.1y", "G12", "LED1.cathode", "A1"]}),
    );
    let levels: Vec<&str> = several
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["level"].as_str().unwrap())
        .collect();
    assert_eq!(levels, ["1", "1", "1", "0", "Z"]);
}

#[test]
fn read_answers_for_every_target_or_for_none() {
    let mut s = demo();
    // A list with a mistake in it is refused as a whole. If it only came
    // back shorter, whoever goes through it side by side with the targets
    // would take the level of one net for that of another.
    for (targets, code) in [
        (json!(["U1.1A", "nowhere", "T+"]), "bad_target"),
        (json!(["U1.1A", "T+", "U1.99"]), "unknown_pin"),
    ] {
        assert_eq!(
            fails(&mut s, json!({"cmd": "read", "targets": targets})),
            code
        );
    }
    // It is one target or a list of them: with both, neither is left out
    // without a word.
    assert_eq!(
        fails(
            &mut s,
            json!({"cmd": "read", "target": "U1.1A", "targets": ["T+"]})
        ),
        "bad_request"
    );
}

#[test]
fn a_rail_is_a_target_that_stands_for_one_of_its_holes() {
    let mut s = Session::default();
    for rail in ["T+", "T-", "B+", "B-"] {
        let driven = ok(&mut s, json!({"cmd": "drive", "target": rail, "value": 1}));
        // The answer names the hole that the signal is clipped to, and that
        // name is good for the next command.
        let hole = driven["hole"].as_str().unwrap();
        assert!(hole.starts_with(rail), "{hole} for {rail}");
        assert_eq!(level(&mut s, hole), "1");
        assert_eq!(level(&mut s, rail), "1");
    }
}

#[test]
fn holes_beyond_the_edge_of_the_board_are_refused() {
    // A half-size board ends at column 30, and its rails at their 25th hole.
    for hole in ["A31", "J63", "T+26"] {
        for request in [
            json!({"cmd": "read", "target": hole}),
            json!({"cmd": "drive", "target": hole, "value": 1}),
            json!({"cmd": "clock", "target": hole, "period": "1us"}),
            json!({"cmd": "watch", "target": hole}),
            json!({"cmd": "connect", "a": hole, "b": "A1"}),
            json!({"cmd": "place", "kind": "wire", "from": hole, "to": "A1"}),
            json!({"cmd": "place", "kind": "wire", "from": "A1", "to": hole}),
        ] {
            let mut s = Session::default();
            assert_eq!(fails(&mut s, request.clone()), "bad_hole", "{request}");
            // Nothing else is wrong with it: a full-size board has the hole.
            ok(&mut s, json!({"cmd": "new", "board": "full"}));
            ok(&mut s, request);
        }
    }
}

#[test]
fn a_reading_says_how_hard_the_net_is_held() {
    // One net for each of the strengths in docs/simulation.md.
    let mut s = Session::default();
    run(
        &mut s,
        &[
            json!({"cmd": "place", "kind": "power", "vcc": "T+1", "gnd": "T-1"}),
            json!({"cmd": "place", "kind": "resistor", "a": "T+5", "b": "A5"}),
            json!({"cmd": "drive", "target": "A9", "value": 1}),
        ],
    );
    for (target, level, strength, code) in [
        ("T+", "1", "supply", "1"),
        ("A9", "1", "strong", "1"),
        ("A5", "1", "weak", "H"),
        ("A20", "Z", "high_z", "Z"),
    ] {
        let reading = ok(&mut s, json!({"cmd": "read", "target": target}));
        assert_eq!(
            [&reading["level"], &reading["strength"], &reading["code"]],
            [level, strength, code],
            "{target}"
        );
    }
}

#[test]
fn a_target_is_the_same_in_small_letters() {
    // Case counts only where a chip has two pins that differ in nothing else:
    // see `pins_named_alike_in_different_case_are_told_apart`.
    let mut s = demo();
    let mut hole = |target: &str| {
        let reading = ok(&mut s, json!({"cmd": "read", "target": target}));
        reading["hole"].clone()
    };
    for target in ["T+", "B-", "B-3", "J10", "U1.1Y", "LED1.anode"] {
        assert_eq!(hole(&target.to_lowercase()), hole(target), "{target}");
    }
}

#[test]
fn an_agent_can_drive_the_inputs_directly() {
    let mut s = demo();
    // A strong driver simply overrides the weak pull-down: no conflict.
    ok(
        &mut s,
        json!({"cmd": "drive", "target": "U1.1A", "value": 1}),
    );
    ok(
        &mut s,
        json!({"cmd": "drive", "target": "U1.1B", "value": true}),
    );
    ok(&mut s, json!({"cmd": "settle"}));
    assert!(!lit(&mut s, "LED1"));
    assert_eq!(codes(&mut s), ["unused_input"]);

    let state = ok(&mut s, json!({"cmd": "state"}));
    assert_eq!(
        state["drivers"],
        json!([
            {"hole": "F10", "net": "N7", "kind": "level", "value": "1"},
            {"hole": "F11", "net": "N8", "kind": "level", "value": "1"},
        ])
    );

    // Letting go hands the net back to the pull-down.
    ok(
        &mut s,
        json!({"cmd": "drive", "target": "U1.1A", "value": null}),
    );
    ok(&mut s, json!({"cmd": "settle"}));
    assert!(lit(&mut s, "LED1"));
    assert_eq!(level(&mut s, "U1.1A"), "0");

    // Driving against a pressed button to VCC is a real conflict.
    ok(&mut s, json!({"cmd": "press", "id": "SW2"}));
    ok(
        &mut s,
        json!({"cmd": "drive", "target": "U1.1B", "value": 0}),
    );
    assert_eq!(codes(&mut s)[0], "overdriven");
    assert_eq!(
        fails(
            &mut s,
            json!({"cmd": "drive", "target": "U1.1B", "value": 2})
        ),
        "bad_value"
    );
}

#[test]
fn drive_takes_a_level_in_any_of_its_spellings() {
    let mut s = Session::default();
    for (value, reads) in [
        (json!(0), "0"),
        (json!(false), "0"),
        (json!("0"), "0"),
        (json!("low"), "0"),
        (json!("L"), "0"),
        (json!(1), "1"),
        (json!(true), "1"),
        (json!("1"), "1"),
        (json!("High"), "1"),
        (json!("h"), "1"),
        // Three ways to let go, one of them the way `read` puts it.
        (json!(null), "Z"),
        (json!("z"), "Z"),
        (json!("Z"), "Z"),
    ] {
        let opposite = if reads == "1" { 0 } else { 1 };
        ok(
            &mut s,
            json!({"cmd": "drive", "target": "A5", "value": opposite}),
        );
        ok(
            &mut s,
            json!({"cmd": "drive", "target": "A5", "value": value}),
        );
        assert_eq!(level(&mut s, "A5"), reads, "{value}");
    }
    for value in [json!(-1), json!(0.5), json!("maybe"), json!(""), json!([1])] {
        assert_eq!(
            fails(
                &mut s,
                json!({"cmd": "drive", "target": "A5", "value": value})
            ),
            "bad_value",
            "{value}"
        );
    }
}

#[test]
fn a_driver_is_listed_with_what_it_drives_not_with_what_its_net_reads() {
    let mut s = Session::default();
    // Two signals against each other on one strip.
    ok(&mut s, json!({"cmd": "drive", "target": "A5", "value": 1}));
    ok(&mut s, json!({"cmd": "drive", "target": "B5", "value": 0}));
    assert_eq!(level(&mut s, "A5"), "X");
    assert_eq!(
        ok(&mut s, json!({"cmd": "state"}))["drivers"],
        json!([
            {"hole": "A5", "net": "A5:E5", "kind": "level", "value": "1"},
            {"hole": "B5", "net": "A5:E5", "kind": "level", "value": "0"},
        ])
    );
}

#[test]
fn a_signal_driver_in_a_conflict_is_named_but_is_not_a_part() {
    let mut s = demo();
    // Both inputs at 1: the gate puts out a 0, and the driver a 1.
    run(
        &mut s,
        &[
            json!({"cmd": "press", "id": "SW1"}),
            json!({"cmd": "press", "id": "SW2"}),
            json!({"cmd": "settle"}),
            json!({"cmd": "drive", "target": "U1.1Y", "value": 1}),
        ],
    );
    let conflict = ok(&mut s, json!({"cmd": "diagnostics"}))[0].clone();
    assert_eq!(conflict["code"], "contention");
    let message = conflict["message"].as_str().unwrap();
    assert!(message.contains("the signal driver at F12"), "{message}");
    assert_eq!(conflict["parts"], json!(["U1"]));
}

#[test]
fn rejected_commands_change_nothing() {
    let mut s = demo();
    let before = ok(&mut s, json!({"cmd": "state"}));
    let attempts = [
        (
            json!({"cmd": "place", "kind": "resistor", "a": "J10", "b": "A1"}),
            "hole_occupied",
        ),
        (
            json!({"cmd": "place", "kind": "resistor", "a": "A1", "b": "A1"}),
            "bad_placement",
        ),
        (
            json!({"cmd": "place", "kind": "resistor", "a": "A1", "b": "A99"}),
            "bad_hole",
        ),
        (
            json!({"cmd": "place", "kind": "resistor", "a": "A1", "b": "A2", "ohm": 5}),
            "bad_part",
        ),
        (
            json!({"cmd": "place", "kind": "resistor", "a": "A1", "b": "A2", "id": "U1"}),
            "duplicate_id",
        ),
        (
            json!({"cmd": "place", "kind": "74HC00", "at": "F10"}),
            "hole_occupied",
        ),
        (
            json!({"cmd": "place", "kind": "74HC9999", "at": "F20"}),
            "bad_part",
        ),
        (
            json!({"cmd": "place", "kind": "chip", "chip": "74HC9999", "at": "F20"}),
            "unknown_chip",
        ),
        (
            json!({"cmd": "place", "kind": "74HC00", "at": "A20"}),
            "bad_placement",
        ),
        (json!({"cmd": "remove", "id": "R99"}), "unknown_part"),
        (
            json!({"cmd": "remove", "ids": ["R1", "R99"]}),
            "unknown_part",
        ),
        (
            json!({"cmd": "update", "id": "R1", "kind": "led"}),
            "bad_request",
        ),
        (
            json!({"cmd": "update", "id": "R1", "a": "J10"}),
            "hole_occupied",
        ),
        (json!({"cmd": "read", "target": "U1.99"}), "unknown_pin"),
        (json!({"cmd": "read", "target": "U9.1"}), "unknown_part"),
        (json!({"cmd": "read", "target": "nowhere"}), "bad_target"),
        (json!({"cmd": "read"}), "bad_request"),
        (json!({"cmd": "step"}), "bad_request"),
        (json!({"cmd": "step", "duration": "soon"}), "bad_request"),
        (json!({"cmd": "state", "verbose": true}), "bad_request"),
        (json!({"cmd": "press", "id": "R1"}), "bad_target"),
        (
            json!({"cmd": "press", "id": "SW1", "button": "en"}),
            "unknown_button",
        ),
        (json!({"cmd": "frobnicate"}), "unknown_command"),
        (json!({"kind": "resistor"}), "bad_request"),
        (json!(["place"]), "bad_request"),
    ];
    for (request, code) in attempts {
        assert_eq!(fails(&mut s, request.clone()), code, "{request}");
    }
    assert_eq!(ok(&mut s, json!({"cmd": "state"})), before);
}

#[test]
fn an_error_reads_as_its_message_with_the_code_behind_it() {
    let mut s = Session::default();
    let error = s.execute(json!({"cmd": "remove", "id": "R9"})).unwrap_err();
    assert_eq!(error.code, "unknown_part");
    // The way `highball check` prints its findings, and Python its errors.
    assert_eq!(
        error.to_string(),
        format!("{} [unknown_part]", error.message)
    );
}

#[test]
fn arguments_written_out_at_their_defaults_change_nothing() {
    // A client may well send every argument it knows of: null for one that
    // it has no value for, false for a flag that is not set.
    let (mut brief, mut full) = (Session::default(), Session::default());
    for (request, defaults) in [
        (json!({"cmd": "new"}), json!({"board": "half"})),
        (
            json!({"cmd": "place", "kind": "led", "anode": "A1", "cathode": "A5"}),
            json!({"id": null, "dry_run": false}),
        ),
        (
            json!({"cmd": "update", "id": "LED1", "cathode": "A9"}),
            json!({"dry_run": false}),
        ),
        (
            json!({"cmd": "connect", "a": "LED1.cathode", "b": "J9"}),
            json!({"color": null, "dry_run": false}),
        ),
        (
            json!({"cmd": "clock", "target": "A1", "period": "1us"}),
            json!({"freq": null, "duty": null}),
        ),
        (
            json!({"cmd": "watch", "target": "LED1.anode"}),
            json!({"name": null}),
        ),
        (
            json!({"cmd": "step", "duration": "5us"}),
            json!({"max_events": null}),
        ),
        (
            json!({"cmd": "settle"}),
            json!({"max": null, "max_events": null}),
        ),
        (
            json!({"cmd": "read", "target": "A1"}),
            json!({"targets": null}),
        ),
        (json!({"cmd": "netlist"}), json!({"all": false})),
        (json!({"cmd": "trace"}), json!({"format": "json"})),
    ] {
        let mut written_out = request.clone();
        for (argument, default) in defaults.as_object().unwrap() {
            written_out[argument] = default.clone();
        }
        assert_eq!(
            ok(&mut full, written_out.clone()),
            ok(&mut brief, request),
            "the reply to {written_out}"
        );
        let state = json!({"cmd": "state"});
        assert_eq!(
            ok(&mut full, state.clone()),
            ok(&mut brief, state),
            "the state after {written_out}"
        );
    }
}

#[test]
fn an_argument_too_many_too_few_or_of_the_wrong_kind_is_an_error() {
    // Every command there is, in an order in which all of them work: with
    // the arguments that it needs, and then the ones that it can do without.
    let requests = [
        (json!({"cmd": "help"}), json!({})),
        (json!({"cmd": "library"}), json!({})),
        (json!({"cmd": "layout"}), json!({})),
        (json!({"cmd": "new"}), json!({"board": "full"})),
        (json!({"cmd": "load", "project": {}}), json!({})),
        (json!({"cmd": "define_chip", "toml": AND_SPEC}), json!({})),
        (
            json!({"cmd": "define_chip", "spec": gate("BUF", "A")}),
            json!({}),
        ),
        (
            json!({"cmd": "place", "kind": "button", "a": "A1", "b": "A5"}),
            json!({"id": "SW1", "dry_run": false}),
        ),
        (
            json!({"cmd": "update", "id": "SW1", "b": "A9"}),
            json!({"dry_run": false}),
        ),
        (
            json!({"cmd": "connect", "a": "SW1.a", "b": "T+"}),
            json!({"color": "red", "dry_run": false}),
        ),
        (
            json!({"cmd": "place", "kind": "raspberry_pi", "at": "G10"}),
            json!({"firmware": {}}),
        ),
        (
            json!({"cmd": "flash", "id": "PI1"}),
            json!({
                "kernel": "Image", "dtb": "pi4.dtb", "initrd": "rootfs.cpio",
                "bootargs": "quiet", "sd": "card.img",
            }),
        ),
        (
            json!({"cmd": "flash", "id": "PI1"}),
            json!({"elf": "blink.elf"}),
        ),
        (json!({"cmd": "remove", "id": "PI1"}), json!({})),
        (json!({"cmd": "undo"}), json!({})),
        (json!({"cmd": "redo"}), json!({})),
        // One argument of `flash` is for an ESP32 alone, which has room on
        // this board now that the Raspberry Pi is off it.
        (
            json!({"cmd": "place", "kind": "esp32", "at": "I11"}),
            json!({"firmware": {}}),
        ),
        (
            json!({"cmd": "flash", "id": "ESP1"}),
            json!({"image": "flash.bin"}),
        ),
        // And only an ESP32 has buttons of its own: which one is meant is
        // an argument that it needs, and that no other part takes.
        (
            json!({"cmd": "press", "id": "ESP1", "button": "en"}),
            json!({}),
        ),
        (
            json!({"cmd": "release", "id": "ESP1", "button": "en"}),
            json!({}),
        ),
        (
            json!({"cmd": "set_switch", "id": "ESP1", "button": "boot", "closed": true}),
            json!({}),
        ),
        (json!({"cmd": "remove", "ids": ["W1"]}), json!({})),
        (json!({"cmd": "save"}), json!({})),
        (json!({"cmd": "press", "id": "SW1"}), json!({})),
        (json!({"cmd": "release", "id": "SW1"}), json!({})),
        (
            json!({"cmd": "set_switch", "id": "SW1", "closed": true}),
            json!({}),
        ),
        (
            json!({"cmd": "drive", "target": "A1", "value": 1}),
            json!({}),
        ),
        (
            json!({"cmd": "clock", "target": "J1", "period": "1us"}),
            json!({"duty": 0.5}),
        ),
        (
            json!({"cmd": "clock", "target": "J1", "freq": "1MHz"}),
            json!({"duty": 0.5}),
        ),
        (
            json!({"cmd": "watch", "target": "J1"}),
            json!({"name": "clk"}),
        ),
        (
            json!({"cmd": "step", "duration": "5us"}),
            json!({"max_events": 100}),
        ),
        (
            json!({"cmd": "settle"}),
            json!({"max": "1ms", "max_events": 100}),
        ),
        (json!({"cmd": "read", "target": "J1"}), json!({})),
        (json!({"cmd": "read", "targets": ["J1"]}), json!({})),
        (json!({"cmd": "trace"}), json!({"format": "vcd"})),
        (json!({"cmd": "unwatch", "name": "clk"}), json!({})),
        (json!({"cmd": "netlist"}), json!({"all": true})),
        (json!({"cmd": "diagnostics"}), json!({})),
        (json!({"cmd": "pcb"}), json!({})),
        (json!({"cmd": "reset"}), json!({})),
        (json!({"cmd": "state"}), json!({})),
    ];
    let mut s = Session::default();
    let mut tried = BTreeSet::new();
    for (needed, optional) in requests {
        let mut request = needed.clone();
        for (argument, value) in optional.as_object().unwrap() {
            request[argument] = value.clone();
        }
        let mut unknown = request.clone();
        unknown["verbose"] = json!(true);
        let mut refused = vec![unknown];
        let arguments = request.as_object().unwrap().keys();
        for argument in arguments.filter(|argument| *argument != "cmd") {
            // None of them is an object with an "x" in it. What can be done
            // without is left out, so that nothing else is wrong.
            let mut of_another_kind = needed.clone();
            of_another_kind[argument] = json!({"x": 1});
            refused.push(of_another_kind);
            if needed.get(argument).is_some() {
                let mut left_out = request.clone();
                left_out.as_object_mut().unwrap().remove(argument);
                refused.push(left_out);
            }
        }

        let before = ok(&mut s, json!({"cmd": "state"}));
        for wrong in refused {
            // The code is one of those that blame the request, not the board.
            let code = fails(&mut s, wrong.clone());
            assert!(
                ["bad_request", "bad_part", "bad_value"].contains(&code),
                "{wrong} is refused with {code}"
            );
        }
        assert_eq!(ok(&mut s, json!({"cmd": "state"})), before, "{request}");
        tried.insert(request["cmd"].as_str().unwrap().to_string());
        ok(&mut s, request);
    }

    let help = ok(&mut s, json!({"cmd": "help"}));
    let commands = help["commands"].as_object().unwrap().keys().cloned();
    assert_eq!(tried, commands.collect(), "every command has its row above");
}

#[test]
fn a_command_answers_with_all_that_came_of_it() {
    // A clocked AND gate in the last four columns of a full-size board, where
    // a half-size one has no holes any more.
    let mut s = Session::default();
    for (request, reply) in [
        (
            json!({"cmd": "new", "board": "full"}),
            json!({"board": "full"}),
        ),
        (
            json!({"cmd": "define_chip", "toml": AND_SPEC}),
            json!({"name": "MYAND", "pins": 8, "tests_passed": 4}),
        ),
        // Its pins count along row F and then back along row E.
        (
            json!({"cmd": "place", "kind": "myand", "at": "f60"}),
            json!({
                "id": "U1",
                "holes": ["F60", "F61", "F62", "F63", "E63", "E62", "E61", "E60"],
                "pins": {"A": "F60", "B": "F61", "Y": "F62", "GND": "F63", "VCC": "E60"},
            }),
        ),
        (
            json!({"cmd": "place", "kind": "power", "vcc": "t+50", "gnd": "t-50"}),
            json!({
                "id": "PWR1",
                "holes": ["T+50", "T-50"],
                "pins": {"vcc": "T+50", "gnd": "T-50"},
            }),
        ),
        (
            json!({"cmd": "clock", "target": "u1.a", "freq": "1MHz"}),
            json!({"hole": "F60", "period": "1us"}),
        ),
        (
            json!({"cmd": "drive", "target": "u1.b", "value": 1}),
            json!({"hole": "F61"}),
        ),
        (
            json!({"cmd": "watch", "target": "u1.y", "name": "out"}),
            json!({"name": "out", "hole": "F62"}),
        ),
        // The rail has 50 holes in groups of five, in the middle of the 63
        // columns. The one that is right above column 60 is the 49th.
        (
            json!({"cmd": "connect", "a": "a60", "b": "T+"}),
            json!({"id": "W1", "from": "A60", "to": "T+49"}),
        ),
        (
            json!({"cmd": "connect", "a": "U1.VCC", "b": "T+"}),
            json!({"id": null, "already_connected": true, "net": "VCC"}),
        ),
        (
            json!({"cmd": "connect", "a": "j63", "b": "t-49"}),
            json!({"id": "W2", "from": "J63", "to": "T-49"}),
        ),
        (
            json!({"cmd": "place", "kind": "resistor", "a": "j62", "b": "j50"}),
            json!({"id": "R1", "holes": ["J62", "J50"], "pins": {"a": "J62", "b": "J50"}}),
        ),
        (
            json!({"cmd": "update", "id": "r1", "b": "j45"}),
            json!({"id": "R1", "holes": ["J62", "J45"], "pins": {"a": "J62", "b": "J45"}}),
        ),
        // The clock goes up half way through and down at the end. The gate
        // follows it 5 ns later each time, and it takes as long to begin with.
        (
            json!({"cmd": "step", "duration": "1us"}),
            json!({"time_ps": 1_000_000, "time": "1us", "events": 4}),
        ),
        (
            json!({"cmd": "settle"}),
            json!({"time_ps": 1_005_000, "time": "1.005us", "events": 1}),
        ),
        (
            json!({"cmd": "trace"}),
            json!({"time_ps": 1_005_000, "probes": [{
                "name": "out",
                "hole": "F62",
                "changes": [[0, "Z"], [5_000, "0"], [505_000, "1"], [1_005_000, "0"]],
            }]}),
        ),
        // The signals before this one are the three pins that are not
        // connected, the far end of the resistor, and the two inputs.
        (
            json!({"cmd": "read", "target": "u1.y"}),
            json!({
                "target": "u1.y", "hole": "F62", "net": "N7",
                "level": "0", "strength": "strong", "code": "0",
            }),
        ),
        (
            json!({"cmd": "remove", "ids": ["r1", "w1", "w2"]}),
            json!({"removed": 3}),
        ),
        (
            json!({"cmd": "load", "project": {"parts": [
                {"id": "SCR1", "kind": "screen", "at": "A1"},
                {"id": "SCR2", "kind": "screen", "at": "A5"},
            ]}}),
            json!({"parts": 2}),
        ),
    ] {
        assert_eq!(ok(&mut s, request.clone()), reply, "{request}");
    }
}

#[test]
fn projects_round_trip_through_save_and_load() {
    let mut s = demo();
    let saved = ok(&mut s, json!({"cmd": "save"}));
    let project = &saved["project"];
    assert_eq!(project["schema_version"], 1);
    assert_eq!(project["board"], "half");
    assert_eq!(project["parts"].as_array().unwrap().len(), 12);
    // The saved form is plain and stable: fields in a fixed order, short ids.
    assert_eq!(
        serde_json::to_string(&project["parts"][0]).unwrap(),
        r#"{"id":"PWR1","kind":"power","vcc":"T+1","gnd":"T-1","volts":5}"#
    );
    assert_eq!(
        serde_json::to_string(&project["parts"][4]).unwrap(),
        r#"{"id":"W3","kind":"wire","from":"A10","to":"T+8","color":"red"}"#
    );

    let mut reloaded = Session::default();
    ok(&mut reloaded, json!({"cmd": "load", "project": project}));
    assert_eq!(ok(&mut reloaded, json!({"cmd": "save"})), saved);
    assert_eq!(
        ok(&mut reloaded, json!({"cmd": "netlist"})),
        ok(&mut s, json!({"cmd": "netlist"}))
    );
    ok(&mut reloaded, json!({"cmd": "settle"}));
    assert!(lit(&mut reloaded, "LED1"));

    // A project that breaks a rule is refused, and the session keeps its own.
    let mut broken = project.clone();
    broken["parts"][11]["cathode"] = json!("I20");
    assert_eq!(
        fails(&mut reloaded, json!({"cmd": "load", "project": broken})),
        "bad_placement"
    );
    assert_eq!(ok(&mut reloaded, json!({"cmd": "save"})), saved);
}

#[test]
fn a_file_that_is_loaded_and_saved_again_is_the_same_text() {
    // Written by hand, as docs/project-files.md has it: every kind of part
    // and every color, and values from a shunt to an insulator. The wires
    // are where there is room left for them: under the board of the ESP32.
    let file = r#"{
  "schema_version": 1,
  "board": "full",
  "parts": [
    {"id": "PWR1", "kind": "power", "vcc": "T+1", "gnd": "T-1", "volts": 5},
    {"id": "PWR2", "kind": "power", "vcc": "B+50", "gnd": "B-50", "volts": 3.3},
    {"id": "U1", "kind": "chip", "chip": "74HC00", "at": "F1"},
    {"id": "DS1", "kind": "seven_segment", "at": "H9", "color": "green"},
    {"id": "CPU1", "kind": "computer", "at": "G15", "firmware": {"elf": "fw_jump.elf", "kernel": "Image", "initrd": "rootfs.cpio", "bootargs": "quiet"}},
    {"id": "PI1", "kind": "raspberry_pi", "at": "G25", "firmware": {"kernel": "Image", "dtb": "pi4.dtb", "sd": "card.img"}},
    {"id": "ESP1", "kind": "esp32", "at": "A63", "firmware": {"image": "micropython.bin"}},
    {"id": "SCR1", "kind": "screen", "at": "A1"},
    {"id": "SW1", "kind": "button", "a": "G1", "b": "G3"},
    {"id": "SW2", "kind": "switch", "a": "H1", "b": "H3"},
    {"id": "SW3", "kind": "switch", "a": "I1", "b": "I3", "closed": true},
    {"id": "R1", "kind": "resistor", "a": "A8", "b": "A14", "ohms": 0.22},
    {"id": "R2", "kind": "resistor", "a": "B8", "b": "B14", "ohms": 4.7},
    {"id": "R3", "kind": "resistor", "a": "C8", "b": "C14", "ohms": 330},
    {"id": "R4", "kind": "resistor", "a": "D8", "b": "D14", "ohms": 2200000},
    {"id": "R5", "kind": "resistor", "a": "E8", "b": "E14", "ohms": 10000000000},
    {"id": "LED1", "kind": "led", "anode": "A15", "cathode": "J15", "color": "red"},
    {"id": "LED2", "kind": "led", "anode": "A16", "cathode": "J16", "color": "green"},
    {"id": "LED3", "kind": "led", "anode": "A17", "cathode": "J17", "color": "yellow"},
    {"id": "LED4", "kind": "led", "anode": "A18", "cathode": "J18", "color": "blue"},
    {"id": "LED5", "kind": "led", "anode": "A19", "cathode": "J19", "color": "white"},
    {"id": "LED6", "kind": "led", "anode": "A20", "cathode": "J20", "color": "orange"},
    {"id": "W1", "kind": "wire", "from": "C54", "to": "T+45", "color": "red"},
    {"id": "W2", "kind": "wire", "from": "C55", "to": "T-45", "color": "black"},
    {"id": "W3", "kind": "wire", "from": "C56", "to": "H56", "color": "yellow"},
    {"id": "W4", "kind": "wire", "from": "C57", "to": "H57", "color": "green"},
    {"id": "W5", "kind": "wire", "from": "C58", "to": "H58", "color": "blue"},
    {"id": "W6", "kind": "wire", "from": "C59", "to": "H59", "color": "orange"},
    {"id": "W7", "kind": "wire", "from": "C60", "to": "H60", "color": "white"},
    {"id": "W8", "kind": "wire", "from": "C61", "to": "H61", "color": "purple"},
    {"id": "W9", "kind": "wire", "from": "C62", "to": "H62", "color": "brown"},
    {"id": "W10", "kind": "wire", "from": "C63", "to": "H63", "color": "gray"}
  ]
}
"#;
    let project: Json = serde_json::from_str(file).unwrap();
    let mut s = Session::default();
    assert_eq!(
        ok(&mut s, json!({"cmd": "load", "project": project})),
        json!({"parts": project["parts"].as_array().unwrap().len()})
    );
    let saved = ok(&mut s, json!({"cmd": "save"}));
    assert_same(&saved["project"], &project, "project");
    let text = saved["text"].as_str().unwrap();
    for (line, expected) in text.lines().zip(file.lines()) {
        assert_eq!(line, expected);
    }
    assert_eq!(text, file);
}

#[test]
fn no_part_is_kept_in_a_color_that_the_library_does_not_have() {
    let mut s = Session::default();
    let library = ok(&mut s, json!({"cmd": "library"}));
    // Whoever draws a part goes by the name of its color. So one that is
    // written differently may be refused or put right, but not taken as it is.
    for color in ["Red", "RED", " red ", "", "pink"] {
        for (mut request, colors) in [
            (
                json!({"cmd": "place", "id": "X1", "kind": "wire", "from": "A1", "to": "A5"}),
                &library["wire_colors"],
            ),
            (
                json!({"cmd": "place", "id": "X1", "kind": "led", "anode": "A1", "cathode": "A5"}),
                &library["led_colors"],
            ),
            (
                json!({"cmd": "place", "id": "X1", "kind": "seven_segment", "at": "H1"}),
                &library["led_colors"],
            ),
        ] {
            // In a color from the list there is nothing wrong with the part.
            request["color"] = colors[0].clone();
            ok(&mut Session::default(), request.clone());

            request["color"] = json!(color);
            let mut s = Session::default();
            match s.execute(request.clone()) {
                Ok(_) => {
                    let kept = &part(&mut s, "X1")["color"];
                    let known = colors.as_array().unwrap().contains(kept);
                    assert!(known, "{request} is taken, with the color {kept}");
                }
                Err(e) => assert_eq!(e.code, "bad_part", "{request}"),
            }
        }
    }
}

#[test]
fn a_project_with_a_bad_chip_spec_in_it_is_refused() {
    let mut s = demo();
    let saved = ok(&mut s, json!({"cmd": "save"}));
    let mut short_of_a_pin = gate("GATE", "A");
    short_of_a_pin["pins"] = json!(["A", "NC", "Y"]);
    // No part on the board is one of these chips. The file is wrong all the
    // same, and is not opened as if it were right.
    for (name, spec) in [
        ("OTHER", gate("GATE", "A")),
        ("GATE", short_of_a_pin),
        ("74HC04", gate("74HC04", "!A")),
        ("74hc04", gate("74hc04", "!A")),
    ] {
        let mut project = saved["project"].clone();
        project["chips"] = json!({name: spec});
        assert_eq!(
            fails(&mut s, json!({"cmd": "load", "project": project})),
            "bad_spec",
            "{name}"
        );
    }
    assert_eq!(ok(&mut s, json!({"cmd": "save"})), saved);
}

#[test]
fn removing_parts_takes_their_lines_out_of_the_file_and_moves_no_others() {
    let mut s = demo();
    let text = |s: &mut Session| {
        let saved = ok(s, json!({"cmd": "save"}));
        saved["text"].as_str().unwrap().to_string()
    };
    let before = text(&mut s);
    ok(&mut s, json!({"cmd": "remove", "ids": ["PWR1", "R2"]}));
    let rest: Vec<&str> = before
        .lines()
        .filter(|line| !line.contains(r#""id": "PWR1""#) && !line.contains(r#""id": "R2""#))
        .collect();
    assert_eq!(text(&mut s).lines().collect::<Vec<_>>(), rest);
}

#[test]
fn undo_and_redo_walk_the_edit_history() {
    let mut s = demo();
    let full = ok(&mut s, json!({"cmd": "save"}));
    assert_eq!(fails(&mut s, json!({"cmd": "redo"})), "nothing_to_redo");

    ok(&mut s, json!({"cmd": "undo"}));
    let state = ok(&mut s, json!({"cmd": "state"}));
    assert_eq!(state["parts"].as_array().unwrap().len(), 11);
    assert_eq!(state["can_undo"], true);
    assert_eq!(state["can_redo"], true);

    ok(&mut s, json!({"cmd": "redo"}));
    assert_eq!(ok(&mut s, json!({"cmd": "save"})), full);

    for _ in 0..12 {
        ok(&mut s, json!({"cmd": "undo"}));
    }
    assert_eq!(
        ok(&mut s, json!({"cmd": "save"}))["project"]["parts"],
        json!([])
    );
    assert_eq!(fails(&mut s, json!({"cmd": "undo"})), "nothing_to_undo");

    // A new edit after undoing forks history: there is nothing left to redo.
    ok(&mut s, json!({"cmd": "redo"}));
    ok(
        &mut s,
        json!({"cmd": "place", "kind": "resistor", "a": "A1", "b": "A5"}),
    );
    assert_eq!(fails(&mut s, json!({"cmd": "redo"})), "nothing_to_redo");
    assert_eq!(
        ok(&mut s, json!({"cmd": "state"}))["parts"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn undo_goes_back_from_the_last_edit_however_many_there_were() {
    let mut s = Session::default();
    ok(
        &mut s,
        json!({"cmd": "place", "kind": "resistor", "a": "A1", "b": "A5", "ohms": 1}),
    );
    for ohms in 2..=300 {
        ok(&mut s, json!({"cmd": "update", "id": "R1", "ohms": ohms}));
    }
    // That is more than the history holds. What it has let go of are the
    // oldest steps: the latest are all there, one after the other.
    for ohms in (200..300).rev() {
        ok(&mut s, json!({"cmd": "undo"}));
        assert_eq!(part(&mut s, "R1")["ohms"], ohms);
    }
}

#[test]
fn the_version_moves_on_with_every_edit_and_every_new_project_and_only_then() {
    let mut s = Session::default();
    let version = |s: &mut Session| ok(s, json!({"cmd": "state"}))["version"].as_u64().unwrap();
    let project = ok(&mut s, json!({"cmd": "save"}))["project"].clone();
    let mut last = version(&mut s);
    for change in [
        json!({"cmd": "place", "kind": "button", "a": "A1", "b": "A5"}),
        json!({"cmd": "update", "id": "SW1", "b": "A9"}),
        json!({"cmd": "connect", "a": "A1", "b": "T+"}),
        json!({"cmd": "remove", "id": "W1"}),
        json!({"cmd": "undo"}),
        json!({"cmd": "redo"}),
        json!({"cmd": "define_chip", "toml": AND_SPEC}),
        // Whoever has worked something out for the board that was there (the
        // browser: its circuit board) has to see that this is another one.
        json!({"cmd": "new"}),
        json!({"cmd": "load", "project": project}),
    ] {
        ok(&mut s, change.clone());
        let now = version(&mut s);
        assert!(now > last, "{change}: still version {now}");
        last = now;
    }

    ok(
        &mut s,
        json!({"cmd": "place", "kind": "button", "a": "A1", "b": "A5"}),
    );
    let last = version(&mut s);
    for other in [
        json!({"cmd": "place", "kind": "led", "anode": "B1", "cathode": "B5", "dry_run": true}),
        json!({"cmd": "press", "id": "SW1"}),
        json!({"cmd": "drive", "target": "A1", "value": 1}),
        json!({"cmd": "step", "duration": "1us"}),
        json!({"cmd": "reset"}),
    ] {
        ok(&mut s, other.clone());
        assert_eq!(version(&mut s), last, "{other}");
    }
}

#[test]
fn connect_picks_tidy_free_holes() {
    let mut s = Session::default();
    ok(
        &mut s,
        json!({"cmd": "place", "kind": "power", "vcc": "T+1", "gnd": "T-1"}),
    );
    // Rail to rail: the first free hole, and the one across from it.
    assert_eq!(
        ok(&mut s, json!({"cmd": "connect", "a": "T+", "b": "B+"})),
        json!({"id": "W1", "from": "T+2", "to": "B+2"})
    );
    ok(
        &mut s,
        json!({"cmd": "place", "kind": "74HC00", "at": "F10"}),
    );
    // Pin to rail: the hole of the pin's strip nearest the rail.
    assert_eq!(
        ok(&mut s, json!({"cmd": "connect", "a": "U1.VCC", "b": "T+"})),
        json!({"id": "W2", "from": "A10", "to": "T+8"})
    );
    assert_eq!(
        ok(&mut s, json!({"cmd": "connect", "a": "T-", "b": "U1.GND"})),
        json!({"id": "W3", "from": "T-13", "to": "G16"})
    );
    // Pin to pin: the two holes facing each other.
    assert_eq!(
        ok(
            &mut s,
            json!({"cmd": "connect", "a": "U1.1Y", "b": "U1.2A"})
        ),
        json!({"id": "W4", "from": "G12", "to": "G13"})
    );
    // A named hole is used as given when it is free.
    assert_eq!(
        ok(
            &mut s,
            json!({"cmd": "connect", "a": "J20", "b": "J25", "color": "white"})
        ),
        json!({"id": "W5", "from": "J20", "to": "J25"})
    );
    // Supply wires default to red and black, signal wires to something else.
    let colors: Vec<String> = ["W1", "W2", "W3", "W4", "W5"]
        .iter()
        .map(|id| part(&mut s, id)["color"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(colors, ["red", "red", "black", "orange", "white"]);

    // Already the same net: nothing to do, and no wire is added.
    assert_eq!(
        ok(&mut s, json!({"cmd": "connect", "a": "U1.14", "b": "B+"})),
        json!({"id": null, "already_connected": true, "net": "VCC"})
    );
    assert_eq!(
        ok(&mut s, json!({"cmd": "state"}))["parts"]
            .as_array()
            .unwrap()
            .len(),
        7
    );
}

#[test]
fn a_wire_to_a_rail_is_red_for_plus_and_black_for_minus() {
    // There is no supply yet that would make one a VCC and the other a GND.
    let mut s = Session::default();
    for (hole, rail, color) in [
        ("A1", "T+", "red"),
        ("A2", "T-", "black"),
        ("J3", "B+", "red"),
        ("J4", "B-", "black"),
    ] {
        let wire = ok(&mut s, json!({"cmd": "connect", "a": hole, "b": rail}));
        let id = wire["id"].as_str().unwrap();
        assert_eq!(part(&mut s, id)["color"], color, "{rail}");
    }
}

#[test]
fn connect_reports_a_full_strip() {
    let mut s = Session::default();
    ok(
        &mut s,
        json!({"cmd": "place", "kind": "74HC00", "at": "F10"}),
    );
    for row in ["A", "B", "C", "D"] {
        ok(
            &mut s,
            json!({"cmd": "place", "kind": "resistor", "a": format!("{row}10"), "b": format!("{row}20")}),
        );
    }
    assert_eq!(
        fails(&mut s, json!({"cmd": "connect", "a": "U1.VCC", "b": "T+"})),
        "strip_full"
    );
    // From the other side of a resistor there is still room.
    let wire = ok(&mut s, json!({"cmd": "connect", "a": "R1.b", "b": "T+"}));
    assert_eq!(wire["from"], "E20");
}

#[test]
fn connect_reaches_every_strip_of_a_board_of_either_size() {
    for (board, columns, rail_holes) in [("half", 30, 25), ("full", 63, 50)] {
        let mut s = Session::default();
        ok(&mut s, json!({"cmd": "new", "board": board}));
        let layout = ok(&mut s, json!({"cmd": "layout"}));
        let strips = layout["strips"].as_array().unwrap();
        // Two strips of five holes in every column, and the four rails, in
        // whatever order they are listed.
        let mut sizes: Vec<usize> = strips
            .iter()
            .map(|strip| strip["holes"].as_array().unwrap().len())
            .collect();
        sizes.sort();
        assert_eq!(sizes, [vec![5; 2 * columns], vec![rail_holes; 4]].concat());
        // A wire from each to the next one, until all of them are one net.
        for pair in strips.windows(2) {
            let request =
                json!({"cmd": "connect", "a": pair[0]["holes"][0], "b": pair[1]["holes"][0]});
            let wire = ok(&mut s, request.clone());
            for (end, strip) in [("from", &pair[0]), ("to", &pair[1])] {
                let holes = strip["holes"].as_array().unwrap();
                assert!(
                    holes.contains(&wire[end]),
                    "{request} on a {board}-size board gives {wire}"
                );
            }
            assert_eq!(
                ok(&mut s, request.clone()),
                json!({"id": null, "already_connected": true, "net": "N1"}),
                "{request} once more"
            );
        }
        let netlist = ok(&mut s, json!({"cmd": "netlist", "all": true}));
        assert_eq!(netlist["nets"].as_array().unwrap().len(), 1);
        let mut joined = netlist["nets"][0]["strips"].as_array().unwrap().clone();
        let mut labels: Vec<Json> = strips.iter().map(|strip| strip["id"].clone()).collect();
        for list in [&mut joined, &mut labels] {
            list.sort_by_key(|label| label.to_string());
        }
        assert_eq!(joined, labels);
    }
}

#[test]
fn wires_on_a_second_supply_are_red_and_black_too() {
    let mut s = Session::default();
    // Both supplies on strips of their own: on a rail, a wire has its color
    // from the rail.
    run(
        &mut s,
        &[
            json!({"cmd": "place", "kind": "power", "vcc": "A1", "gnd": "A2"}),
            json!({"cmd": "place", "kind": "power", "vcc": "A3", "gnd": "A4"}),
        ],
    );
    for (terminal, hole, color) in [
        ("PWR1.vcc", "J10", "red"),
        ("PWR1.gnd", "J11", "black"),
        ("PWR2.vcc", "J12", "red"),
        ("PWR2.gnd", "J13", "black"),
    ] {
        let wire = ok(&mut s, json!({"cmd": "connect", "a": terminal, "b": hole}));
        let id = wire["id"].as_str().unwrap();
        assert_eq!(part(&mut s, id)["color"], color, "{terminal}");
    }
}

#[test]
fn clocks_and_probes_record_waveforms() {
    let mut s = demo();
    ok(
        &mut s,
        json!({"cmd": "watch", "target": "U1.1Y", "name": "y"}),
    );
    assert_eq!(
        ok(&mut s, json!({"cmd": "watch", "target": "U1.1A"}))["name"],
        "U1.1A"
    );
    assert_eq!(
        fails(&mut s, json!({"cmd": "watch", "target": "A1", "name": "y"})),
        "duplicate_name"
    );

    ok(
        &mut s,
        json!({"cmd": "drive", "target": "U1.1B", "value": 1}),
    );
    let clock = ok(
        &mut s,
        json!({"cmd": "clock", "target": "U1.1A", "freq": "10MHz"}),
    );
    assert_eq!(clock, json!({"hole": "F10", "period": "100ns"}));
    let stepped = ok(&mut s, json!({"cmd": "step", "duration": "1us"}));
    assert_eq!(stepped["time"], "1us");

    let trace = ok(&mut s, json!({"cmd": "trace"}));
    assert_eq!(trace["time_ps"], 1_000_000);
    assert_eq!(trace["probes"][0]["name"], "y");
    // The output follows the clock, inverted and 9 ns late.
    let y: Vec<(u64, String)> = trace["probes"][0]["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c[0].as_u64().unwrap(), c[1].as_str().unwrap().to_string()))
        .collect();
    assert_eq!(y[0], (0, "Z".to_string()));
    assert_eq!(y[1], (9_000, "1".to_string()));
    assert_eq!(y[2], (59_000, "0".to_string()));
    assert_eq!(y[3], (109_000, "1".to_string()));
    assert_eq!(y.len(), 21);
    // The clock was clipped on at time zero, replacing the pull-down's weak
    // 0 ("L") with a strong one in the same instant; only the result shows.
    let a = trace["probes"][1]["changes"].as_array().unwrap();
    assert_eq!(a[0], json!([0, "0"]));
    assert_eq!(a[1], json!([50_000, "1"]));

    let vcd = ok(&mut s, json!({"cmd": "trace", "format": "vcd"}));
    let vcd = vcd["vcd"].as_str().unwrap();
    assert!(vcd.contains("$timescale 1ps $end"));
    assert!(vcd.contains("$var wire 1 ! y $end"));
    assert!(vcd.contains("$var wire 1 \" U1_1A $end"));
    assert!(vcd.contains("#59000\n0!\n"));

    ok(&mut s, json!({"cmd": "unwatch", "name": "y"}));
    assert_eq!(
        fails(&mut s, json!({"cmd": "unwatch", "name": "y"})),
        "unknown_probe"
    );

    // Reset: time zero, no drivers, an empty trace for what is still watched.
    ok(&mut s, json!({"cmd": "reset"}));
    let state = ok(&mut s, json!({"cmd": "state"}));
    assert_eq!(state["time"], "0s");
    assert_eq!(state["drivers"], json!([]));
    assert_eq!(state["probes"].as_array().unwrap().len(), 1);

    for bad in [
        json!({"cmd": "clock", "target": "A1"}),
        json!({"cmd": "clock", "target": "A1", "period": "1us", "freq": "1MHz"}),
    ] {
        assert_eq!(fails(&mut s, bad), "bad_request");
    }
    assert_eq!(
        fails(
            &mut s,
            json!({"cmd": "clock", "target": "A1", "period": "1ps"})
        ),
        "bad_time"
    );
    assert_eq!(
        fails(
            &mut s,
            json!({"cmd": "clock", "target": "A1", "period": "1us", "duty": 1.5})
        ),
        "bad_value"
    );
    ok(
        &mut s,
        json!({"cmd": "clock", "target": "A1", "freq": 1000}),
    );
}

#[test]
fn a_frequency_may_be_a_number_of_hertz() {
    let mut s = Session::default();
    for (freq, period) in [
        (json!(1), "1s"),
        (json!(0.5), "2s"),
        (json!(2.5), "400ms"),
        (json!(1e6), "1us"),
    ] {
        let clock = ok(
            &mut s,
            json!({"cmd": "clock", "target": "A1", "freq": freq}),
        );
        assert_eq!(clock["period"], period, "{freq} Hz");
    }
    for freq in [json!(0), json!(-0.5)] {
        assert_eq!(
            fails(
                &mut s,
                json!({"cmd": "clock", "target": "A1", "freq": freq})
            ),
            "bad_time",
            "{freq} Hz"
        );
    }
}

#[test]
fn a_time_has_a_unit_or_is_a_number_of_nanoseconds() {
    for (ways, time_ps, time) in [
        (
            json!(["1500ps", "1.5ns", " 1.5 ns ", "0.0015us", 1.5]),
            1_500,
            "1.5ns",
        ),
        (json!(["20ns", "0.02us", 20]), 20_000, "20ns"),
        (
            json!(["3ms", "3000us", "0.003s", 3_000_000]),
            3_000_000_000_u64,
            "3ms",
        ),
    ] {
        for written in ways.as_array().unwrap() {
            let mut s = Session::default();
            assert_eq!(
                ok(
                    &mut s,
                    json!({"cmd": "clock", "target": "A1", "period": written})
                ),
                json!({"hole": "A1", "period": time}),
                "a period of {written}"
            );
            // In one period the clock goes up and down again.
            assert_eq!(
                ok(&mut s, json!({"cmd": "step", "duration": written})),
                json!({"time_ps": time_ps, "time": time, "events": 2}),
                "a step of {written}"
            );
        }
    }

    // Nothing else is a time, and neither is what lies before zero or beyond
    // all that can be counted.
    let mut s = Session::default();
    for wrong in [
        json!("20"),
        json!("ns"),
        json!("20 parsecs"),
        json!(""),
        json!(true),
        json!(-1),
        json!(-1.5),
        json!("-1ns"),
        json!(1e300),
        json!("1e300s"),
    ] {
        for request in [
            json!({"cmd": "step", "duration": wrong}),
            json!({"cmd": "settle", "max": wrong}),
            json!({"cmd": "clock", "target": "A1", "period": wrong}),
        ] {
            let reply = s.execute_json(&request.to_string());
            let error = serde_json::from_str::<Json>(&reply).unwrap()["error"].clone();
            assert_eq!(error["code"], "bad_request", "{request}");
            // The message is for people. The code stands beside it, not in it.
            let message = error["message"].as_str().unwrap();
            assert!(!message.contains("[bad_"), "{request}: {message}");
        }
    }
    let state = ok(&mut s, json!({"cmd": "state"}));
    assert_eq!(state["time_ps"], 0);
    assert_eq!(state["drivers"], json!([]));
}

#[test]
fn a_clock_goes_high_and_low_in_every_period_however_lopsided_it_is() {
    // Of the 1000 ps of a period one is left for the shorter part, though
    // these duties, to the nearest picosecond, would leave it nothing.
    for (duty, changes) in [
        (
            0.9999,
            json!([[0, "0"], [1, "1"], [1000, "0"], [1001, "1"], [2000, "0"]]),
        ),
        (
            0.0001,
            json!([[0, "0"], [999, "1"], [1000, "0"], [1999, "1"], [2000, "0"]]),
        ),
    ] {
        let mut s = Session::default();
        run(
            &mut s,
            &[
                json!({"cmd": "clock", "target": "A1", "period": "1ns", "duty": duty}),
                json!({"cmd": "watch", "target": "A1"}),
                json!({"cmd": "step", "duration": "2ns"}),
            ],
        );
        let trace = ok(&mut s, json!({"cmd": "trace"}));
        assert_eq!(trace["probes"][0]["changes"], changes, "duty {duty}");
    }
    // If there is nothing at all for one of the two, it is no clock.
    let mut s = Session::default();
    for duty in [0, 1] {
        let request = json!({"cmd": "clock", "target": "A1", "period": "1ns", "duty": duty});
        assert_eq!(fails(&mut s, request), "bad_value", "duty {duty}");
    }
}

#[test]
fn a_trace_begins_with_the_watch_and_has_every_change_that_lasts() {
    let mut s = Session::default();
    let trace = |s: &mut Session| {
        let trace = ok(s, json!({"cmd": "trace"}));
        trace["probes"][0]["changes"].clone()
    };
    run(
        &mut s,
        &[
            json!({"cmd": "place", "kind": "power", "vcc": "T+1", "gnd": "T-1"}),
            json!({"cmd": "place", "kind": "button", "a": "T+5", "b": "A5"}),
            json!({"cmd": "step", "duration": "5ns"}),
            json!({"cmd": "watch", "target": "A5"}),
        ],
    );
    assert_eq!(trace(&mut s), json!([[5_000, "Z"]]));

    // Pressed and let go in the same instant: that lasted no time at all.
    run(
        &mut s,
        &[
            json!({"cmd": "step", "duration": "5ns"}),
            json!({"cmd": "press", "id": "SW1"}),
            json!({"cmd": "release", "id": "SW1"}),
        ],
    );
    assert_eq!(trace(&mut s), json!([[5_000, "Z"]]));

    // Then it is held down, until an edit takes away the only thing on the
    // board that drives anything.
    run(
        &mut s,
        &[
            json!({"cmd": "press", "id": "SW1"}),
            json!({"cmd": "step", "duration": "5ns"}),
            json!({"cmd": "remove", "id": "PWR1"}),
        ],
    );
    assert_eq!(
        trace(&mut s),
        json!([[5_000, "Z"], [10_000, "1"], [15_000, "Z"]])
    );
}

#[test]
fn a_waveform_is_the_same_in_a_trace_and_in_a_vcd_file() {
    let mut s = Session::default();
    run(
        &mut s,
        &[
            json!({"cmd": "place", "kind": "power", "vcc": "T+1", "gnd": "T-1"}),
            json!({"cmd": "watch", "target": "a5", "name": "bus"}),
        ],
    );
    // The part of the file that comes after the names.
    let dump = |s: &mut Session| -> String {
        let file = ok(s, json!({"cmd": "trace", "format": "vcd"}));
        let text = file["vcd"].as_str().unwrap();
        let (head, dump) = text.split_once("$enddefinitions $end\n").unwrap();
        assert!(head.contains("$var wire 1 ! bus $end\n"), "{head}");
        dump.to_string()
    };
    // A net is taken from one level to the next, a picosecond for each: there
    // is nothing shorter. A VCD file has only four levels, so in there a weak
    // one looks like a strong one.
    let (mut changes, mut written) = (Vec::new(), String::new());
    for (request, code, level) in [
        (json!({"cmd": "state"}), "Z", "z"),
        (
            json!({"cmd": "place", "kind": "resistor", "a": "B5", "b": "T+5"}),
            "H",
            "1",
        ),
        (
            json!({"cmd": "place", "kind": "resistor", "a": "C5", "b": "T-5"}),
            "W",
            "x",
        ),
        (json!({"cmd": "remove", "id": "R1"}), "L", "0"),
        (
            json!({"cmd": "drive", "target": "D5", "value": 1}),
            "1",
            "1",
        ),
        (
            json!({"cmd": "drive", "target": "D5", "value": 0}),
            "0",
            "0",
        ),
        (
            json!({"cmd": "drive", "target": "E5", "value": 1}),
            "X",
            "x",
        ),
    ] {
        ok(&mut s, request);
        let now = changes.len();
        changes.push(json!([now, code]));
        written += &format!("#{now}\n{level}!\n");
        assert_eq!(
            ok(&mut s, json!({"cmd": "trace", "format": "json"})),
            json!({"time_ps": now, "probes": [{"name": "bus", "hole": "A5", "changes": changes}]})
        );
        assert_eq!(dump(&mut s), written);
        // When time goes on, the file goes on to the present as well.
        ok(&mut s, json!({"cmd": "step", "duration": "1ps"}));
        assert_eq!(dump(&mut s), format!("{written}#{}\n", now + 1));
    }
}

const AND_SPEC: &str = r#"
name = "MYAND"
title = "One 2-input AND gate"
package = "DIP-8"
pins = ["A", "B", "Y", "GND", "NC", "NC", "NC", "VCC"]
delay_ns = 5

[power]
vcc = "VCC"
gnd = "GND"

[[output]]
pin = "Y"
expr = "A & B"

[[test]]
name = "truth table"
inputs = ["A", "B"]
outputs = ["Y"]
vectors = ["00 0", "01 0", "10 0", "11 1"]
"#;

/// A chip that needs no supply: its pin Y gives `expr`, of what is at pin A.
fn gate(name: &str, expr: &str) -> Json {
    json!({
        "name": name, "package": "DIP-4", "pins": ["A", "NC", "NC", "Y"],
        "output": [{"pin": "Y", "expr": expr}],
    })
}

#[test]
fn custom_chips_are_tested_on_import_and_travel_with_the_project() {
    let mut s = Session::default();
    let defined = ok(&mut s, json!({"cmd": "define_chip", "toml": AND_SPEC}));
    assert_eq!(
        defined,
        json!({"name": "MYAND", "pins": 8, "tests_passed": 4})
    );

    run(
        &mut s,
        &[
            json!({"cmd": "place", "kind": "power", "vcc": "T+1", "gnd": "T-1"}),
            json!({"cmd": "place", "kind": "myand", "at": "F5"}),
            json!({"cmd": "connect", "a": "U1.VCC", "b": "T+"}),
            json!({"cmd": "connect", "a": "U1.GND", "b": "T-"}),
            json!({"cmd": "drive", "target": "U1.A", "value": 1}),
            json!({"cmd": "drive", "target": "U1.B", "value": 1}),
            json!({"cmd": "settle"}),
        ],
    );
    assert_eq!(part(&mut s, "U1")["chip"], "MYAND");
    assert_eq!(level(&mut s, "U1.Y"), "1");
    let library = ok(&mut s, json!({"cmd": "library"}));
    let chip = library["chips"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "MYAND")
        .unwrap();
    assert_eq!(chip["builtin"], false);
    assert_eq!(
        chip["pins"][2],
        json!({"n": 3, "name": "Y", "role": "output"})
    );

    // The spec is embedded in the saved project, so the file stands alone.
    let saved = ok(&mut s, json!({"cmd": "save"}));
    assert_eq!(
        saved["project"]["chips"]["MYAND"]["output"][0]["expr"],
        "A & B"
    );
    let mut elsewhere = Session::default();
    ok(
        &mut elsewhere,
        json!({"cmd": "load", "project": saved["project"]}),
    );
    ok(
        &mut elsewhere,
        json!({"cmd": "drive", "target": "U1.A", "value": 1}),
    );
    ok(
        &mut elsewhere,
        json!({"cmd": "drive", "target": "U1.B", "value": 0}),
    );
    ok(&mut elsewhere, json!({"cmd": "settle"}));
    assert_eq!(level(&mut elsewhere, "U1.Y"), "0");

    // Undoing the import takes the chip out of the library again... but not
    // while it is on the board.
    let mut fresh = Session::default();
    ok(&mut fresh, json!({"cmd": "define_chip", "toml": AND_SPEC}));
    ok(&mut fresh, json!({"cmd": "undo"}));
    assert_eq!(
        fails(
            &mut fresh,
            json!({"cmd": "place", "kind": "chip", "chip": "MYAND", "at": "F5"})
        ),
        "unknown_chip"
    );
}

#[test]
fn a_chip_that_is_defined_anew_starts_afresh() {
    // The flip-flop of docs/chip-specs.md, at first without its output Q_n.
    let define = |outputs: Json| {
        json!({"cmd": "define_chip", "spec": {
            "name": "DFF1",
            "package": "DIP-8",
            "pins": ["D", "CLK", "CLR_n", "GND", "NC", "Q_n", "Q", "VCC"],
            "power": {"vcc": "VCC", "gnd": "GND"},
            "register": [{"name": "ff", "clock": "CLK", "next": "D", "clear": "!CLR_n"}],
            "output": outputs,
        }})
    };
    let mut s = Session::default();
    run(
        &mut s,
        &[
            define(json!([{"pin": "Q", "expr": "ff"}])),
            json!({"cmd": "place", "kind": "power", "vcc": "T+1", "gnd": "T-1"}),
            json!({"cmd": "place", "kind": "DFF1", "at": "F5"}),
            json!({"cmd": "connect", "a": "U1.VCC", "b": "T+"}),
            json!({"cmd": "connect", "a": "U1.GND", "b": "T-"}),
            json!({"cmd": "drive", "target": "U1.CLR_n", "value": 1}),
            json!({"cmd": "drive", "target": "U1.D", "value": 1}),
            json!({"cmd": "drive", "target": "U1.CLK", "value": 0}),
            json!({"cmd": "drive", "target": "U1.CLK", "value": 1}),
        ],
    );
    let held = |s: &mut Session| part(s, "U1")["state"]["registers"]["ff"].clone();
    assert_eq!(held(&mut s), "1");

    // With another output it is another chip. It knows nothing of what the
    // old one held, and works as it is described now.
    ok(
        &mut s,
        define(json!([{"pin": "Q", "expr": "ff"}, {"pin": "Q_n", "expr": "!ff"}])),
    );
    assert_eq!(held(&mut s), "X");
    ok(
        &mut s,
        json!({"cmd": "drive", "target": "U1.CLR_n", "value": 0}),
    );
    ok(&mut s, json!({"cmd": "settle"}));
    assert_eq!(level(&mut s, "U1.Q"), "0");
    assert_eq!(level(&mut s, "U1.Q_n"), "1");
}

#[test]
fn a_spec_that_fails_its_own_tests_is_refused() {
    let mut s = Session::default();
    let before = ok(&mut s, json!({"cmd": "library"}));

    let wrong = AND_SPEC.replace("A & B", "A | B");
    let error = s
        .execute(json!({"cmd": "define_chip", "toml": wrong}))
        .unwrap_err();
    assert_eq!(error.code, "spec_test_failed");
    assert!(
        error.message.contains("fails 2 of its own test checks"),
        "{}",
        error.message
    );
    assert!(
        error
            .message
            .contains("vector 2 (\"01 0\"): Y is 1, expected 0"),
        "{}",
        error.message
    );

    assert_eq!(
        fails(&mut s, json!({"cmd": "define_chip", "toml": "name = 5"})),
        "bad_spec"
    );
    assert_eq!(fails(&mut s, json!({"cmd": "define_chip"})), "bad_request");
    let builtin = AND_SPEC.replace("MYAND", "74HC00");
    assert_eq!(
        fails(&mut s, json!({"cmd": "define_chip", "toml": builtin})),
        "bad_spec"
    );
    assert_eq!(ok(&mut s, json!({"cmd": "library"})), before);

    // A spec may come as JSON, and may lack tests; that earns a warning.
    let untested = json!({
        "name": "BUF1", "package": "DIP-4", "pins": ["A", "NC", "NC", "Y"],
        "output": [{"pin": "Y", "expr": "A"}],
    });
    let defined = ok(&mut s, json!({"cmd": "define_chip", "spec": untested}));
    assert_eq!(defined["tests_passed"], 0);
    assert!(
        defined["warning"]
            .as_str()
            .unwrap()
            .contains("no test vectors")
    );
}

#[test]
fn a_chip_has_as_many_tests_as_there_are_vectors_in_its_tables() {
    let mut s = Session::default();
    let listed = |s: &mut Session, name: &str| {
        let library = ok(s, json!({"cmd": "library"}));
        let chips = library["chips"].as_array().unwrap();
        let chip = chips.iter().find(|chip| chip["name"] == name).unwrap();
        chip["tests"].clone()
    };
    // Four gates, each with the four rows of a NAND's function table.
    assert_eq!(listed(&mut s, "74HC00"), 16);

    // The four rows of an AND, and two more in a table of their own.
    let two_tables = format!(
        r#"{AND_SPEC}
[[test]]
name = "with B left open"
inputs = ["A"]
outputs = ["Y"]
vectors = ["0 0", "1 X"]
"#
    );
    let defined = ok(&mut s, json!({"cmd": "define_chip", "toml": two_tables}));
    assert_eq!(defined["tests_passed"], 6);
    assert_eq!(listed(&mut s, "MYAND"), 6);

    // A table with nothing in it is no test: the warning is the same as for
    // a spec without any.
    let mut untested = gate("BUF1", "A");
    let warned = ok(&mut s, json!({"cmd": "define_chip", "spec": untested}));
    untested["test"] = json!([{"inputs": ["A"], "outputs": ["Y"], "vectors": []}]);
    let defined = ok(&mut s, json!({"cmd": "define_chip", "spec": untested}));
    assert_eq!(defined["tests_passed"], 0);
    assert!(defined["warning"].is_string());
    assert_eq!(defined, warned);
}

#[test]
fn an_imported_chip_is_in_the_library_with_all_that_its_spec_says() {
    let mut s = Session::default();
    // It has a pin for every role that a pin can have, and a wide package.
    let spec = json!({
        "name": "MYBUS",
        "title": "One-bit bus transceiver",
        "description": "Passes A on to B, or B to A.",
        "aliases": ["BUS1", "BUS1A"],
        "package": "DIP-8W",
        "pins": ["DIR", "A", "B", "GND", "NC", "BUSY", "OE_n", "VCC"],
        "power": {"vcc": "VCC", "gnd": "GND"},
        "output": [
            {"pin": "B", "expr": "A", "enable": "!OE_n & DIR"},
            {"pin": "A", "expr": "B", "enable": "!OE_n & !DIR"},
            {"pin": "BUSY", "expr": "!OE_n"},
        ],
        "test": [{
            "inputs": ["OE_n", "DIR", "A", "B"],
            "outputs": ["A", "B", "BUSY"],
            "vectors": ["011Z 111", "00Z0 001", "111Z 1Z0"],
        }],
    });
    ok(&mut s, json!({"cmd": "define_chip", "spec": spec}));
    let library = ok(&mut s, json!({"cmd": "library"}));
    let chips = library["chips"].as_array().unwrap();
    let listed = chips.iter().find(|chip| chip["name"] == "MYBUS").unwrap();
    let expected = json!({
        "name": "MYBUS",
        "title": "One-bit bus transceiver",
        "description": "Passes A on to B, or B to A.",
        "aliases": ["BUS1", "BUS1A"],
        "package": "DIP-8W",
        // From one row of pins to the other it is 0.6", or six holes.
        "width": 6,
        "builtin": false,
        "tests": 3,
        "pins": [
            {"n": 1, "name": "DIR", "role": "input"},
            {"n": 2, "name": "A", "role": "bidir"},
            {"n": 3, "name": "B", "role": "bidir"},
            {"n": 4, "name": "GND", "role": "gnd"},
            {"n": 5, "name": "NC", "role": "unused"},
            {"n": 6, "name": "BUSY", "role": "output"},
            {"n": 7, "name": "OE_n", "role": "input"},
            {"n": 8, "name": "VCC", "role": "vcc"},
        ],
    });
    assert_same(listed, &expected, "MYBUS");
}

#[test]
fn unconnected_pins_take_a_hole_but_are_not_called_by_name() {
    let mut s = Session::default();
    ok(&mut s, json!({"cmd": "define_chip", "toml": AND_SPEC}));
    assert_eq!(
        ok(&mut s, json!({"cmd": "place", "kind": "MYAND", "at": "F5"})),
        json!({
            "id": "U1",
            "holes": ["F5", "F6", "F7", "F8", "E8", "E7", "E6", "E5"],
            "pins": {"A": "F5", "B": "F6", "Y": "F7", "GND": "F8", "VCC": "E5"},
        })
    );
    // There are three of them: which one would it be?
    assert_eq!(
        fails(&mut s, json!({"cmd": "read", "target": "U1.NC"})),
        "unknown_pin"
    );
}

#[test]
fn a_chip_on_the_board_is_redefined_only_if_the_new_one_fits() {
    let mut s = Session::default();
    let define = |pins: usize| {
        let names: Vec<String> = (1..=pins).map(|n| format!("P{n}")).collect();
        let spec = json!({"name": "BOX", "package": format!("DIP-{pins}"), "pins": names});
        json!({"cmd": "define_chip", "spec": spec})
    };
    run(
        &mut s,
        &[
            define(4),
            json!({"cmd": "place", "kind": "BOX", "at": "F1"}),
            json!({"cmd": "place", "kind": "resistor", "a": "F3", "b": "F9"}),
        ],
    );
    let before = ok(&mut s, json!({"cmd": "state"}));
    // With six pins its third would have to go in F3, where the resistor is.
    assert_eq!(fails(&mut s, define(6)), "hole_occupied");
    assert_eq!(ok(&mut s, json!({"cmd": "state"})), before);

    ok(&mut s, json!({"cmd": "remove", "id": "R1"}));
    ok(&mut s, define(6));
    assert_eq!(part(&mut s, "U1")["pins"][2]["hole"], "F3");
}

#[test]
fn defining_a_chip_again_changes_the_ones_on_the_board() {
    let mut s = Session::default();
    run(
        &mut s,
        &[
            json!({"cmd": "define_chip", "toml": AND_SPEC}),
            json!({"cmd": "place", "kind": "power", "vcc": "T+1", "gnd": "T-1"}),
            json!({"cmd": "place", "kind": "MYAND", "at": "F5"}),
            json!({"cmd": "connect", "a": "U1.VCC", "b": "T+"}),
            json!({"cmd": "connect", "a": "U1.GND", "b": "T-"}),
            json!({"cmd": "drive", "target": "U1.A", "value": 1}),
            json!({"cmd": "drive", "target": "U1.B", "value": 0}),
            json!({"cmd": "settle"}),
        ],
    );
    assert_eq!(level(&mut s, "U1.Y"), "0");

    // The same part number, but an OR gate from now on.
    let or_gate = AND_SPEC
        .replace("A & B", "A | B")
        .replace(r#""01 0", "10 0""#, r#""01 1", "10 1""#);
    ok(&mut s, json!({"cmd": "define_chip", "toml": or_gate}));
    ok(&mut s, json!({"cmd": "settle"}));
    assert_eq!(level(&mut s, "U1.Y"), "1");

    // It is an edit like any other, and can be taken back and made again.
    for (cmd, output) in [("undo", "0"), ("redo", "1")] {
        ok(&mut s, json!({"cmd": cmd}));
        ok(&mut s, json!({"cmd": "settle"}));
        assert_eq!(level(&mut s, "U1.Y"), output, "after {cmd}");
    }
}

#[test]
fn update_moves_parts_and_changes_parameters() {
    let mut s = demo();
    ok(&mut s, json!({"cmd": "update", "id": "R3", "ohms": 220}));
    assert_eq!(part(&mut s, "R3")["ohms"], 220);
    ok(
        &mut s,
        json!({"cmd": "update", "id": "led1", "color": "green"}),
    );
    assert_eq!(part(&mut s, "LED1")["color"], "green");
    assert_eq!(
        fails(
            &mut s,
            json!({"cmd": "update", "id": "LED1", "color": "pink"})
        ),
        "bad_part"
    );
    assert_eq!(
        fails(&mut s, json!({"cmd": "update", "id": "LED1", "ohms": 5})),
        "bad_part"
    );
    assert_eq!(
        fails(&mut s, json!({"cmd": "update", "id": "LED1"})),
        "bad_request"
    );

    // Pull the chip out and plug it in two columns to the right: the wires
    // stay where they were, so it loses power.
    ok(&mut s, json!({"cmd": "update", "id": "U1", "at": "F18"}));
    ok(&mut s, json!({"cmd": "settle"}));
    assert_eq!(part(&mut s, "U1")["pins"][0]["hole"], "F18");
    assert_eq!(part(&mut s, "U1")["state"]["powered"], false);
    assert!(codes(&mut s).contains(&"unpowered".to_string()));
    ok(&mut s, json!({"cmd": "undo"}));
    ok(&mut s, json!({"cmd": "settle"}));
    assert_eq!(part(&mut s, "U1")["state"]["powered"], true);
    assert!(lit(&mut s, "LED1"));
}

#[test]
fn a_chip_is_kept_under_its_real_part_number_whatever_alias_was_typed() {
    let mut s = Session::default();
    ok(
        &mut s,
        json!({"cmd": "place", "kind": "chip", "chip": "7400", "at": "F10"}),
    );
    assert_eq!(part(&mut s, "U1")["chip"], "74HC00");
    ok(
        &mut s,
        json!({"cmd": "update", "id": "U1", "chip": "74ls08"}),
    );
    assert_eq!(part(&mut s, "U1")["chip"], "74HC08");
    assert_eq!(
        ok(&mut s, json!({"cmd": "save"}))["project"]["parts"],
        json!([{"id": "U1", "kind": "chip", "chip": "74HC08", "at": "F10"}])
    );
}

#[test]
fn oscillation_is_reported_not_endured() {
    let mut s = Session::default();
    run(
        &mut s,
        &[
            json!({"cmd": "place", "kind": "power", "vcc": "T+1", "gnd": "T-1"}),
            json!({"cmd": "place", "kind": "74HC00", "at": "F10"}),
            json!({"cmd": "connect", "a": "U1.VCC", "b": "T+"}),
            json!({"cmd": "connect", "a": "U1.GND", "b": "T-"}),
            // Output fed back to one input: a ring oscillator gated by 1A.
            json!({"cmd": "connect", "a": "U1.1Y", "b": "U1.1B"}),
            json!({"cmd": "drive", "target": "U1.1A", "value": 0}),
            json!({"cmd": "settle"}),
        ],
    );
    assert_eq!(level(&mut s, "U1.1Y"), "1");
    ok(
        &mut s,
        json!({"cmd": "drive", "target": "U1.1A", "value": 1}),
    );
    let error = s
        .execute(json!({"cmd": "settle", "max": "1us"}))
        .unwrap_err();
    assert_eq!(error.code, "not_settled");
    let error = s
        .execute(json!({"cmd": "step", "duration": "1s", "max_events": 1000}))
        .unwrap_err();
    assert_eq!(error.code, "event_budget");
    assert!(
        error.message.contains("after 1000 events"),
        "{}",
        error.message
    );
    // The same budget is plenty once the loop is gated off again.
    ok(
        &mut s,
        json!({"cmd": "drive", "target": "U1.1A", "value": 0}),
    );
    ok(
        &mut s,
        json!({"cmd": "step", "duration": "1s", "max_events": 1000}),
    );
    assert_eq!(level(&mut s, "U1.1Y"), "1");
}

#[test]
fn a_step_counts_its_own_events_and_stops_after_five_million() {
    let mut s = Session::default();
    // Twenty clocks that go up and down once a microsecond: forty events.
    for column in 1..=20 {
        ok(
            &mut s,
            json!({"cmd": "clock", "target": format!("A{column}"), "period": "1us"}),
        );
    }
    for _ in 0..2 {
        let stepped = ok(&mut s, json!({"cmd": "step", "duration": "1us"}));
        assert_eq!(stepped["events"], 40);
    }
    // At forty a microsecond, five million of them last for 125 ms.
    assert_eq!(
        fails(&mut s, json!({"cmd": "step", "duration": "1s"})),
        "event_budget"
    );
    assert_eq!(ok(&mut s, json!({"cmd": "state"}))["time"], "125.002ms");
}

#[test]
fn settle_waits_for_a_millisecond_unless_told_otherwise() {
    let slow = |delay_us: u64| {
        let mut spec = gate("SLOW", "A");
        spec["delay_ns"] = json!(delay_us * 1000);
        let mut s = Session::default();
        run(
            &mut s,
            &[
                json!({"cmd": "define_chip", "spec": spec}),
                json!({"cmd": "place", "kind": "SLOW", "at": "F10"}),
                json!({"cmd": "drive", "target": "U1.A", "value": 1}),
            ],
        );
        s
    };
    let mut s = slow(999);
    assert_eq!(ok(&mut s, json!({"cmd": "settle"}))["time"], "999us");
    assert_eq!(level(&mut s, "U1.Y"), "1");
    // It is counted from the command on, whatever the time is by then.
    run(
        &mut s,
        &[
            json!({"cmd": "step", "duration": "5ms"}),
            json!({"cmd": "drive", "target": "U1.A", "value": 0}),
        ],
    );
    assert_eq!(ok(&mut s, json!({"cmd": "settle"}))["time"], "6.998ms");
    // Two microseconds more are too many.
    let mut s = slow(1001);
    assert_eq!(fails(&mut s, json!({"cmd": "settle"})), "not_settled");
    let mut s = slow(1001);
    let settled = ok(&mut s, json!({"cmd": "settle", "max": "2ms"}));
    assert_eq!(settled["time"], "1.001ms");
    // It can be told a number of events as well. A clock that goes up or down
    // every 50 us has done so 19 times when the chip's own event comes.
    for (max_events, refused) in [(20, None), (19, Some("not_settled"))] {
        let mut s = slow(999);
        ok(
            &mut s,
            json!({"cmd": "clock", "target": "A1", "period": "100us"}),
        );
        let settled = s.execute(json!({"cmd": "settle", "max_events": max_events}));
        let error = settled.err().map(|e| e.code);
        assert_eq!(error, refused, "within {max_events} events");
    }
}

#[test]
fn the_same_commands_always_give_the_same_result() {
    let script = || {
        let mut s = demo();
        run(
            &mut s,
            &[
                json!({"cmd": "watch", "target": "U1.1Y"}),
                json!({"cmd": "clock", "target": "U1.1A", "period": "70ns", "duty": 0.3}),
                json!({"cmd": "clock", "target": "U1.1B", "freq": "3MHz"}),
                json!({"cmd": "step", "duration": "5us"}),
                json!({"cmd": "press", "id": "SW1"}),
                json!({"cmd": "step", "duration": "5us"}),
            ],
        );
        let state = ok(&mut s, json!({"cmd": "state"})).to_string();
        let trace = ok(&mut s, json!({"cmd": "trace"})).to_string();
        (state, trace)
    };
    let first = script();
    assert_eq!(first, script());
    assert!(first.1.len() > 1000);
}

#[test]
fn switches_remember_their_position_and_buttons_do_not() {
    let mut s = Session::default();
    run(
        &mut s,
        &[
            json!({"cmd": "place", "kind": "switch", "a": "A1", "b": "A5"}),
            json!({"cmd": "place", "kind": "button", "a": "B1", "b": "B9"}),
            json!({"cmd": "press", "id": "SW1"}),
            json!({"cmd": "press", "id": "SW2"}),
        ],
    );
    assert_eq!(part(&mut s, "SW1")["state"]["closed"], true);
    assert_eq!(part(&mut s, "SW2")["state"]["closed"], true);
    let saved = ok(&mut s, json!({"cmd": "save"}));
    assert_eq!(saved["project"]["parts"][0]["closed"], true);
    assert_eq!(saved["project"]["parts"][1].get("closed"), None);

    // Flipping a switch is not an edit: undo removes the button that was
    // placed last and leaves the switch closed.
    ok(&mut s, json!({"cmd": "undo"}));
    assert_eq!(
        ok(&mut s, json!({"cmd": "state"}))["parts"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(part(&mut s, "SW1")["state"]["closed"], true);

    let mut reloaded = Session::default();
    ok(
        &mut reloaded,
        json!({"cmd": "load", "project": saved["project"]}),
    );
    assert_eq!(part(&mut reloaded, "SW1")["state"]["closed"], true);
    assert_eq!(part(&mut reloaded, "SW2")["state"]["closed"], false);
    ok(
        &mut reloaded,
        json!({"cmd": "set_switch", "id": "SW1", "closed": false}),
    );
    assert_eq!(part(&mut reloaded, "SW1")["state"]["closed"], false);
}

#[test]
fn a_switch_answers_to_its_id_in_any_case() {
    let mut s = Session::default();
    run(
        &mut s,
        &[
            json!({"cmd": "place", "kind": "button", "a": "A1", "b": "A5"}),
            json!({"cmd": "place", "kind": "switch", "id": "Mode", "a": "A10", "b": "A15"}),
            json!({"cmd": "press", "id": "sw1"}),
            json!({"cmd": "set_switch", "id": "MODE", "closed": true}),
        ],
    );
    assert_eq!(part(&mut s, "SW1")["state"]["closed"], true);
    assert_eq!(part(&mut s, "Mode")["state"]["closed"], true);
    ok(&mut s, json!({"cmd": "release", "id": "Sw1"}));
    ok(&mut s, json!({"cmd": "release", "id": "mode"}));
    assert_eq!(part(&mut s, "SW1")["state"]["closed"], false);
    assert_eq!(part(&mut s, "Mode")["state"]["closed"], false);
}

#[test]
fn an_edit_moves_a_switch_as_it_says_and_leaves_a_held_button_held() {
    let mut s = Session::default();
    run(
        &mut s,
        &[
            json!({"cmd": "place", "kind": "switch", "a": "A1", "b": "A5"}),
            json!({"cmd": "place", "kind": "button", "a": "A11", "b": "A15"}),
            json!({"cmd": "drive", "target": "B1", "value": 1}),
            json!({"cmd": "drive", "target": "B11", "value": 1}),
            json!({"cmd": "press", "id": "SW2"}),
        ],
    );
    assert_eq!(level(&mut s, "A5"), "Z");
    assert_eq!(level(&mut s, "A15"), "1");

    // The position of a toggle switch is in the project, so an edit can change
    // it. The finger on a push button is not, and stays where it is.
    for (closed, through) in [(true, "1"), (false, "Z")] {
        ok(
            &mut s,
            json!({"cmd": "update", "id": "SW1", "closed": closed}),
        );
        assert_eq!(part(&mut s, "SW1")["state"]["closed"], closed);
        assert_eq!(level(&mut s, "A5"), through, "behind the switch");
        assert_eq!(level(&mut s, "A15"), "1", "behind the button");
    }
    ok(&mut s, json!({"cmd": "release", "id": "SW2"}));
    assert_eq!(level(&mut s, "A15"), "Z");
}

#[test]
fn drivers_stay_clipped_to_their_hole_through_edits() {
    let mut s = Session::default();
    ok(&mut s, json!({"cmd": "drive", "target": "A5", "value": 1}));
    assert_eq!(level(&mut s, "E5"), "1");
    assert_eq!(level(&mut s, "A9"), "Z");
    // Wire column 5 to column 9: the driver now reaches both.
    let wire = ok(
        &mut s,
        json!({"cmd": "place", "kind": "wire", "from": "B5", "to": "B9"}),
    );
    assert_eq!(wire["id"], "W1");
    assert_eq!(level(&mut s, "A9"), "1");
    ok(&mut s, json!({"cmd": "remove", "id": "W1"}));
    assert_eq!(level(&mut s, "A9"), "Z");
    assert_eq!(level(&mut s, "A5"), "1");
    // Time did not move while editing.
    assert_eq!(ok(&mut s, json!({"cmd": "state"}))["time_ps"], 0);
}

#[test]
fn what_is_clipped_to_a_hole_stays_there_when_the_nets_are_renumbered() {
    let mut s = Session::default();
    run(
        &mut s,
        &[
            json!({"cmd": "drive", "target": "A20", "value": 1}),
            json!({"cmd": "watch", "target": "A20"}),
            // Two strips become one net: all the nets after them move up.
            json!({"cmd": "place", "kind": "wire", "from": "A1", "to": "A2"}),
        ],
    );
    let levels = |s: &mut Session| ["A19", "A20", "A21"].map(|hole| level(s, hole));
    assert_eq!(levels(&mut s), ["Z", "1", "Z"]);
    // Some time goes by before the nets get their old numbers back: of what
    // happens in one instant, a trace has only the outcome.
    ok(&mut s, json!({"cmd": "step", "duration": "1ns"}));
    ok(&mut s, json!({"cmd": "undo"}));
    assert_eq!(levels(&mut s), ["Z", "1", "Z"]);
    // The probe has seen nothing of it.
    let trace = ok(&mut s, json!({"cmd": "trace"}));
    assert_eq!(trace["probes"][0]["changes"], json!([[0, "1"]]));
}

#[test]
fn text_envelope() {
    let mut s = Session::default();
    let reply: Json =
        serde_json::from_str(&s.execute_json(r#"{"cmd": "read", "target": "A1"}"#)).unwrap();
    assert_eq!(reply["ok"], true);
    assert_eq!(reply["result"]["level"], "Z");
    let reply: Json = serde_json::from_str(&s.execute_json(r#"{"cmd": "nope"}"#)).unwrap();
    assert_eq!(reply["ok"], false);
    assert_eq!(reply["error"]["code"], "unknown_command");
    let reply: Json = serde_json::from_str(&s.execute_json("{not json")).unwrap();
    assert_eq!(reply["error"]["code"], "bad_request");
}

#[test]
fn help_matches_the_dispatcher() {
    let mut s = Session::default();
    let help = ok(&mut s, json!({"cmd": "help"}));
    let commands = help["commands"].as_object().unwrap();
    assert!(commands.len() >= 25);
    // Every advertised command exists; called bare it either works or
    // complains about its arguments, never about its name.
    for name in commands.keys() {
        if let Err(e) = s.execute(json!({"cmd": name})) {
            assert_ne!(e.code, "unknown_command", "{name}");
        }
    }
}

#[test]
fn help_lists_every_command_that_is_documented() {
    let mut s = Session::default();
    let help = ok(&mut s, json!({"cmd": "help"}));
    // The table of commands has a row for each kind of them. (Those for
    // computers and those of a server are not all the session's own.)
    let page = include_str!("../../../docs/protocol.md");
    for kind in ["Look", "Edit", "Project", "Stimulus", "Time", "Waveforms"] {
        let row = page
            .lines()
            .find(|line| line.starts_with(&format!("| {kind} |")))
            .unwrap_or_else(|| panic!("docs/protocol.md has no row {kind}"));
        let names: Vec<&str> = row.split('`').skip(1).step_by(2).collect();
        assert!(!names.is_empty(), "no command found in {row:?}");
        for name in names {
            assert!(help["commands"][name].is_string(), "no help on {name}");
        }
    }
}

#[test]
fn the_library_offers_the_parts_and_colors_that_are_documented() {
    fn names(list: &Json) -> BTreeSet<&str> {
        let names = list.as_array().unwrap().iter();
        names.map(|name| name.as_str().unwrap()).collect()
    }
    let library = ok(&mut Session::default(), json!({"cmd": "library"}));

    // The table of parts has a row for every kind, and an LED and a wire have
    // their colors listed there.
    let page = include_str!("../../../docs/project-files.md");
    let (_, table) = page
        .split_once("\n| `kind` | Fields |\n|---|---|\n")
        .expect("docs/project-files.md has a table of the kinds of part");
    let rows: BTreeMap<&str, &str> = table
        .lines()
        .map_while(|line| line.strip_prefix("| `")?.strip_suffix(" |"))
        .map(|row| row.split_once("` | ").unwrap())
        .collect();
    let colors = |kind: &str| -> BTreeSet<&str> {
        let (_, colors) = rows[kind]
            .split_once("`color`: ")
            .unwrap_or_else(|| panic!("docs/project-files.md lists no colors for {kind}"));
        colors.split(", ").collect()
    };
    assert_eq!(names(&library["kinds"]), rows.keys().copied().collect());
    assert_eq!(names(&library["wire_colors"]), colors("wire"));
    assert_eq!(names(&library["led_colors"]), colors("led"));

    // The module and the Raspberry Pi are 0.6" wide and an ESP32 is 1.0",
    // and the pins of a Raspberry Pi count across the two rows. A screen has
    // 640 by 480 pixels.
    for (kind, at, mut expected) in [
        ("computer", "G3", json!({"width": 6})),
        ("raspberry_pi", "G3", json!({"width": 6, "across": true})),
        ("esp32", "I3", json!({"width": 10})),
        ("screen", "G3", json!({"width": 640, "height": 480})),
    ] {
        let mut s = Session::default();
        let placed = ok(&mut s, json!({"cmd": "place", "kind": kind, "at": at}));
        // The pins are the ones that it has on the board.
        let on_the_board = part(&mut s, placed["id"].as_str().unwrap());
        let pins = on_the_board["pins"].as_array().unwrap().iter();
        expected["pins"] = pins
            .map(|pin| json!({"n": pin["n"], "name": pin["name"]}))
            .collect();
        let mut listed = library[kind].clone();
        let title = listed.as_object_mut().unwrap().remove("title");
        assert!(title.unwrap().is_string());
        // Each pin of an ESP32 comes with what its board has printed beside
        // it, which is not always its name.
        if kind == "esp32" {
            let mut labels = Vec::new();
            for pin in listed["pins"].as_array_mut().unwrap() {
                labels.extend(pin.as_object_mut().unwrap().remove("label"));
            }
            assert_eq!(labels.len(), 38);
            assert_eq!(labels[..5], ["3V3", "EN", "VP", "VN", "34"]);
            assert_eq!(labels[31..], ["GND", "21", "RX", "TX", "22", "23", "GND"]);
        }
        assert_same(&listed, &expected, kind);
    }
    assert_eq!(library["esp32"]["title"], "ESP32-DevKitC V4");
}

#[test]
fn a_full_size_board_has_room_to_the_right() {
    let mut s = Session::default();
    assert_eq!(
        fails(
            &mut s,
            json!({"cmd": "place", "kind": "74HC00", "at": "F50"})
        ),
        "bad_hole"
    );
    ok(&mut s, json!({"cmd": "new", "board": "full"}));
    ok(
        &mut s,
        json!({"cmd": "place", "kind": "74HC00", "at": "F50"}),
    );
    let layout = ok(&mut s, json!({"cmd": "layout"}));
    assert_eq!(layout["holes"].as_array().unwrap().len(), 830);
    assert_eq!(ok(&mut s, json!({"cmd": "state"}))["board"], "full");
}

#[test]
fn state_snapshot_has_what_a_front_end_needs() {
    let mut s = demo();
    ok(&mut s, json!({"cmd": "settle"}));
    let state = ok(&mut s, json!({"cmd": "state"}));
    let chip = state["parts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "U1")
        .unwrap();
    assert_eq!(chip["chip"], "74HC00");
    assert_eq!(chip["state"], json!({"powered": true}));
    assert_eq!(chip["pins"].as_array().unwrap().len(), 14);
    assert_eq!(
        chip["pins"][2],
        json!({"n": 3, "name": "1Y", "hole": "F12", "net": "N9", "level": "1"})
    );
    // Wires are listed by their two holes only.
    let wire = state["parts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "W1")
        .unwrap();
    assert_eq!(
        wire,
        &json!({"id": "W1", "kind": "wire", "from": "T+2", "to": "B+2", "color": "red"})
    );
    // Only nets with something on them are listed, each with its strips.
    let vcc = state["nets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["name"] == "VCC")
        .unwrap();
    assert_eq!(vcc["strips"], json!(["A10:E10", "T+", "B+"]));
    assert_eq!(vcc["level"], "1");
    assert_eq!(
        vcc["pins"][0],
        json!({"part": "PWR1", "n": 1, "name": "vcc"})
    );
    assert!(state["nets"].as_array().unwrap().len() < 30);
    assert_eq!(state["time"], "9ns");
    assert_eq!(state["pending"], 0);
}

#[test]
fn a_small_board_is_described_in_full_by_its_state_and_its_netlist() {
    // In which order a net lists its pins is not said anywhere, so they are
    // sorted by part and number before they are compared.
    fn pins_by_part(nets: &Json) -> Json {
        let mut nets = nets.clone();
        for net in nets.as_array_mut().unwrap() {
            let pins = net["pins"].as_array_mut().unwrap();
            pins.sort_by_key(|pin| (pin["part"].to_string(), pin["n"].as_u64()));
        }
        nets
    }
    let mut s = Session::default();
    run(
        &mut s,
        &[
            json!({"cmd": "define_chip", "toml": AND_SPEC}),
            json!({"cmd": "place", "kind": "power", "vcc": "T+1", "gnd": "T-1"}),
            json!({"cmd": "place", "kind": "MYAND", "at": "F5"}),
            // The first wire gets the color of its supply, the second one the
            // color that it is given.
            json!({"cmd": "place", "kind": "wire", "from": "A5", "to": "T+5"}),
            json!({"cmd": "connect", "a": "J8", "b": "T-8", "color": "brown"}),
            // Input B is pulled up, and a button would pull it to ground.
            json!({"cmd": "place", "kind": "resistor", "a": "J6", "b": "T+10", "ohms": 10000}),
            json!({"cmd": "place", "kind": "button", "a": "I6", "b": "T-6"}),
            // The output has an LED, with the resistor on its other side.
            json!({"cmd": "place", "kind": "led", "anode": "J7", "cathode": "J12", "color": "green"}),
            json!({"cmd": "place", "kind": "resistor", "a": "I12", "b": "T-12", "ohms": 330}),
            json!({"cmd": "clock", "target": "U1.A", "period": "100ns", "duty": 0.25}),
            json!({"cmd": "watch", "target": "U1.B", "name": "button"}),
        ],
    );
    // The clock goes up after three quarters of its period, at 75 ns, and the
    // output 5 ns later. Before that there is its first 0, once it has power.
    for (duration, events, time_ps, time, y, pending) in [
        ("77ns", 2, 77_000, "77ns", "0", 1),
        ("3ns", 1, 80_000, "80ns", "1", 0),
    ] {
        assert_eq!(
            ok(&mut s, json!({"cmd": "step", "duration": duration})),
            json!({"time_ps": time_ps, "time": time, "events": events})
        );
        let parts = json!([
            {
                "id": "PWR1", "kind": "power", "vcc": "T+1", "gnd": "T-1", "volts": 5,
                "pins": [
                    {"n": 1, "name": "vcc", "hole": "T+1", "net": "VCC", "level": "1"},
                    {"n": 2, "name": "gnd", "hole": "T-1", "net": "GND", "level": "0"},
                ],
            },
            {
                "id": "U1", "kind": "chip", "chip": "MYAND", "at": "F5",
                "pins": [
                    {"n": 1, "name": "A", "hole": "F5", "net": "N4", "level": "1"},
                    {"n": 2, "name": "B", "hole": "F6", "net": "N5", "level": "1"},
                    {"n": 3, "name": "Y", "hole": "F7", "net": "N6", "level": y},
                    {"n": 4, "name": "GND", "hole": "F8", "net": "GND", "level": "0"},
                    {"n": 5, "name": "NC", "hole": "E8", "net": "N3", "level": "Z"},
                    {"n": 6, "name": "NC", "hole": "E7", "net": "N2", "level": "Z"},
                    {"n": 7, "name": "NC", "hole": "E6", "net": "N1", "level": "Z"},
                    {"n": 8, "name": "VCC", "hole": "E5", "net": "VCC", "level": "1"},
                ],
                "state": {"powered": true},
            },
            {"id": "W1", "kind": "wire", "from": "A5", "to": "T+5", "color": "red"},
            {"id": "W2", "kind": "wire", "from": "J8", "to": "T-8", "color": "brown"},
            {
                "id": "R1", "kind": "resistor", "a": "J6", "b": "T+10", "ohms": 10000,
                "pins": [
                    {"n": 1, "name": "a", "hole": "J6", "net": "N5", "level": "1"},
                    {"n": 2, "name": "b", "hole": "T+10", "net": "VCC", "level": "1"},
                ],
            },
            {
                "id": "SW1", "kind": "button", "a": "I6", "b": "T-6",
                "pins": [
                    {"n": 1, "name": "a", "hole": "I6", "net": "N5", "level": "1"},
                    {"n": 2, "name": "b", "hole": "T-6", "net": "GND", "level": "0"},
                ],
                "state": {"closed": false},
            },
            {
                "id": "LED1", "kind": "led", "anode": "J7", "cathode": "J12", "color": "green",
                "pins": [
                    {"n": 1, "name": "anode", "hole": "J7", "net": "N6", "level": y},
                    {"n": 2, "name": "cathode", "hole": "J12", "net": "N7", "level": "0"},
                ],
                "state": {"lit": y == "1", "overcurrent": false},
            },
            {
                "id": "R2", "kind": "resistor", "a": "I12", "b": "T-12", "ohms": 330,
                "pins": [
                    {"n": 1, "name": "a", "hole": "I12", "net": "N7", "level": "0"},
                    {"n": 2, "name": "b", "hole": "T-12", "net": "GND", "level": "0"},
                ],
            },
        ]);
        // Nets come by their lowest strip: rows A to E from the left, then
        // rows F to J, then the rails.
        let nets = json!([
            {
                "name": "VCC", "level": "1", "strength": "supply", "code": "1",
                "strips": ["A5:E5", "T+"],
                "pins": [
                    {"part": "PWR1", "n": 1, "name": "vcc"},
                    {"part": "R1", "n": 2, "name": "b"},
                    {"part": "U1", "n": 8, "name": "VCC"},
                ],
            },
            {
                "name": "N1", "level": "Z", "strength": "high_z", "code": "Z",
                "strips": ["A6:E6"], "pins": [{"part": "U1", "n": 7, "name": "NC"}],
            },
            {
                "name": "N2", "level": "Z", "strength": "high_z", "code": "Z",
                "strips": ["A7:E7"], "pins": [{"part": "U1", "n": 6, "name": "NC"}],
            },
            {
                "name": "N3", "level": "Z", "strength": "high_z", "code": "Z",
                "strips": ["A8:E8"], "pins": [{"part": "U1", "n": 5, "name": "NC"}],
            },
            {
                "name": "N4", "level": "1", "strength": "strong", "code": "1",
                "strips": ["F5:J5"], "pins": [{"part": "U1", "n": 1, "name": "A"}],
            },
            {
                "name": "N5", "level": "1", "strength": "weak", "code": "H",
                "strips": ["F6:J6"],
                "pins": [
                    {"part": "R1", "n": 1, "name": "a"},
                    {"part": "SW1", "n": 1, "name": "a"},
                    {"part": "U1", "n": 2, "name": "B"},
                ],
            },
            {
                "name": "N6", "level": y, "strength": "strong", "code": y,
                "strips": ["F7:J7"],
                "pins": [
                    {"part": "LED1", "n": 1, "name": "anode"},
                    {"part": "U1", "n": 3, "name": "Y"},
                ],
            },
            {
                "name": "GND", "level": "0", "strength": "supply", "code": "0",
                "strips": ["F8:J8", "T-"],
                "pins": [
                    {"part": "PWR1", "n": 2, "name": "gnd"},
                    {"part": "R2", "n": 2, "name": "b"},
                    {"part": "SW1", "n": 2, "name": "b"},
                    {"part": "U1", "n": 4, "name": "GND"},
                ],
            },
            {
                "name": "N7", "level": "0", "strength": "weak", "code": "L",
                "strips": ["F12:J12"],
                "pins": [
                    {"part": "LED1", "n": 2, "name": "cathode"},
                    {"part": "R2", "n": 1, "name": "a"},
                ],
            },
        ]);
        let mut state = ok(&mut s, json!({"cmd": "state"}));
        // All that is said of the version is that it moves on with an edit.
        let version = state.as_object_mut().unwrap().remove("version");
        assert!(version.unwrap().is_u64());
        state["nets"] = pins_by_part(&state["nets"]);
        let expected = json!({
            "time_ps": time_ps, "time": time, "board": "half",
            "parts": parts,
            "nets": nets,
            "drivers": [{
                "hole": "F5", "net": "N4", "kind": "clock", "value": "1",
                "period": "100ns", "high": "25ns",
            }],
            "probes": [{"name": "button", "hole": "F6", "net": "N5", "level": "1"}],
            "diagnostics": [],
            "pending": pending,
            "can_undo": true,
            "can_redo": false,
        });
        assert_same(&state, &expected, "state");
        let netlist = ok(&mut s, json!({"cmd": "netlist"}));
        assert_same(&pins_by_part(&netlist["nets"]), &nets, "nets");

        // On request the strips with nothing on them come as well, each as a
        // net that is called by its label. The nets above take up eleven.
        let all = ok(&mut s, json!({"cmd": "netlist", "all": true}));
        let (used, empty): (Vec<Json>, Vec<Json>) = all["nets"]
            .as_array()
            .unwrap()
            .iter()
            .cloned()
            .partition(|net| net["pins"] != json!([]));
        assert_same(&pins_by_part(&json!(used)), &nets, "all nets");
        assert_eq!(empty.len(), 2 * 30 + 4 - 11);
        for net in empty {
            let strip = &net["strips"][0];
            let expected = json!({
                "name": strip, "level": "Z", "strength": "high_z", "code": "Z",
                "strips": [strip], "pins": [],
            });
            assert_same(&net, &expected, "empty strip");
        }
    }
}

#[test]
fn a_net_is_listed_as_soon_as_there_is_anything_on_it() {
    let mut s = Session::default();
    let strips = |s: &mut Session, request: Json| -> Json {
        let reply = ok(s, request);
        let nets = reply["nets"].as_array().unwrap();
        nets.iter().map(|net| net["strips"].clone()).collect()
    };
    assert_eq!(strips(&mut s, json!({"cmd": "state"})), json!([]));

    // A wire is enough, with no pin on the net, and so is a signal clipped
    // onto a strip that has nothing plugged in.
    ok(
        &mut s,
        json!({"cmd": "place", "kind": "wire", "from": "A1", "to": "A5"}),
    );
    ok(&mut s, json!({"cmd": "drive", "target": "J20", "value": 0}));
    let both = json!([["A1:E1", "A5:E5"], ["F20:J20"]]);
    assert_eq!(strips(&mut s, json!({"cmd": "state"})), both);
    assert_eq!(strips(&mut s, json!({"cmd": "netlist"})), both);

    ok(
        &mut s,
        json!({"cmd": "drive", "target": "J20", "value": null}),
    );
    ok(&mut s, json!({"cmd": "remove", "id": "W1"}));
    assert_eq!(strips(&mut s, json!({"cmd": "state"})), json!([]));
    // Whoever asks for all of them gets the empty strips too: two in each
    // of the thirty columns, and the four rails.
    let all = strips(&mut s, json!({"cmd": "netlist", "all": true}));
    assert_eq!(all.as_array().unwrap().len(), 64);
}

#[test]
fn dry_runs_check_without_changing_anything() {
    let mut s = demo();
    let before = ok(&mut s, json!({"cmd": "state"}));

    // A placement that would work: the reply says where the pins would go.
    let would = ok(
        &mut s,
        json!({"cmd": "place", "kind": "74HC04", "at": "F20", "dry_run": true}),
    );
    assert_eq!(would["id"], "U2");
    assert_eq!(would["holes"].as_array().unwrap().len(), 14);
    assert_eq!(would["holes"][0], "F20");
    assert_eq!(would["pins"]["VCC"], "E20");
    // One that would not: the same error a real attempt gives.
    assert_eq!(
        fails(
            &mut s,
            json!({"cmd": "place", "kind": "74HC04", "at": "F14", "dry_run": true})
        ),
        "hole_occupied"
    );

    // Moving a part does not collide with where it is now.
    let moved = ok(
        &mut s,
        json!({"cmd": "update", "id": "U1", "at": "F11", "dry_run": true}),
    );
    assert_eq!(moved["holes"][0], "F11");
    assert_eq!(
        fails(
            &mut s,
            json!({"cmd": "update", "id": "U1", "at": "F25", "dry_run": true})
        ),
        "bad_placement"
    );

    let wire = ok(
        &mut s,
        json!({"cmd": "connect", "a": "U1.2Y", "b": "U1.3A", "dry_run": true}),
    );
    assert_eq!(wire, json!({"id": "W5", "from": "G15", "to": "D15"}));
    assert_eq!(
        fails(
            &mut s,
            json!({"cmd": "place", "kind": "led", "anode": "A1", "cathode": "A2", "dry_run": "yes"})
        ),
        "bad_request"
    );

    assert_eq!(ok(&mut s, json!({"cmd": "state"})), before);
    assert_eq!(fails(&mut s, json!({"cmd": "redo"})), "nothing_to_redo");
}

#[test]
fn seven_segment_display_lights_the_segments_that_are_driven() {
    let mut s = Session::default();
    run(
        &mut s,
        &[
            json!({"cmd": "place", "kind": "power", "vcc": "T+1", "gnd": "T-1"}),
            // Pin 1 in row H: a 0.6" package, so the other row of pins is D.
            json!({"cmd": "place", "kind": "seven_segment", "at": "H10"}),
            // One resistor on the common cathode limits every segment.
            json!({"cmd": "place", "kind": "resistor", "a": "J12", "b": "B-12", "ohms": 220}),
            json!({"cmd": "connect", "a": "T-", "b": "B-"}),
        ],
    );
    let display = part(&mut s, "DS1");
    let holes: Vec<&str> = display["pins"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["hole"].as_str().unwrap())
        .collect();
    assert_eq!(
        holes,
        [
            "H10", "H11", "H12", "H13", "H14", "D14", "D13", "D12", "D11", "D10"
        ]
    );
    assert_eq!(display["pins"][6]["name"], "a");
    assert_eq!(
        display["state"],
        json!({"segments": "", "shows": "", "overcurrent": false})
    );
    // Holes under the body cannot be used.
    assert_eq!(
        fails(
            &mut s,
            json!({"cmd": "place", "kind": "led", "anode": "F12", "cathode": "A1"})
        ),
        "hole_blocked"
    );

    // Drive segments b and c: a "1".
    ok(
        &mut s,
        json!({"cmd": "drive", "target": "DS1.b", "value": 1}),
    );
    ok(
        &mut s,
        json!({"cmd": "drive", "target": "DS1.c", "value": 1}),
    );
    assert_eq!(
        part(&mut s, "DS1")["state"],
        json!({"segments": "b c", "shows": "1", "overcurrent": false})
    );
    // Add a, d, e and g: an "8" without its f bar is no digit at all.
    for segment in ["a", "d", "e", "g"] {
        ok(
            &mut s,
            json!({"cmd": "drive", "target": format!("DS1.{segment}"), "value": 1}),
        );
    }
    assert_eq!(part(&mut s, "DS1")["state"]["shows"], Json::Null);
    ok(
        &mut s,
        json!({"cmd": "drive", "target": "DS1.f", "value": 1}),
    );
    assert_eq!(part(&mut s, "DS1")["state"]["shows"], "8");
    assert_eq!(part(&mut s, "DS1")["state"]["segments"], "a b c d e f g");
    assert_eq!(codes(&mut s), Vec::<String>::new());

    // Ground the second common pin directly: now nothing limits the current.
    ok(
        &mut s,
        json!({"cmd": "place", "kind": "wire", "from": "A12", "to": "T-12"}),
    );
    assert_eq!(part(&mut s, "DS1")["state"]["overcurrent"], true);
    assert_eq!(codes(&mut s), ["led_overcurrent"]);

    // It saves and loads like any other part. Like a wide chip it has to
    // straddle the channel: pin 1 in row J would leave no row for the far side.
    let saved = ok(&mut s, json!({"cmd": "save"}));
    assert_eq!(
        saved["project"]["parts"][1],
        json!({"id": "DS1", "kind": "seven_segment", "at": "H10", "color": "red"})
    );
    assert_eq!(
        fails(
            &mut s,
            json!({"cmd": "place", "kind": "seven_segment", "at": "J20"})
        ),
        "bad_placement"
    );
}

#[test]
fn a_digit_is_the_same_with_its_decimal_point_lit() {
    let mut s = Session::default();
    run(
        &mut s,
        &[
            json!({"cmd": "place", "kind": "power", "vcc": "T+1", "gnd": "T-1"}),
            json!({"cmd": "place", "kind": "seven_segment", "at": "H10"}),
            json!({"cmd": "place", "kind": "resistor", "a": "J12", "b": "T-12", "ohms": 220}),
        ],
    );
    // Lit one after the other, on top of what is lit already.
    for (more, segments, shows) in [
        (vec!["dp"], "dp", ""),
        (vec!["b", "c"], "b c dp", "1"),
        (vec!["a", "d", "e", "f", "g"], "a b c d e f g dp", "8"),
    ] {
        for segment in more {
            ok(
                &mut s,
                json!({"cmd": "drive", "target": format!("DS1.{segment}"), "value": 1}),
            );
        }
        assert_eq!(
            part(&mut s, "DS1")["state"],
            json!({"segments": segments, "shows": shows, "overcurrent": false})
        );
    }
}

#[test]
fn pins_named_alike_in_different_case_are_told_apart() {
    let mut s = Session::default();
    ok(&mut s, json!({"cmd": "place", "kind": "7448", "at": "F5"}));
    let read = |s: &mut Session, target: &str| {
        ok(s, json!({"cmd": "read", "target": target}))["hole"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert_eq!(part(&mut s, "U1")["chip"], "74LS48");
    assert_eq!(read(&mut s, "U1.A"), "F11"); // pin 7, the least significant input
    assert_eq!(read(&mut s, "U1.a"), "E8"); // pin 13, the top segment
    assert_eq!(read(&mut s, "U1.RBI_n"), "F9");
    assert_eq!(read(&mut s, "u1.rbi_n"), "F9"); // no exact match: case is ignored
}

#[test]
fn a_counter_remembers_and_forgets_when_it_loses_power() {
    let mut s = Session::default();
    run(
        &mut s,
        &[
            json!({"cmd": "place", "kind": "power", "vcc": "T+1", "gnd": "T-1"}),
            json!({"cmd": "place", "kind": "74HC161", "at": "F5"}),
            json!({"cmd": "connect", "a": "U1.VCC", "b": "T+"}),
            json!({"cmd": "connect", "a": "U1.GND", "b": "T-"}),
            json!({"cmd": "drive", "target": "U1.ENP", "value": 1}),
            json!({"cmd": "drive", "target": "U1.ENT", "value": 1}),
            json!({"cmd": "drive", "target": "U1.LOAD_n", "value": 1}),
            json!({"cmd": "drive", "target": "U1.CLK", "value": 0}),
            json!({"cmd": "drive", "target": "U1.CLR_n", "value": 1}),
            json!({"cmd": "settle"}),
        ],
    );
    // Never cleared: what it holds is anybody's guess.
    assert_eq!(level(&mut s, "U1.QA"), "X");
    assert_eq!(
        part(&mut s, "U1")["state"]["registers"],
        json!({"qa": "X", "qb": "X", "qc": "X", "qd": "X"})
    );

    let count = |s: &mut Session| {
        ["U1.QD", "U1.QC", "U1.QB", "U1.QA"]
            .map(|pin| level(s, pin))
            .join("")
    };
    ok(
        &mut s,
        json!({"cmd": "drive", "target": "U1.CLR_n", "value": 0}),
    );
    ok(
        &mut s,
        json!({"cmd": "drive", "target": "U1.CLR_n", "value": 1}),
    );
    ok(&mut s, json!({"cmd": "settle"}));
    assert_eq!(count(&mut s), "0000");

    // Five clock pulses: the outputs follow each edge after the chip's delay.
    for _ in 0..5 {
        ok(
            &mut s,
            json!({"cmd": "drive", "target": "U1.CLK", "value": 1}),
        );
        ok(
            &mut s,
            json!({"cmd": "drive", "target": "U1.CLK", "value": 0}),
        );
    }
    assert_eq!(part(&mut s, "U1")["state"]["registers"]["qa"], "1"); // counted already...
    assert_eq!(count(&mut s), "0000"); // ...but the pins have not caught up
    ok(&mut s, json!({"cmd": "settle"}));
    assert_eq!(count(&mut s), "0101");

    // A free-running clock: 16 more edges bring it back to where it was.
    ok(
        &mut s,
        json!({"cmd": "clock", "target": "U1.CLK", "period": "100ns"}),
    );
    ok(&mut s, json!({"cmd": "step", "duration": "1600ns"}));
    assert_eq!(count(&mut s), "0101");
    ok(&mut s, json!({"cmd": "step", "duration": "300ns"}));
    assert_eq!(count(&mut s), "1000");

    // An unrelated edit leaves its memory alone...
    ok(
        &mut s,
        json!({"cmd": "drive", "target": "U1.CLK", "value": 0}),
    );
    ok(
        &mut s,
        json!({"cmd": "place", "kind": "led", "anode": "A20", "cathode": "A21"}),
    );
    ok(&mut s, json!({"cmd": "settle"}));
    assert_eq!(count(&mut s), "1000");
    // ...but pulling its power wire wipes it.
    let wires: Vec<String> = ok(&mut s, json!({"cmd": "state"}))["parts"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["kind"] == "wire" && p["color"] == "red")
        .map(|p| p["id"].as_str().unwrap().to_string())
        .collect();
    ok(&mut s, json!({"cmd": "remove", "ids": wires}));
    ok(&mut s, json!({"cmd": "settle"}));
    assert_eq!(part(&mut s, "U1")["state"]["powered"], false);
    assert_eq!(level(&mut s, "U1.QA"), "Z");
    ok(&mut s, json!({"cmd": "undo"}));
    ok(&mut s, json!({"cmd": "settle"}));
    assert_eq!(part(&mut s, "U1")["state"]["registers"]["qd"], "X");
    assert_eq!(count(&mut s), "XXXX");
}

#[test]
fn neither_an_edit_nor_the_return_of_power_is_a_clock_edge() {
    let mut s = Session::default();
    run(
        &mut s,
        &[
            json!({"cmd": "place", "kind": "power", "vcc": "T+1", "gnd": "T-1"}),
            json!({"cmd": "place", "kind": "74HC74", "at": "F10"}),
            json!({"cmd": "place", "kind": "switch", "id": "SW_PWR", "a": "T+8", "b": "A10", "closed": true}),
            json!({"cmd": "connect", "a": "U1.GND", "b": "T-"}),
            json!({"cmd": "drive", "target": "U1.1PRE_n", "value": 1}),
            json!({"cmd": "drive", "target": "U1.1CLR_n", "value": 1}),
            json!({"cmd": "drive", "target": "U1.1CLK", "value": 0}),
        ],
    );
    let drive = |s: &mut Session, pin: &str, value: u8| {
        ok(s, json!({"cmd": "drive", "target": pin, "value": value}));
    };
    let held = |s: &mut Session| part(s, "U1")["state"]["registers"]["ff1"].clone();
    drive(&mut s, "U1.1D", 1);
    drive(&mut s, "U1.1CLK", 1);
    assert_eq!(held(&mut s), "1");

    // A part is put in somewhere else while the clock is still high and D has
    // changed: there was no edge that could have loaded it.
    drive(&mut s, "U1.1D", 0);
    ok(
        &mut s,
        json!({"cmd": "place", "kind": "resistor", "a": "A25", "b": "A28"}),
    );
    assert_eq!(held(&mut s), "1");

    // The clock rises while the chip has no power: the chip has missed that
    // edge when the power is back, and has forgotten what it held.
    drive(&mut s, "U1.1D", 1);
    drive(&mut s, "U1.1CLK", 0);
    ok(
        &mut s,
        json!({"cmd": "set_switch", "id": "SW_PWR", "closed": false}),
    );
    drive(&mut s, "U1.1CLK", 1);
    ok(
        &mut s,
        json!({"cmd": "set_switch", "id": "SW_PWR", "closed": true}),
    );
    assert_eq!(
        part(&mut s, "U1")["state"],
        json!({"powered": true, "registers": {"ff1": "X", "ff2": "X"}})
    );
}

#[test]
fn an_input_at_an_unknown_level_is_not_called_floating() {
    // An inverter with an open input puts out an unknown level, which is what
    // the input of the next one gets.
    let mut s = Session::default();
    run(
        &mut s,
        &[
            json!({"cmd": "place", "kind": "power", "vcc": "T+1", "gnd": "T-1"}),
            json!({"cmd": "place", "kind": "74HC04", "at": "F5"}),
            json!({"cmd": "connect", "a": "U1.VCC", "b": "T+"}),
            json!({"cmd": "connect", "a": "U1.GND", "b": "T-"}),
            json!({"cmd": "connect", "a": "U1.1Y", "b": "U1.2A"}),
            json!({"cmd": "settle"}),
        ],
    );
    assert_eq!(level(&mut s, "U1.2A"), "X");
    assert_eq!(codes(&mut s), ["floating_input", "unused_input"]);
    let diagnostics = ok(&mut s, json!({"cmd": "diagnostics"}));
    let floating = diagnostics[0]["message"].as_str().unwrap();
    assert!(floating.contains("1A (pin 1) is floating"), "{floating}");
    assert!(!diagnostics.to_string().contains("2A"), "{diagnostics}");
}

#[test]
fn nothing_has_power_without_a_solid_ground() {
    // A chip, a computer and a screen, all with their VCC on the top rail and
    // their GND on the bottom one, which is not connected to the supply yet.
    let mut s = Session::default();
    run(
        &mut s,
        &[
            json!({"cmd": "place", "kind": "power", "vcc": "T+1", "gnd": "T-1"}),
            json!({"cmd": "place", "kind": "74HC04", "at": "F3"}),
            json!({"cmd": "place", "kind": "computer", "at": "G12"}),
            json!({"cmd": "place", "kind": "screen", "at": "A24"}),
        ],
    );
    let ids = ["U1", "CPU1", "SCR1"];
    for id in ids {
        ok(
            &mut s,
            json!({"cmd": "connect", "a": format!("{id}.VCC"), "b": "T+"}),
        );
        ok(
            &mut s,
            json!({"cmd": "connect", "a": format!("{id}.GND"), "b": "B-"}),
        );
    }
    let powered = |s: &mut Session| ids.map(|id| part(s, id)["state"]["powered"].clone());
    assert_eq!(powered(&mut s), [false; 3]);
    // Each of them says which side it is that is missing.
    let diagnostics = ok(&mut s, json!({"cmd": "diagnostics"}));
    assert_eq!(codes(&mut s), ["unpowered"; 3]);
    for (diagnostic, missing) in diagnostics.as_array().unwrap().iter().zip([
        "GND (pin 7) reads Z",
        "GND (pin 10) reads Z",
        "GND reads Z",
    ]) {
        let message = diagnostic["message"].as_str().unwrap();
        assert!(message.contains(missing), "{message}");
    }

    // Through a resistor it is a 0, but a weak one, and still no supply.
    ok(
        &mut s,
        json!({"cmd": "place", "kind": "resistor", "a": "T-25", "b": "B-25"}),
    );
    assert_eq!(level(&mut s, "B-"), "0");
    assert_eq!(powered(&mut s), [false; 3]);

    ok(&mut s, json!({"cmd": "connect", "a": "T-", "b": "B-"}));
    assert_eq!(powered(&mut s), [true; 3]);
}

#[test]
fn a_chip_shows_in_its_state_what_no_pin_of_it_shows() {
    // It keeps the first bit that is clocked in after a clear: `taken` is set
    // along with it, and then the clock does nothing to `bit` any more. There
    // is no output for either, as in a spec that is still being written.
    let spec = r#"
name = "FIRST1"
package = "DIP-8"
pins = ["D", "CLK", "CLR_n", "GND", "NC", "NC", "NC", "VCC"]

[power]
vcc = "VCC"
gnd = "GND"

[[register]]
name = "bit"
clock = "CLK"
next = "D"
enable = "!taken"
clear = "!CLR_n"

[[register]]
name = "taken"
clock = "CLK"
next = "1"
clear = "!CLR_n"
"#;
    let mut s = Session::default();
    run(
        &mut s,
        &[
            json!({"cmd": "define_chip", "toml": spec}),
            json!({"cmd": "place", "kind": "power", "vcc": "T+1", "gnd": "T-1"}),
            json!({"cmd": "place", "kind": "FIRST1", "at": "F5"}),
            json!({"cmd": "connect", "a": "U1.VCC", "b": "T+"}),
            json!({"cmd": "connect", "a": "U1.GND", "b": "T-"}),
        ],
    );
    // What it holds after its pins have been driven like this, one by one.
    let after = |s: &mut Session, drives: &[(&str, u8)]| {
        for (pin, value) in drives {
            ok(
                s,
                json!({"cmd": "drive", "target": format!("U1.{pin}"), "value": value}),
            );
        }
        part(s, "U1")["state"]["registers"].clone()
    };
    assert_eq!(
        after(&mut s, &[("CLK", 0), ("CLR_n", 0)]),
        json!({"bit": "0", "taken": "0"})
    );
    assert_eq!(
        after(&mut s, &[("CLR_n", 1), ("D", 1), ("CLK", 1)]),
        json!({"bit": "1", "taken": "1"})
    );
    assert_eq!(
        after(&mut s, &[("CLK", 0), ("D", 0), ("CLK", 1)]),
        json!({"bit": "1", "taken": "1"})
    );
}

#[test]
fn a_circuit_board_is_laid_out_from_the_circuit() {
    let mut s = demo();
    let board = ok(&mut s, json!({"cmd": "pcb"}));

    // Every part but the wires is on it, and every net is routed.
    let ids: Vec<&str> = board["parts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|part| part["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["LED1", "PWR1", "R1", "R2", "R3", "SW1", "SW2", "U1"]);
    assert_eq!(board["unrouted"], json!([]));
    assert_eq!(board["stats"]["unrouted"], 0);
    assert!(!board["tracks"].as_array().unwrap().is_empty());

    // Its nets are the circuit's nets, under the same names: each one that
    // joins two pins or more, with exactly those pins.
    let netlist = ok(&mut s, json!({"cmd": "netlist"}));
    let pins = |net: &Json, key: &str| -> Vec<String> {
        let mut pins: Vec<String> = net[key]
            .as_array()
            .unwrap()
            .iter()
            .map(|pin| format!("{}.{}", pin["part"].as_str().unwrap(), pin["n"]))
            .collect();
        pins.sort();
        pins
    };
    let mut expected: Vec<(String, Vec<String>)> = netlist["nets"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|net| net["pins"].as_array().unwrap().len() >= 2)
        .map(|net| (net["name"].as_str().unwrap().to_string(), pins(net, "pins")))
        .collect();
    let mut laid: Vec<(String, Vec<String>)> = board["nets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|net| (net["name"].as_str().unwrap().to_string(), pins(net, "pads")))
        .collect();
    laid.sort();
    expected.sort();
    assert_eq!(laid, expected);
    assert_eq!(laid.len(), 6);

    // The board follows the circuit, not the breadboard. Holding a button
    // down, or moving a lead to another hole of the same strip, changes
    // nothing about it.
    ok(&mut s, json!({"cmd": "press", "id": "SW1"}));
    assert_eq!(ok(&mut s, json!({"cmd": "pcb"})), board);
    ok(&mut s, json!({"cmd": "release", "id": "SW1"}));
    ok(
        &mut s,
        json!({"cmd": "update", "id": "LED1", "cathode": "B-20"}),
    );
    assert_eq!(ok(&mut s, json!({"cmd": "pcb"})), board);

    // A new connection does: the second gate's input now hangs on the
    // first one's output.
    ok(
        &mut s,
        json!({"cmd": "connect", "a": "U1.2A", "b": "U1.1Y"}),
    );
    let changed = ok(&mut s, json!({"cmd": "pcb"}));
    assert_ne!(changed, board);
    assert_eq!(changed["stats"]["unrouted"], 0);
    let output = changed["nets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|net| pins(net, "pads").contains(&"U1.3".to_string()))
        .unwrap();
    assert_eq!(pins(output, "pads"), ["R3.1", "U1.3", "U1.4"]);

    // Taking it back gives the first board again, to the last coordinate.
    ok(&mut s, json!({"cmd": "undo"}));
    assert_eq!(ok(&mut s, json!({"cmd": "pcb"})), board);

    // So does a session that never laid out anything else.
    let mut fresh = demo();
    ok(
        &mut fresh,
        json!({"cmd": "update", "id": "LED1", "cathode": "B-20"}),
    );
    assert_eq!(ok(&mut fresh, json!({"cmd": "pcb"})), board);

    assert_eq!(
        fails(&mut s, json!({"cmd": "pcb", "layers": 4})),
        "bad_request"
    );
}

#[test]
fn a_board_with_nothing_on_it_can_still_be_asked_for() {
    let mut s = Session::default();
    let board = ok(&mut s, json!({"cmd": "pcb"}));
    assert_eq!(board["parts"], json!([]));
    assert_eq!(board["tracks"], json!([]));
    assert_eq!(board["stats"]["parts"], 0);

    // Parts that are not connected to anything are placed all the same.
    ok(
        &mut s,
        json!({"cmd": "place", "kind": "resistor", "a": "A1", "b": "A5"}),
    );
    ok(
        &mut s,
        json!({"cmd": "place", "kind": "74HC00", "at": "F10"}),
    );
    let board = ok(&mut s, json!({"cmd": "pcb"}));
    assert_eq!(board["stats"]["parts"], 2);
    assert_eq!(board["stats"]["nets"], 0);
    assert_eq!(board["tracks"], json!([]));
}

/// A computer module with an LED on GP0, a switch that pulls GP1 to ground,
/// and a push button that pulls its reset pin low. Nothing here runs its
/// processor: the tests say what its pins drive, as an emulator would.
fn computer_board() -> Session {
    let mut session = Session::default();
    run(
        &mut session,
        &[
            json!({"cmd": "place", "kind": "power", "vcc": "T+1", "gnd": "T-1"}),
            json!({"cmd": "place", "kind": "computer", "at": "G3"}),
            json!({"cmd": "place", "kind": "switch", "id": "SW_PWR", "a": "T+3", "b": "A3", "closed": true}),
            json!({"cmd": "place", "kind": "wire", "from": "J12", "to": "T-12"}),
            json!({"cmd": "place", "kind": "resistor", "a": "J3", "b": "J16", "ohms": 330}),
            json!({"cmd": "place", "kind": "led", "anode": "I16", "cathode": "T-16"}),
            json!({"cmd": "place", "kind": "switch", "id": "SW_IN", "a": "J4", "b": "T-4"}),
            json!({"cmd": "place", "kind": "button", "id": "SW_RST", "a": "A4", "b": "T-5"}),
        ],
    );
    session
}

/// What a computer's pins drive: everything let go, except the pins named.
fn pins(drive: &[(&str, highball_core::logic::Signal)]) -> Vec<highball_core::logic::Signal> {
    use highball_core::project::COMPUTER_PINS;
    let mut pins = vec![highball_core::logic::Signal::Z; COMPUTER_PINS.len()];
    for (name, signal) in drive {
        let pin = COMPUTER_PINS.iter().position(|pin| pin == name).unwrap();
        pins[pin] = *signal;
    }
    pins
}

#[test]
fn a_computer_sits_like_a_wide_chip_and_its_pins_do_as_they_are_told() {
    use highball_core::logic::{Signal, Value};
    let mut session = computer_board();
    let computer = part(&mut session, "CPU1");
    assert_eq!(computer["kind"], "computer");
    assert_eq!(computer["pins"].as_array().unwrap().len(), 20);
    assert_eq!(
        computer["pins"][0],
        json!({"n": 1, "name": "GP0", "hole": "G3", "net": "N11", "level": "Z"})
    );
    assert_eq!(computer["pins"][8]["name"], "VIDEO");
    assert_eq!(computer["pins"][19]["name"], "VCC");
    assert_eq!(computer["pins"][19]["hole"], "C3");
    assert_eq!(
        computer["state"],
        json!({"powered": true, "reset": false, "on": true})
    );
    // Its body covers the rows between its two rows of pins.
    assert_eq!(
        fails(
            &mut session,
            json!({"cmd": "place", "kind": "wire", "from": "E5", "to": "A20"})
        ),
        "hole_blocked"
    );
    // The reset pin is pulled high inside the module.
    assert_eq!(
        ok(&mut session, json!({"cmd": "read", "target": "CPU1.RST"}))["code"],
        "H"
    );

    // Nothing is driven until something says so.
    assert!(!lit(&mut session, "LED1"));
    assert_eq!(level(&mut session, "CPU1.GP0"), "Z");
    assert!(
        session
            .sim_mut()
            .set_computer_pins("CPU1", &pins(&[("GP0", Signal::strong(Value::One))]))
    );
    assert!(lit(&mut session, "LED1"));
    assert_eq!(level(&mut session, "CPU1.1"), "1");

    // An input with its pull-up on reads 1 until the switch grounds it.
    let gp1 = |session: &Session| session.sim().computer_reads("CPU1").unwrap()[1];
    assert_eq!(gp1(&session), Value::X);
    session.sim_mut().set_computer_pins(
        "CPU1",
        &pins(&[
            ("GP0", Signal::strong(Value::One)),
            ("GP1", Signal::weak(Value::One)),
        ]),
    );
    assert_eq!(gp1(&session), Value::One);
    ok(
        &mut session,
        json!({"cmd": "set_switch", "id": "SW_IN", "closed": true}),
    );
    assert_eq!(gp1(&session), Value::Zero);
    assert!(codes(&mut session).is_empty(), "{:?}", codes(&mut session));

    // Two outputs against each other are reported like any others.
    ok(
        &mut session,
        json!({"cmd": "drive", "target": "J3", "value": 0}),
    );
    assert_eq!(codes(&mut session), ["contention"]);
    let message = ok(&mut session, json!({"cmd": "diagnostics"}))[0]["message"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(message.contains("CPU1.1 (GP0) drives 1"), "{message}");
    ok(
        &mut session,
        json!({"cmd": "drive", "target": "J3", "value": null}),
    );

    // It is not a computer's business to drive its own supply.
    let mut all = pins(&[
        ("VCC", Signal::strong(Value::Zero)),
        ("RST", Signal::strong(Value::Zero)),
    ]);
    all[0] = Signal::strong(Value::One);
    assert!(session.sim_mut().set_computer_pins("CPU1", &all));
    assert_eq!(part(&mut session, "CPU1")["state"]["on"], true);
    assert!(!session.sim_mut().set_computer_pins("LED1", &all));
    assert!(!session.sim_mut().set_computer_pins("CPU1", &all[..3]));
}

#[test]
fn a_computer_without_power_or_in_reset_lets_go_of_its_pins() {
    use highball_core::logic::{Signal, Value};
    let mut session = computer_board();
    let high = pins(&[("GP0", Signal::strong(Value::One))]);
    session.sim_mut().set_computer_pins("CPU1", &high);
    assert!(lit(&mut session, "LED1"));
    let epoch = |session: &Session| session.sim().computer("CPU1").unwrap().epoch;
    assert_eq!(epoch(&session), 0);

    // Power off: the pins are gone at once, and what ran is gone for good.
    ok(
        &mut session,
        json!({"cmd": "set_switch", "id": "SW_PWR", "closed": false}),
    );
    assert!(!lit(&mut session, "LED1"));
    assert_eq!(
        part(&mut session, "CPU1")["state"],
        json!({"powered": false, "reset": false, "on": false})
    );
    assert_eq!(epoch(&session), 1);
    assert_eq!(codes(&mut session), ["unpowered"]);
    assert!(
        !session.sim_mut().set_computer_pins("CPU1", &high),
        "nothing to drive with"
    );
    // Power back on does not bring the old pins back.
    ok(
        &mut session,
        json!({"cmd": "set_switch", "id": "SW_PWR", "closed": true}),
    );
    assert!(part(&mut session, "CPU1")["state"]["on"].as_bool().unwrap());
    assert!(!lit(&mut session, "LED1"));
    assert_eq!(epoch(&session), 1);

    // The reset button does the same while it is held.
    session.sim_mut().set_computer_pins("CPU1", &high);
    assert!(lit(&mut session, "LED1"));
    ok(&mut session, json!({"cmd": "press", "id": "SW_RST"}));
    assert!(!lit(&mut session, "LED1"));
    assert_eq!(
        part(&mut session, "CPU1")["state"],
        json!({"powered": true, "reset": true, "on": false})
    );
    assert_eq!(codes(&mut session), ["in_reset"]);
    assert_eq!(epoch(&session), 2);
    ok(&mut session, json!({"cmd": "release", "id": "SW_RST"}));
    assert!(part(&mut session, "CPU1")["state"]["on"].as_bool().unwrap());
    assert!(!lit(&mut session, "LED1"));

    // A computer that pulls its own reset low resets itself, once.
    ok(
        &mut session,
        json!({"cmd": "place", "kind": "wire", "from": "B4", "to": "H5"}),
    );
    session
        .sim_mut()
        .set_computer_pins("CPU1", &pins(&[("GP2", Signal::strong(Value::Zero))]));
    assert_eq!(epoch(&session), 3);
    assert_eq!(part(&mut session, "CPU1")["state"]["on"], true);
    assert_eq!(
        ok(&mut session, json!({"cmd": "read", "target": "CPU1.RST"}))["code"],
        "H"
    );

    // Editing the board around a running computer leaves it running.
    session.sim_mut().set_computer_pins("CPU1", &high);
    ok(
        &mut session,
        json!({"cmd": "place", "kind": "wire", "from": "A25", "to": "A28"}),
    );
    assert!(lit(&mut session, "LED1"));
    assert_eq!(epoch(&session), 3);
    ok(&mut session, json!({"cmd": "undo"}));
    assert!(lit(&mut session, "LED1"));
    // Time zero is a fresh start.
    ok(&mut session, json!({"cmd": "reset"}));
    assert!(!lit(&mut session, "LED1"));
}

#[test]
fn a_computer_held_in_reset_takes_no_orders_for_its_pins() {
    use highball_core::logic::{Signal, Value};
    let mut session = computer_board();
    ok(&mut session, json!({"cmd": "press", "id": "SW_RST"}));
    let high = pins(&[("GP0", Signal::strong(Value::One))]);
    assert!(!session.sim_mut().set_computer_pins("CPU1", &high));
    assert!(!lit(&mut session, "LED1"));
    // Nor does it carry them out later, when it is let go.
    ok(&mut session, json!({"cmd": "release", "id": "SW_RST"}));
    assert!(!lit(&mut session, "LED1"));
    assert_eq!(level(&mut session, "CPU1.GP0"), "Z");
}

#[test]
fn a_reset_pin_is_pulled_up_from_the_moment_there_is_power() {
    // A board that is loaded is worked out once, with nothing after it to
    // put a first guess right.
    let mut built = computer_board();
    let project = ok(&mut built, json!({"cmd": "save"}))["project"].clone();
    let mut session = Session::default();
    ok(&mut session, json!({"cmd": "load", "project": project}));
    let reset = |session: &mut Session| {
        ok(session, json!({"cmd": "read", "target": "CPU1.RST"}))["code"].clone()
    };
    assert_eq!(reset(&mut session), "H");
    assert_eq!(part(&mut session, "CPU1")["state"]["on"], true);

    // No power, no pull-up; and back again, with nothing else happening.
    ok(
        &mut session,
        json!({"cmd": "set_switch", "id": "SW_PWR", "closed": false}),
    );
    assert_eq!(reset(&mut session), "Z");
    ok(
        &mut session,
        json!({"cmd": "set_switch", "id": "SW_PWR", "closed": true}),
    );
    assert_eq!(reset(&mut session), "H");
    ok(&mut session, json!({"cmd": "reset"}));
    assert_eq!(reset(&mut session), "H");

    // A resistor that pulls the pin down as the module pulls it up leaves
    // it unknown, which is not low: the same before and after anything else
    // happens on the board.
    ok(
        &mut session,
        json!({"cmd": "place", "kind": "resistor", "a": "B4", "b": "T-9", "ohms": 10000}),
    );
    let mut loaded = Session::default();
    let project = ok(&mut session, json!({"cmd": "save"}))["project"].clone();
    ok(&mut loaded, json!({"cmd": "load", "project": project}));
    let first = (
        reset(&mut loaded),
        part(&mut loaded, "CPU1")["state"].clone(),
    );
    ok(
        &mut loaded,
        json!({"cmd": "set_switch", "id": "SW_IN", "closed": true}),
    );
    assert_eq!(
        (
            reset(&mut loaded),
            part(&mut loaded, "CPU1")["state"].clone()
        ),
        first
    );
    assert_eq!(first.0, "W");
    assert_eq!(
        first.1,
        json!({"powered": true, "reset": false, "on": true})
    );
}

#[test]
fn a_screen_shows_the_computer_whose_video_reaches_it() {
    use highball_core::logic::{Signal, Value};
    let mut session = computer_board();
    run(
        &mut session,
        &[
            json!({"cmd": "place", "kind": "screen", "at": "A20"}),
            json!({"cmd": "place", "kind": "wire", "from": "B20", "to": "T+20"}),
            json!({"cmd": "place", "kind": "wire", "from": "B21", "to": "T-21"}),
        ],
    );
    let screen = part(&mut session, "SCR1");
    assert_eq!(
        screen["pins"],
        json!([
            {"n": 1, "name": "VCC", "hole": "A20", "net": "VCC", "level": "1"},
            {"n": 2, "name": "GND", "hole": "A21", "net": "GND", "level": "0"},
            {"n": 3, "name": "IN", "hole": "A22", "net": "N11", "level": "Z"},
        ])
    );
    assert_eq!(
        screen["state"],
        json!({"powered": true, "source": null, "width": 640, "height": 480})
    );
    assert_eq!(codes(&mut session), ["no_signal"]);

    // Wired to the video pin, it has a picture once the computer sends one.
    ok(
        &mut session,
        json!({"cmd": "connect", "a": "CPU1.VIDEO", "b": "SCR1.IN"}),
    );
    assert_eq!(part(&mut session, "SCR1")["state"]["source"], Json::Null);
    let video = pins(&[("VIDEO", Signal::strong(Value::One))]);
    session.sim_mut().set_computer_pins("CPU1", &video);
    assert_eq!(part(&mut session, "SCR1")["state"]["source"], "CPU1");
    assert!(codes(&mut session).is_empty());
    assert_eq!(session.sim().screen("SCR1"), Some((true, Some("CPU1"))));

    // The picture goes with the computer's power, and with the screen's own.
    ok(&mut session, json!({"cmd": "press", "id": "SW_RST"}));
    assert_eq!(part(&mut session, "SCR1")["state"]["source"], Json::Null);
    ok(&mut session, json!({"cmd": "release", "id": "SW_RST"}));
    session.sim_mut().set_computer_pins("CPU1", &video);
    assert_eq!(part(&mut session, "SCR1")["state"]["source"], "CPU1");
    ok(&mut session, json!({"cmd": "remove", "id": "W2"}));
    assert_eq!(
        part(&mut session, "SCR1")["state"],
        json!({"powered": false, "source": null, "width": 640, "height": 480})
    );
    assert_eq!(codes(&mut session), ["unpowered"]);
    ok(&mut session, json!({"cmd": "undo"}));
    assert_eq!(part(&mut session, "SCR1")["state"]["source"], "CPU1");

    // A level from anywhere else is not a picture, and two video outputs on
    // one input make none.
    session.sim_mut().set_computer_pins("CPU1", &pins(&[]));
    ok(
        &mut session,
        json!({"cmd": "drive", "target": "SCR1.IN", "value": 1}),
    );
    assert_eq!(part(&mut session, "SCR1")["state"]["source"], Json::Null);
    ok(
        &mut session,
        json!({"cmd": "drive", "target": "SCR1.IN", "value": null}),
    );
    run(
        &mut session,
        &[
            json!({"cmd": "new", "board": "full"}),
            json!({"cmd": "place", "kind": "power", "vcc": "T+1", "gnd": "T-1"}),
            json!({"cmd": "place", "kind": "computer", "at": "G3"}),
            json!({"cmd": "place", "kind": "computer", "at": "G20"}),
            json!({"cmd": "place", "kind": "screen", "at": "A40"}),
            json!({"cmd": "connect", "a": "CPU1.VCC", "b": "T+"}),
            json!({"cmd": "connect", "a": "CPU2.VCC", "b": "T+"}),
            json!({"cmd": "connect", "a": "SCR1.VCC", "b": "T+"}),
            json!({"cmd": "connect", "a": "CPU1.GND", "b": "T-"}),
            json!({"cmd": "connect", "a": "CPU2.GND", "b": "T-"}),
            json!({"cmd": "connect", "a": "SCR1.GND", "b": "T-"}),
            json!({"cmd": "connect", "a": "CPU2.VIDEO", "b": "SCR1.IN"}),
        ],
    );
    session.sim_mut().set_computer_pins("CPU1", &video);
    session.sim_mut().set_computer_pins("CPU2", &video);
    assert_eq!(part(&mut session, "SCR1")["state"]["source"], "CPU2");
    ok(
        &mut session,
        json!({"cmd": "connect", "a": "CPU1.VIDEO", "b": "SCR1.IN"}),
    );
    assert_eq!(part(&mut session, "SCR1")["state"]["source"], Json::Null);
}

#[test]
fn a_picture_comes_through_a_closed_switch() {
    use highball_core::logic::{Signal, Value};
    // A screen on either side of the channel, each with a switch in its line:
    // the input of one comes before the computer's video pin in the order of
    // the nets, and the input of the other after it.
    let mut session = computer_board();
    run(
        &mut session,
        &[
            json!({"cmd": "place", "kind": "screen", "at": "A20"}),
            json!({"cmd": "connect", "a": "SCR1.VCC", "b": "T+"}),
            json!({"cmd": "connect", "a": "SCR1.GND", "b": "T-"}),
            json!({"cmd": "place", "kind": "switch", "id": "SW_1", "a": "J11", "b": "B22"}),
            json!({"cmd": "place", "kind": "screen", "at": "J20"}),
            json!({"cmd": "connect", "a": "SCR2.VCC", "b": "T+"}),
            json!({"cmd": "connect", "a": "SCR2.GND", "b": "T-"}),
            json!({"cmd": "place", "kind": "switch", "id": "SW_2", "a": "I11", "b": "I22"}),
        ],
    );
    let video = pins(&[("VIDEO", Signal::strong(Value::One))]);
    session.sim_mut().set_computer_pins("CPU1", &video);
    let sources = |session: &mut Session| {
        ["SCR1", "SCR2"].map(|id| part(session, id)["state"]["source"].clone())
    };
    assert_eq!(sources(&mut session), [Json::Null, Json::Null]);
    ok(&mut session, json!({"cmd": "press", "id": "SW_1"}));
    assert_eq!(sources(&mut session), [json!("CPU1"), Json::Null]);
    ok(&mut session, json!({"cmd": "press", "id": "SW_2"}));
    assert_eq!(sources(&mut session), [json!("CPU1"), json!("CPU1")]);
    ok(&mut session, json!({"cmd": "release", "id": "SW_1"}));
    assert_eq!(sources(&mut session), [Json::Null, json!("CPU1")]);
}

#[test]
fn firmware_is_flashed_by_name_and_saved_with_the_project() {
    let mut session = computer_board();
    let saved = ok(&mut session, json!({"cmd": "save"}));
    assert_eq!(
        saved["project"]["parts"][1],
        json!({"id": "CPU1", "kind": "computer", "at": "G3"})
    );

    let flashed = ok(
        &mut session,
        json!({"cmd": "flash", "id": "cpu1", "elf": "firmware/blink.elf"}),
    );
    assert_eq!(
        flashed,
        json!({"id": "CPU1", "firmware": {"elf": "firmware/blink.elf"}})
    );
    assert_eq!(
        part(&mut session, "CPU1")["firmware"],
        json!({"elf": "firmware/blink.elf"})
    );
    let linux = json!({"elf": "fw_jump.elf", "kernel": "Image", "initrd": "rootfs.cpio", "bootargs": "console=tty0"});
    let mut request = linux.clone();
    request["cmd"] = json!("flash");
    request["id"] = json!("CPU1");
    ok(&mut session, request);
    let saved = ok(&mut session, json!({"cmd": "save"}));
    assert_eq!(saved["project"]["parts"][1]["firmware"], linux);
    assert!(saved["text"].as_str().unwrap().contains(
        r#"{"id": "CPU1", "kind": "computer", "at": "G3", "firmware": {"elf": "fw_jump.elf", "kernel": "Image", "initrd": "rootfs.cpio", "bootargs": "console=tty0"}}"#
    ));
    // It loads back, and can be given when the part is placed.
    let mut copy = Session::default();
    ok(
        &mut copy,
        json!({"cmd": "load", "project": saved["project"]}),
    );
    assert_eq!(part(&mut copy, "CPU1")["firmware"], linux);
    ok(&mut copy, json!({"cmd": "new"}));
    ok(
        &mut copy,
        json!({"cmd": "place", "kind": "computer", "at": "G3", "firmware": {"elf": "a.elf"}}),
    );
    assert_eq!(part(&mut copy, "CPU1")["firmware"], json!({"elf": "a.elf"}));

    // Flashing is an edit like any other, and with no file it wipes.
    ok(&mut session, json!({"cmd": "undo"}));
    assert_eq!(
        part(&mut session, "CPU1")["firmware"],
        json!({"elf": "firmware/blink.elf"})
    );
    ok(&mut session, json!({"cmd": "flash", "id": "CPU1"}));
    assert_eq!(part(&mut session, "CPU1").get("firmware"), None);

    assert_eq!(
        fails(
            &mut session,
            json!({"cmd": "flash", "id": "LED1", "elf": "a.elf"})
        ),
        "bad_target"
    );
    assert_eq!(
        fails(
            &mut session,
            json!({"cmd": "flash", "id": "CPU9", "elf": "a.elf"})
        ),
        "unknown_part"
    );
    assert_eq!(
        fails(
            &mut session,
            json!({"cmd": "flash", "id": "CPU1", "kernel": "Image"})
        ),
        "bad_part"
    );
    assert_eq!(
        fails(
            &mut session,
            json!({"cmd": "flash", "id": "CPU1", "elf": "a.elf", "rom": "b"})
        ),
        "bad_request"
    );
    assert_eq!(
        fails(
            &mut session,
            json!({"cmd": "flash", "id": "CPU1", "elf": "a\nb"})
        ),
        "bad_part"
    );
    assert_eq!(
        fails(
            &mut session,
            json!({"cmd": "update", "id": "CPU1", "firmware": {"elf": "a.elf", "speed": 3}})
        ),
        "bad_part"
    );
}

#[test]
fn computers_and_screens_go_where_they_fit() {
    let mut session = Session::default();
    // A computer straddles the channel like any wide package ...
    assert_eq!(
        fails(
            &mut session,
            json!({"cmd": "place", "kind": "computer", "at": "A3"})
        ),
        "bad_placement"
    );
    assert_eq!(
        fails(
            &mut session,
            json!({"cmd": "place", "kind": "computer", "at": "G25"})
        ),
        "bad_placement"
    );
    let placed = ok(
        &mut session,
        json!({"cmd": "place", "kind": "computer", "at": "G21", "dry_run": true}),
    );
    assert_eq!(placed["pins"]["VCC"], "C21");
    assert_eq!(placed["pins"]["GND"], "G30");
    // ... and can be turned round.
    let turned = ok(
        &mut session,
        json!({"cmd": "place", "kind": "computer", "at": "C12"}),
    );
    assert_eq!(turned["id"], "CPU1");
    assert_eq!(turned["pins"]["GP0"], "C12");
    assert_eq!(turned["pins"]["VCC"], "G12");

    // A screen's three pins stand side by side in any row but a rail.
    let screen = ok(
        &mut session,
        json!({"cmd": "place", "kind": "screen", "at": "J28"}),
    );
    assert_eq!(
        screen,
        json!({"id": "SCR1", "holes": ["J28", "J29", "J30"], "pins": {"VCC": "J28", "GND": "J29", "IN": "J30"}})
    );
    assert_eq!(
        fails(
            &mut session,
            json!({"cmd": "place", "kind": "screen", "at": "J29"})
        ),
        "bad_placement"
    );
    assert_eq!(
        fails(
            &mut session,
            json!({"cmd": "place", "kind": "screen", "at": "T+3"})
        ),
        "bad_placement"
    );
    assert_eq!(
        fails(
            &mut session,
            json!({"cmd": "place", "kind": "screen", "at": "J27"})
        ),
        "hole_occupied"
    );
    ok(
        &mut session,
        json!({"cmd": "update", "id": "SCR1", "at": "A1"}),
    );
    assert_eq!(part(&mut session, "SCR1")["pins"][2]["hole"], "A3");

    let library = ok(&mut session, json!({"cmd": "library"}));
    assert!(
        library["kinds"]
            .as_array()
            .unwrap()
            .contains(&json!("computer"))
    );
    assert_eq!(library["computer"]["pins"].as_array().unwrap().len(), 20);
    assert_eq!(library["screen"]["pins"][2], json!({"n": 3, "name": "IN"}));

    // On a circuit board the module has a socket and the screen a header.
    let board = ok(&mut session, json!({"cmd": "pcb"}));
    let footprints: Vec<&str> = board["parts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["footprint"].as_str().unwrap())
        .collect();
    assert_eq!(footprints, ["DIP-20W", "header-1x3"]);
}

#[test]
fn a_raspberry_pi_has_the_pins_of_its_header_and_a_supply_of_its_own() {
    use highball_core::logic::{Signal, Value};
    use highball_core::project::{ComputerKind, PI_PINS};

    let mut session = Session::default();
    let placed = ok(
        &mut session,
        json!({"cmd": "place", "kind": "raspberry_pi", "at": "G5"}),
    );
    assert_eq!(placed["id"], "PI1");
    // Pins count as a Pi's header counts them: across the two rows, the
    // odd ones in the row of pin 1, so that 1 and 2 face each other.
    let pi = part(&mut session, "PI1");
    let pin = |number: usize| {
        let pin = &pi["pins"][number - 1];
        assert_eq!(pin["n"], number);
        (
            pin["name"].as_str().unwrap().to_string(),
            pin["hole"].as_str().unwrap().to_string(),
        )
    };
    assert_eq!(pi["pins"].as_array().unwrap().len(), 40);
    assert_eq!(pin(1), ("3V3".into(), "G5".into()));
    assert_eq!(pin(2), ("5V".into(), "C5".into()));
    assert_eq!(pin(3), ("GPIO2".into(), "G6".into()));
    assert_eq!(pin(6), ("GND".into(), "C7".into()));
    assert_eq!(pin(11), ("GPIO17".into(), "G10".into()));
    assert_eq!(pin(39), ("GND_39".into(), "G24".into()));
    assert_eq!(pin(40), ("GPIO21".into(), "C24".into()));
    // Every general-purpose pin is where its name says, and nowhere else.
    let kind = ComputerKind::Pi4;
    for line in 0..kind.lines() {
        assert_eq!(PI_PINS[kind.line_pin(line).unwrap()], format!("GPIO{line}"));
    }
    assert_eq!(
        PI_PINS
            .iter()
            .filter(|name| name.starts_with("GPIO"))
            .count(),
        kind.lines()
    );

    // It is on from the start, with nothing else on the board: its supply
    // is its own, and is there on the header.
    assert_eq!(
        pi["state"],
        json!({"powered": true, "reset": false, "on": true})
    );
    let read = |session: &mut Session, target: &str| {
        ok(session, json!({"cmd": "read", "target": target}))["code"].clone()
    };
    for (target, level) in [
        ("PI1.3V3", "1"),
        ("PI1.5V", "1"),
        ("PI1.5V_4", "1"),
        ("PI1.17", "1"),
        ("PI1.GND", "0"),
        ("PI1.GND_39", "0"),
        ("PI1.GPIO17", "Z"),
        ("PI1.11", "Z"),
    ] {
        assert_eq!(read(&mut session, target), level, "{target}");
    }
    // So it can light an LED with no power supply part anywhere.
    run(
        &mut session,
        &[
            json!({"cmd": "place", "kind": "resistor", "a": "J5", "b": "J27", "ohms": 330}),
            json!({"cmd": "place", "kind": "led", "anode": "I27", "cathode": "I29"}),
            json!({"cmd": "place", "kind": "wire", "from": "J29", "to": "A7"}),
        ],
    );
    assert!(lit(&mut session, "LED1"));
    assert_eq!(ok(&mut session, json!({"cmd": "diagnostics"})), json!([]));

    // Its general-purpose pins do as its processor says; the supply pins
    // are not the processor's.
    let mut drive = vec![Signal::Z; PI_PINS.len()];
    drive[kind.line_pin(17).unwrap()] = Signal::strong(Value::One);
    drive[kind.line_pin(27).unwrap()] = Signal::weak(Value::Zero);
    drive[0] = Signal::strong(Value::Zero); // 3V3: not for the taking
    assert!(session.sim_mut().set_computer_pins("PI1", &drive));
    assert_eq!(read(&mut session, "PI1.GPIO17"), "1");
    assert_eq!(read(&mut session, "PI1.GPIO27"), "L");
    assert_eq!(read(&mut session, "PI1.3V3"), "1");
    assert!(lit(&mut session, "LED1"));
    let reads = session.sim().computer_reads("PI1").unwrap();
    assert_eq!(reads[kind.line_pin(17).unwrap()], Value::One);
    assert_eq!(reads[kind.line_pin(27).unwrap()], Value::Zero);

    // Wired to a board's own supply as well: the same levels, no quarrel.
    // But its 5 V to ground is a short like any other.
    ok(
        &mut session,
        json!({"cmd": "place", "kind": "power", "vcc": "T+1", "gnd": "T-1"}),
    );
    ok(
        &mut session,
        json!({"cmd": "place", "kind": "wire", "from": "A5", "to": "T+5"}),
    );
    assert_eq!(ok(&mut session, json!({"cmd": "diagnostics"})), json!([]));
    ok(
        &mut session,
        json!({"cmd": "place", "kind": "wire", "from": "B5", "to": "T-5"}),
    );
    let diagnostics = ok(&mut session, json!({"cmd": "diagnostics"}));
    assert_eq!(diagnostics[0]["code"], "power_short", "{diagnostics}");
    assert!(
        diagnostics[0]["message"]
            .as_str()
            .unwrap()
            .contains("PI1.2 (5V)")
    );
}

#[test]
fn a_raspberry_pi_holds_its_ground_as_firmly_as_its_3v3() {
    use highball_core::project::PI_PINS;
    let mut session = Session::default();
    ok(
        &mut session,
        json!({"cmd": "place", "kind": "raspberry_pi", "at": "G5"}),
    );
    // Every pin that is not the processor's is one of its supply's.
    for name in PI_PINS.iter().filter(|name| !name.starts_with("GPIO")) {
        let reading = ok(
            &mut session,
            json!({"cmd": "read", "target": format!("PI1.{name}")}),
        );
        let level = if name.starts_with("GND") { "0" } else { "1" };
        assert_eq!(
            [&reading["level"], &reading["strength"]],
            [level, "supply"],
            "{name}"
        );
    }
    // So neither of the two gives way when they are joined.
    ok(
        &mut session,
        json!({"cmd": "connect", "a": "PI1.3V3", "b": "PI1.GND"}),
    );
    assert_eq!(codes(&mut session), ["power_short"]);
    assert_eq!(level(&mut session, "PI1.GND"), "X");
}

#[test]
fn a_raspberry_pi_is_flashed_with_a_kernel_or_a_program_of_its_own() {
    let mut session = Session::default();
    ok(
        &mut session,
        json!({"cmd": "place", "kind": "raspberry_pi", "at": "G5"}),
    );
    // Linux: the kernel itself, and the Pi's device tree with it.
    let flashed = ok(
        &mut session,
        json!({"cmd": "flash", "id": "PI1", "kernel": "pi/Image", "dtb": "pi/pi4.dtb", "initrd": "pi/rootfs.cpio", "bootargs": "quiet", "sd": "card.img"}),
    );
    assert_eq!(
        flashed["firmware"],
        json!({"kernel": "pi/Image", "dtb": "pi/pi4.dtb", "initrd": "pi/rootfs.cpio", "bootargs": "quiet", "sd": "card.img"})
    );
    // Or a program with no system under it.
    ok(
        &mut session,
        json!({"cmd": "flash", "id": "PI1", "elf": "pi/blink.elf"}),
    );
    assert_eq!(
        part(&mut session, "PI1")["firmware"],
        json!({"elf": "pi/blink.elf"})
    );
    // Not half of one, and not both.
    for bad in [
        json!({"cmd": "flash", "id": "PI1", "kernel": "pi/Image"}),
        json!({"cmd": "flash", "id": "PI1", "dtb": "pi/pi4.dtb"}),
        json!({"cmd": "flash", "id": "PI1", "elf": "a.elf", "kernel": "pi/Image", "dtb": "pi/pi4.dtb"}),
    ] {
        assert_eq!(fails(&mut session, bad), "bad_part");
    }
    assert_eq!(
        part(&mut session, "PI1")["firmware"],
        json!({"elf": "pi/blink.elf"})
    );
    // Wiped, saved and loaded like the other computer.
    ok(&mut session, json!({"cmd": "flash", "id": "PI1"}));
    assert!(part(&mut session, "PI1").get("firmware").is_none());
    ok(&mut session, json!({"cmd": "undo"}));
    let saved = ok(&mut session, json!({"cmd": "save"}));
    assert!(saved["text"].as_str().unwrap().contains(
        r#"{"id": "PI1", "kind": "raspberry_pi", "at": "G5", "firmware": {"elf": "pi/blink.elf"}}"#
    ));
    let mut loaded = Session::default();
    ok(
        &mut loaded,
        json!({"cmd": "load", "project": saved["project"]}),
    );
    assert_eq!(
        part(&mut loaded, "PI1")["firmware"],
        json!({"elf": "pi/blink.elf"})
    );

    // The computer module still starts in its boot firmware, and has no
    // use for a device tree or a card.
    let mut module = Session::default();
    ok(
        &mut module,
        json!({"cmd": "place", "kind": "computer", "at": "G3"}),
    );
    for bad in [
        json!({"cmd": "flash", "id": "CPU1", "kernel": "Image"}),
        json!({"cmd": "flash", "id": "CPU1", "elf": "fw.elf", "dtb": "pi4.dtb"}),
        json!({"cmd": "flash", "id": "CPU1", "elf": "fw.elf", "sd": "card.img"}),
    ] {
        assert_eq!(fails(&mut module, bad), "bad_part");
    }
    ok(
        &mut module,
        json!({"cmd": "flash", "id": "CPU1", "elf": "fw.elf", "kernel": "Image"}),
    );
}

/// An ESP32 with its ground on the bottom rail, an LED on GPIO13, and a push
/// button that pulls its enable pin to ground. As with the module, nothing
/// here runs its processor: the tests say what its pins drive.
fn esp32_board() -> Session {
    let mut session = Session::default();
    run(
        &mut session,
        &[
            json!({"cmd": "place", "kind": "esp32", "at": "I3"}),
            json!({"cmd": "place", "kind": "wire", "from": "J16", "to": "B-16"}),
            json!({"cmd": "place", "kind": "resistor", "a": "J17", "b": "J25", "ohms": 330}),
            json!({"cmd": "place", "kind": "led", "anode": "I25", "cathode": "B-20"}),
            json!({"cmd": "place", "kind": "button", "id": "SW_EN", "a": "J4", "b": "B-4"}),
        ],
    );
    session
}

/// The holes in these rows and columns, in reading order.
fn holes(rows: &str, columns: std::ops::RangeInclusive<u16>) -> Vec<String> {
    rows.chars()
        .flat_map(|row| columns.clone().map(move |column| format!("{row}{column}")))
        .collect()
}

/// The state of an ESP32 that is held in reset, or is not, and whose own
/// two buttons nobody holds.
fn esp32_state(reset: bool) -> Json {
    json!({
        "powered": true, "reset": reset, "on": !reset,
        "buttons": {"en": false, "boot": false},
    })
}

/// What an ESP32's pins drive: everything let go, except the pins named.
fn esp32_pins(drive: &[(&str, highball_core::logic::Signal)]) -> Vec<highball_core::logic::Signal> {
    use highball_core::project::ESP32_PINS;
    let mut pins = vec![highball_core::logic::Signal::Z; ESP32_PINS.len()];
    for (name, signal) in drive {
        let pin = ESP32_PINS.iter().position(|pin| pin == name).unwrap();
        pins[pin] = *signal;
    }
    pins
}

#[test]
fn every_pin_of_an_esp32_is_where_espressif_puts_it() {
    // Each of the 38 pins: its number, its name, what is printed beside it,
    // and the hole it is in with pin 1 in I3. Copied from the tables J2 and
    // J3 under "Header Block" in Espressif's guide to the board
    // (https://docs.espressif.com/projects/esp-dev-kits/en/latest/esp32/esp32-devkitc/user_guide.html),
    // which gives most of them as IO34 where the board has 34 printed. J2 is
    // pins 1 to 19; J3 is 38 to 20, because the guide counts it from the
    // antenna as well. This is not worked out from the tables in the program:
    // it is what they are checked against.
    let expected = [
        (1, "3V3", "3V3", "I3"),
        (2, "EN", "EN", "I4"),
        (3, "GPIO36", "VP", "I5"),
        (4, "GPIO39", "VN", "I6"),
        (5, "GPIO34", "34", "I7"),
        (6, "GPIO35", "35", "I8"),
        (7, "GPIO32", "32", "I9"),
        (8, "GPIO33", "33", "I10"),
        (9, "GPIO25", "25", "I11"),
        (10, "GPIO26", "26", "I12"),
        (11, "GPIO27", "27", "I13"),
        (12, "GPIO14", "14", "I14"),
        (13, "GPIO12", "12", "I15"),
        (14, "GND", "GND", "I16"),
        (15, "GPIO13", "13", "I17"),
        (16, "D2", "D2", "I18"),
        (17, "D3", "D3", "I19"),
        (18, "CMD", "CMD", "I20"),
        (19, "5V", "5V", "I21"),
        (20, "CLK", "CLK", "A21"),
        (21, "D0", "D0", "A20"),
        (22, "D1", "D1", "A19"),
        (23, "GPIO15", "15", "A18"),
        (24, "GPIO2", "2", "A17"),
        (25, "GPIO0", "0", "A16"),
        (26, "GPIO4", "4", "A15"),
        (27, "GPIO16", "16", "A14"),
        (28, "GPIO17", "17", "A13"),
        (29, "GPIO5", "5", "A12"),
        (30, "GPIO18", "18", "A11"),
        (31, "GPIO19", "19", "A10"),
        (32, "GND_32", "GND", "A9"),
        (33, "GPIO21", "21", "A8"),
        (34, "GPIO3", "RX", "A7"),
        (35, "GPIO1", "TX", "A6"),
        (36, "GPIO22", "22", "A5"),
        (37, "GPIO23", "23", "A4"),
        (38, "GND_38", "GND", "A3"),
    ];
    let mut s = Session::default();
    let printed = ok(&mut s, json!({"cmd": "library"}))["esp32"]["pins"].clone();
    ok(&mut s, json!({"cmd": "place", "kind": "esp32", "at": "I3"}));
    let placed = part(&mut s, "ESP1")["pins"].clone();
    let found: Vec<_> = printed
        .as_array()
        .unwrap()
        .iter()
        .zip(placed.as_array().unwrap())
        .map(|(printed, placed)| {
            assert_eq!(
                (&printed["n"], &printed["name"]),
                (&placed["n"], &placed["name"])
            );
            (
                placed["n"].as_i64().unwrap(),
                placed["name"].as_str().unwrap(),
                printed["label"].as_str().unwrap(),
                placed["hole"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(printed.as_array().unwrap().len(), expected.len());
    assert_eq!(placed.as_array().unwrap().len(), expected.len());
    assert_eq!(found, expected);
    // And that is the hole a pin is found in, by its number and by its name.
    for (number, name, _, hole) in expected {
        for pin in [number.to_string(), name.to_string()] {
            let target = format!("ESP1.{pin}");
            let read = ok(&mut s, json!({"cmd": "read", "target": target}));
            assert_eq!(read["hole"], hole, "{target}");
        }
    }
}

#[test]
fn a_pin_of_an_esp32_goes_by_the_name_printed_beside_it_too() {
    let mut s = Session::default();
    ok(&mut s, json!({"cmd": "place", "kind": "esp32", "at": "I3"}));
    let hole = |s: &mut Session, pin: &str| {
        let request = json!({"cmd": "read", "target": format!("ESP1.{pin}")});
        s.execute(request).map(|read| read["hole"].clone())
    };
    // Four general-purpose pins have a word printed beside them and not
    // their number. In whatever case it is written, it is that pin.
    for (printed, name) in [
        ("TX", "GPIO1"),
        ("RX", "GPIO3"),
        ("VP", "GPIO36"),
        ("VN", "GPIO39"),
    ] {
        let expected = hole(&mut s, name).unwrap();
        let (lower, mixed) = (
            printed.to_lowercase(),
            format!("{}{}", &printed[..1], printed[1..].to_lowercase()),
        );
        for written in [printed, &lower, &mixed, &format!(" {printed} ")] {
            assert_eq!(hole(&mut s, written).unwrap(), expected, "{written:?}");
        }
    }
    // A ground is printed as one three times; the name is that of the first.
    assert_eq!(hole(&mut s, "GND").unwrap(), "I16");
    // Where a number is printed it is no name: by itself it is the number of
    // a pin, as it is for every part. The pin beside which 2 is printed is
    // the twenty-fourth, and pin 2 is EN.
    assert_eq!(hole(&mut s, "2").unwrap(), hole(&mut s, "EN").unwrap());
    assert_eq!(hole(&mut s, "24").unwrap(), hole(&mut s, "GPIO2").unwrap());
    assert_eq!(hole(&mut s, "14").unwrap(), hole(&mut s, "GND").unwrap());

    // It is a name wherever a pin is named, and highball itself goes on
    // calling the pin what it did.
    let wire = ok(
        &mut s,
        json!({"cmd": "connect", "a": "ESP1.TX", "b": "ESP1.rx"}),
    );
    assert_eq!((&wire["from"], &wire["to"]), (&json!("B6"), &json!("B7")));
    ok(
        &mut s,
        json!({"cmd": "drive", "target": "ESP1.TX", "value": 1}),
    );
    ok(&mut s, json!({"cmd": "settle"}));
    assert_eq!(level(&mut s, "ESP1.GPIO3"), "1");
    ok(
        &mut s,
        json!({"cmd": "watch", "target": "ESP1.VP", "name": "vp"}),
    );
    ok(
        &mut s,
        json!({"cmd": "clock", "target": "ESP1.VN", "period": "1us"}),
    );
    let state = ok(&mut s, json!({"cmd": "state"}));
    let driven: Vec<&Json> = state["drivers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|driver| &driver["hole"])
        .collect();
    assert_eq!(driven, ["A6", "I6"]);
    assert_eq!(state["probes"][0]["hole"], "I5");
    let pins = &state["parts"][0]["pins"];
    let names = [2, 3, 33, 34].map(|pin: usize| pins[pin]["name"].clone());
    assert_eq!(names, ["GPIO36", "GPIO39", "GPIO3", "GPIO1"]);

    // No other part has a second name for a pin.
    ok(&mut s, json!({"cmd": "new", "board": "half"}));
    ok(
        &mut s,
        json!({"cmd": "place", "kind": "raspberry_pi", "at": "G3"}),
    );
    for printed in ["TX", "RX", "VP", "VN"] {
        let target = format!("PI1.{printed}");
        assert_eq!(
            fails(&mut s, json!({"cmd": "read", "target": target})),
            "unknown_pin"
        );
    }
}

#[test]
fn a_gpio_number_that_is_no_pin_of_an_esp32_is_refused_with_the_name_of_the_pin() {
    let mut s = Session::default();
    ok(&mut s, json!({"cmd": "place", "kind": "esp32", "at": "I3"}));
    let refusal = |s: &mut Session, target: &str| {
        let refusal = s.execute(json!({"cmd": "read", "target": target}));
        let refusal = refusal.unwrap_err();
        assert_eq!(refusal.code, "unknown_pin", "{target}");
        refusal.message
    };
    let pins = "(its pins: 3V3, EN, GPIO36, GPIO39, GPIO34, GPIO35, GPIO32, GPIO33, GPIO25, \
                GPIO26, GPIO27, GPIO14, GPIO12, GND, GPIO13, D2, D3, CMD, 5V, CLK, D0, D1, \
                GPIO15, GPIO2, GPIO0, GPIO4, GPIO16, GPIO17, GPIO5, GPIO18, GPIO19, GND_32, \
                GPIO21, GPIO3, GPIO1, GPIO22, GPIO23, GND_38)";
    assert_eq!(
        refusal(&mut s, "ESP1.IO2"),
        format!(
            "ESP1 has no pin \"IO2\": did you mean GPIO2? A number alone is a pin number, 1 to \
             38 {pins}"
        )
    );
    for (pin, meant) in [
        ("io13", "GPIO13"),
        ("GPIO04", "GPIO4"),
        // The first and the last of the GPIO numbers, neither of which is
        // the number of a pin.
        ("0", "GPIO0"),
        ("39", "GPIO39"),
    ] {
        let message = refusal(&mut s, &format!("ESP1.{pin}"));
        let hint = format!("ESP1 has no pin \"{pin}\": did you mean {meant}? ");
        assert!(message.starts_with(&hint), "{message}");
    }
    // Where there is nothing to suggest it is refused as before: a GPIO that
    // has no pin, a number that is neither, and what is no such name.
    for pin in ["GPIO6", "IO20", "40", "99", "", "IO", "TX0", "GND_14", "2V"] {
        let expected = format!("ESP1 has no pin \"{pin}\" {pins}");
        assert_eq!(refusal(&mut s, &format!("ESP1.{pin}")), expected);
    }
    // And so is a pin of any other part.
    ok(&mut s, json!({"cmd": "new", "board": "half"}));
    ok(
        &mut s,
        json!({"cmd": "place", "kind": "raspberry_pi", "at": "G3"}),
    );
    let message = refusal(&mut s, "PI1.IO2");
    assert!(
        message.starts_with("PI1 has no pin \"IO2\" (its pins: 3V3, "),
        "{message}"
    );
}

#[test]
fn an_esp32_has_the_pins_of_its_two_headers_and_a_supply_of_its_own() {
    use highball_core::project::{ComputerKind, ESP32_PINS};

    let mut session = Session::default();
    let placed = ok(
        &mut session,
        json!({"cmd": "place", "kind": "esp32", "at": "I3"}),
    );
    assert_eq!(placed["id"], "ESP1");
    // Pins count round the board as round a chip: header J2 from the
    // antenna along the row of pin 1, and header J3 from the USB socket back
    // along the other row, ten holes away.
    let esp32 = part(&mut session, "ESP1");
    assert_eq!(esp32["kind"], "esp32");
    let pin = |number: usize| {
        let pin = &esp32["pins"][number - 1];
        assert_eq!(pin["n"], number);
        (
            pin["name"].as_str().unwrap().to_string(),
            pin["hole"].as_str().unwrap().to_string(),
        )
    };
    assert_eq!(esp32["pins"].as_array().unwrap().len(), 38);
    assert_eq!(pin(1), ("3V3".into(), "I3".into()));
    assert_eq!(pin(2), ("EN".into(), "I4".into()));
    assert_eq!(pin(3), ("GPIO36".into(), "I5".into()));
    assert_eq!(pin(14), ("GND".into(), "I16".into()));
    assert_eq!(pin(19), ("5V".into(), "I21".into()));
    assert_eq!(pin(20), ("CLK".into(), "A21".into()));
    assert_eq!(pin(24), ("GPIO2".into(), "A17".into()));
    assert_eq!(pin(32), ("GND_32".into(), "A9".into()));
    assert_eq!(pin(38), ("GND_38".into(), "A3".into()));
    // Every general-purpose pin is where its name says, and nowhere else.
    // The chip numbers its lines up to 39; the headers have 26 of them.
    let kind = ComputerKind::Esp32;
    let on_the_headers: Vec<usize> = (0..kind.lines())
        .filter(|line| kind.line_pin(*line).is_some())
        .collect();
    for line in &on_the_headers {
        let pin = kind.line_pin(*line).unwrap();
        assert_eq!(ESP32_PINS[pin], format!("GPIO{line}"));
    }
    assert_eq!(on_the_headers.len(), 26);
    assert_eq!(
        ESP32_PINS
            .iter()
            .filter(|name| name.starts_with("GPIO"))
            .count(),
        26
    );

    // It is on from the start, with nothing else on the board: it is fed
    // through its USB socket, and what that gives is there on its headers.
    assert_eq!(
        esp32["state"],
        json!({
            "powered": true, "reset": false, "on": true,
            "buttons": {"en": false, "boot": false},
        })
    );
    let read = |session: &mut Session, target: &str| {
        ok(session, json!({"cmd": "read", "target": target}))["code"].clone()
    };
    for (target, level) in [
        ("ESP1.3V3", "1"),
        ("ESP1.5V", "1"),
        ("ESP1.19", "1"),
        ("ESP1.GND", "0"),
        ("ESP1.GND_32", "0"),
        ("ESP1.38", "0"),
        ("ESP1.GPIO2", "Z"),
        ("ESP1.24", "Z"),
        // The enable pin is pulled up on the board.
        ("ESP1.EN", "H"),
        // And six positions are connected to nothing at all.
        ("ESP1.D2", "Z"),
        ("ESP1.CLK", "Z"),
    ] {
        assert_eq!(read(&mut session, target), level, "{target}");
    }
    // So it can light an LED with no power supply part anywhere. The one
    // free hole beside its 3V3 is in row J, and so is the one beside GND.
    run(
        &mut session,
        &[
            json!({"cmd": "place", "kind": "resistor", "a": "J3", "b": "J25", "ohms": 330}),
            json!({"cmd": "place", "kind": "led", "anode": "I25", "cathode": "J16"}),
        ],
    );
    assert!(lit(&mut session, "LED1"));
    assert_eq!(ok(&mut session, json!({"cmd": "diagnostics"})), json!([]));
    // A wire to one of its supply pins is red, and one to a ground black.
    for (pin, hole, color) in [("ESP1.5V", "J28", "red"), ("ESP1.GND_38", "A28", "black")] {
        let wire = ok(&mut session, json!({"cmd": "connect", "a": pin, "b": hole}));
        let id = wire["id"].as_str().unwrap();
        assert_eq!(part(&mut session, id)["color"], color, "{pin}");
    }

    // Wired to a board's own supply as well: the same levels, no quarrel.
    // But its 5 V to ground is a short like any other, and a wire under its
    // board makes one as well as a wire beside it.
    ok(
        &mut session,
        json!({"cmd": "place", "kind": "power", "vcc": "I28", "gnd": "B28"}),
    );
    assert_eq!(ok(&mut session, json!({"cmd": "diagnostics"})), json!([]));
    ok(
        &mut session,
        json!({"cmd": "place", "kind": "wire", "from": "H21", "to": "B9"}),
    );
    let diagnostics = ok(&mut session, json!({"cmd": "diagnostics"}));
    assert_eq!(diagnostics[0]["code"], "power_short", "{diagnostics}");
    let message = diagnostics[0]["message"].as_str().unwrap();
    assert!(message.contains("ESP1.19 (5V)"), "{message}");
}

#[test]
fn an_esp32_holds_its_grounds_as_firmly_as_its_3v3() {
    use highball_core::project::ESP32_PINS;
    let mut session = Session::default();
    ok(
        &mut session,
        json!({"cmd": "place", "kind": "esp32", "at": "I3"}),
    );
    for (name, level) in [
        ("3V3", "1"),
        ("5V", "1"),
        ("GND", "0"),
        ("GND_32", "0"),
        ("GND_38", "0"),
    ] {
        assert!(ESP32_PINS.contains(&name));
        let reading = ok(
            &mut session,
            json!({"cmd": "read", "target": format!("ESP1.{name}")}),
        );
        assert_eq!(
            [&reading["level"], &reading["strength"]],
            [level, "supply"],
            "{name}"
        );
    }
    // So neither of the two gives way when they are joined.
    ok(
        &mut session,
        json!({"cmd": "connect", "a": "ESP1.3V3", "b": "ESP1.GND"}),
    );
    assert_eq!(codes(&mut session), ["power_short"]);
    assert_eq!(level(&mut session, "ESP1.GND"), "X");
}

#[test]
fn an_esp32_goes_in_the_four_rows_from_which_it_reaches_across_the_board() {
    // Where pin 1 goes, and where that puts the first and the last pin of
    // each header: with pin 1 in the upper rows the board is turned around.
    for (at, pins) in [
        ("I3", ["I3", "I21", "A21", "A3"]),
        ("J3", ["J3", "J21", "B21", "B3"]),
        ("A21", ["A21", "A3", "I3", "I21"]),
        ("B21", ["B21", "B3", "J3", "J21"]),
    ] {
        let mut session = Session::default();
        let placed = ok(
            &mut session,
            json!({"cmd": "place", "kind": "esp32", "at": at}),
        );
        let holes = &placed["holes"];
        assert_eq!(
            [&holes[0], &holes[18], &holes[19], &holes[37]],
            pins,
            "pin 1 at {at}"
        );
        assert_eq!(placed["pins"]["3V3"], pins[0]);
        assert_eq!(placed["pins"]["5V"], pins[1]);
        assert_eq!(placed["pins"]["CLK"], pins[2]);
        assert_eq!(placed["pins"]["GND_38"], pins[3]);
    }
    // From no other row is there a row of holes ten holes away.
    let mut session = Session::default();
    for row in ["C", "D", "E", "F", "G", "H"] {
        let request = json!({"cmd": "place", "kind": "esp32", "at": format!("{row}10")});
        let refusal = session.execute(request.clone()).unwrap_err();
        assert_eq!(refusal.code, "bad_placement", "{request}");
        assert!(
            refusal
                .message
                .contains("put pin 1 in row I or J, or in row A or B to turn it around"),
            "{request}: {refusal}"
        );
    }
    assert_eq!(
        fails(
            &mut session,
            json!({"cmd": "place", "kind": "esp32", "at": "T+3"})
        ),
        "bad_placement"
    );

    // It is nineteen holes long: the last place for pin 1 is the twelfth
    // column of a half-size board, or the nineteenth when it is turned
    // around; a full-size board has thirty-three columns more.
    for (board, at, fits) in [
        ("half", "I1", true),
        ("half", "J12", true),
        ("half", "J13", false),
        ("half", "A30", true),
        ("half", "B19", true),
        ("half", "B18", false),
        ("full", "I45", true),
        ("full", "I46", false),
        ("full", "A63", true),
        ("full", "A19", true),
        ("full", "A18", false),
    ] {
        let mut session = Session::default();
        ok(&mut session, json!({"cmd": "new", "board": board}));
        let request = json!({"cmd": "place", "kind": "esp32", "at": at, "dry_run": true});
        match session.execute(request.clone()) {
            Ok(placed) => {
                assert!(fits, "{request} on a {board}-size board gives {placed}");
                assert_eq!(placed["holes"].as_array().unwrap().len(), 38);
            }
            Err(refusal) => {
                assert!(!fits, "{request} on a {board}-size board: {refusal}");
                assert_eq!(refusal.code, "bad_placement");
                assert!(refusal.message.contains("runs off the board"), "{refusal}");
            }
        }
    }
    let mut session = Session::default();
    assert_eq!(
        fails(
            &mut session,
            json!({"cmd": "place", "kind": "esp32", "at": "I31"})
        ),
        "bad_hole"
    );

    // Moved along its row, and turned around where it stands: pin 1 then
    // goes where the last pin of the other row was.
    ok(
        &mut session,
        json!({"cmd": "place", "kind": "esp32", "at": "I3"}),
    );
    let moved = ok(
        &mut session,
        json!({"cmd": "update", "id": "ESP1", "at": "I12"}),
    );
    assert_eq!(moved["pins"]["GND_38"], "A12");
    let turned = ok(
        &mut session,
        json!({"cmd": "update", "id": "ESP1", "at": "A30"}),
    );
    assert_eq!(turned["pins"]["3V3"], "A30");
    assert_eq!(turned["pins"]["GND_38"], "I30");
    // Its board is over the same holes. Its antenna was over fifteen more,
    // beyond pin 1, and is now beyond the end of the breadboard.
    let (under, beyond) = (holes("BCDEFGH", 12..=30), holes("CDEFG", 9..=11));
    assert_eq!(turned["wire_only"], json!(under));
    let mut both: BTreeSet<String> = under.into_iter().chain(beyond).collect();
    for hole in moved["wire_only"].as_array().unwrap() {
        assert!(both.remove(hole.as_str().unwrap()), "{hole}");
    }
    assert!(both.is_empty(), "{both:?}");
    assert_eq!(
        fails(
            &mut session,
            json!({"cmd": "update", "id": "ESP1", "at": "G12"})
        ),
        "bad_placement"
    );

    // On a circuit board it is plugged into two rows of sockets, as far
    // apart as its headers are; a square pad says which is pin 1.
    let board = ok(&mut session, json!({"cmd": "pcb"}));
    let on_the_board = &board["parts"][0];
    assert_eq!(on_the_board["kind"], "esp32");
    assert_eq!(on_the_board["footprint"], "socket-2x19-25.4mm");
    let pads = on_the_board["pads"].as_array().unwrap();
    assert_eq!(pads.len(), 38);
    assert_eq!(pads[0]["name"], "3V3");
    assert_eq!(pads[0]["shape"], "square");
    assert_eq!(pads[37]["shape"], "round");
}

#[test]
fn the_end_of_a_wire_goes_under_an_esp32_and_no_other_lead_does() {
    let mut s = Session::default();
    ok(&mut s, json!({"cmd": "place", "kind": "esp32", "at": "I3"}));
    // The holes between its two rows of pins are under its board, seven rows
    // of nineteen, and five rows of the two columns beside it are under its
    // antenna. Its entry in the state lists them all, row by row.
    let esp32 = part(&mut s, "ESP1");
    let under = [
        holes("B", 3..=21),
        holes("CDEFG", 1..=21),
        holes("H", 3..=21),
    ]
    .concat();
    assert_eq!(under.len(), 143);
    assert_eq!(esp32["wire_only"], json!(under));
    // No other kind of part says anything of the sort.
    for (kind, at) in [("computer", "G3"), ("seven_segment", "H3")] {
        let mut other = Session::default();
        let placed = ok(&mut other, json!({"cmd": "place", "kind": kind, "at": at}));
        assert_eq!(placed.get("wire_only"), None, "{kind}");
        let id = placed["id"].as_str().unwrap();
        assert_eq!(part(&mut other, id).get("wire_only"), None, "{kind}");
    }

    // A wire is plugged in there like anywhere else: here from the strip of
    // GPIO22 to that of GPIO33, both ends under the board.
    assert_eq!(
        ok(
            &mut s,
            json!({"cmd": "place", "kind": "wire", "from": "C5", "to": "G10"})
        ),
        json!({"id": "W1", "holes": ["C5", "G10"], "pins": {"from": "C5", "to": "G10"}})
    );
    assert_eq!(
        ok(&mut s, json!({"cmd": "read", "target": "ESP1.GPIO22"}))["net"],
        ok(&mut s, json!({"cmd": "read", "target": "ESP1.GPIO33"}))["net"]
    );
    // The lead of anything else is not, whether it is tried or only asked
    // about, and the refusal says what would fit.
    let before = ok(&mut s, json!({"cmd": "state"}));
    let (board, antenna) = ("board", "antenna");
    for (request, lead, hole, over) in [
        (
            json!({"cmd": "place", "kind": "resistor", "a": "C6", "b": "A25"}),
            "R1.a",
            "C6",
            board,
        ),
        (
            json!({"cmd": "place", "kind": "led", "anode": "A25", "cathode": "H21"}),
            "LED1.cathode",
            "H21",
            board,
        ),
        (
            json!({"cmd": "place", "kind": "button", "a": "B3", "b": "A25"}),
            "SW1.a",
            "B3",
            board,
        ),
        (
            json!({"cmd": "place", "kind": "switch", "a": "A25", "b": "E12"}),
            "SW1.b",
            "E12",
            board,
        ),
        (
            json!({"cmd": "place", "kind": "power", "vcc": "F12", "gnd": "T-1"}),
            "PWR1.vcc",
            "F12",
            board,
        ),
        (
            json!({"cmd": "place", "kind": "74HC00", "at": "F8"}),
            "U1.1A",
            "F8",
            board,
        ),
        (
            json!({"cmd": "place", "kind": "screen", "at": "G20"}),
            "SCR1.VCC",
            "G20",
            board,
        ),
        (
            json!({"cmd": "place", "kind": "resistor", "a": "C1", "b": "A25"}),
            "R1.a",
            "C1",
            antenna,
        ),
        (
            json!({"cmd": "place", "kind": "screen", "at": "G1"}),
            "SCR1.VCC",
            "G1",
            antenna,
        ),
    ] {
        for dry_run in [true, false] {
            let mut request = request.clone();
            request["dry_run"] = json!(dry_run);
            let refusal = s.execute(request.clone()).unwrap_err();
            assert_eq!(refusal.code, "hole_blocked", "{request}");
            assert_eq!(
                refusal.message,
                format!(
                    "{lead} cannot go in {hole}: that hole is under the {over} of ESP1, where \
                     only the end of a wire fits"
                ),
                "{request}"
            );
        }
    }
    // Nor do two wires share a hole there.
    assert_eq!(
        fails(
            &mut s,
            json!({"cmd": "place", "kind": "wire", "from": "T+1", "to": "C5"})
        ),
        "hole_occupied"
    );
    assert_eq!(ok(&mut s, json!({"cmd": "state"})), before);

    // What is on the board already is moved by the same rule: an end of
    // the wire to another hole under the board or the antenna, but no lead
    // of a resistor.
    ok(&mut s, json!({"cmd": "update", "id": "W1", "to": "D21"}));
    ok(&mut s, json!({"cmd": "update", "id": "W1", "from": "D2"}));
    ok(
        &mut s,
        json!({"cmd": "place", "kind": "resistor", "a": "J3", "b": "A25"}),
    );
    let refusal = s
        .execute(json!({"cmd": "update", "id": "R1", "b": "D20"}))
        .unwrap_err();
    assert_eq!(refusal.code, "hole_blocked");
    assert_eq!(
        refusal.message,
        "R1.b cannot go in D20: that hole is under the board of ESP1, where only the end of a \
         wire fits"
    );
    assert_eq!(part(&mut s, "R1")["b"], "A25");
}

#[test]
fn an_esp32_goes_over_the_ends_of_wires_and_over_no_other_lead() {
    let mut s = Session::default();
    run(
        &mut s,
        &[
            json!({"cmd": "place", "kind": "wire", "from": "C5", "to": "C25"}),
            json!({"cmd": "place", "kind": "resistor", "a": "D7", "b": "T+10"}),
        ],
    );
    // Over the resistor's lead it does not go, tried or only asked about.
    for dry_run in [true, false] {
        let request = json!({"cmd": "place", "kind": "esp32", "at": "I3", "dry_run": dry_run});
        let refusal = s.execute(request.clone()).unwrap_err();
        assert_eq!(refusal.code, "hole_blocked", "{request}");
        assert_eq!(
            refusal.message,
            "ESP1 would cover hole D7, where R1.a is plugged in: only the end of a wire fits \
             under its board"
        );
    }
    // Nor does it go beside it, with its antenna over the lead.
    for at in ["I8", "I9", "I10"] {
        let request = json!({"cmd": "place", "kind": "esp32", "at": at});
        let refusal = s.execute(request.clone()).unwrap_err();
        assert_eq!(refusal.code, "hole_blocked", "{request}");
        assert_eq!(
            refusal.message,
            "ESP1 would cover hole D7, where R1.a is plugged in: only the end of a wire fits \
             under its antenna"
        );
    }
    // One column on it is clear of the resistor. It is over one end of the
    // wire, which stays.
    let placed = ok(
        &mut s,
        json!({"cmd": "place", "kind": "esp32", "at": "I11"}),
    );
    let under = placed["wire_only"].as_array().unwrap();
    assert!(under.contains(&json!("C25")) && !under.contains(&json!("C5")));
    assert_eq!(part(&mut s, "W1")["to"], "C25");

    // Moved, it is the one that does not fit, and is told so. Once the
    // resistor is out of the way it goes over both ends of the wire.
    let refusal = s
        .execute(json!({"cmd": "update", "id": "ESP1", "at": "I3"}))
        .unwrap_err();
    assert_eq!(refusal.code, "hole_blocked");
    assert_eq!(
        refusal.message,
        "ESP1 would cover hole D7, where R1.a is plugged in: only the end of a wire fits under \
         its board"
    );
    ok(&mut s, json!({"cmd": "update", "id": "R1", "a": "D30"}));
    ok(&mut s, json!({"cmd": "update", "id": "ESP1", "at": "I3"}));
    // The wire is where it was, and joins what is in its two holes now: the
    // strip of GPIO22, whose pin is in A5, and one beside the board.
    assert_eq!(
        ok(&mut s, json!({"cmd": "read", "target": "ESP1.GPIO22"}))["net"],
        ok(&mut s, json!({"cmd": "read", "target": "C25"}))["net"]
    );

    // Each of this is an edit that can be taken back and made again.
    let at = |s: &mut Session| part(s, "ESP1")["at"].clone();
    ok(&mut s, json!({"cmd": "undo"}));
    assert_eq!(at(&mut s), "I11");
    ok(&mut s, json!({"cmd": "redo"}));
    assert_eq!(at(&mut s), "I3");
    // And a project that is saved opens again, in whichever order it
    // lists the wire and the board over it.
    let saved = ok(&mut s, json!({"cmd": "save"}))["project"].clone();
    let mut reversed = saved.clone();
    reversed["parts"].as_array_mut().unwrap().reverse();
    for project in [saved, reversed.clone()] {
        let mut opened = Session::default();
        ok(&mut opened, json!({"cmd": "load", "project": project}));
        assert_eq!(
            ok(&mut opened, json!({"cmd": "netlist"})),
            ok(&mut s, json!({"cmd": "netlist"}))
        );
    }
    // With a resistor under the board it does not open.
    let mut wrong = reversed;
    wrong["parts"][1]["a"] = json!("D7");
    assert_eq!(wrong["parts"][1]["id"], "R1");
    assert_eq!(
        fails(
            &mut Session::default(),
            json!({"cmd": "load", "project": wrong})
        ),
        "hole_blocked"
    );

    // When the ESP32 is taken off the board the wire stays, and the holes
    // that were under it are holes like any other again.
    ok(&mut s, json!({"cmd": "remove", "id": "ESP1"}));
    assert_eq!(part(&mut s, "W1")["from"], "C5");
    ok(
        &mut s,
        json!({"cmd": "place", "kind": "resistor", "a": "C6", "b": "D10"}),
    );
    // History goes back over both, to the board where it was, and forward
    // again to the resistor in its place: where the board then no longer
    // goes.
    ok(&mut s, json!({"cmd": "undo"}));
    ok(&mut s, json!({"cmd": "undo"}));
    assert_eq!(at(&mut s), "I3");
    ok(&mut s, json!({"cmd": "redo"}));
    ok(&mut s, json!({"cmd": "redo"}));
    assert_eq!(
        fails(&mut s, json!({"cmd": "place", "kind": "esp32", "at": "I3"})),
        "hole_blocked"
    );
}

#[test]
fn a_dry_run_names_the_holes_that_an_esp32_would_be_over() {
    let mut s = Session::default();
    // Those under its board, and beyond pin 1 those under its antenna: where
    // it is asked about, which is not where it is.
    for (request, under) in [
        (
            json!({"cmd": "place", "kind": "esp32", "at": "I3"}),
            [
                holes("B", 3..=21),
                holes("CDEFG", 1..=21),
                holes("H", 3..=21),
            ],
        ),
        (
            json!({"cmd": "update", "id": "ESP1", "at": "J9"}),
            [
                holes("C", 9..=27),
                holes("DEFGH", 6..=27),
                holes("I", 9..=27),
            ],
        ),
        (
            json!({"cmd": "update", "id": "ESP1", "at": "A21"}),
            [
                holes("B", 3..=21),
                holes("CDEFG", 3..=24),
                holes("H", 3..=21),
            ],
        ),
    ] {
        let before = ok(&mut s, json!({"cmd": "state"}));
        let mut asked = request.clone();
        asked["dry_run"] = json!(true);
        let would = ok(&mut s, asked);
        assert_eq!(would["wire_only"], json!(under.concat()), "{request}");
        assert_eq!(ok(&mut s, json!({"cmd": "state"})), before, "{request}");
        // It is what the edit itself says, and then the state.
        assert_eq!(ok(&mut s, request.clone()), would, "{request}");
        assert_eq!(part(&mut s, "ESP1")["wire_only"], would["wire_only"]);
    }
    // Of a part that stands on its holes there is nothing to say.
    let module = json!({"cmd": "place", "kind": "computer", "at": "G3", "dry_run": true});
    let would = ok(&mut Session::default(), module);
    assert_eq!(would.get("wire_only"), None);
}

#[test]
fn two_esp32s_need_three_free_columns_between_them_however_they_come_there() {
    let refused = |s: &mut Session, request: Json, what: &str| {
        for dry_run in [true, false] {
            let mut request = request.clone();
            request["dry_run"] = json!(dry_run);
            let refusal = s.execute(request.clone()).unwrap_err();
            assert_eq!(refusal.code, "hole_blocked", "{request}");
            let why = "the antenna of an ESP32 reaches over the three columns beyond its pin 1";
            assert_eq!(refusal.message, format!("{what}: {why}"), "{request}");
        }
    };
    let mut s = Session::default();
    ok(&mut s, json!({"cmd": "new", "board": "full"}));
    // The board of the first is over columns 3 to 21, and the antenna of the
    // next one is over the three to the left of its pin 1.
    ok(&mut s, json!({"cmd": "place", "kind": "esp32", "at": "I3"}));
    for (at, hole) in [("I22", "C19"), ("I23", "C20"), ("I24", "C21")] {
        refused(
            &mut s,
            json!({"cmd": "place", "kind": "esp32", "at": at}),
            &format!(
                "ESP2 would cover hole {hole} with its antenna, and that hole is under the board \
                 of ESP1"
            ),
        );
    }
    ok(
        &mut s,
        json!({"cmd": "place", "kind": "esp32", "at": "I25"}),
    );

    // Neither of them is moved nearer to the other, nor turned round where it
    // stands if that puts its antenna between them as well.
    let before = ok(&mut s, json!({"cmd": "state"}));
    refused(
        &mut s,
        json!({"cmd": "update", "id": "ESP2", "at": "I24"}),
        "ESP2 would cover hole C21 with its antenna, and that hole is under the board of ESP1",
    );
    refused(
        &mut s,
        json!({"cmd": "update", "id": "ESP1", "at": "I4"}),
        "ESP1 would cover hole C22 with its board, and that hole is under the antenna of ESP2",
    );
    refused(
        &mut s,
        json!({"cmd": "update", "id": "ESP1", "at": "A21"}),
        "ESP1 would cover hole C22 with its antenna, and that hole is under the antenna of ESP2",
    );
    assert_eq!(ok(&mut s, json!({"cmd": "state"})), before);

    // With three columns more there is room for both antennas, and history
    // goes back over that and forward again.
    ok(&mut s, json!({"cmd": "update", "id": "ESP2", "at": "I28"}));
    ok(&mut s, json!({"cmd": "update", "id": "ESP1", "at": "A21"}));
    let at = |s: &mut Session| ["ESP1", "ESP2"].map(|id| part(s, id)["at"].clone());
    ok(&mut s, json!({"cmd": "undo"}));
    ok(&mut s, json!({"cmd": "undo"}));
    assert_eq!(at(&mut s), ["I3", "I25"]);
    ok(&mut s, json!({"cmd": "redo"}));
    ok(&mut s, json!({"cmd": "redo"}));
    assert_eq!(at(&mut s), ["A21", "I28"]);

    // A file is held to the same rule, in whichever order it lists the two.
    let saved = ok(&mut s, json!({"cmd": "save"}))["project"].clone();
    for (first, second, opens) in [
        ("A21", "I28", true),
        ("A21", "I27", false),
        ("I3", "I25", true),
        ("I3", "I24", false),
    ] {
        let mut project = saved.clone();
        project["parts"][0]["at"] = json!(first);
        project["parts"][1]["at"] = json!(second);
        for _ in 0..2 {
            let request = json!({"cmd": "load", "project": project});
            let refusal = Session::default().execute(request.clone()).err();
            let expected = if opens { None } else { Some("hole_blocked") };
            assert_eq!(refusal.map(|e| e.code), expected, "{request}");
            project["parts"].as_array_mut().unwrap().reverse();
        }
    }
}

#[test]
fn connect_reaches_every_pin_of_an_esp32() {
    // Wherever it sits, one of its rows of pins has a free hole beside each
    // pin and the other has none: there the wire goes under the board.
    for (at, beside) in [
        ("I3", [('I', 'J'), ('A', 'B')]),
        ("J3", [('J', 'I'), ('B', 'A')]),
        ("A21", [('A', 'B'), ('I', 'J')]),
        ("B21", [('B', 'A'), ('J', 'I')]),
    ] {
        let mut s = Session::default();
        ok(&mut s, json!({"cmd": "place", "kind": "esp32", "at": at}));
        let esp32 = part(&mut s, "ESP1");
        let under = esp32["wire_only"].as_array().unwrap();
        for pin in esp32["pins"].as_array().unwrap() {
            let (name, hole) = (pin["name"].as_str().unwrap(), pin["hole"].as_str().unwrap());
            let (row, column) = (hole.chars().next().unwrap(), &hole[1..]);
            // To the rail on its own side of the board, which has a hole
            // for each of the nineteen.
            let rail = if "ABCDE".contains(row) { "T-" } else { "B-" };
            let request = json!({"cmd": "connect", "a": format!("ESP1.{name}"), "b": rail});
            let mut asked = request.clone();
            asked["dry_run"] = json!(true);
            let would = ok(&mut s, asked);
            let wire = ok(&mut s, request.clone());
            assert_eq!(wire, would, "{request} with pin 1 at {at}");
            // The hole next to the pin, on its strip: in the open where
            // there is one, and under the board where there is not.
            let (_, next) = beside.iter().find(|(pins, _)| *pins == row).unwrap();
            assert_eq!(wire["from"], format!("{next}{column}"), "{request}");
            let in_the_open = "AJ".contains(*next);
            assert_eq!(under.contains(&wire["from"]), !in_the_open, "{request}");
            assert!(wire["to"].as_str().unwrap().starts_with(rail), "{request}");
            // The pin is on the rail's net now.
            let net = |s: &mut Session, target: &str| {
                ok(s, json!({"cmd": "read", "target": target}))["net"].clone()
            };
            assert_eq!(net(&mut s, hole), net(&mut s, rail), "{request}");
            assert_eq!(
                ok(&mut s, request.clone())["already_connected"],
                true,
                "{request} once more"
            );
        }
    }
}

#[test]
fn connect_takes_a_hole_under_an_esp32_only_when_the_strip_has_no_other() {
    let mut s = Session::default();
    ok(&mut s, json!({"cmd": "place", "kind": "esp32", "at": "I3"}));
    // GPIO13 is in I17. Of the four other holes of its strip one is in the
    // open, which is taken first though the others are nearer to the top.
    let wire = |s: &mut Session, to: &str| {
        let wire = ok(s, json!({"cmd": "connect", "a": "ESP1.GPIO13", "b": to}));
        wire["from"].clone()
    };
    assert_eq!(wire(&mut s, "A25"), "J17");
    // Then the three under the board, the nearest to the other end first.
    assert_eq!(wire(&mut s, "A26"), "F17");
    assert_eq!(wire(&mut s, "J27"), "H17");
    assert_eq!(wire(&mut s, "A28"), "G17");
    let refusal = s
        .execute(json!({"cmd": "connect", "a": "ESP1.GPIO13", "b": "A29"}))
        .unwrap_err();
    assert_eq!(refusal.code, "strip_full");
    assert_eq!(
        refusal.message,
        "cannot connect ESP1.GPIO13: every hole on F17:J17 is taken"
    );

    // A hole that is asked for by name is the one that is used, under the
    // board or not, as long as it is free.
    assert_eq!(
        ok(&mut s, json!({"cmd": "connect", "a": "D10", "b": "T+"})),
        json!({"id": "W5", "from": "D10", "to": "T+8"})
    );
    // When it is not, another hole of its strip is, and row A has the pin.
    assert_eq!(
        ok(&mut s, json!({"cmd": "connect", "a": "D10", "b": "B+"})),
        json!({"id": "W6", "from": "E10", "to": "B+8"})
    );
    // It is the same under the antenna. Of the strip A2:E2 two holes are in
    // the open: they come first, though the other three are nearer.
    let wire = |s: &mut Session, to: &str| {
        let wire = ok(s, json!({"cmd": "connect", "a": "B2", "b": to}));
        wire["from"].clone()
    };
    assert_eq!(wire(&mut s, "J25"), "B2");
    assert_eq!(wire(&mut s, "J26"), "A2");
    assert_eq!(wire(&mut s, "J28"), "E2");
}

#[test]
fn an_esp32_is_held_in_reset_for_as_long_as_its_en_is_low() {
    use highball_core::logic::{Signal, Value};
    let mut session = esp32_board();
    let high = esp32_pins(&[("GPIO13", Signal::strong(Value::One))]);
    assert!(session.sim_mut().set_computer_pins("ESP1", &high));
    assert!(lit(&mut session, "LED1"));
    let epoch = |session: &Session| session.sim().computer("ESP1").unwrap().epoch;
    let en = |session: &mut Session| {
        ok(session, json!({"cmd": "read", "target": "ESP1.EN"}))["code"].clone()
    };
    assert_eq!(epoch(&session), 0);
    assert_eq!(en(&mut session), "H");

    // The button pulls the pin to ground against the pull-up on the board:
    // the pins are gone at once, and what ran is gone for good. The supply
    // is not: that comes through the USB socket.
    ok(&mut session, json!({"cmd": "press", "id": "SW_EN"}));
    assert_eq!(en(&mut session), "0");
    assert!(!lit(&mut session, "LED1"));
    assert_eq!(level(&mut session, "ESP1.GPIO13"), "Z");
    assert_eq!(part(&mut session, "ESP1")["state"], esp32_state(true));
    assert_eq!(level(&mut session, "ESP1.3V3"), "1");
    assert_eq!(epoch(&session), 1);
    assert_eq!(
        ok(&mut session, json!({"cmd": "diagnostics"})),
        json!([{
            "severity": "info",
            "code": "in_reset",
            "message": "ESP1 (ESP32) is held in reset: EN (pin 2) reads 0",
            "parts": ["ESP1"],
        }])
    );
    // While it is held it takes no orders for its pins, and does not carry
    // them out later either.
    assert!(!session.sim_mut().set_computer_pins("ESP1", &high));
    ok(&mut session, json!({"cmd": "release", "id": "SW_EN"}));
    assert_eq!(en(&mut session), "H");
    assert_eq!(part(&mut session, "ESP1")["state"], esp32_state(false));
    assert!(!lit(&mut session, "LED1"));
    assert_eq!(epoch(&session), 1);
    assert_eq!(codes(&mut session), Vec::<String>::new());

    // A wire to ground does what the button does, for as long as it is in.
    // The one free hole beside the pin has the button in it, so the wire
    // goes under the board.
    session.sim_mut().set_computer_pins("ESP1", &high);
    assert!(lit(&mut session, "LED1"));
    let wire = ok(
        &mut session,
        json!({"cmd": "connect", "a": "ESP1.EN", "b": "B-"}),
    );
    assert_eq!(wire["from"], "H4");
    assert!(!lit(&mut session, "LED1"));
    assert_eq!(part(&mut session, "ESP1")["state"]["reset"], true);
    assert_eq!(codes(&mut session), ["in_reset"]);
    assert_eq!(epoch(&session), 2);
    ok(&mut session, json!({"cmd": "remove", "id": wire["id"]}));
    assert_eq!(part(&mut session, "ESP1")["state"]["on"], true);
    assert!(!lit(&mut session, "LED1"));
    assert_eq!(epoch(&session), 2);

    // An ESP32 that pulls its own enable pin low resets itself, once: here
    // by a wire under its board from GPIO13 to the strip of EN.
    ok(
        &mut session,
        json!({"cmd": "place", "kind": "wire", "from": "H17", "to": "H4"}),
    );
    let low = esp32_pins(&[("GPIO13", Signal::strong(Value::Zero))]);
    session.sim_mut().set_computer_pins("ESP1", &low);
    assert_eq!(epoch(&session), 3);
    assert_eq!(part(&mut session, "ESP1")["state"]["on"], true);
    assert_eq!(en(&mut session), "H");
    ok(&mut session, json!({"cmd": "undo"}));

    // Editing the board around a running ESP32 leaves it running, and time
    // zero is a fresh start.
    session.sim_mut().set_computer_pins("ESP1", &high);
    ok(
        &mut session,
        json!({"cmd": "place", "kind": "wire", "from": "A25", "to": "A28"}),
    );
    assert!(lit(&mut session, "LED1"));
    assert_eq!(epoch(&session), 3);
    ok(&mut session, json!({"cmd": "reset"}));
    assert!(!lit(&mut session, "LED1"));
    assert_eq!(epoch(&session), 0);
    assert_eq!(part(&mut session, "ESP1")["state"]["on"], true);
}

#[test]
fn an_esp32_whose_en_is_low_from_the_start_has_not_been_on() {
    // A board that is loaded is worked out once, with nothing after it to
    // put a first guess right.
    let mut built = esp32_board();
    ok(
        &mut built,
        json!({"cmd": "place", "kind": "wire", "from": "H4", "to": "B-5"}),
    );
    let project = ok(&mut built, json!({"cmd": "save"}))["project"].clone();
    let mut session = Session::default();
    ok(&mut session, json!({"cmd": "load", "project": project}));
    assert_eq!(part(&mut session, "ESP1")["state"], esp32_state(true));
    assert_eq!(session.sim().computer("ESP1").unwrap().epoch, 0);
    assert_eq!(codes(&mut session), ["in_reset"]);
    // Let go, it is on for the first time.
    ok(&mut session, json!({"cmd": "remove", "id": "W2"}));
    assert_eq!(part(&mut session, "ESP1")["state"], esp32_state(false));
    assert_eq!(session.sim().computer("ESP1").unwrap().epoch, 0);

    // A resistor that pulls the pin down as the board pulls it up leaves it
    // unknown, which is not low: the same when the board is loaded with it
    // as when it is put in.
    ok(
        &mut session,
        json!({"cmd": "place", "kind": "resistor", "a": "B-9", "b": "A25", "ohms": 10000}),
    );
    ok(
        &mut session,
        json!({"cmd": "place", "kind": "wire", "from": "B25", "to": "G4"}),
    );
    let state = |session: &mut Session| {
        let reading = ok(session, json!({"cmd": "read", "target": "ESP1.EN"}));
        (
            reading["code"].clone(),
            part(session, "ESP1")["state"].clone(),
        )
    };
    let put_in = state(&mut session);
    assert_eq!(put_in.0, "W");
    assert_eq!(put_in.1, esp32_state(false));
    let project = ok(&mut session, json!({"cmd": "save"}))["project"].clone();
    let mut loaded = Session::default();
    ok(&mut loaded, json!({"cmd": "load", "project": project}));
    assert_eq!(state(&mut loaded), put_in);
}

#[test]
fn the_pins_of_an_esp32_do_as_they_are_told_but_for_those_that_are_not_the_processors() {
    use highball_core::logic::{Signal, Value};
    use highball_core::project::{ComputerKind, ESP32_PINS};
    let kind = ComputerKind::Esp32;
    let pin = |line: usize| kind.line_pin(line).unwrap();
    let mut session = Session::default();
    ok(
        &mut session,
        json!({"cmd": "place", "kind": "esp32", "at": "I3"}),
    );
    let read = |session: &mut Session, name: &str| {
        let reading = ok(
            session,
            json!({"cmd": "read", "target": format!("ESP1.{name}")}),
        );
        reading["code"].as_str().unwrap().to_string()
    };

    // Out. A line from each run of GPIO numbers that the headers have, in
    // both rows of pins: driven, or pulled one way or the other.
    let lines = [2, 13, 22, 26, 33, 39];
    let mut drive = vec![Signal::Z; ESP32_PINS.len()];
    for line in lines {
        drive[pin(line)] = Signal::strong(Value::from_bool(line % 2 == 1));
    }
    drive[pin(4)] = Signal::weak(Value::One);
    drive[pin(12)] = Signal::weak(Value::Zero);
    assert!(session.sim_mut().set_computer_pins("ESP1", &drive));
    for line in lines {
        let expected = if line % 2 == 1 { "1" } else { "0" };
        assert_eq!(read(&mut session, &format!("GPIO{line}")), expected);
    }
    assert_eq!(read(&mut session, "GPIO4"), "H");
    assert_eq!(read(&mut session, "GPIO12"), "L");
    assert_eq!(read(&mut session, "GPIO5"), "Z");
    assert_eq!(codes(&mut session), Vec::<String>::new());

    // In. What the board puts on a pin is what the line reads; a pin with
    // nothing on it reads nothing certain, and a pull of its own counts.
    let pulled = esp32_pins(&[("GPIO4", Signal::weak(Value::One))]);
    assert!(session.sim_mut().set_computer_pins("ESP1", &pulled));
    for line in lines {
        ok(
            &mut session,
            json!({"cmd": "drive", "target": format!("ESP1.GPIO{line}"), "value": line % 2}),
        );
    }
    let reads = session.sim().computer_reads("ESP1").unwrap();
    assert_eq!(reads.len(), ESP32_PINS.len());
    for line in lines {
        assert_eq!(
            reads[pin(line)],
            Value::from_bool(line % 2 == 1),
            "GPIO{line}"
        );
    }
    assert_eq!(reads[pin(4)], Value::One);
    assert_eq!(reads[pin(5)], Value::X);
    // The numbers between have no pin, and so nothing to drive or to read.
    for line in [6, 7, 8, 9, 10, 11, 20, 24, 28, 29, 30, 31, 37, 38] {
        assert_eq!(kind.line_pin(line), None, "GPIO{line}");
    }

    // Not the processor's: the supply, the enable pin, and the six
    // positions that the board connects to nothing. Told to pull every pin
    // low, and then every pin high, it does so with its own and with no
    // other: nothing is driven into its supply, and it is still on.
    let mut session = Session::default();
    ok(
        &mut session,
        json!({"cmd": "place", "kind": "esp32", "at": "I3"}),
    );
    for (value, own) in [(Value::Zero, "0"), (Value::One, "1")] {
        let all = vec![Signal::strong(value); ESP32_PINS.len()];
        assert!(session.sim_mut().set_computer_pins("ESP1", &all));
        for name in ESP32_PINS {
            let reading = ok(
                &mut session,
                json!({"cmd": "read", "target": format!("ESP1.{name}")}),
            );
            let expected = match name {
                "3V3" | "5V" => ("1", "supply"),
                "GND" | "GND_32" | "GND_38" => ("0", "supply"),
                "EN" => ("H", "weak"),
                "D2" | "D3" | "CMD" | "CLK" | "D0" | "D1" => ("Z", "high_z"),
                _ => (own, "strong"),
            };
            assert_eq!(
                (
                    reading["code"].as_str().unwrap(),
                    reading["strength"].as_str().unwrap()
                ),
                expected,
                "{name}, with every pin told to drive {own}"
            );
        }
        assert_eq!(part(&mut session, "ESP1")["state"], esp32_state(false));
        assert_eq!(codes(&mut session), Vec::<String>::new());
    }
    assert_eq!(session.sim().computer("ESP1").unwrap().epoch, 0);
    let low = vec![Signal::strong(Value::Zero); ESP32_PINS.len()];
    // Nothing of that is for another part, or for another number of pins.
    assert!(!session.sim_mut().set_computer_pins("ESP2", &low));
    assert!(!session.sim_mut().set_computer_pins("ESP1", &low[..37]));
}

#[test]
fn an_esp32_is_flashed_with_an_image_or_with_a_program_of_its_own() {
    let mut session = Session::default();
    ok(
        &mut session,
        json!({"cmd": "place", "kind": "esp32", "at": "I3"}),
    );
    // What ESP-IDF, Arduino or MicroPython make: one image of its flash.
    let flashed = ok(
        &mut session,
        json!({"cmd": "flash", "id": "esp1", "image": "esp32/micropython.bin"}),
    );
    assert_eq!(
        flashed,
        json!({"id": "ESP1", "firmware": {"image": "esp32/micropython.bin"}})
    );
    // Or a program with nothing under it.
    ok(
        &mut session,
        json!({"cmd": "flash", "id": "ESP1", "elf": "esp32/blink.elf"}),
    );
    let firmware = |session: &mut Session| part(session, "ESP1")["firmware"].clone();
    assert_eq!(firmware(&mut session), json!({"elf": "esp32/blink.elf"}));
    // Not both, not neither when something else is given, and nothing of
    // what a kernel is started with: each refusal names what is wrong.
    for (fields, said) in [
        (
            json!({"image": "flash.bin", "elf": "blink.elf"}),
            "an ESP32 starts in an \"image\" or in an \"elf\", not in both",
        ),
        (
            json!({"image": "flash.bin", "kernel": "Image"}),
            "has no use for \"kernel\"",
        ),
        (
            json!({"image": "flash.bin", "dtb": "pi4.dtb"}),
            "has no use for \"dtb\"",
        ),
        (
            json!({"elf": "blink.elf", "initrd": "rootfs.cpio"}),
            "has no use for \"initrd\"",
        ),
        (
            json!({"elf": "blink.elf", "bootargs": "quiet"}),
            "has no use for \"bootargs\"",
        ),
        (
            json!({"image": "flash.bin", "sd": "card.img"}),
            "has no use for \"sd\"",
        ),
        (json!({"kernel": "Image"}), "has no use for \"kernel\""),
    ] {
        let mut request = fields.clone();
        request["cmd"] = json!("flash");
        request["id"] = json!("ESP1");
        let refusal = session.execute(request.clone()).unwrap_err();
        assert_eq!(refusal.code, "bad_part", "{request}");
        assert!(
            refusal.message.starts_with("ESP1: "),
            "{request}: {refusal}"
        );
        assert!(refusal.message.contains(said), "{request}: {refusal}");
        // The same when the part is placed with it, or changed to it.
        let placed = json!({"cmd": "place", "kind": "esp32", "at": "I3", "firmware": fields});
        assert_eq!(fails(&mut Session::default(), placed), "bad_part");
        let changed = json!({"cmd": "update", "id": "ESP1", "firmware": fields});
        assert_eq!(fails(&mut session, changed), "bad_part");
    }
    for bad in [
        json!({"cmd": "flash", "id": "ESP1", "image": "a\nb"}),
        json!({"cmd": "update", "id": "ESP1", "firmware": {"image": "a.bin", "flash": "b"}}),
    ] {
        assert_eq!(fails(&mut session, bad), "bad_part");
    }
    assert_eq!(
        fails(
            &mut session,
            json!({"cmd": "flash", "id": "ESP1", "image": "a.bin", "rom": "b"})
        ),
        "bad_request"
    );
    assert_eq!(firmware(&mut session), json!({"elf": "esp32/blink.elf"}));

    // Wiped, saved and loaded like the other computers; and placed with it.
    ok(&mut session, json!({"cmd": "flash", "id": "ESP1"}));
    assert!(part(&mut session, "ESP1").get("firmware").is_none());
    ok(&mut session, json!({"cmd": "undo"}));
    ok(&mut session, json!({"cmd": "undo"}));
    let saved = ok(&mut session, json!({"cmd": "save"}));
    assert!(saved["text"].as_str().unwrap().contains(
        r#"{"id": "ESP1", "kind": "esp32", "at": "I3", "firmware": {"image": "esp32/micropython.bin"}}"#
    ));
    let mut loaded = Session::default();
    ok(
        &mut loaded,
        json!({"cmd": "load", "project": saved["project"]}),
    );
    assert_eq!(
        firmware(&mut loaded),
        json!({"image": "esp32/micropython.bin"})
    );
    ok(&mut loaded, json!({"cmd": "new"}));
    ok(
        &mut loaded,
        json!({"cmd": "place", "kind": "esp32", "at": "I3", "firmware": {"elf": "a.elf"}}),
    );
    assert_eq!(firmware(&mut loaded), json!({"elf": "a.elf"}));

    // An image is for an ESP32 alone: the other two have no flash chip to
    // start from, with or without what they do start in.
    for (kind, at, id, others, said) in [
        (
            "computer",
            "G3",
            "CPU1",
            json!({"elf": "fw_jump.elf"}),
            "the computer module has no flash chip to start from: \"image\" is for an ESP32",
        ),
        (
            "raspberry_pi",
            "G5",
            "PI1",
            json!({"kernel": "Image", "dtb": "pi4.dtb"}),
            "a Raspberry Pi has no flash chip to start from: \"image\" is for an ESP32 (the \
             image of a Pi's card is its \"sd\")",
        ),
    ] {
        let mut other = Session::default();
        ok(&mut other, json!({"cmd": "place", "kind": kind, "at": at}));
        for mut request in [json!({}), others.clone()] {
            request["cmd"] = json!("flash");
            request["id"] = json!(id);
            request["image"] = json!("flash.bin");
            let refusal = other.execute(request.clone()).unwrap_err();
            assert_eq!(refusal.code, "bad_part", "{request}");
            assert_eq!(refusal.message, format!("{id}: {said}"), "{request}");
        }
        // Without it, what they start in is taken as it was.
        let mut request = others;
        request["cmd"] = json!("flash");
        request["id"] = json!(id);
        ok(&mut other, request);
    }

    // The help says which fields are whose.
    let help = ok(&mut session, json!({"cmd": "help"}));
    let about = |command: &str| help["commands"][command].as_str().unwrap().to_string();
    assert!(about("flash").contains("an ESP32 takes either elf"));
    assert!(about("flash").contains("or image ("));
    assert!(about("place").contains("esp32 {at, firmware}"));
}

/// A command about one of the two buttons on the board of `ESP1`.
fn own(cmd: &str, button: &str) -> Json {
    json!({"cmd": cmd, "id": "ESP1", "button": button})
}

#[test]
fn the_two_buttons_of_an_esp32_put_a_pin_each_at_ground_for_as_long_as_they_are_held() {
    use highball_core::logic::{Signal, Value};
    let mut session = esp32_board();
    // The firmware has the LED on, and GPIO0 pulled up as the chip has it.
    let firmware = esp32_pins(&[
        ("GPIO13", Signal::strong(Value::One)),
        ("GPIO0", Signal::weak(Value::One)),
    ]);
    assert!(session.sim_mut().set_computer_pins("ESP1", &firmware));

    // What there is to see: the state, the two pins, the LED, and how often
    // the ESP32 has been in reset.
    let look = |session: &mut Session| {
        let pin = |session: &mut Session, name: &str| {
            let reading = ok(
                session,
                json!({"cmd": "read", "target": format!("ESP1.{name}")}),
            );
            let field = |name: &str| reading[name].as_str().unwrap().to_string();
            format!("{} {}", field("code"), field("strength"))
        };
        (
            part(session, "ESP1")["state"].clone(),
            [pin(session, "EN"), pin(session, "GPIO0")],
            lit(session, "LED1"),
            session.sim().computer("ESP1").unwrap().epoch,
        )
    };
    let expected = |en: bool, boot: bool, pins: [&str; 2], lit: bool, epoch: u64| {
        (
            json!({
                "powered": true, "reset": en, "on": !en,
                "buttons": {"en": en, "boot": boot},
            }),
            pins.map(str::to_string),
            lit,
            epoch,
        )
    };
    // At ground as its ground pins are: by the supply of the board, not by
    // something that a pull or an output could win against.
    let (ground, pulled, nothing) = ("0 supply", "H weak", "Z high_z");
    let idle = expected(false, false, [pulled, pulled], true, 0);
    assert_eq!(look(&mut session), idle);

    // Boot is a pin at ground, and nothing else: the program runs on.
    ok(&mut session, own("press", "boot"));
    let held = expected(false, true, [pulled, ground], true, 0);
    assert_eq!(look(&mut session), held);
    // Held a second time it is held as before, and once let go it is let go.
    ok(&mut session, own("press", "boot"));
    assert_eq!(look(&mut session), held);
    ok(&mut session, own("release", "boot"));
    assert_eq!(look(&mut session), idle);
    ok(&mut session, own("release", "boot"));
    assert_eq!(look(&mut session), idle);

    // EN holds it in reset, as anything does that takes the pin low: what
    // ran is gone, and its pins with it.
    ok(&mut session, own("press", "en"));
    assert_eq!(
        look(&mut session),
        expected(true, false, [ground, nothing], false, 1)
    );
    assert_eq!(codes(&mut session), ["in_reset"]);
    assert!(!session.sim_mut().set_computer_pins("ESP1", &firmware));
    for (pin, level) in [("3V3", "1"), ("5V", "1"), ("GND", "0"), ("GPIO13", "Z")] {
        assert_eq!(crate::level(&mut session, &format!("ESP1.{pin}")), level);
    }
    // Both at once, which is how a board is told to wait for a program: the
    // one is let go, and the other is still down as the ESP32 comes on.
    ok(&mut session, own("press", "boot"));
    assert_eq!(
        look(&mut session),
        expected(true, true, [ground, ground], false, 1)
    );
    ok(&mut session, own("release", "en"));
    assert_eq!(
        look(&mut session),
        expected(false, true, [pulled, ground], false, 1)
    );
    ok(&mut session, own("release", "boot"));
    assert_eq!(
        look(&mut session),
        expected(false, false, [pulled, nothing], false, 1)
    );
    assert_eq!(codes(&mut session), Vec::<String>::new());

    // `set_switch` says the same of a button in one word more.
    for (button, closed) in [("en", true), ("en", false), ("boot", true), ("boot", false)] {
        let mut request = own("set_switch", button);
        request["closed"] = json!(closed);
        ok(&mut session, request);
        let state = part(&mut session, "ESP1")["state"].clone();
        assert_eq!(state["buttons"][button], closed, "{button}");
        assert_eq!(state["reset"], button == "en" && closed);
    }

    // The two buttons are this ESP32's own: of two, the other has let go.
    ok(&mut session, json!({"cmd": "new", "board": "full"}));
    for at in ["I3", "I25"] {
        ok(
            &mut session,
            json!({"cmd": "place", "kind": "esp32", "at": at}),
        );
    }
    ok(&mut session, own("press", "en"));
    assert_eq!(part(&mut session, "ESP1")["state"]["reset"], true);
    assert_eq!(part(&mut session, "ESP2")["state"], esp32_state(false));
    // There is no third, and no other computer has any or is said to.
    let sim = session.sim_mut();
    assert_eq!(
        [0, 1, 2].map(|button| sim.set_computer_button("ESP2", button, true)),
        [true, true, false]
    );
    assert!(!sim.set_computer_button("ESP3", 0, true));
    for (kind, at) in [("computer", "G47"), ("raspberry_pi", "G35")] {
        let mut other = Session::default();
        ok(&mut other, json!({"cmd": "new", "board": "full"}));
        let placed = ok(&mut other, json!({"cmd": "place", "kind": kind, "at": at}));
        let id = placed["id"].as_str().unwrap();
        let state = part(&mut other, id)["state"].clone();
        assert!(state.get("buttons").is_none(), "{state}");
        assert_eq!(other.sim().computer_buttons(id), Some(vec![]));
        assert!(!other.sim_mut().set_computer_button(id, 0, true));
    }
}

#[test]
fn a_press_on_an_esp32_has_to_say_which_of_its_two_buttons_it_is_on() {
    let mut session = esp32_board();
    ok(
        &mut session,
        json!({"cmd": "place", "kind": "switch", "id": "MODE", "a": "A25", "b": "A28"}),
    );
    let before = ok(&mut session, json!({"cmd": "state"}));
    let which = "ESP1 is an ESP32, which has two buttons: say which one with \"button\", \"en\" \
                 or \"boot\"";
    let none = |id: &str, name: &str| {
        format!(
            "{id} has no button {name:?}: only an ESP32 has buttons to choose from, \"en\" and \
             \"boot\". Leave \"button\" out for any other part"
        )
    };
    for cmd in ["press", "release", "set_switch"] {
        for (id, button, code, message) in [
            ("ESP1", None, "bad_request", which.to_string()),
            ("esp1", Some(json!(null)), "bad_request", which.to_string()),
            (
                "ESP1",
                Some(json!("reset")),
                "unknown_button",
                "ESP1 has no button \"reset\" (its buttons: en, boot)".to_string(),
            ),
            (
                "ESP1",
                Some(json!("")),
                "unknown_button",
                "ESP1 has no button \"\" (its buttons: en, boot)".to_string(),
            ),
            // A push button, a switch and a resistor have none to name.
            (
                "SW_EN",
                Some(json!("en")),
                "unknown_button",
                none("SW_EN", "en"),
            ),
            (
                "mode",
                Some(json!("boot")),
                "unknown_button",
                none("MODE", "boot"),
            ),
            ("R1", Some(json!("en")), "unknown_button", none("R1", "en")),
        ] {
            let mut request = json!({"cmd": cmd, "id": id});
            if cmd == "set_switch" {
                request["closed"] = json!(true);
            }
            if let Some(button) = button {
                request["button"] = button;
            }
            let refusal = session.execute(request.clone()).unwrap_err();
            assert_eq!(refusal.code, code, "{request}");
            assert_eq!(refusal.message, message, "{request}");
        }
    }
    assert_eq!(ok(&mut session, json!({"cmd": "state"})), before);

    // Its name is read as an id and a pin are: in any case. What is printed
    // on the board will do.
    let buttons = |session: &mut Session| part(session, "ESP1")["state"]["buttons"].clone();
    ok(
        &mut session,
        json!({"cmd": "press", "id": "esp1", "button": "EN"}),
    );
    assert_eq!(buttons(&mut session), json!({"en": true, "boot": false}));
    ok(&mut session, own("release", " En "));
    ok(&mut session, own("press", "Boot"));
    assert_eq!(buttons(&mut session), json!({"en": false, "boot": true}));
    // Nothing given for it is nothing said, for a part that needs nothing.
    ok(
        &mut session,
        json!({"cmd": "press", "id": "MODE", "button": null}),
    );
    assert_eq!(part(&mut session, "MODE")["state"]["closed"], true);

    // The help says whose the argument is.
    let help = ok(&mut session, json!({"cmd": "help"}));
    for cmd in ["press", "release", "set_switch"] {
        let about = help["commands"][cmd].as_str().unwrap();
        assert!(about.contains("button (for an ESP32"), "{cmd}: {about}");
        assert!(about.contains("\"en\" or \"boot\""), "{cmd}: {about}");
    }
}

#[test]
fn a_held_button_of_an_esp32_is_let_go_by_what_lets_go_of_a_push_button() {
    // An ESP32 with both of its buttons held, and beside it a push button
    // that is held as well.
    let board = || {
        let mut session = Session::default();
        run(
            &mut session,
            &[
                json!({"cmd": "place", "kind": "esp32", "at": "I3"}),
                json!({"cmd": "place", "kind": "button", "id": "SW1", "a": "A25", "b": "A28"}),
                json!({"cmd": "place", "kind": "wire", "from": "C16", "to": "T+5"}),
            ],
        );
        let edited = |session: &mut Session| {
            let state = ok(session, json!({"cmd": "state"}));
            let saved = ok(session, json!({"cmd": "save"}));
            (state["version"].clone(), state["can_redo"].clone(), saved)
        };
        // To hold a button is no edit: the project is as it was, and there
        // is as much to undo as before.
        let before = edited(&mut session);
        run(
            &mut session,
            &[
                own("press", "en"),
                own("press", "boot"),
                json!({"cmd": "press", "id": "SW1"}),
            ],
        );
        assert_eq!(edited(&mut session), before);
        session
    };
    let held = |session: &mut Session| {
        let buttons = part(session, "ESP1")["state"]["buttons"].clone();
        let closed = part(session, "SW1")["state"]["closed"].clone();
        [buttons["en"].clone(), buttons["boot"].clone(), closed]
    };
    assert_eq!(held(&mut board()), [true, true, true]);
    let project = ok(&mut board(), json!({"cmd": "save"}))["project"].clone();
    assert!(!project.to_string().contains("button\":"), "{project}");

    // Whatever is done to the board around them, the fingers stay where
    // they are: also when it is the ESP32 itself that is moved, turned
    // round, or flashed.
    let undo = json!({"cmd": "undo"});
    let led = json!({"cmd": "place", "kind": "led", "anode": "J25", "cathode": "J28"});
    for edits in [
        vec![led.clone()],
        vec![led.clone(), undo.clone()],
        vec![led, undo.clone(), json!({"cmd": "redo"})],
        vec![json!({"cmd": "remove", "id": "W1"})],
        // (This takes the wire away again, not the fingers.)
        vec![undo.clone()],
        vec![json!({"cmd": "update", "id": "ESP1", "at": "I5"})],
        vec![json!({"cmd": "update", "id": "ESP1", "at": "A21"})],
        vec![
            json!({"cmd": "update", "id": "ESP1", "at": "A21"}),
            undo.clone(),
        ],
        vec![json!({"cmd": "flash", "id": "ESP1", "elf": "blink.elf"})],
        vec![json!({"cmd": "define_chip", "toml": AND_SPEC})],
        vec![json!({"cmd": "step", "duration": "1ms"})],
        vec![json!({"cmd": "drive", "target": "A1", "value": 1})],
    ] {
        let mut session = board();
        run(&mut session, &edits);
        let what = json!(edits);
        assert_eq!(held(&mut session), [true, true, true], "after {what}");
        // And they hold the pins, wherever those are by now.
        for pin in ["EN", "GPIO0"] {
            let target = format!("ESP1.{pin}");
            assert_eq!(level(&mut session, &target), "0", "{pin} after {what}");
        }
        assert_eq!(part(&mut session, "ESP1")["state"]["reset"], true);
        let up = json!({"cmd": "read", "target": "ESP1.EN"});
        ok(&mut session, own("release", "en"));
        assert_eq!(ok(&mut session, up)["code"], "H", "after {what}");
    }
    // Moved away, it has left nothing at ground where it stood.
    let mut session = board();
    ok(
        &mut session,
        json!({"cmd": "update", "id": "ESP1", "at": "I5"}),
    );
    assert_eq!(level(&mut session, "J4"), "Z");

    // From time zero, on another board, or taken off and put back, it is a
    // board that nobody has touched.
    let both = json!({"cmd": "remove", "ids": ["ESP1", "SW1"]});
    let place = |mut part: Json| {
        part["cmd"] = json!("place");
        part
    };
    for fresh in [
        vec![json!({"cmd": "reset"})],
        vec![json!({"cmd": "load", "project": project})],
        vec![
            json!({"cmd": "new"}),
            place(project["parts"][0].clone()),
            place(project["parts"][1].clone()),
        ],
        vec![both.clone(), undo],
        vec![
            both,
            place(project["parts"][0].clone()),
            place(project["parts"][1].clone()),
        ],
    ] {
        let mut session = board();
        run(&mut session, &fresh);
        let what = json!(fresh);
        assert_eq!(held(&mut session), [false, false, false], "after {what}");
        assert_eq!(
            part(&mut session, "ESP1")["state"],
            esp32_state(false),
            "after {what}"
        );
    }
}

#[test]
fn an_esp32_whose_en_button_is_held_before_time_begins_is_off_until_it_is_let_go() {
    use highball_core::logic::{Signal, Value};
    let mut session = Session::default();
    ok(
        &mut session,
        json!({"cmd": "place", "kind": "esp32", "at": "I3"}),
    );
    ok(&mut session, own("press", "en"));
    // However long it is, and with nothing else happening on the board.
    for _ in 0..3 {
        ok(&mut session, json!({"cmd": "step", "duration": "1s"}));
        assert_eq!(part(&mut session, "ESP1")["state"]["on"], false);
        assert_eq!(codes(&mut session), ["in_reset"]);
    }
    let high = esp32_pins(&[("GPIO2", Signal::strong(Value::One))]);
    assert!(!session.sim_mut().set_computer_pins("ESP1", &high));
    let epoch = session.sim().computer("ESP1").unwrap().epoch;
    ok(&mut session, own("release", "en"));
    assert_eq!(part(&mut session, "ESP1")["state"], esp32_state(false));
    assert_eq!(session.sim().computer("ESP1").unwrap().epoch, epoch);
    assert!(session.sim_mut().set_computer_pins("ESP1", &high));
    assert_eq!(level(&mut session, "ESP1.GPIO2"), "1");
}

#[test]
fn what_drives_a_pin_high_against_a_held_button_of_an_esp32_is_a_conflict_like_any_other() {
    use highball_core::logic::{Signal, Value};
    let mut session = Session::default();
    ok(
        &mut session,
        json!({"cmd": "place", "kind": "esp32", "at": "I3"}),
    );
    let found = |session: &mut Session| {
        let diagnostics = ok(session, json!({"cmd": "diagnostics"}));
        let errors = diagnostics.as_array().unwrap().iter().map(|found| {
            assert_eq!(found["severity"], "error", "{found}");
            assert_eq!(found["parts"], json!(["ESP1"]), "{found}");
            let word = |field: &str| found[field].as_str().unwrap().to_string();
            (word("code"), word("message"))
        });
        errors.collect::<Vec<_>>()
    };
    let error = |code: &str, message: &str| vec![(code.to_string(), message.to_string())];

    // EN wired to 3.3 V, as it may well be: with the button held that is
    // the supply on its own ground. The pin is then at neither level, which
    // is not low, and the ESP32 is not in reset.
    ok(
        &mut session,
        json!({"cmd": "connect", "a": "ESP1.EN", "b": "ESP1.3V3"}),
    );
    assert_eq!(found(&mut session), []);
    ok(&mut session, own("press", "en"));
    assert_eq!(
        found(&mut session),
        error(
            "power_short",
            "power supply short circuit: ESP1.1 (3V3) and the EN button of ESP1 are connected \
             together"
        )
    );
    assert_eq!(level(&mut session, "ESP1.EN"), "X");
    assert_eq!(level(&mut session, "ESP1.3V3"), "X");
    // (The ground pins are pins of their own, and stay what they are.)
    assert_eq!(level(&mut session, "ESP1.GND"), "0");
    assert_eq!(part(&mut session, "ESP1")["state"]["reset"], false);
    ok(&mut session, own("release", "en"));
    assert_eq!(found(&mut session), []);
    ok(&mut session, json!({"cmd": "undo"}));

    // The same with a supply that is not its own: both parts are named.
    run(
        &mut session,
        &[
            json!({"cmd": "place", "kind": "power", "vcc": "T+1", "gnd": "T-1"}),
            json!({"cmd": "connect", "a": "ESP1.EN", "b": "T+"}),
            own("press", "en"),
        ],
    );
    let short = ok(&mut session, json!({"cmd": "diagnostics"}))[0].clone();
    assert_eq!(short["code"], "power_short", "{short}");
    assert_eq!(
        short["message"],
        "power supply short circuit: PWR1.vcc and the EN button of ESP1 are connected together"
    );
    assert_eq!(short["parts"], json!(["PWR1", "ESP1"]));
    run(
        &mut session,
        &[
            own("release", "en"),
            json!({"cmd": "undo"}),
            json!({"cmd": "undo"}),
        ],
    );
    assert_eq!(found(&mut session), []);

    // An output at 1 has no chance against ground: the pin is low, and the
    // diagnostics say who drives it. Here that is the ESP32's own firmware.
    let high = esp32_pins(&[("GPIO0", Signal::strong(Value::One))]);
    assert!(session.sim_mut().set_computer_pins("ESP1", &high));
    assert_eq!(found(&mut session), []);
    ok(&mut session, own("press", "boot"));
    assert_eq!(
        found(&mut session),
        error(
            "overdriven",
            "ESP1.25 (GPIO0) is driving 1 straight into GND"
        )
    );
    assert_eq!(level(&mut session, "ESP1.GPIO0"), "0");
    // One that drives it low is in agreement, and a pull is no output.
    for agrees in [Signal::strong(Value::Zero), Signal::weak(Value::One)] {
        let pins = esp32_pins(&[("GPIO0", agrees)]);
        assert!(session.sim_mut().set_computer_pins("ESP1", &pins));
        assert_eq!(found(&mut session), []);
        assert_eq!(level(&mut session, "ESP1.GPIO0"), "0");
    }
    // The same for a signal that somebody has clipped onto the pin.
    ok(&mut session, own("release", "boot"));
    for (button, pin) in [("en", "EN"), ("boot", "GPIO0")] {
        let clip =
            |value: Json| json!({"cmd": "drive", "target": format!("ESP1.{pin}"), "value": value});
        let hole = ok(&mut session, clip(json!(1)))["hole"].clone();
        assert_eq!(found(&mut session), []);
        ok(&mut session, own("press", button));
        let diagnostics = ok(&mut session, json!({"cmd": "diagnostics"}));
        assert_eq!(diagnostics[0]["code"], "overdriven", "{diagnostics}");
        assert_eq!(
            diagnostics[0]["message"],
            format!(
                "the signal driver at {} is driving 1 straight into GND",
                hole.as_str().unwrap()
            )
        );
        assert_eq!(level(&mut session, &format!("ESP1.{pin}")), "0");
        assert_eq!(part(&mut session, "ESP1")["state"]["reset"], button == "en");
        ok(&mut session, clip(json!(null)));
        ok(&mut session, own("release", button));
        assert_eq!(found(&mut session), []);
    }
}

#[test]
fn a_press_that_moves_no_level_is_a_change_all_the_same() {
    // With GPIO0 at ground already the button does nothing to the board, but
    // it is down: whoever draws the board is to hear of it. A second press
    // of a held button is no news.
    let mut session = Session::default();
    ok(
        &mut session,
        json!({"cmd": "place", "kind": "esp32", "at": "I3"}),
    );
    ok(
        &mut session,
        json!({"cmd": "connect", "a": "ESP1.GPIO0", "b": "ESP1.GND"}),
    );
    let mut told = session.sim().changes();
    for (cmd, news) in [
        ("press", true),
        ("press", false),
        ("release", true),
        ("release", false),
    ] {
        ok(&mut session, own(cmd, "boot"));
        let now = session.sim().changes();
        assert_eq!(now != told, news, "{cmd}");
        told = now;
    }
}
