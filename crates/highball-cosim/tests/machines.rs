//! Computers that really run: these tests start Spike. Without Spike they
//! say so and pass, so the rest of the suite does not depend on it. Set
//! `HIGHBALL_SPIKE` to the simulator if it is not on the `PATH`.

use std::path::{Path, PathBuf};

use highball_cosim::Host;
use highball_cosim::spike::Spike;
use serde_json::{Value as Json, json};

fn examples() -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples"))
}

/// Whether there is a Spike to run the test with. That there is none is a
/// reason to skip a test; that there is one and it cannot be used (the
/// plugin does not build, a Spike was named that is not there) is not.
fn spike() -> bool {
    match Spike::locate() {
        Ok(_) => true,
        Err(e) if e.code == "no_emulator" && std::env::var_os("HIGHBALL_SPIKE").is_none() => {
            eprintln!("skipped, there being no Spike to run it: {}", e.message);
            false
        }
        Err(e) => panic!("there is a Spike, and it cannot be used: {}", e.message),
    }
}

fn ok(host: &mut Host, request: Json) -> Json {
    match host.execute(request.clone()) {
        Ok(result) => result,
        Err(e) => panic!("{request} failed: {e}"),
    }
}

fn part(host: &mut Host, id: &str) -> Json {
    let state = ok(host, json!({"cmd": "state"}));
    let parts = state["parts"].as_array().unwrap();
    parts
        .iter()
        .find(|part| part["id"] == id)
        .unwrap_or_else(|| panic!("no part {id}"))
        .clone()
}

fn status(host: &mut Host, id: &str) -> String {
    part(host, id)["state"]["status"]
        .as_str()
        .unwrap()
        .to_string()
}

fn console(host: &mut Host, id: &str) -> String {
    ok(host, json!({"cmd": "console", "id": id}))["text"]
        .as_str()
        .unwrap()
        .to_string()
}

/// A computer with an LED on GP0 and a switch from GP1 to ground, wired to
/// a supply through a power switch.
fn board(firmware: &str) -> Host {
    let mut host = Host::default();
    host.set_dir(Some(examples()));
    for request in [
        json!({"cmd": "place", "kind": "power", "vcc": "T+1", "gnd": "T-1"}),
        json!({"cmd": "place", "kind": "computer", "at": "G3"}),
        json!({"cmd": "place", "kind": "switch", "id": "SW_PWR", "a": "T+3", "b": "A3", "closed": true}),
        json!({"cmd": "place", "kind": "wire", "from": "J12", "to": "T-12"}),
        json!({"cmd": "place", "kind": "resistor", "a": "J3", "b": "J16", "ohms": 330}),
        json!({"cmd": "place", "kind": "led", "anode": "I16", "cathode": "T-16"}),
        json!({"cmd": "place", "kind": "switch", "id": "SW1", "a": "J4", "b": "T-4"}),
        json!({"cmd": "watch", "target": "CPU1.GP0", "name": "led"}),
    ] {
        ok(&mut host, request);
    }
    if !firmware.is_empty() {
        ok(
            &mut host,
            json!({"cmd": "flash", "id": "CPU1", "elf": firmware}),
        );
    }
    host
}

/// When the watched LED pin changed, in microseconds, and to what.
fn led_changes(host: &mut Host) -> Vec<(u64, String)> {
    let trace = ok(host, json!({"cmd": "trace"}));
    let changes = trace["probes"][0]["changes"].as_array().unwrap();
    changes
        .iter()
        .map(|change| {
            (
                change[0].as_u64().unwrap() / 1_000_000,
                change[1].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

#[test]
fn a_bare_metal_program_blinks_an_led_on_the_board() {
    if !spike() {
        return;
    }
    let mut host = board("firmware/blink.elf");
    // Flashed and powered, but no time has passed: nothing has run yet.
    assert_eq!(status(&mut host, "CPU1"), "ready");
    assert_eq!(console(&mut host, "CPU1"), "");

    ok(&mut host, json!({"cmd": "step", "duration": "2ms"}));
    assert_eq!(status(&mut host, "CPU1"), "running");
    assert_eq!(
        console(&mut host, "CPU1"),
        "blink: LED on GP0, switch to ground on GP1\nslow\n"
    );
    assert_eq!(part(&mut host, "LED1")["state"]["lit"], true);
    // The pull-up that the program switched on shows on the board.
    assert_eq!(
        ok(&mut host, json!({"cmd": "read", "target": "CPU1.GP1"}))["code"],
        "H"
    );

    // Twice a second: a change every 250 ms, to within a time slice.
    ok(&mut host, json!({"cmd": "step", "duration": "1s"}));
    let changes = led_changes(&mut host);
    let levels: Vec<&str> = changes.iter().map(|(_, level)| level.as_str()).collect();
    assert_eq!(levels, ["Z", "0", "1", "0", "1", "0", "1"], "{changes:?}");
    let rises: Vec<u64> = changes[2..].iter().map(|(time, _)| *time).collect();
    assert!(
        (1000..1100).contains(&rises[0]),
        "first lit at {} us",
        rises[0]
    );
    for pair in rises.windows(2) {
        assert!(
            (249_990..=250_010).contains(&(pair[1] - pair[0])),
            "{rises:?}"
        );
    }

    // With the switch closed, five times as fast, and it says so.
    ok(
        &mut host,
        json!({"cmd": "set_switch", "id": "SW1", "closed": true}),
    );
    ok(&mut host, json!({"cmd": "step", "duration": "200ms"}));
    assert!(console(&mut host, "CPU1").ends_with("slow\nfast\n"));
    let fast: Vec<u64> = led_changes(&mut host)
        .iter()
        .map(|(time, _)| *time)
        .filter(|time| *time > 1_002_000)
        .collect();
    assert!(fast.len() >= 4, "{fast:?}");
    for pair in fast[1..].windows(2) {
        assert!((49_990..=50_010).contains(&(pair[1] - pair[0])), "{fast:?}");
    }
}

#[test]
fn the_same_board_runs_the_same_way_every_time() {
    if !spike() {
        return;
    }
    let run = |chunks: &[&str]| {
        let mut host = board("firmware/blink.elf");
        for (i, duration) in chunks.iter().enumerate() {
            if i == 1 {
                ok(
                    &mut host,
                    json!({"cmd": "set_switch", "id": "SW1", "closed": true}),
                );
            }
            ok(&mut host, json!({"cmd": "step", "duration": duration}));
        }
        let trace = ok(&mut host, json!({"cmd": "trace"}));
        (
            trace["probes"][0]["changes"].clone(),
            console(&mut host, "CPU1"),
        )
    };
    let first = run(&["300ms", "300ms"]);
    assert_eq!(first, run(&["300ms", "300ms"]));
    // However the time is cut up, as long as the switch moves at the same moment.
    assert_eq!(first, run(&["300ms", "1ms", "7us", "13ns", "298992987ns"]));
    assert_eq!(first.0.as_array().unwrap().len(), 10, "{}", first.0);
}

#[test]
fn power_and_reset_start_a_computer_afresh() {
    if !spike() {
        return;
    }
    let mut host = board("firmware/blink.elf");
    ok(&mut host, json!({"cmd": "step", "duration": "3ms"}));
    assert!(part(&mut host, "LED1")["state"]["lit"].as_bool().unwrap());

    // Power off: the LED goes out at once, and the machine is gone.
    ok(
        &mut host,
        json!({"cmd": "set_switch", "id": "SW_PWR", "closed": false}),
    );
    assert_eq!(part(&mut host, "LED1")["state"]["lit"], false);
    assert_eq!(status(&mut host, "CPU1"), "off");
    assert_eq!(console(&mut host, "CPU1"), "");
    ok(&mut host, json!({"cmd": "step", "duration": "10ms"}));
    assert_eq!(status(&mut host, "CPU1"), "off");

    // Power on: it boots again, from the beginning, 10 ms later.
    ok(
        &mut host,
        json!({"cmd": "set_switch", "id": "SW_PWR", "closed": true}),
    );
    assert_eq!(status(&mut host, "CPU1"), "ready");
    ok(&mut host, json!({"cmd": "step", "duration": "3ms"}));
    assert_eq!(status(&mut host, "CPU1"), "running");
    assert_eq!(
        console(&mut host, "CPU1"),
        "blink: LED on GP0, switch to ground on GP1\nslow\n"
    );
    assert_eq!(
        part(&mut host, "CPU1")["state"]["since_ps"],
        13_000_000_000u64
    );

    // Flashing something else starts that instead; time zero starts over.
    ok(
        &mut host,
        json!({"cmd": "flash", "id": "CPU1", "elf": "firmware/hello.elf"}),
    );
    ok(&mut host, json!({"cmd": "step", "duration": "1ms"}));
    assert_eq!(console(&mut host, "CPU1"), "hello from the breadboard\n");
    ok(&mut host, json!({"cmd": "undo"}));
    ok(&mut host, json!({"cmd": "step", "duration": "3ms"}));
    assert!(console(&mut host, "CPU1").starts_with("blink"));
    ok(&mut host, json!({"cmd": "reset"}));
    assert_eq!(status(&mut host, "CPU1"), "ready");
    assert_eq!(ok(&mut host, json!({"cmd": "state"}))["time_ps"], 0);
}

#[test]
fn a_program_that_ends_leaves_the_computer_halted() {
    if !spike() {
        return;
    }
    let mut host = board("firmware/hello.elf");
    ok(&mut host, json!({"cmd": "step", "duration": "1ms"}));
    let computer = part(&mut host, "CPU1");
    assert_eq!(computer["state"]["status"], "halted");
    assert_eq!(computer["state"]["exit_code"], 0);
    assert_eq!(console(&mut host, "CPU1"), "hello from the breadboard\n");
    let state = ok(&mut host, json!({"cmd": "state"}));
    let codes: Vec<&str> = state["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["code"].as_str().unwrap())
        .collect();
    assert_eq!(codes, ["halted"]);
    // Time goes on without it.
    ok(&mut host, json!({"cmd": "step", "duration": "5ms"}));
    assert_eq!(
        ok(&mut host, json!({"cmd": "state"}))["time_ps"],
        6_000_000_000u64
    );
    // Flashing it again runs it again.
    ok(
        &mut host,
        json!({"cmd": "flash", "id": "CPU1", "elf": "firmware/hello.elf"}),
    );
    assert_eq!(status(&mut host, "CPU1"), "ready");
    ok(&mut host, json!({"cmd": "step", "duration": "1ms"}));
    assert_eq!(status(&mut host, "CPU1"), "halted");
}

/// A computer with a screen, and a switch from GP5 to ground.
fn screen_board(firmware: &str) -> Host {
    let mut host = Host::default();
    host.set_dir(Some(examples()));
    for request in [
        json!({"cmd": "place", "kind": "power", "vcc": "T+1", "gnd": "T-1"}),
        json!({"cmd": "place", "kind": "computer", "at": "G3", "firmware": {"elf": firmware}}),
        json!({"cmd": "place", "kind": "screen", "at": "A20"}),
        json!({"cmd": "connect", "a": "CPU1.VCC", "b": "T+"}),
        json!({"cmd": "connect", "a": "CPU1.GND", "b": "T-"}),
        json!({"cmd": "connect", "a": "SCR1.VCC", "b": "T+"}),
        json!({"cmd": "connect", "a": "SCR1.GND", "b": "T-"}),
        json!({"cmd": "connect", "a": "CPU1.VIDEO", "b": "SCR1.IN"}),
        json!({"cmd": "place", "kind": "switch", "id": "SW1", "a": "J8", "b": "T-8"}),
    ] {
        ok(&mut host, request);
    }
    host
}

/// The color of the pixel at (x, y) of a picture, as [red, green, blue].
fn pixel(frame: &highball_cosim::Frame, x: usize, y: usize) -> [u8; 3] {
    let at = (y * frame.width as usize + x) * 4;
    assert_eq!(frame.rgba[at + 3], 255);
    [frame.rgba[at], frame.rgba[at + 1], frame.rgba[at + 2]]
}

#[test]
fn a_program_draws_on_the_screen_that_is_wired_to_it() {
    if !spike() {
        return;
    }
    let mut host = screen_board("firmware/paint.elf");
    // Before anything runs there is no picture to be had.
    assert!(host.frame("SCR1").unwrap().is_none());
    assert_eq!(part(&mut host, "SCR1")["state"]["source"], Json::Null);
    assert_eq!(
        ok(&mut host, json!({"cmd": "screen", "id": "SCR1"}))["data"],
        Json::Null
    );

    ok(&mut host, json!({"cmd": "step", "duration": "5ms"}));
    assert_eq!(part(&mut host, "SCR1")["state"]["source"], "CPU1");
    let frame = host.frame("SCR1").unwrap().expect("a picture");
    assert_eq!(
        (frame.source.as_str(), frame.width, frame.height),
        ("CPU1", 640, 480)
    );
    assert_eq!(frame.rgba.len(), 640 * 480 * 4);
    // Color bars: white, yellow, cyan, green, magenta, red, blue, black.
    assert_eq!(pixel(&frame, 40, 100), [255, 255, 255]);
    assert_eq!(pixel(&frame, 120, 100), [255, 255, 0]);
    assert_eq!(pixel(&frame, 440, 100), [255, 0, 0]);
    assert_eq!(pixel(&frame, 520, 100), [0, 0, 255]);
    assert_eq!(pixel(&frame, 320, 250), [16, 18, 24]);
    // A lamp for each pin: all lit, every pin being pulled up.
    let lamp = |frame: &highball_cosim::Frame, pin: usize| pixel(frame, 24 + pin * 38 + 15, 315);
    for pin in 0..16 {
        assert_eq!(lamp(&frame, pin), [60, 220, 90], "pin {pin}");
    }

    // The same picture by the protocol, for a script.
    let reply = ok(&mut host, json!({"cmd": "screen", "id": "scr1"}));
    assert_eq!(reply["id"], "SCR1");
    assert_eq!(reply["source"], "CPU1");
    assert_eq!(reply["frame"], format!("{:016x}", frame.checksum));
    let data = reply["data"].as_str().unwrap();
    assert_eq!(data.len(), 640 * 480 * 4 / 3 * 4);
    assert!(data.starts_with("////////////"), "white comes first");
    let brief = ok(
        &mut host,
        json!({"cmd": "screen", "id": "SCR1", "data": false}),
    );
    assert_eq!(brief["frame"], reply["frame"]);
    assert_eq!(brief["data"], Json::Null);
    // The computer has the picture too, whatever it is wired to.
    assert_eq!(
        ok(
            &mut host,
            json!({"cmd": "screen", "id": "CPU1", "data": false})
        )["frame"],
        reply["frame"]
    );

    // Ground a pin, and its lamp goes out; the picture is another one.
    ok(
        &mut host,
        json!({"cmd": "set_switch", "id": "SW1", "closed": true}),
    );
    ok(&mut host, json!({"cmd": "step", "duration": "3ms"}));
    let after = host.frame("SCR1").unwrap().expect("a picture");
    assert_ne!(after.checksum, frame.checksum);
    assert_eq!(lamp(&after, 5), [40, 44, 52]);
    assert_eq!(lamp(&after, 4), [60, 220, 90]);

    // Pull the video wire, and the screen has nothing to show.
    let state = ok(&mut host, json!({"cmd": "state"}));
    let parts = state["parts"].as_array().unwrap();
    let wire = parts.iter().rfind(|part| part["kind"] == "wire").unwrap()["id"].clone();
    ok(&mut host, json!({"cmd": "remove", "id": wire}));
    assert!(host.frame("SCR1").unwrap().is_none());
    assert!(host.frame("CPU1").unwrap().is_some());
    assert_eq!(
        status(&mut host, "CPU1"),
        "running",
        "the computer does not mind"
    );
}

#[test]
fn a_pin_can_wake_a_sleeping_program_with_an_interrupt() {
    if !spike() {
        return;
    }
    let mut host = board("firmware/button.elf");
    // A push button to ground on GP1, where the board has its switch.
    ok(&mut host, json!({"cmd": "remove", "id": "SW1"}));
    ok(
        &mut host,
        json!({"cmd": "place", "kind": "button", "id": "SW1", "a": "J4", "b": "T-4"}),
    );
    ok(&mut host, json!({"cmd": "step", "duration": "5ms"}));
    assert_eq!(
        console(&mut host, "CPU1"),
        "button: press the button on GP1\n"
    );
    assert_eq!(part(&mut host, "LED1")["state"]["lit"], false);

    // It sleeps for as long as nothing happens: a second goes by in no time.
    let started = std::time::Instant::now();
    ok(&mut host, json!({"cmd": "step", "duration": "1s"}));
    assert!(
        started.elapsed().as_secs_f64() < 0.9,
        "asleep, it is quick to simulate"
    );
    assert_eq!(part(&mut host, "LED1")["state"]["lit"], false);

    for (press, lit) in [(1, true), (2, false), (3, true)] {
        ok(&mut host, json!({"cmd": "press", "id": "SW1"}));
        // Seen within a time slice, and acted on at once.
        ok(&mut host, json!({"cmd": "step", "duration": "20us"}));
        assert_eq!(
            part(&mut host, "LED1")["state"]["lit"],
            lit,
            "press {press}"
        );
        assert!(console(&mut host, "CPU1").ends_with(&format!("pressed {press}\n")));
        // Letting go is not a press.
        ok(&mut host, json!({"cmd": "release", "id": "SW1"}));
        ok(&mut host, json!({"cmd": "step", "duration": "1ms"}));
        assert_eq!(part(&mut host, "LED1")["state"]["lit"], lit);
    }
    assert_eq!(console(&mut host, "CPU1").lines().count(), 4);
}

fn type_at(host: &mut Host, text: &str) {
    let typed = ok(host, json!({"cmd": "type", "id": "CPU1", "text": text}));
    assert_eq!(typed, json!({"id": "CPU1", "bytes": text.len()}));
}

#[test]
fn what_is_typed_reaches_the_program_on_its_serial_port() {
    if !spike() {
        return;
    }
    let mut host = board("firmware/shell.elf");
    // Before anything runs there is nothing to type at.
    let refused = host.execute(json!({"cmd": "type", "id": "CPU1", "text": "help\r"}));
    assert_eq!(refused.unwrap_err().code, "not_running");
    ok(&mut host, json!({"cmd": "step", "duration": "2ms"}));
    let greeting = "shell: type a command and press Enter (help lists them)\r\n> ";
    assert_eq!(console(&mut host, "CPU1"), greeting);

    // Typing takes time like everything else: a character a time slice.
    type_at(&mut host, "on 0\r");
    assert_eq!(console(&mut host, "CPU1"), greeting);
    ok(&mut host, json!({"cmd": "step", "duration": "1ms"}));
    // It echoes what it is sent, and does as it is told.
    assert_eq!(
        console(&mut host, "CPU1"),
        format!("{greeting}on 0\r\nGP0 drives 1\r\n> ")
    );
    assert_eq!(part(&mut host, "LED1")["state"]["lit"], true);

    // Several lines at once are taken one after the other. The pull-up
    // that the second switches on is there by the time the third reads.
    type_at(&mut host, "off 0\rin 1\rread 1\r");
    ok(&mut host, json!({"cmd": "step", "duration": "2ms"}));
    let said = console(&mut host, "CPU1");
    assert!(
        said.ends_with(
            "> off 0\r\nGP0 drives 0\r\n> in 1\r\nGP1 is an input\r\n> read 1\r\nGP1 reads 1\r\n> "
        ),
        "{said:?}"
    );
    assert_eq!(part(&mut host, "LED1")["state"]["lit"], false);

    // The board answers back: close the switch to ground, and it reads 0.
    ok(
        &mut host,
        json!({"cmd": "set_switch", "id": "SW1", "closed": true}),
    );
    type_at(&mut host, "read 1\rpins\r");
    ok(&mut host, json!({"cmd": "step", "duration": "2ms"}));
    let said = console(&mut host, "CPU1");
    assert!(
        said.ends_with("GP1 reads 0\r\n> pins\r\nGP0 to GP15: 0000000000000000\r\n> "),
        "{said:?}"
    );

    // A character rubbed out is gone, and what makes no sense is said so.
    type_at(&mut host, "ox\x7fn 0\rblink\ron 16\r");
    ok(&mut host, json!({"cmd": "step", "duration": "2ms"}));
    let said = console(&mut host, "CPU1");
    assert!(
        said.contains("> ox\x08 \x08n 0\r\nGP0 drives 1\r\n"),
        "{said:?}"
    );
    assert!(
        said.ends_with(
            "> blink\r\nwhat? (help lists the commands)\r\n> on 16\r\nwhich pin? 0 to 15\r\n> "
        ),
        "{said:?}"
    );
    assert_eq!(part(&mut host, "LED1")["state"]["lit"], true);

    assert_eq!(
        host.execute(json!({"cmd": "type", "id": "LED1", "text": "x"}))
            .unwrap_err()
            .code,
        "bad_target"
    );
    assert_eq!(
        host.execute(json!({"cmd": "type", "id": "CPU1"}))
            .unwrap_err()
            .code,
        "bad_request"
    );
    assert!(ok(&mut host, json!({"cmd": "help"}))["commands"]["type"].is_string());
}

#[test]
fn typing_is_as_repeatable_as_everything_else() {
    if !spike() {
        return;
    }
    // The same things typed at the same moments, with the time between
    // them cut up differently.
    let run = |chunks: [&[&str]; 3]| {
        let mut host = board("firmware/shell.elf");
        for (lines, durations) in ["on 0\rin 1\r", "read 1\roff 0\r", "pins\r"]
            .iter()
            .zip(chunks)
        {
            for duration in durations {
                ok(&mut host, json!({"cmd": "step", "duration": duration}));
            }
            type_at(&mut host, lines);
        }
        ok(&mut host, json!({"cmd": "step", "duration": "3ms"}));
        let trace = ok(&mut host, json!({"cmd": "trace"}));
        (
            console(&mut host, "CPU1"),
            trace["probes"][0]["changes"].clone(),
        )
    };
    let first = run([&["3ms"], &["2ms"], &["2ms"]]);
    assert_eq!(first, run([&["3ms"], &["2ms"], &["2ms"]]));
    assert_eq!(
        first,
        run([
            &["1ms", "1999993ns", "7ns"],
            &["13us", "1987us"],
            &["500us", "1500us"]
        ])
    );
    assert!(
        first.0.ends_with("GP0 to GP15: 0100000000000000\r\n> "),
        "{:?}",
        first.0
    );
    // The pin was let alone, then driven high, then low: two changes.
    let levels: Vec<&str> = first
        .1
        .as_array()
        .unwrap()
        .iter()
        .map(|change| change[1].as_str().unwrap())
        .collect();
    assert_eq!(levels, ["Z", "1", "0"]);
}

#[test]
fn a_computer_that_is_wiped_or_reflashed_lets_go_of_its_pins() {
    if !spike() {
        return;
    }
    let mut host = screen_board("firmware/blink.elf");
    for request in [
        json!({"cmd": "place", "kind": "resistor", "a": "J3", "b": "J16", "ohms": 330}),
        json!({"cmd": "place", "kind": "led", "anode": "I16", "cathode": "T-16"}),
        json!({"cmd": "step", "duration": "2ms"}),
    ] {
        ok(&mut host, request);
    }
    let lit = |host: &mut Host| part(host, "LED1")["state"]["lit"].as_bool().unwrap();
    let source = |host: &mut Host| part(host, "SCR1")["state"]["source"].clone();
    assert!(lit(&mut host));
    assert_eq!(source(&mut host), "CPU1");

    // Wiped: nothing runs, so nothing drives, from that moment on.
    ok(&mut host, json!({"cmd": "flash", "id": "CPU1"}));
    assert_eq!(status(&mut host, "CPU1"), "blank");
    assert!(!lit(&mut host));
    assert_eq!(source(&mut host), Json::Null);
    assert_eq!(
        ok(&mut host, json!({"cmd": "read", "target": "CPU1.GP0"}))["level"],
        "Z"
    );

    // Flashed with something else by an edit (here, undone): the old
    // program's pins do not outlive it either, before any time has passed.
    ok(
        &mut host,
        json!({"cmd": "flash", "id": "CPU1", "elf": "firmware/blink.elf"}),
    );
    ok(&mut host, json!({"cmd": "step", "duration": "2ms"}));
    assert!(lit(&mut host));
    ok(
        &mut host,
        json!({"cmd": "update", "id": "CPU1", "firmware": {"elf": "firmware/hello.elf"}}),
    );
    assert!(!lit(&mut host));
    assert_eq!(source(&mut host), Json::Null);
    ok(&mut host, json!({"cmd": "undo"}));
    assert_eq!(status(&mut host, "CPU1"), "ready");
    assert!(!lit(&mut host));

    // And when what it is flashed with cannot be started.
    ok(&mut host, json!({"cmd": "step", "duration": "2ms"}));
    assert!(lit(&mut host));
    ok(
        &mut host,
        json!({"cmd": "flash", "id": "CPU1", "elf": "firmware/no-such.elf"}),
    );
    ok(&mut host, json!({"cmd": "step", "duration": "2ms"}));
    assert_eq!(status(&mut host, "CPU1"), "failed");
    assert!(!lit(&mut host));
}

#[test]
fn a_computer_starts_when_the_board_switches_it_on_not_when_the_step_ends() {
    if !spike() {
        return;
    }
    // A square wave on the reset pin: low for a millisecond, then high.
    let boot = |durations: &[&str]| {
        let mut host = board("firmware/blink.elf");
        ok(
            &mut host,
            json!({"cmd": "clock", "target": "CPU1.RST", "period": "2ms"}),
        );
        for duration in durations {
            ok(&mut host, json!({"cmd": "step", "duration": duration}));
        }
        let computer = part(&mut host, "CPU1");
        (
            computer["state"]["since_ps"].clone(),
            console(&mut host, "CPU1"),
            led_changes(&mut host),
        )
    };
    let whole = boot(&["1500us"]);
    assert_eq!(
        whole.0, 1_000_000_000u64,
        "started as reset was let go, at 1 ms"
    );
    assert!(whole.1.starts_with("blink: LED on GP0"), "{:?}", whole.1);
    assert_eq!(whole, boot(&["1ms", "500us"]));
    assert_eq!(whole, boot(&["300us", "900us", "300us"]));

    // Held in reset again from 2 ms: it stops there, and starts over at 3 ms.
    let again = boot(&["3500us"]);
    assert_eq!(again.0, 3_000_000_000u64);
    assert_eq!(again, boot(&["2500us", "1ms"]));
}

#[test]
fn a_program_that_ends_lets_go_of_its_pins_when_it_ends() {
    if !spike() {
        return;
    }
    // GP0 high for 300 us, then the program is over.
    let pulse = |durations: &[&str]| {
        let mut host = Host::default();
        host.set_dir(Some(PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests"
        ))));
        for request in [
            json!({"cmd": "place", "kind": "power", "vcc": "T+1", "gnd": "T-1"}),
            json!({"cmd": "place", "kind": "computer", "at": "G3", "firmware": {"elf": "firmware/pulse.elf"}}),
            json!({"cmd": "connect", "a": "CPU1.VCC", "b": "T+"}),
            json!({"cmd": "connect", "a": "CPU1.GND", "b": "T-"}),
            json!({"cmd": "watch", "target": "CPU1.GP0", "name": "pin"}),
            json!({"cmd": "watch", "target": "CPU1.VIDEO", "name": "video"}),
        ] {
            ok(&mut host, request);
        }
        for duration in durations {
            ok(&mut host, json!({"cmd": "step", "duration": duration}));
        }
        assert_eq!(status(&mut host, "CPU1"), "halted");
        let trace = ok(&mut host, json!({"cmd": "trace"}));
        (
            trace["probes"][0]["changes"].clone(),
            trace["probes"][1]["changes"].clone(),
        )
    };
    let whole = pulse(&["1ms"]);
    // High from the middle of its first time slice to the end of the slice
    // in which it ended; the picture goes at that moment too.
    assert_eq!(
        whole.0,
        json!([[0, "Z"], [2_500_000, "1"], [305_000_000, "Z"]])
    );
    assert_eq!(whole.1, json!([[0, "1"], [305_000_000, "Z"]]));
    // However the time is cut up, and wherever the cuts fall.
    let pieces = ["100us"; 10];
    assert_eq!(whole, pulse(&pieces));
    assert_eq!(whole, pulse(&["305us", "695us"]));
    assert_eq!(whole, pulse(&["304999999ps", "1ps", "1ms"]));
    assert_eq!(whole, pulse(&["3us", "301us", "2us", "694us"]));
}

#[test]
fn a_machine_has_a_picture_from_the_moment_it_is_there() {
    if !spike() {
        return;
    }
    let mut host = screen_board("firmware/paint.elf");
    // Started, by a settle that moves no time, and not yet run.
    ok(&mut host, json!({"cmd": "settle"}));
    assert_eq!(status(&mut host, "CPU1"), "running");
    assert_eq!(ok(&mut host, json!({"cmd": "state"}))["time_ps"], 0);
    let frame = host
        .frame("SCR1")
        .unwrap()
        .expect("a picture, if a black one");
    assert!(frame.rgba.chunks(4).all(|pixel| pixel == [0, 0, 0, 255]));
    assert_eq!(
        ok(
            &mut host,
            json!({"cmd": "screen", "id": "SCR1", "data": false})
        )["source"],
        "CPU1"
    );
}

#[test]
fn every_start_of_a_computer_has_a_number() {
    if !spike() {
        return;
    }
    let mut host = board("firmware/hello.elf");
    let boot = |host: &mut Host| {
        let state = part(host, "CPU1")["state"]["boot"].clone();
        assert_eq!(
            ok(host, json!({"cmd": "console", "id": "CPU1"}))["boot"],
            state
        );
        state
    };
    assert_eq!(boot(&mut host), Json::Null);
    ok(&mut host, json!({"cmd": "step", "duration": "1ms"}));
    assert_eq!(boot(&mut host), 1);
    // Started again at the very same time zero: another start all the same.
    ok(&mut host, json!({"cmd": "reset"}));
    assert_eq!(boot(&mut host), Json::Null);
    ok(&mut host, json!({"cmd": "step", "duration": "1ms"}));
    assert_eq!(boot(&mut host), 2);
    assert_eq!(part(&mut host, "CPU1")["state"]["since_ps"], 0);
    ok(
        &mut host,
        json!({"cmd": "flash", "id": "CPU1", "elf": "firmware/hello.elf"}),
    );
    ok(&mut host, json!({"cmd": "step", "duration": "1ms"}));
    assert_eq!(boot(&mut host), 3);
}

#[test]
fn firmware_that_does_not_fit_is_refused_and_firmware_found_later_is_started() {
    let dir = std::env::temp_dir().join(format!("highball-test-fit-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let sized = |name: &str, bytes: u64| {
        // A file of that length with nothing in it: no room is taken.
        std::fs::File::create(dir.join(name))
            .unwrap()
            .set_len(bytes)
            .unwrap();
        dir.join(name).to_str().unwrap().to_string()
    };
    let mut host = board("");
    let message = |host: &mut Host, firmware: Json| {
        let mut request = firmware;
        request["cmd"] = json!("flash");
        request["id"] = json!("CPU1");
        ok(host, request);
        ok(host, json!({"cmd": "step", "duration": "1ms"}));
        let computer = part(host, "CPU1");
        assert_eq!(computer["state"]["status"], "failed");
        computer["state"]["message"].as_str().unwrap().to_string()
    };
    let elf = examples()
        .join("firmware/hello.elf")
        .to_str()
        .unwrap()
        .to_string();
    let (small, big, huge) = (
        sized("small", 4096),
        sized("big", 300 << 20),
        sized("huge", 3 << 30),
    );
    let said = message(
        &mut host,
        json!({"elf": elf, "kernel": small, "initrd": big}),
    );
    assert!(
        said.starts_with(
            "the initial file system is 300.0 MiB, more than fits in the computer's 256 MiB"
        ),
        "{said}"
    );
    assert!(said.ends_with(&format!("{big:?}")), "{said}");
    // A disk image named by mistake: an answer, not a crash.
    let said = message(
        &mut host,
        json!({"elf": elf, "kernel": small, "initrd": huge}),
    );
    assert!(said.contains("3072.0 MiB"), "{said}");
    let said = message(&mut host, json!({"elf": elf, "kernel": big}));
    assert!(said.starts_with("the kernel is 300.0 MiB"), "{said}");
    let said = message(&mut host, json!({"elf": elf, "kernel": sized("empty", 0)}));
    assert!(said.starts_with("the kernel is an empty file"), "{said}");
    std::fs::remove_dir_all(&dir).unwrap();

    // Not found where the project was thought to live; told where it does
    // live, the computer tries again by itself.
    let mut host = board("");
    host.set_dir(None);
    let said = message(&mut host, json!({"elf": "firmware/hello.elf"}));
    assert!(said.contains("was not found"), "{said}");
    ok(&mut host, json!({"cmd": "dir", "path": examples()}));
    assert_eq!(status(&mut host, "CPU1"), "ready");
    if spike() {
        ok(&mut host, json!({"cmd": "step", "duration": "1ms"}));
        assert_eq!(status(&mut host, "CPU1"), "halted");
    }
}

#[test]
fn a_project_saved_somewhere_else_names_its_firmware_from_there() {
    let firmware = |saved: &Json| saved["project"]["parts"][1]["firmware"].clone();
    let examples = examples().canonicalize().unwrap();
    let save = |host: &mut Host, dir: &Path| ok(host, json!({"cmd": "save", "dir": dir}));
    let mut host = board("firmware/blink.elf");
    ok(
        &mut host,
        json!({"cmd": "flash", "id": "CPU1", "elf": "firmware/blink.elf", "kernel": "firmware/hello.elf", "initrd": "no/such.cpio", "bootargs": "quiet"}),
    );

    // Where it lives, and with no place given: as it is.
    let as_it_is = json!({"elf": "firmware/blink.elf", "kernel": "firmware/hello.elf", "initrd": "no/such.cpio", "bootargs": "quiet"});
    assert_eq!(firmware(&ok(&mut host, json!({"cmd": "save"}))), as_it_is);
    assert_eq!(firmware(&save(&mut host, &examples)), as_it_is);
    assert_eq!(
        firmware(&save(&mut host, &examples.join("firmware").join(".."))),
        as_it_is
    );

    // One directory up, one down, and somewhere else altogether: the files
    // that are there are named from the new place. One that is not there
    // is found some other way, if at all, and keeps its name.
    let up = save(&mut host, examples.parent().unwrap());
    assert_eq!(firmware(&up)["elf"], "examples/firmware/blink.elf");
    assert_eq!(firmware(&up)["kernel"], "examples/firmware/hello.elf");
    assert_eq!(firmware(&up)["initrd"], "no/such.cpio");
    assert_eq!(firmware(&up)["bootargs"], "quiet");
    assert!(
        up["text"]
            .as_str()
            .unwrap()
            .contains("\"elf\": \"examples/firmware/blink.elf\"")
    );
    assert_eq!(
        firmware(&save(&mut host, &examples.join("firmware")))["elf"],
        "blink.elf"
    );
    let elsewhere = std::env::temp_dir().canonicalize().unwrap();
    let named = firmware(&save(&mut host, &elsewhere))["elf"]
        .as_str()
        .unwrap()
        .to_string();
    // (Up and over, or straight down: the repository may be anywhere.)
    assert!(
        Path::new(&named).is_relative() && named.ends_with("examples/firmware/blink.elf"),
        "{named}"
    );
    assert_eq!(
        elsewhere.join(&named).canonicalize().unwrap(),
        examples.join("firmware/blink.elf")
    );

    // None of which has changed the project, or where it lives.
    assert_eq!(firmware(&ok(&mut host, json!({"cmd": "save"}))), as_it_is);
    assert_eq!(part(&mut host, "CPU1")["firmware"], as_it_is);
    assert_eq!(ok(&mut host, json!({"cmd": "state"}))["can_undo"], true);
    ok(
        &mut host,
        json!({"cmd": "flash", "id": "CPU1", "elf": "firmware/hello.elf"}),
    );
    if spike() {
        ok(&mut host, json!({"cmd": "step", "duration": "1ms"}));
        assert_eq!(status(&mut host, "CPU1"), "halted");
    }

    // A project that lives nowhere lives where it is first saved.
    let mut host = board("");
    host.set_dir(None);
    ok(
        &mut host,
        json!({"cmd": "flash", "id": "CPU1", "elf": "firmware/hello.elf"}),
    );
    assert_eq!(
        firmware(&save(&mut host, &examples))["elf"],
        "firmware/hello.elf"
    );
    assert_eq!(
        firmware(&save(&mut host, examples.parent().unwrap()))["elf"],
        "examples/firmware/hello.elf"
    );
    // A name from the root is one from anywhere.
    let whole = examples.join("firmware/hello.elf");
    ok(
        &mut host,
        json!({"cmd": "flash", "id": "CPU1", "elf": whole}),
    );
    assert_eq!(
        firmware(&save(&mut host, &elsewhere))["elf"],
        whole.to_str().unwrap()
    );
    let refused = host
        .execute(json!({"cmd": "save", "where": "x"}))
        .unwrap_err();
    assert_eq!(refused.code, "bad_request");
}

#[test]
fn a_computer_that_cannot_start_says_why() {
    let mut host = board("");
    assert_eq!(status(&mut host, "CPU1"), "blank");
    ok(&mut host, json!({"cmd": "step", "duration": "1ms"}));
    assert_eq!(status(&mut host, "CPU1"), "blank");
    let codes = |host: &mut Host| -> Vec<String> {
        let found = ok(host, json!({"cmd": "diagnostics"}));
        found
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["code"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(codes(&mut host), ["no_firmware"]);

    ok(
        &mut host,
        json!({"cmd": "flash", "id": "CPU1", "elf": "firmware/no-such.elf"}),
    );
    ok(&mut host, json!({"cmd": "step", "duration": "1ms"}));
    let computer = part(&mut host, "CPU1");
    assert_eq!(computer["state"]["status"], "failed");
    let message = computer["state"]["message"].as_str().unwrap();
    assert!(
        message.contains("\"firmware/no-such.elf\" was not found"),
        "{message}"
    );
    assert_eq!(codes(&mut host), ["emulator_failed"]);
    // The rest of the board is none the worse for it.
    assert_eq!(
        ok(&mut host, json!({"cmd": "state"}))["time_ps"],
        2_000_000_000u64
    );

    assert_eq!(
        host.execute(json!({"cmd": "console", "id": "LED1"}))
            .unwrap_err()
            .code,
        "bad_target"
    );
    assert_eq!(
        host.execute(json!({"cmd": "console", "id": "CPU7"}))
            .unwrap_err()
            .code,
        "unknown_part"
    );
    assert_eq!(
        host.execute(json!({"cmd": "screen", "id": "R1"}))
            .unwrap_err()
            .code,
        "bad_target"
    );
    assert_eq!(
        host.execute(json!({"cmd": "console"})).unwrap_err().code,
        "bad_request"
    );
    let help = ok(&mut host, json!({"cmd": "help"}));
    assert!(help["commands"]["console"].is_string() && help["commands"]["screen"].is_string());
}

#[test]
fn a_board_without_a_computer_is_just_the_session() {
    let mut host = Host::default();
    let mut session = highball_core::Session::default();
    for request in [
        json!({"cmd": "place", "kind": "power", "vcc": "T+1", "gnd": "T-1"}),
        json!({"cmd": "place", "kind": "74HC04", "at": "F5"}),
        json!({"cmd": "connect", "a": "U1.VCC", "b": "T+"}),
        json!({"cmd": "connect", "a": "U1.GND", "b": "T-"}),
        json!({"cmd": "clock", "target": "U1.1", "freq": "1MHz"}),
        json!({"cmd": "step", "duration": "3us"}),
        json!({"cmd": "settle"}),
        json!({"cmd": "state"}),
        json!({"cmd": "diagnostics"}),
    ] {
        assert_eq!(
            host.execute(request.clone()).unwrap(),
            session.execute(request).unwrap()
        );
    }
}

// ---------------------------------------------------------- Raspberry Pi

/// Whether there is a QEMU to run a Raspberry Pi in. That there is none is
/// a reason to skip a test; that there is one and it cannot be used is not.
fn qemu() -> bool {
    match highball_cosim::qemu::Qemu::locate() {
        Ok(_) => true,
        Err(e) if e.code == "no_emulator" && std::env::var_os("HIGHBALL_QEMU").is_none() => {
            eprintln!("skipped, there being no QEMU to run it: {}", e.message);
            false
        }
        Err(e) => panic!("there is a QEMU, and it cannot be used: {}", e.message),
    }
}

/// A Raspberry Pi with an LED on GPIO17 and a switch from GPIO27 to ground,
/// its firmware named from the repository's top.
fn pi_board(elf: &str) -> Host {
    let mut host = Host::default();
    host.set_dir(Some(PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../.."
    ))));
    for request in [
        json!({"cmd": "place", "kind": "raspberry_pi", "at": "G5", "firmware": {"elf": elf}}),
        json!({"cmd": "place", "kind": "resistor", "a": "J10", "b": "J27", "ohms": 330}),
        json!({"cmd": "place", "kind": "led", "anode": "I27", "cathode": "I29"}),
        json!({"cmd": "place", "kind": "wire", "from": "J29", "to": "J9"}),
        json!({"cmd": "place", "kind": "wire", "from": "I11", "to": "A27"}),
        json!({"cmd": "place", "kind": "switch", "id": "SW1", "a": "B27", "b": "B29"}),
        json!({"cmd": "place", "kind": "wire", "from": "A29", "to": "A11"}),
        json!({"cmd": "watch", "target": "PI1.GPIO17", "name": "led"}),
    ] {
        ok(&mut host, request);
    }
    host
}

fn led_trace(host: &mut Host) -> Json {
    ok(host, json!({"cmd": "trace"}))["probes"][0]["changes"].clone()
}

#[test]
fn a_raspberry_pi_blinks_an_led_by_its_own_clock() {
    if !qemu() {
        return;
    }
    let mut host = pi_board("examples/firmware/pi/blink.elf");
    assert_eq!(status(&mut host, "PI1"), "ready");
    ok(&mut host, json!({"cmd": "step", "duration": "600ms"}));
    assert_eq!(status(&mut host, "PI1"), "running");
    assert_eq!(
        console(&mut host, "PI1"),
        "blink: LED on GPIO17, button to ground on GPIO27\r\nslow\r\n"
    );
    // Pulled down as a Pi's GPIO17 starts out; an output from the moment
    // the program says so, and then on and off a quarter of a second each.
    let changes = led_trace(&mut host);
    let changes = changes.as_array().unwrap();
    let levels: Vec<&str> = changes.iter().map(|c| c[1].as_str().unwrap()).collect();
    assert_eq!(levels, ["L", "0", "1", "0", "1"]);
    let times: Vec<u64> = changes.iter().map(|c| c[0].as_u64().unwrap()).collect();
    for (a, b) in times[2..].iter().zip(&times[3..]) {
        assert!((b - a).abs_diff(250_000_000_000) < 200_000, "{times:?}");
    }
    // It has a display, with nothing on it.
    let frame = host.frame("PI1").unwrap().expect("a picture");
    assert_eq!(
        (frame.width, frame.height, frame.source.as_str()),
        (640, 480, "PI1")
    );
    // And what is on the board is what it does: the switch makes it fast.
    ok(
        &mut host,
        json!({"cmd": "set_switch", "id": "SW1", "closed": true}),
    );
    ok(&mut host, json!({"cmd": "step", "duration": "450ms"}));
    assert!(console(&mut host, "PI1").ends_with("fast\r\n"));
}

#[test]
fn a_raspberry_pi_is_the_same_every_time_however_time_is_cut() {
    if !qemu() {
        return;
    }
    let run = |steps: &[&str]| {
        let mut host = pi_board("tests/firmware/pi/pulse.elf");
        for step in steps {
            ok(&mut host, json!({"cmd": "step", "duration": step}));
        }
        let state = part(&mut host, "PI1")["state"].clone();
        (led_trace(&mut host), console(&mut host, "PI1"), state)
    };
    let whole = run(&["1ms"]);
    // High for 300 us of its own time, and let go when it switched itself
    // off: the watchdog takes ten of its ticks to do that.
    let changes = whole.0.as_array().unwrap();
    assert_eq!(changes.len(), 4, "{changes:?}");
    assert_eq!(changes[2][1], "1");
    assert_eq!(changes[3][1], "Z", "its pins go when it does");
    let high = changes[3][0].as_u64().unwrap() - changes[2][0].as_u64().unwrap();
    assert!((300_000_000..460_000_000).contains(&high), "{high} ps");
    assert_eq!(whole.1, "pulse\r\n");
    assert_eq!(whole.2["status"], "halted");
    assert_eq!(whole.2["message"], "it has switched itself off");
    assert_eq!(whole.2["exit_code"], 0);

    assert_eq!(whole, run(&["1ms"]));
    assert_eq!(whole, run(&["100us"; 10]));
    assert_eq!(whole, run(&["3us", "301us", "2us", "694us"]));
    assert_eq!(whole, run(&["299999999ps", "1ps", "700us"]));
}

#[test]
fn a_raspberry_pi_reads_its_pins_at_the_same_moments_however_time_is_cut() {
    if !qemu() {
        return;
    }
    // The switch is closed and opened again at odd moments, and the
    // program's GPIO17 says when it saw each. In between, time is cut one
    // way or another: three stretches, of the same lengths every time.
    let run = |stretches: [&[&str]; 3]| {
        let mut host = pi_board("tests/firmware/pi/follow.elf");
        for (n, steps) in stretches.iter().enumerate() {
            for step in *steps {
                ok(&mut host, json!({"cmd": "step", "duration": step}));
            }
            if n < 2 {
                ok(
                    &mut host,
                    json!({"cmd": "set_switch", "id": "SW1", "closed": n == 0}),
                );
            }
        }
        led_trace(&mut host)
    };
    let whole = run([&["1234567ns"], &["2345678ns"], &["1ms"]]);
    let changes: Vec<(u64, String)> = whole
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c[0].as_u64().unwrap(), c[1].as_str().unwrap().to_string()))
        .collect();
    let levels: Vec<&str> = changes.iter().map(|(_, level)| level.as_str()).collect();
    assert_eq!(levels, ["L", "0", "1", "0", "1"], "{changes:?}");
    // The Pi reads its pins a slice of its time at a stretch, 5 us: what
    // the board did at 1.234567 ms it sees from 1.235 ms on, and what the
    // board did at 3.580245 ms from 3.585 ms. (Its own pull-up, likewise:
    // switched on in its first few instructions, read from 5 us.)
    let slice = 5_000_000;
    for (seen, done) in [
        (changes[2].0, 40_000),
        (changes[3].0, 1_234_567_000),
        (changes[4].0, 3_580_245_000),
    ] {
        let from = u64::div_ceil(done, slice) * slice;
        assert!(
            (from..from + 100_000).contains(&seen),
            "{seen} ps for {done} ps"
        );
    }

    assert_eq!(whole, run([&["1234567ns"], &["2345678ns"], &["1ms"]]));
    assert_eq!(
        whole,
        run([
            &["1ms", "234567ns"],
            &["345678ns", "1us", "1999us"],
            &["500us"; 2]
        ])
    );
    assert_eq!(
        whole,
        run([
            &["1233ns", "1233334ns"],
            &["1ps", "2345677999ps"],
            &["1us"; 1000]
        ])
    );
    assert_eq!(
        whole,
        run([
            &["617283500ps", "617283500ps"],
            &["2ms", "345678ns"],
            &["999999999ps", "1ps"]
        ])
    );
}

#[test]
fn what_is_typed_at_a_raspberry_pi_arrives_at_the_same_moments_however_time_is_cut() {
    if !qemu() {
        return;
    }
    // More than its serial port takes at once: the rest goes in as it is
    // read, on the beat of the Pi's own clock.
    let typed = "The quick brown fox jumps over the lazy dog, twice over and then some.";
    let run = |before: &[&str], after: &[&str]| {
        let mut host = pi_board("tests/firmware/pi/echo.elf");
        for step in before {
            ok(&mut host, json!({"cmd": "step", "duration": step}));
        }
        ok(
            &mut host,
            json!({"cmd": "type", "id": "PI1", "text": typed}),
        );
        for step in after {
            ok(&mut host, json!({"cmd": "step", "duration": step}));
        }
        let state = part(&mut host, "PI1")["state"].clone();
        (
            led_trace(&mut host),
            console(&mut host, "PI1"),
            state["status"].clone(),
        )
    };
    let whole = run(&["1ms"], &["9ms"]);
    assert_eq!(whole.1, format!("echo\r\n{typed}\r\ndone\r\n"));
    assert_eq!(whole.2, "halted");
    // GPIO17 turned over once for every character, each at its moment.
    let turns = whole.0.as_array().unwrap().len();
    assert!(
        turns >= typed.len(),
        "{turns} changes for {} characters",
        typed.len()
    );

    assert_eq!(whole, run(&["1ms"], &["9ms"]));
    assert_eq!(whole, run(&["250us"; 4], &["10us"; 900]));
    assert_eq!(whole, run(&["999us", "1us"], &["37us", "1463us", "7500us"]));
    assert_eq!(whole, run(&["1ms"], &["1ps", "8999999999ps"]));
}

#[test]
fn a_raspberry_pi_that_restarts_is_started_again_where_it_stopped() {
    if !qemu() {
        return;
    }
    let mut host = pi_board("tests/firmware/pi/again.elf");
    let boot = |host: &mut Host| part(host, "PI1")["state"]["boot"].clone();
    // Each start takes a little over a millisecond, and says "again".
    ok(&mut host, json!({"cmd": "step", "duration": "1100us"}));
    assert_eq!(
        (boot(&mut host), console(&mut host, "PI1").as_str()),
        (json!(1), "again\r\n")
    );
    ok(&mut host, json!({"cmd": "step", "duration": "600us"}));
    assert_eq!(boot(&mut host), 2);
    assert_eq!(status(&mut host, "PI1"), "running");
    // Between two starts its pins were let go, and are a new Pi's pins from
    // that moment: pulled down, as GPIO17 is to begin with. High, not, high.
    let levels: Vec<String> = led_trace(&mut host)
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c[1].as_str().unwrap().to_string())
        .collect();
    assert_eq!(&levels[..6], ["L", "0", "1", "L", "0", "1"], "{levels:?}");
    // Until the board says otherwise: then it stays off.
    ok(
        &mut host,
        json!({"cmd": "set_switch", "id": "SW1", "closed": true}),
    );
    ok(&mut host, json!({"cmd": "step", "duration": "5ms"}));
    assert_eq!(status(&mut host, "PI1"), "halted");
    assert!(console(&mut host, "PI1").ends_with("off\r\n"));
    let again = boot(&mut host).as_u64().unwrap();
    ok(&mut host, json!({"cmd": "step", "duration": "5ms"}));
    assert_eq!(boot(&mut host), again, "and is not started a further time");
}

#[test]
fn a_raspberry_pi_that_cannot_start_says_why() {
    // With no QEMU named, and none built: nothing is run, and it says so.
    let mut host = pi_board("examples/firmware/pi/no-such.elf");
    ok(&mut host, json!({"cmd": "step", "duration": "1ms"}));
    let state = part(&mut host, "PI1")["state"].clone();
    assert_eq!(state["status"], "failed");
    assert!(
        state["message"].as_str().unwrap().contains("was not found"),
        "{state}"
    );
    let diagnostics = ok(&mut host, json!({"cmd": "diagnostics"}));
    assert_eq!(diagnostics[0]["code"], "emulator_failed");
    assert!(
        diagnostics[0]["message"]
            .as_str()
            .unwrap()
            .starts_with("PI1 (Raspberry Pi) cannot run:")
    );
    // The board goes on without it, and its supply is there all the same.
    assert_eq!(
        ok(&mut host, json!({"cmd": "read", "target": "PI1.5V"}))["code"],
        "1"
    );
}
