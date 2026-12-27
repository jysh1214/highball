//! Computers that really run: these tests start Spike. Without Spike they
//! say so and pass, so the rest of the suite does not depend on it. Set
//! `HIGHBALL_SPIKE` to the simulator if it is not on the `PATH`.

use std::path::PathBuf;

use highball_cosim::Host;
use highball_cosim::spike::Spike;
use serde_json::{Value as Json, json};

fn examples() -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples"))
}

/// Whether there is a Spike to run the test with.
fn spike() -> bool {
    match Spike::locate() {
        Ok(_) => true,
        Err(e) => {
            eprintln!("skipped, there being no Spike to run it: {}", e.message);
            false
        }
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
