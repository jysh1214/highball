//! Computers that really run: these tests start Spike. Without Spike they
//! say so and pass, so the rest of the suite does not depend on it. Set
//! `HIGHBALL_SPIKE` to the simulator if it is not on the `PATH`.

use std::collections::BTreeSet;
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

/// A directory of a test's own, gone when the test is over, however it ends.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        // Under target/, and not where temporary files go: Spike takes no
        // program with a comma in its path, and there may be one in that.
        let dir =
            Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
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

#[test]
fn a_program_that_ends_with_an_error_is_something_to_warn_of() {
    if !spike() {
        return;
    }
    // This program ends with whatever digit it is sent.
    for (code, severity) in [(0, "info"), (3, "warning")] {
        let mut host = board("../tests/firmware/orders.elf");
        ok(&mut host, json!({"cmd": "step", "duration": "1ms"}));
        type_at(&mut host, &code.to_string());
        ok(&mut host, json!({"cmd": "step", "duration": "2ms"}));
        assert_eq!(part(&mut host, "CPU1")["state"]["exit_code"], code);
        let diagnostics = ok(&mut host, json!({"cmd": "diagnostics"}));
        assert_eq!(diagnostics[0]["code"], "halted");
        assert_eq!(diagnostics[0]["severity"], severity, "ended with {code}");
    }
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
    // (The quickest of three, as other tests run at the same moment.)
    let quickest = (0..3)
        .map(|_| {
            let started = std::time::Instant::now();
            ok(&mut host, json!({"cmd": "step", "duration": "1s"}));
            started.elapsed()
        })
        .min()
        .unwrap();
    assert!(
        quickest.as_secs_f64() < 0.9,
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

#[test]
fn a_program_sees_all_that_the_board_does_during_a_step() {
    if !spike() {
        return;
    }
    // The button is pressed by the board itself: GP1 falls every 100 us.
    let mut host = board("firmware/button.elf");
    ok(
        &mut host,
        json!({"cmd": "clock", "target": "CPU1.GP1", "freq": "10kHz"}),
    );
    ok(&mut host, json!({"cmd": "step", "duration": "3050us"}));
    // The program is ready for it after a millisecond, and changes GP0 at
    // every press from then on. It reads its pins as its next time slice
    // begins, and has answered when that slice ends: 10 us at the most.
    let turns: Vec<u64> = led_changes(&mut host)
        .iter()
        .map(|(time, _)| *time)
        .filter(|time| *time > 1050)
        .collect();
    let presses: Vec<u64> = (11..=30).map(|n| n * 100).collect();
    assert_eq!(turns.len(), presses.len(), "{turns:?}");
    for (turn, press) in turns.into_iter().zip(presses) {
        assert!(
            (press..press + 10).contains(&turn),
            "pressed at {press} us, and answered at {turn} us"
        );
    }
}

#[test]
fn one_computer_sees_what_another_does_within_a_time_slice() {
    if !spike() {
        return;
    }
    // GP0 of the second is the button of the first, which sleeps until it
    // is pressed, and then changes its own GP0. The first is the one that
    // is run first, and must not get ahead of the second.
    let mut host = board("firmware/button.elf");
    for request in [
        json!({"cmd": "place", "kind": "computer", "at": "G18", "firmware": {"elf": "firmware/shell.elf"}}),
        json!({"cmd": "connect", "a": "CPU2.VCC", "b": "T+"}),
        json!({"cmd": "connect", "a": "CPU2.GND", "b": "T-"}),
        json!({"cmd": "connect", "a": "CPU2.GP0", "b": "CPU1.GP1"}),
        json!({"cmd": "watch", "target": "CPU2.GP0", "name": "button"}),
        json!({"cmd": "step", "duration": "2ms"}),
        json!({"cmd": "type", "id": "CPU2", "text": "off 0\ron 0\roff 0\r"}),
        json!({"cmd": "step", "duration": "1ms"}),
    ] {
        ok(&mut host, request);
    }
    let trace = ok(&mut host, json!({"cmd": "trace"}));
    let since_typed = |probe: usize| -> Vec<(u64, &str)> {
        let changes = trace["probes"][probe]["changes"].as_array().unwrap();
        changes
            .iter()
            .map(|change| (change[0].as_u64().unwrap(), change[1].as_str().unwrap()))
            .filter(|(time, _)| *time > 2_000_000_000)
            .collect()
    };
    let (turns, mut presses) = (since_typed(0), since_typed(1));
    presses.retain(|(_, level)| *level == "0");
    assert_eq!((presses.len(), turns.len()), (2, 2), "{trace}");
    for ((press, _), (turn, _)) in presses.iter().zip(&turns) {
        assert!(
            (press + 1..press + 10_000_000).contains(turn),
            "pressed at {press} ps, and answered at {turn} ps"
        );
    }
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
fn a_console_says_where_in_all_that_was_printed_its_text_begins() {
    if !spike() {
        return;
    }
    const MEGABYTE: u64 = 1 << 20;
    // For every `m` it is sent, this program prints a megabyte: lines of
    // eight characters, numbered from the very first on.
    let mut host = board("../tests/firmware/orders.elf");
    ok(&mut host, json!({"cmd": "step", "duration": "1ms"}));
    let read = |host: &mut Host, from: u64| {
        let console = ok(host, json!({"cmd": "console", "id": "CPU1", "from": from}));
        let offset = |end: &str| console[end].as_u64().unwrap();
        let text = console["text"].as_str().unwrap().to_string();
        ((offset("from"), offset("next")), text)
    };
    // Whether a text is what was printed between two offsets.
    let is_from = |text: &str, (from, next): (u64, u64)| {
        let line = |number: u64| format!("{number:07}\n");
        let first = from.div_ceil(8);
        text.len() as u64 == next - from
            && text[(first * 8 - from) as usize..].starts_with(&line(first))
            && text.ends_with(&line(next / 8 - 1))
    };

    // Whoever reads on from where the last reading ended gets it all.
    for n in 0..5 {
        type_at(&mut host, "m");
        ok(&mut host, json!({"cmd": "step", "duration": "4ms"}));
        let (place, text) = read(&mut host, n * MEGABYTE);
        assert_eq!(place, (n * MEGABYTE, (n + 1) * MEGABYTE));
        assert!(is_from(&text, place), "megabyte {n}");
    }
    // Whoever comes late does not, for not all of it is kept, but is told
    // at which offset the text begins.
    let (place, text) = read(&mut host, 0);
    assert!(place.0 > 0, "the beginning is still there");
    assert_eq!(place.1, 5 * MEGABYTE);
    assert!(is_from(&text, place), "{place:?}");
    // How much has been printed does not go down with what is kept of it.
    let state = part(&mut host, "CPU1")["state"].clone();
    assert_eq!(state["console"], 5 * MEGABYTE);
}

#[test]
fn whoever_reads_on_after_a_restart_is_past_the_end_and_can_go_on_from_there() {
    if !spike() {
        return;
    }
    let mut host = board("firmware/shell.elf");
    let read = |host: &mut Host, from: &Json| {
        ok(host, json!({"cmd": "console", "id": "CPU1", "from": from}))
    };
    ok(&mut host, json!({"cmd": "step", "duration": "2ms"}));
    type_at(&mut host, "on 0\r");
    ok(&mut host, json!({"cmd": "step", "duration": "1ms"}));
    let before = read(&mut host, &json!(0));

    // Switched off and on, it has printed less than they have already read.
    for closed in [false, true] {
        ok(
            &mut host,
            json!({"cmd": "set_switch", "id": "SW_PWR", "closed": closed}),
        );
    }
    ok(&mut host, json!({"cmd": "step", "duration": "2ms"}));
    let printed = console(&mut host, "CPU1").len() as u64;
    assert!((1..before["next"].as_u64().unwrap()).contains(&printed));

    // Their offset means nothing in the console of another start. The reply
    // says which start it is from, and its `next` is good to go on from.
    let after = read(&mut host, &before["next"]);
    assert_ne!(after["boot"], before["boot"]);
    assert_eq!(after["next"], printed);
    type_at(&mut host, "on 0\r");
    ok(&mut host, json!({"cmd": "step", "duration": "1ms"}));
    assert_eq!(
        read(&mut host, &after["next"])["text"],
        "on 0\r\nGP0 drives 1\r\n> "
    );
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
fn a_reset_in_the_middle_of_a_step_starts_the_computer_again() {
    if !spike() {
        return;
    }
    // The reset pin is low for the first microsecond, and for one more
    // when two milliseconds have gone by: nobody who looks at the end of
    // the step sees any of that.
    let reset = |firmware: &str| {
        let mut host = board(firmware);
        ok(
            &mut host,
            json!({"cmd": "clock", "target": "CPU1.RST", "period": "2ms", "duty": 0.9995}),
        );
        ok(&mut host, json!({"cmd": "step", "duration": "3500us"}));
        let state = part(&mut host, "CPU1")["state"].clone();
        assert_eq!(state["boot"], 2);
        assert_eq!(state["since_ps"], 2_001_000_000u64);
        host
    };
    // From the beginning: its first words, once, and its LED lit anew.
    let mut host = reset("firmware/blink.elf");
    assert_eq!(
        console(&mut host, "CPU1"),
        "blink: LED on GP0, switch to ground on GP1\nslow\n"
    );
    assert_eq!(part(&mut host, "LED1")["state"]["lit"], true);
    // Likewise one whose program had ended long before. This one raises its
    // pin in the middle of its first time slice, and is over in 305 us.
    let mut host = reset("../tests/firmware/pulse.elf");
    assert_eq!(
        led_trace(&mut host),
        json!([
            [0, "Z"],
            [3_500_000, "1"],
            [306_000_000, "Z"],
            [2_003_500_000u64, "1"],
            [2_306_000_000u64, "Z"]
        ])
    );
}

#[test]
fn a_computer_held_in_reset_is_off_until_it_is_let_go() {
    let mut host = board("firmware/blink.elf");
    ok(
        &mut host,
        json!({"cmd": "place", "kind": "button", "id": "RESET", "a": "A4", "b": "T-5"}),
    );
    assert_eq!(status(&mut host, "CPU1"), "ready");
    ok(&mut host, json!({"cmd": "press", "id": "RESET"}));
    assert_eq!(status(&mut host, "CPU1"), "off");
    // However long that is, nothing is started.
    ok(&mut host, json!({"cmd": "step", "duration": "5ms"}));
    assert_eq!(status(&mut host, "CPU1"), "off");
    assert_eq!(part(&mut host, "CPU1")["state"]["boot"], Json::Null);
    let diagnostics = ok(&mut host, json!({"cmd": "diagnostics"}));
    assert_eq!(diagnostics[0]["code"], "in_reset", "{diagnostics}");
    ok(&mut host, json!({"cmd": "release", "id": "RESET"}));
    assert_eq!(status(&mut host, "CPU1"), "ready");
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
fn the_answer_to_screen_says_whose_picture_it_is_and_how_to_read_it() {
    let mut host = screen_board("firmware/paint.elf");
    let screen = |host: &mut Host, id: &str, data: bool| {
        ok(host, json!({"cmd": "screen", "id": id, "data": data}))
    };
    // The format names the bytes of a pixel in their order: red, green,
    // blue, and one that is 255 throughout, each of eight bits.
    let answer = |id: &str, source: Json, frame: Json| {
        json!({
            "id": id, "source": source, "width": 640, "height": 480,
            "format": "rgba8", "frame": frame, "data": null,
        })
    };
    // Nothing runs yet, so there is no picture, and nobody whose it is.
    for data in [true, false] {
        let nothing = answer("SCR1", Json::Null, Json::Null);
        assert_eq!(screen(&mut host, "SCR1", data), nothing);
    }

    if !spike() {
        return;
    }
    // Started, and yet to draw anything: all of it is black. Three pixels
    // are twelve bytes, and sixteen characters in base64.
    ok(&mut host, json!({"cmd": "settle"}));
    let black = "AAAA/wAAAP8AAAD/".repeat(640 * 480 / 3);
    let frame = screen(&mut host, "SCR1", false)["frame"].clone();
    assert_ne!(frame, Json::Null);
    // The computer has the same picture as the screen that it is wired to.
    for id in ["SCR1", "CPU1"] {
        let mut whole = screen(&mut host, id, true);
        assert!(whole["data"].take() == black, "{id} is not black");
        assert_eq!(whole, answer(id, json!("CPU1"), frame.clone()));
        assert_eq!(screen(&mut host, id, false), whole);
    }
}

#[test]
fn settling_waits_for_what_a_program_has_done_to_its_pins() {
    if !spike() {
        return;
    }
    // The first thing the program does is to raise GP0. One change in a
    // time slice of 5 us shows on the board in the middle of it.
    let mut host = board("../tests/firmware/pulse.elf");
    ok(&mut host, json!({"cmd": "step", "duration": "1us"}));
    assert_eq!(part(&mut host, "LED1")["state"]["lit"], false);
    let settled = ok(&mut host, json!({"cmd": "settle"}));
    assert_eq!(settled["time_ps"], 2_500_000);
    assert_eq!(part(&mut host, "LED1")["state"]["lit"], true);
    // That it goes on running is nothing to wait for.
    let settled = ok(&mut host, json!({"cmd": "settle"}));
    assert_eq!(settled["time_ps"], 2_500_000);
    assert_eq!(status(&mut host, "CPU1"), "running");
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
fn a_file_system_that_does_not_fit_beside_the_kernel_is_refused_by_name() {
    let dir = Scratch::new("both");
    // Either fits in the computer's 256 MiB by itself.
    let sized = |name: &str| {
        let file = std::fs::File::create(dir.0.join(name)).unwrap();
        file.set_len(150 << 20).unwrap();
        dir.0.join(name).to_str().unwrap().to_string()
    };
    let (kernel, initrd) = (sized("kernel"), sized("initrd"));
    let mut host = board("");
    ok(
        &mut host,
        json!({"cmd": "flash", "id": "CPU1", "elf": "firmware/hello.elf", "kernel": kernel, "initrd": initrd}),
    );
    ok(&mut host, json!({"cmd": "step", "duration": "1ms"}));
    let state = part(&mut host, "CPU1")["state"].clone();
    assert_eq!(state["status"], "failed");
    let said = state["message"].as_str().unwrap();
    assert!(
        said.starts_with("the initial file system is 150.0 MiB, which with the kernel is more"),
        "{said}"
    );
    assert!(said.ends_with(&format!("{initrd:?}")), "{said}");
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
fn whatever_becomes_of_a_computer_is_announced() {
    for (mut host, id, there, elf) in [
        (
            board("no-such.elf"),
            "CPU1",
            spike(),
            "examples/firmware/hello.elf",
        ),
        (
            pi_board("no-such.elf"),
            "PI1",
            qemu(),
            "tests/firmware/pi/pulse.elf",
        ),
    ] {
        // Who shows the state to somebody asks this number whether to show
        // it again. Nothing on the board need have moved: it does not when a
        // computer cannot start.
        let mut told = host.changes();
        let mut becomes = |request: Json, expected: &str, diagnosed: Option<(&str, &str)>| {
            ok(&mut host, request);
            let state = part(&mut host, id)["state"].clone();
            assert_eq!(state["status"], expected, "{id}: {state}");
            assert_ne!(host.changes(), told, "{id} {expected}: nobody is told");
            told = host.changes();
            // Its console says the same of it as the state.
            let console = ok(&mut host, json!({"cmd": "console", "id": id}));
            for said in ["status", "message", "boot"] {
                assert_eq!(console[said], state[said], "{id} {expected}: {said}");
            }
            // The diagnostics have an entry for it where that is something
            // to know of, by the table in docs/computers.md.
            let mut found = ok(&mut host, json!({"cmd": "diagnostics"}));
            for entry in found.as_array_mut().unwrap() {
                assert!(entry["message"].take().is_string());
            }
            let entry = diagnosed.map(|(severity, code)| {
                json!({"severity": severity, "code": code, "message": null, "parts": [id]})
            });
            let entries: Vec<Json> = entry.into_iter().collect();
            assert_eq!(found, json!(entries), "{id} {expected}");
        };

        let step = json!({"cmd": "step", "duration": "1ms"});
        let failed = Some(("warning", "emulator_failed"));
        becomes(step.clone(), "failed", failed);
        // Told where the project lives, it may find what it did not find.
        // (It is the repository's top, from where the programs are named.)
        let top = examples().join("..");
        becomes(json!({"cmd": "dir", "path": top}), "ready", None);
        if !there {
            continue;
        }
        becomes(json!({"cmd": "flash", "id": id, "elf": elf}), "ready", None);
        becomes(json!({"cmd": "settle"}), "running", None);
        let halted = Some(("info", "halted"));
        becomes(step.clone(), "halted", halted);
        becomes(json!({"cmd": "reset"}), "ready", None);
        becomes(step, "halted", halted);
        // (A Raspberry Pi has a supply of its own.)
        if id == "CPU1" {
            let off = json!({"cmd": "set_switch", "id": "SW_PWR", "closed": false});
            becomes(off, "off", Some(("warning", "unpowered")));
        }
    }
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

#[test]
fn a_board_whose_computer_does_not_run_keeps_time_as_the_session_does() {
    // The plain session has the computer too, and nothing to run it with;
    // the host has looked for its program and not found it.
    let mut host = Host::default();
    let mut session = highball_core::Session::default();
    let mut both = |request: Json| {
        let ours = host.execute(request.clone());
        match (ours, session.execute(request.clone())) {
            (Ok(ours), Ok(its)) => {
                assert_eq!(ours, its, "{request}");
                Ok(ours["time_ps"].as_u64().unwrap_or_default())
            }
            (Err(ours), Err(its)) => {
                assert_eq!(ours.code, its.code, "{request}");
                Err(ours)
            }
            (ours, its) => panic!("{request}: {ours:?}, and {its:?} of the session"),
        }
    };
    for request in [
        json!({"cmd": "place", "kind": "power", "vcc": "T+1", "gnd": "T-1"}),
        json!({"cmd": "place", "kind": "computer", "at": "G3", "firmware": {"elf": "no-such.elf"}}),
        json!({"cmd": "connect", "a": "CPU1.VCC", "b": "T+"}),
        json!({"cmd": "connect", "a": "CPU1.GND", "b": "T-"}),
        json!({"cmd": "place", "kind": "74HC04", "at": "F20"}),
        json!({"cmd": "connect", "a": "U1.VCC", "b": "T+"}),
        json!({"cmd": "connect", "a": "U1.GND", "b": "T-"}),
        json!({"cmd": "clock", "target": "U1.1", "freq": "100kHz"}),
        json!({"cmd": "watch", "target": "U1.2"}),
    ] {
        both(request).unwrap();
    }

    // The clock has two edges every 10 us, and a gate that answers each.
    let step = json!({"cmd": "step", "duration": "5ms"});
    assert_eq!(both(step).unwrap(), 5_000_000_000);
    // The events of a step are counted from its beginning to its end,
    // however often the host stops on the way to look after its computers.
    let refused = both(json!({"cmd": "step", "duration": "1ms", "max_events": 50})).unwrap_err();
    assert_eq!(refused.code, "event_budget");
    assert!(
        refused.message.contains("after 50 events, short of 6ms"),
        "{refused}"
    );
    // Whoever goes on goes on from there, and by as much as they say.
    let from = both(json!({"cmd": "trace"})).unwrap();
    let step = json!({"cmd": "step", "duration": "1234567ps"});
    assert_eq!(both(step.clone()).unwrap(), from + 1_234_567);
    assert_eq!(both(step).unwrap(), from + 2 * 1_234_567);

    // Once the gates have answered, the board has settled: that the clock
    // will tick again is no output on its way to a new value.
    let settled = both(json!({"cmd": "settle"})).unwrap();
    assert_eq!(both(json!({"cmd": "settle"})).unwrap(), settled);
    // The time that a gate takes is enough for it to settle in, and a
    // picosecond less is not.
    both(json!({"cmd": "drive", "target": "U1.3", "value": 1})).unwrap();
    let delay = both(json!({"cmd": "settle"})).unwrap() - settled;
    assert!(delay > 0);
    both(json!({"cmd": "drive", "target": "U1.3", "value": 0})).unwrap();
    let within = |picoseconds: u64| json!({"cmd": "settle", "max": format!("{picoseconds}ps")});
    assert_eq!(both(within(delay)).unwrap(), settled + 2 * delay);
    // And in all that time the board has done the same on either side.
    both(json!({"cmd": "trace"})).unwrap();
    both(json!({"cmd": "drive", "target": "U1.3", "value": 1})).unwrap();
    assert_eq!(both(within(delay - 1)).unwrap_err().code, "not_settled");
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
fn a_raspberry_pi_draws_the_same_random_numbers_every_time() {
    if !qemu() {
        return;
    }
    let draw = || {
        let mut host = pi_board("tests/firmware/pi/random.elf");
        ok(&mut host, json!({"cmd": "step", "duration": "1ms"}));
        console(&mut host, "PI1")
    };
    let drawn = draw();
    let numbers: BTreeSet<&str> = drawn.lines().collect();
    assert_eq!(numbers.len(), 4, "no two of them alike: {drawn:?}");
    assert_eq!(draw(), drawn);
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
fn what_is_typed_at_a_raspberry_pi_before_the_rest_has_arrived_comes_after_it() {
    if !qemu() {
        return;
    }
    let mut host = pi_board("tests/firmware/pi/echo.elf");
    ok(&mut host, json!({"cmd": "step", "duration": "1ms"}));
    for (typed, time) in [
        // A key at a time, while the clock stands still.
        (vec!["o", "n", "e", ",", " "], "1ms"),
        // More than the serial port takes at once, and then the end while
        // some of that is still on its way.
        (vec!["two and a good deal more than sixteen, "], "100us"),
        (vec!["three."], "1ms"),
    ] {
        for text in typed {
            ok(&mut host, json!({"cmd": "type", "id": "PI1", "text": text}));
        }
        ok(&mut host, json!({"cmd": "step", "duration": time}));
    }
    assert_eq!(
        console(&mut host, "PI1"),
        "echo\r\none, two and a good deal more than sixteen, three.\r\ndone\r\n"
    );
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

#[test]
fn a_raspberry_pi_is_not_started_without_one_of_its_files() {
    // It need not have a card, or a file system; but what the project
    // names has to be there.
    let (there, gone) = ("tests/firmware/pi/pulse.elf", "no/such.img");
    for firmware in [
        json!({"elf": there, "sd": gone}),
        json!({"kernel": gone, "dtb": there}),
        json!({"kernel": there, "dtb": gone}),
        json!({"kernel": there, "dtb": there, "initrd": gone}),
        json!({"kernel": there, "dtb": there, "sd": gone}),
    ] {
        let mut host = pi_board("");
        ok(
            &mut host,
            json!({"cmd": "update", "id": "PI1", "firmware": firmware}),
        );
        ok(&mut host, json!({"cmd": "step", "duration": "1ms"}));
        let state = part(&mut host, "PI1")["state"].clone();
        assert_eq!(state["status"], "failed", "{firmware}");
        let message = state["message"].as_str().unwrap();
        assert!(
            message.contains("\"no/such.img\" was not found"),
            "{firmware}: {message}"
        );
    }
}

#[test]
fn a_raspberry_pi_saved_somewhere_else_names_all_of_its_files_from_there() {
    let dir = Scratch::new("files");
    let copy = dir.0.join("copy");
    std::fs::create_dir(&copy).unwrap();
    for name in ["Image", "pi4.dtb", "rootfs.cpio", "card.img"] {
        std::fs::write(dir.0.join(name), "").unwrap();
    }
    let mut host = Host::default();
    host.set_dir(Some(dir.0.clone()));
    let files =
        json!({"kernel": "Image", "dtb": "pi4.dtb", "initrd": "rootfs.cpio", "sd": "card.img"});
    ok(
        &mut host,
        json!({"cmd": "place", "kind": "raspberry_pi", "at": "G5", "firmware": files}),
    );
    let saved = ok(&mut host, json!({"cmd": "save", "dir": copy}));
    assert_eq!(
        saved["project"]["parts"][0]["firmware"],
        json!({"kernel": "../Image", "dtb": "../pi4.dtb", "initrd": "../rootfs.cpio", "sd": "../card.img"})
    );
}

#[test]
fn a_raspberry_pi_that_is_wiped_lets_go_of_its_pins() {
    if !qemu() {
        return;
    }
    // Its program holds GPIO17 high for the first 300 us.
    let mut host = pi_board("tests/firmware/pi/pulse.elf");
    ok(&mut host, json!({"cmd": "step", "duration": "200us"}));
    assert_eq!(part(&mut host, "LED1")["state"]["lit"], true);
    ok(&mut host, json!({"cmd": "flash", "id": "PI1"}));
    assert_eq!(status(&mut host, "PI1"), "blank");
    assert_eq!(part(&mut host, "LED1")["state"]["lit"], false);
    assert_eq!(
        ok(&mut host, json!({"cmd": "read", "target": "PI1.GPIO17"}))["level"],
        "Z"
    );
}

#[test]
fn a_console_read_piece_by_piece_has_every_character_whole() {
    if !qemu() {
        return;
    }
    // One byte and then two to a character: the sixteen that the serial
    // port takes every tenth of a millisecond end in the middle of one.
    let typed = format!("a{}.", "\u{e9}".repeat(20));
    let mut host = pi_board("tests/firmware/pi/echo.elf");
    ok(&mut host, json!({"cmd": "step", "duration": "1ms"}));
    let reply = ok(
        &mut host,
        json!({"cmd": "type", "id": "PI1", "text": typed}),
    );
    assert_eq!(reply, json!({"id": "PI1", "bytes": 1 + 2 * 20 + 1}));

    let (mut text, mut next, mut cut) = (String::new(), json!(0), false);
    for _ in 0..10 {
        ok(&mut host, json!({"cmd": "step", "duration": "100us"}));
        let piece = ok(
            &mut host,
            json!({"cmd": "console", "id": "PI1", "from": next}),
        );
        text += piece["text"].as_str().unwrap();
        next = piece["next"].clone();
        // Half a character has been printed, and waits for its other half.
        cut |= next != part(&mut host, "PI1")["state"]["console"];
    }
    assert_eq!(text, format!("echo\r\n{typed}\r\ndone\r\n"));
    assert!(cut, "no reading ended within a character");
}

#[test]
fn a_raspberry_pis_kernel_gets_what_a_pis_firmware_would_have_told_it() {
    if !qemu() {
        return;
    }
    let dir = Scratch::new("tree");
    let dtb = dir.0.join("some.dtb");
    // Any device tree will do, such as the one of the computer module: once
    // as it is, and once with the changes made, so that none are left to do.
    let plain = highball_cosim::machine::device_tree("", None, (640, 480));
    let changed = highball_cosim::qemu::as_firmware_would(&plain);
    let changed = changed.unwrap().expect("something to do");
    for tree in [plain, changed] {
        std::fs::write(&dtb, &tree).unwrap();
        let mut host = pi_board("");
        ok(
            &mut host,
            json!({
                "cmd": "flash", "id": "PI1", "kernel": "tests/firmware/pi/tree.img", "dtb": dtb,
                "bootargs": "console=serial0,115200 root=/dev/mmcblk0p2",
            }),
        );
        ok(&mut host, json!({"cmd": "step", "duration": "10ms"}));
        assert_eq!(status(&mut host, "PI1"), "halted");
        // The kernel prints its tree, a line for each property.
        let printed = console(&mut host, "PI1");
        let property = |name: &str| {
            let mut lines = printed.lines();
            lines.find_map(|line| line.strip_prefix(name)?.strip_prefix('='))
        };
        let digits = |text: &str| -> String {
            let bytes = text.bytes().chain([0]);
            bytes.map(|byte| format!("{byte:02x}")).collect()
        };
        // Which board it is on: a Pi 4 Model B, revision 1.5, with 2 GiB.
        assert_eq!(property("/system:linux,revision"), Some("00b03115"));
        // And its command line, with the serial port by the kernel's name
        // for it, and the one processor that there is.
        let bootargs = "console=ttyAMA0,115200 root=/dev/mmcblk0p2 maxcpus=1";
        assert_eq!(
            property("/chosen:bootargs"),
            Some(digits(bootargs).as_str())
        );
        // The file itself is only read.
        assert!(std::fs::read(&dtb).unwrap() == tree, "the file is changed");
    }
}

#[test]
fn what_a_raspberry_pi_writes_to_its_card_is_gone_when_the_pi_is() {
    if !qemu() {
        return;
    }
    // QEMU keeps what is written in a file of its own. It makes that in
    // /var/tmp, unless TMPDIR names another place than /tmp.
    let in_var_tmp = std::env::temp_dir() == Path::new("/tmp");
    // SAFETY: the path is a string that ends with a zero.
    if in_var_tmp && unsafe { libc::access(c"/var/tmp".as_ptr(), libc::W_OK) } != 0 {
        eprintln!("skipped, there being no /var/tmp for QEMU to write to");
        return;
    }
    let dir = Scratch::new("card");
    // Any name will do, one with a comma in it too, though that is where
    // QEMU takes its options apart.
    let image = dir.0.join("card, 1 MiB.img");
    let mut card = b"as it came".to_vec();
    card.resize(1 << 20, 0);
    std::fs::write(&image, &card).unwrap();

    // The program prints what the card begins with, writes over it, and
    // prints it again. It finds the same card the next time.
    let mut host = pi_board("");
    for _ in 0..2 {
        ok(
            &mut host,
            json!({"cmd": "flash", "id": "PI1", "elf": "tests/firmware/pi/card.elf", "sd": image}),
        );
        ok(&mut host, json!({"cmd": "step", "duration": "2ms"}));
        let state = part(&mut host, "PI1")["state"].clone();
        assert_eq!(state["status"], "halted", "{state}");
        assert_eq!(
            console(&mut host, "PI1"),
            "as it came\r\nthe Pi was here\r\n"
        );
    }
    assert!(
        std::fs::read(&image).unwrap() == card,
        "the file is changed"
    );
}

/// A computer of either kind, as far as there is something here to run it
/// in, blinking its LED: the board it is on, its id, and the process that
/// runs it.
fn running_computers(test: &str) -> Vec<(Host, &'static str, libc::pid_t)> {
    let dir = Scratch::new(test);
    let mut running = Vec::new();
    for (there, mut host, id, firmware) in [
        (spike(), board(""), "CPU1", "firmware/blink.elf"),
        (qemu(), pi_board(""), "PI1", "firmware/pi/blink.elf"),
    ] {
        if !there {
            continue;
        }
        // Its process is known by the program, a file of this test's own.
        let program = dir.0.canonicalize().unwrap().join(format!("{id}.elf"));
        std::fs::copy(examples().join(firmware), &program).unwrap();
        ok(&mut host, json!({"cmd": "flash", "id": id, "elf": program}));
        ok(&mut host, json!({"cmd": "step", "duration": "2ms"}));
        assert_eq!(status(&mut host, id), "running");
        let process = std::fs::read_dir("/proc")
            .unwrap()
            .flatten()
            .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
            .find(|process: &libc::pid_t| {
                let command = std::fs::read(format!("/proc/{process}/cmdline"));
                command.is_ok_and(|command| {
                    command
                        .split(|&byte| byte == 0)
                        .any(|word| word == program.as_os_str().as_encoded_bytes())
                })
            });
        running.push((host, id, process.expect("a process that runs it")));
    }
    running
}

#[test]
fn a_computer_whose_simulator_is_stopped_did_not_end_by_itself() {
    for (mut host, id, process) in running_computers("stopped") {
        // As the system does with a program when memory runs out.
        // SAFETY: a signal to a process that this test has started.
        assert_eq!(unsafe { libc::kill(process, libc::SIGKILL) }, 0);
        ok(&mut host, json!({"cmd": "step", "duration": "1ms"}));
        let state = part(&mut host, id)["state"].clone();
        assert_eq!(state["status"], "halted");
        assert_eq!(state["exit_code"], Json::Null);
        // That is all there is to say: the simulator had no complaint.
        assert_eq!(state["message"], "the simulator running it was stopped");
        // Nobody is left to drive its pins, one of which lit the LED.
        assert_eq!(part(&mut host, "LED1")["state"]["lit"], false);
        let diagnostics = ok(&mut host, json!({"cmd": "diagnostics"}));
        assert_eq!(diagnostics[0]["code"], "halted");
        assert_eq!(diagnostics[0]["severity"], "warning");
    }
}

#[test]
fn a_ctrl_c_at_the_terminal_is_not_for_the_simulators() {
    // A terminal sends it to every process in the group in front, which is
    // the one that highball itself is in.
    for (_host, id, process) in running_computers("group") {
        // SAFETY: these only look up numbers.
        let (theirs, ours) = unsafe { (libc::getpgid(process), libc::getpgid(0)) };
        assert!(theirs > 0 && theirs != ours, "{id}: {theirs} and {ours}");
    }
}

#[test]
fn a_computer_that_is_taken_off_the_board_leaves_no_process_behind() {
    for (mut host, id, process) in running_computers("removed") {
        ok(&mut host, json!({"cmd": "remove", "id": id}));
        // Not even one that has ended and waits to be asked how.
        let there = Path::new("/proc").join(process.to_string()).exists();
        assert!(!there, "{id} was run by process {process}");
    }
}

/// The directory with the files of the computer that a process runs.
fn files_of(process: libc::pid_t) -> PathBuf {
    // What it prints is one of them. A test deletes there, so it has to be
    // certain that this is a directory made for one of our computers.
    let console = std::fs::read_link(format!("/proc/{process}/fd/1")).unwrap();
    let files = console.parent().unwrap();
    let ours = format!("highball-{}-", std::process::id());
    let name = files.file_name().unwrap().to_str().unwrap();
    assert!(name.starts_with(&ours), "{files:?}");
    files.to_path_buf()
}

#[test]
fn a_computer_whose_files_are_cleared_away_runs_on() {
    // They are in a directory that goes when the user logs out, which a
    // server that is left running outlives.
    for (mut host, id, process) in running_computers("cleared") {
        std::fs::remove_dir_all(files_of(process)).unwrap();
        // The picture may have gone with them. Then there is none to be
        // had, which is no error.
        ok(&mut host, json!({"cmd": "screen", "id": id}));
        ok(&mut host, json!({"cmd": "step", "duration": "1ms"}));
        assert_eq!(status(&mut host, id), "running");
    }
}

#[test]
fn a_picture_that_cannot_be_read_is_not_said_to_be_missing() {
    for (mut host, id, process) in running_computers("unreadable") {
        // A Raspberry Pi's is not kept in a file, but written to one when
        // somebody asks for it.
        if id != "CPU1" {
            continue;
        }
        // Nobody can read a directory as if it were a file.
        let picture = files_of(process).join("screen");
        std::fs::remove_file(&picture).unwrap();
        std::fs::create_dir(&picture).unwrap();
        // There is a picture, so to say that there is none would be wrong.
        // (To have it all the same, from a file held open, would not.)
        match host.execute(json!({"cmd": "screen", "id": id, "data": false})) {
            Ok(reply) => assert_ne!(reply["frame"], Json::Null, "{reply}"),
            Err(e) => assert_eq!(e.code, "emulator_failed"),
        }
    }
}

/// A board with a computer module and one with a Raspberry Pi, as far as
/// there is something here to run them in, each flashed with its own of these
/// programs; and the computer's id.
fn either(module: &str, pi: &str) -> Vec<(Host, &'static str)> {
    let mut boards = Vec::new();
    if spike() {
        boards.push((board(module), "CPU1"));
    }
    if qemu() {
        boards.push((pi_board(pi), "PI1"));
    }
    boards
}

#[test]
fn a_computer_does_the_same_however_late_it_is_started() {
    // The board has been there for a while when the computer is flashed. Its
    // program answers the switch with the LED: at the moments that it would
    // from the outset, and so much later.
    let run = |late: u64| {
        let mut seen = Vec::new();
        for (mut host, id) in either("", "") {
            let elf = match id {
                "CPU1" => "firmware/button.elf",
                _ => "tests/firmware/pi/follow.elf",
            };
            for request in [
                json!({"cmd": "step", "duration": format!("{late}ps")}),
                json!({"cmd": "flash", "id": id, "elf": elf}),
                json!({"cmd": "step", "duration": "1234567ns"}),
                json!({"cmd": "set_switch", "id": "SW1", "closed": true}),
                json!({"cmd": "step", "duration": "1ms"}),
            ] {
                ok(&mut host, request);
            }
            let mut state = part(&mut host, id)["state"].clone();
            assert_eq!(state["since_ps"].take(), late);
            let changes: Vec<(u64, Json)> = led_trace(&mut host)
                .as_array()
                .unwrap()
                .iter()
                .map(|change| (change[0].as_u64().unwrap(), change[1].clone()))
                .filter(|(time, _)| *time > late)
                .map(|(time, level)| (time - late, level))
                .collect();
            let answered = changes.iter().any(|(time, _)| *time > 1_234_567_000);
            assert!(answered, "{id} takes no notice of its switch");
            seen.push((id, changes, console(&mut host, id), state));
        }
        seen
    };
    assert_eq!(run(7_654_321_000), run(0));
}

#[test]
fn a_computer_is_not_disturbed_by_what_is_done_around_it() {
    let toml = std::fs::read_to_string(examples().join("hex_display/hex7seg.toml")).unwrap();
    let around = [
        json!({"cmd": "place", "kind": "button", "id": "B9", "a": "A25", "b": "A28"}),
        json!({"cmd": "press", "id": "B9"}),
        json!({"cmd": "update", "id": "B9", "b": "A30"}),
        json!({"cmd": "connect", "a": "A26", "b": "A28"}),
        json!({"cmd": "remove", "id": "B9"}),
        json!({"cmd": "undo"}),
        json!({"cmd": "redo"}),
        json!({"cmd": "define_chip", "toml": toml}),
        json!({"cmd": "drive", "target": "A28", "value": 1}),
        json!({"cmd": "clock", "target": "A30", "freq": "1kHz"}),
        json!({"cmd": "watch", "target": "A30"}),
        json!({"cmd": "unwatch", "name": "A30"}),
        json!({"cmd": "save", "dir": std::env::temp_dir()}),
        json!({"cmd": "dir", "path": examples()}),
        json!({"cmd": "dir"}),
        json!({"cmd": "settle"}),
        json!({"cmd": "step", "duration": "1ms"}),
    ];
    // Beside a Raspberry Pi there is no room for another computer.
    let beside = [
        json!({"cmd": "place", "kind": "computer", "at": "G18"}),
        json!({"cmd": "flash", "id": "CPU2", "elf": "no-such.elf"}),
    ];

    // It goes on, or stays as its program left it, for as long as nobody
    // flashes it, resets it or takes its power away.
    let running = either("firmware/blink.elf", "examples/firmware/pi/blink.elf");
    let halted = either("firmware/hello.elf", "tests/firmware/pi/pulse.elf");
    for (status, boards) in [("running", running), ("halted", halted)] {
        for (mut host, id) in boards {
            ok(&mut host, json!({"cmd": "step", "duration": "2ms"}));
            let seen = |host: &mut Host| {
                let console = ok(host, json!({"cmd": "console", "id": id}));
                let [computer, led] = [id, "LED1"].map(|id| part(host, id)["state"].clone());
                [computer, console, led]
            };
            let before = seen(&mut host);
            assert_eq!(before[0]["status"], status);
            let beside = if id == "CPU1" { &beside[..] } else { &[] };
            for request in around.iter().chain(beside) {
                ok(&mut host, request.clone());
                let cmd = &request["cmd"];
                assert_eq!(seen(&mut host), before, "{id}, {status}, after {cmd}");
            }

            // Loaded anew, the same project is another board: the computer
            // on that one has yet to start.
            let project = ok(&mut host, json!({"cmd": "save"}))["project"].take();
            ok(&mut host, json!({"cmd": "load", "project": project}));
            assert_eq!(part(&mut host, id)["state"]["status"], "ready");
        }
    }
}
