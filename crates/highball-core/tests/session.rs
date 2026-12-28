//! End-to-end tests of the command protocol: everything here goes through
//! `Session::execute`, exactly as a UI or an agent would.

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
        assert_eq!(PI_PINS[kind.line_pin(line)], format!("GPIO{line}"));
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
    drive[kind.line_pin(17)] = Signal::strong(Value::One);
    drive[kind.line_pin(27)] = Signal::weak(Value::Zero);
    drive[0] = Signal::strong(Value::Zero); // 3V3: not for the taking
    assert!(session.sim_mut().set_computer_pins("PI1", &drive));
    assert_eq!(read(&mut session, "PI1.GPIO17"), "1");
    assert_eq!(read(&mut session, "PI1.GPIO27"), "L");
    assert_eq!(read(&mut session, "PI1.3V3"), "1");
    assert!(lit(&mut session, "LED1"));
    let reads = session.sim().computer_reads("PI1").unwrap();
    assert_eq!(reads[kind.line_pin(17)], Value::One);
    assert_eq!(reads[kind.line_pin(27)], Value::Zero);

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
