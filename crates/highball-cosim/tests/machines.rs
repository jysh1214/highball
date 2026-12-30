//! Computers that really run: these tests start Spike. Without Spike they
//! say so and pass, so the rest of the suite does not depend on it. Set
//! `HIGHBALL_SPIKE` to the simulator if it is not on the `PATH`.
//!
//! Further down, the same for a Raspberry Pi and for an ESP32, each of
//! which runs in a QEMU of its own (`HIGHBALL_QEMU`, `HIGHBALL_QEMU_ESP32`).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use highball_cosim::qemu::{Boot, Emulator, Over, Qemu};
use highball_cosim::spike::Spike;
use highball_cosim::{Host, esp32};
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
fn a_raspberry_pi_sees_in_the_next_slice_what_the_last_instruction_of_one_did_to_a_pin() {
    if !qemu() {
        return;
    }
    // The program turns GPIO17 over 5100 times, each time one instruction
    // later in a slice of its time than the time before, and a wire takes
    // that to GPIO27. GPIO18 says of every change whether GPIO27 has
    // followed by the thousandth instruction after it.
    let ways = each_at_once(&[WHOLE, EVERY_SLICE, ODD], |cut| {
        let mut host = pi_board("tests/firmware/pi/sweep.elf");
        for request in [
            json!({"cmd": "connect", "a": "PI1.GPIO17", "b": "PI1.GPIO27"}),
            json!({"cmd": "watch", "target": "PI1.GPIO18", "name": "followed"}),
        ] {
            ok(&mut host, request);
        }
        play(&mut host, &[], 77 * MS, cut);
        assert_eq!(console(&mut host, "PI1"), "sweep\r\ndone\r\n");
        let changes = changes_of(&mut host, "led");
        (changes, changes_of(&mut host, "followed"))
    });
    for (changes, followed) in &ways {
        // (The last is that the Pi has switched itself off.)
        assert_eq!(levels_of(changes), format!("L0{}Z", "10".repeat(2550)));
        let mut at_an_end = 0;
        for (made, _) in &changes[2..5102] {
            // It has if the slice that the change was made in is over by
            // then, and a slice's last instruction ends with the slice.
            let over = made.div_ceil(SLICE) < (made + US).div_ceil(SLICE);
            let said = followed.iter().rfind(|(time, _)| *time <= made + 2 * US);
            assert_eq!(said.unwrap().1 == "1", over, "made at {made} ps");
            at_an_end += u32::from(made % SLICE == 0);
        }
        assert_eq!(at_an_end, 1);
    }
    assert!(ways.iter().all(|way| *way == ways[0]));
}

/// A Raspberry Pi's machine with no board around it, for what a board does
/// not show.
fn pi_without_a_board(elf: &str) -> Emulator {
    let boot = Boot {
        kernel: top().join(elf),
        dtb: None,
        initrd: None,
        bootargs: String::new(),
        sd: None,
    };
    Emulator::start(&Qemu::locate().unwrap(), &boot).unwrap()
}

#[test]
fn a_raspberry_pi_stops_at_the_end_of_the_slice_in_which_a_pin_changed() {
    if !qemu() {
        return;
    }
    // It is told to run for five seconds. If the last instruction of a slice
    // made the change, it stops before the next one. (The second program is
    // here for the changes it makes after two seconds, of which the
    // nanoseconds take more than 31 bits.)
    for (elf, until) in [
        ("tests/firmware/pi/sweep.elf", 76 * MS),
        ("examples/firmware/pi/blink.elf", 2300 * MS),
    ] {
        let mut pi = pi_without_a_board(elf);
        while pi.time() * NS < until {
            let ran = pi.run(5000 * MS / NS, 0);
            let changed = ran.changes[0].0 * NS;
            assert_eq!(ran.time * NS, changed.next_multiple_of(SLICE), "{elf}");
        }
    }
}

#[test]
fn a_raspberry_pi_that_sleeps_stops_where_it_is_told_to() {
    if !qemu() {
        return;
    }
    // The clock of a machine that sleeps skips to the next timer, be it the
    // one that wakes it or the one that stops it, and no further. It has gone
    // further by chance: once in some thousands of stops, with eight of them
    // at work at once. (On a computer with few processors it was rarer, and
    // this test did not always see it.)
    let elsewhere = each_at_once(&[(); 8], |()| {
        let mut pi = pi_without_a_board("tests/firmware/pi/doze.elf");
        let stops = (1..=20_000).map(|slice| slice * SLICE / NS);
        stops
            .filter(|until| pi.run(*until, 0).time != *until)
            .count()
    });
    assert_eq!(elsewhere, [0; 8]);
}

#[test]
fn a_raspberry_pi_that_goes_off_at_the_moment_of_a_stop_is_off() {
    if !qemu() {
        return;
    }
    // The program switches the Pi off as many instructions later as the
    // levels on its pins say, so that it can be made to happen where a slice
    // ends, and where the machine stops anyway.
    let off = "tests/firmware/pi/off.elf";
    let soonest = pi_without_a_board(off).run(MS / NS, 0);
    assert_eq!(soonest.over, Some(Over::Off));
    let end = soonest.time.next_multiple_of(SLICE / NS);
    for step in [end, SLICE / NS] {
        let mut pi = pi_without_a_board(off);
        let mut ran = pi.run(step, end - soonest.time);
        while ran.over.is_none() && ran.time < end {
            ran = pi.run(ran.time + step, end - soonest.time);
        }
        assert_eq!((ran.time, ran.over), (end, Some(Over::Off)));
    }
    // One that starts again at such a moment does that, and is not off. Told
    // to stop a nanosecond sooner, it is not over yet.
    let again = "tests/firmware/pi/restart.elf";
    let end = pi_without_a_board(again).run(MS / NS, 0).time;
    for (until, over) in [(end, Some(Over::Reboot)), (end - 1, None)] {
        let ran = pi_without_a_board(again).run(until, 0);
        assert_eq!((ran.time, ran.over), (until, over));
    }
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
fn a_raspberry_pi_that_restarts_at_once_is_started_no_more_than_a_command_may_take() {
    if !qemu() {
        return;
    }
    let mut host = pi_board("tests/firmware/pi/restart.elf");
    let step = json!({"cmd": "step", "duration": "1s", "max_events": 500_000});
    let refused = host.execute(step).unwrap_err();
    let expected = "PI1 is started over and over, 11 times since the command began";
    assert_eq!(refused.code, "event_budget", "{refused}");
    assert!(refused.message.contains(expected), "{refused}");
    let found = ok(&mut host, json!({"cmd": "diagnostics"}));
    let found = found.as_array().unwrap();
    let told = found.iter().find(|one| one["code"] == "reset_loop");
    let told = told.unwrap()["message"].as_str().unwrap();
    let expected = "Its program restarts it as soon as it runs";
    assert!(told.ends_with(expected), "{told}");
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

/// A computer of every kind, as far as there is something here to run it
/// in, with a program that blinks its LED: the board it is on, its id, and
/// the process that runs it.
fn running_computers(test: &str) -> Vec<(Host, &'static str, libc::pid_t)> {
    let dir = Scratch::new(test);
    let mut running = Vec::new();
    for (there, mut host, id, firmware) in [
        (spike(), board(""), "CPU1", "firmware/blink.elf"),
        (qemu(), pi_board(""), "PI1", "firmware/pi/blink.elf"),
        (
            qemu_esp32(),
            esp32_board(""),
            "ESP1",
            "firmware/esp32/blink.elf",
        ),
    ] {
        if !there {
            continue;
        }
        // Its process is known by the program, a file of this test's own.
        let program = dir.0.canonicalize().unwrap().join(format!("{id}.elf"));
        std::fs::copy(examples().join(firmware), &program).unwrap();
        let mut flash = json!({"cmd": "flash", "id": id, "elf": program});
        // An ESP32's simulator is not given the program, but a flash of
        // the ESP32's own with the program in it: that is known by what
        // is in it. So this one's flash says whose it is, where the
        // program does not look.
        let mut flashed = Vec::new();
        if id == "ESP1" {
            let elf = std::fs::read(&program).unwrap();
            flashed = highball_cosim::esp32::flash_of_elf(&elf).unwrap();
            let whose = format!("the ESP32 of {test} in process {}", std::process::id());
            flashed[0x30_0000..][..whose.len()].copy_from_slice(whose.as_bytes());
            std::fs::write(&program, &flashed).unwrap();
            flash = json!({"cmd": "flash", "id": id, "image": program});
        }
        ok(&mut host, flash);
        ok(&mut host, json!({"cmd": "step", "duration": "2ms"}));
        assert_eq!(status(&mut host, id), "running");
        let runs_it = |word: &[u8]| {
            let drive = word.strip_prefix(b"file=");
            match drive.and_then(|drive| drive.strip_suffix(b",if=mtd,format=raw")) {
                Some(flash) => {
                    let flash = String::from_utf8_lossy(flash).into_owned();
                    std::fs::read(flash).is_ok_and(|flash| flash == flashed)
                }
                None => word == program.as_os_str().as_encoded_bytes(),
            }
        };
        let process = std::fs::read_dir("/proc")
            .unwrap()
            .flatten()
            .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
            .find(|process: &libc::pid_t| {
                let command = std::fs::read(format!("/proc/{process}/cmdline"));
                command.is_ok_and(|command| command.split(|&byte| byte == 0).any(runs_it))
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

/// A board with a computer module, one with a Raspberry Pi and one with an
/// ESP32, as far as there is something here to run them in, each flashed
/// with its own of these programs; and the computer's id.
fn either(module: &str, pi: &str, esp32: &str) -> Vec<(Host, &'static str)> {
    let mut boards = Vec::new();
    if spike() {
        boards.push((board(module), "CPU1"));
    }
    if qemu() {
        boards.push((pi_board(pi), "PI1"));
    }
    if qemu_esp32() {
        boards.push((esp32_board(esp32), "ESP1"));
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
        for (mut host, id) in either("", "", "") {
            // (An ESP32's program begins when its ROM has taken 300 ms to
            // look at the chip.)
            let (elf, begun) = match id {
                "CPU1" => ("firmware/button.elf", 0),
                "PI1" => ("tests/firmware/pi/follow.elf", 0),
                _ => ("tests/firmware/esp32/follow.elf", 300_000_000),
            };
            for request in [
                json!({"cmd": "step", "duration": format!("{late}ps")}),
                json!({"cmd": "flash", "id": id, "elf": elf}),
                json!({"cmd": "step", "duration": format!("{}ns", begun + 1_234_567)}),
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
            let closed = (begun + 1_234_567) * 1000;
            let answered = changes.iter().any(|(time, _)| *time > closed);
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
    // flashes it, resets it or takes its power away. (An ESP32 does not
    // stop when its program ends: it sleeps.)
    let running = either(
        "firmware/blink.elf",
        "examples/firmware/pi/blink.elf",
        "examples/firmware/esp32/blink.elf",
    );
    let mut halted = either("firmware/hello.elf", "tests/firmware/pi/pulse.elf", "");
    halted.retain(|(_, id)| *id != "ESP1");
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

// ------------------------------------------------------------------ ESP32

/// Whether there is a QEMU to run an ESP32 in. That there is none is a
/// reason to skip a test; that there is one and it cannot be used is not.
fn qemu_esp32() -> bool {
    match highball_cosim::esp32::locate() {
        Ok(_) => true,
        Err(e) if e.code == "no_emulator" && std::env::var_os("HIGHBALL_QEMU_ESP32").is_none() => {
            eprintln!(
                "skipped, there being no QEMU to run an ESP32 in: {}",
                e.message
            );
            false
        }
        Err(e) => panic!(
            "there is a QEMU for an ESP32, and it cannot be used: {}",
            e.message
        ),
    }
}

/// The repository's top, from where the ESP32's programs are named.
fn top() -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
}

/// An ESP32 on a full-size board, with nothing on its pins: its ground and
/// its 3.3 V are on the two bottom rails, by wires that go under it.
fn bare_esp32(elf: &str) -> Host {
    let mut host = Host::default();
    host.set_dir(Some(top()));
    for request in [
        json!({"cmd": "new", "board": "full"}),
        json!({"cmd": "place", "kind": "esp32", "at": "I3", "firmware": {"elf": elf}}),
        json!({"cmd": "place", "kind": "wire", "from": "H16", "to": "B-40"}),
        json!({"cmd": "place", "kind": "wire", "from": "H3", "to": "B+40"}),
    ] {
        ok(&mut host, request);
    }
    host
}

/// A switch between a pin of the ESP32 and one of the two rails, in a
/// column of its own beside the board. `kind` says whether it is one that
/// stays as it is put or a push button.
fn esp32_switch(host: &mut Host, kind: &str, id: &str, pin: &str, rail: &str, column: u32) {
    let to = format!("{rail}{}", column - 20);
    for request in [
        json!({"cmd": "connect", "a": format!("ESP1.{pin}"), "b": format!("J{column}")}),
        json!({"cmd": "place", "kind": kind, "id": id, "a": format!("I{column}"), "b": to}),
    ] {
        ok(host, request);
    }
}

/// The board of most tests here: an ESP32 with an LED on GPIO2, which is
/// watched, a switch from GPIO4 to ground and a push button from EN to
/// ground. Its firmware is named from the repository's top.
fn esp32_board(elf: &str) -> Host {
    let mut host = bare_esp32(elf);
    for request in [
        json!({"cmd": "connect", "a": "ESP1.GPIO2", "b": "J24"}),
        json!({"cmd": "place", "kind": "resistor", "a": "I24", "b": "I26", "ohms": 330}),
        json!({"cmd": "place", "kind": "led", "anode": "J26", "cathode": "B-6"}),
        json!({"cmd": "watch", "target": "ESP1.GPIO2", "name": "led"}),
    ] {
        ok(&mut host, request);
    }
    esp32_switch(&mut host, "switch", "SW1", "GPIO4", "B-", 28);
    esp32_switch(&mut host, "button", "EN", "EN", "B-", 30);
    host
}

/// What a watched net did: when, in picoseconds, and what it was at from
/// then on.
fn changes_of(host: &mut Host, name: &str) -> Vec<(u64, String)> {
    let trace = ok(host, json!({"cmd": "trace"}));
    let probes = trace["probes"].as_array().unwrap();
    let probe = probes.iter().find(|probe| probe["name"] == name);
    let changes = probe.unwrap_or_else(|| panic!("nothing is watched as {name}"))["changes"]
        .as_array()
        .unwrap();
    changes
        .iter()
        .map(|c| (c[0].as_u64().unwrap(), c[1].as_str().unwrap().to_string()))
        .collect()
}

/// The levels of what a net did, one after the other, in one word.
fn levels_of(changes: &[(u64, String)]) -> String {
    changes.iter().map(|(_, level)| level.as_str()).collect()
}

/// The console of an ESP32, start by start: for each time that its ROM
/// started the program, the line in which the ROM says why and how
/// ("rst:0x1 (POWERON_RESET),boot:0x13 (SPI_FAST_FLASH_BOOT)"), and what
/// the program then printed.
fn starts(console: &str) -> Vec<(String, String)> {
    let rom = console.split("ets Jul 29 2019 12:21:46\r\n\r\n").skip(1);
    rom.map(|start| {
        let why = start.lines().next().unwrap_or_default().to_string();
        let said = start.split_once("entry 0x40080420\r\n");
        (why, said.map_or("", |(_, said)| said).to_string())
    })
    .collect()
}

/// What a program printed that the power started, once, on an ESP32 that
/// is strapped as a bare board straps it.
fn said_once(console: &str) -> String {
    let starts = starts(console);
    assert!(console.starts_with("ets Jul 29 2019"), "{console:?}");
    assert_eq!(starts.len(), 1, "{console:?}");
    assert_eq!(
        starts[0].0,
        "rst:0x1 (POWERON_RESET),boot:0x13 (SPI_FAST_FLASH_BOOT)"
    );
    starts[0].1.clone()
}

/// Advance the board to `until` picoseconds, doing each thing of `acts` at
/// its moment, with the time in between cut into steps of the lengths in
/// `cut`, taken in turn over and over.
fn play(host: &mut Host, acts: &[(u64, Json)], until: u64, cut: &[u64]) {
    let mut lengths = cut.iter().cycle();
    let mut time = ok(host, json!({"cmd": "state"}))["time_ps"]
        .as_u64()
        .unwrap();
    let marks = acts.iter().map(|(at, _)| *at).chain([until]);
    for (n, mark) in marks.enumerate() {
        while time < mark {
            let step = (*lengths.next().unwrap()).min(mark - time);
            let stepped = ok(
                host,
                json!({"cmd": "step", "duration": format!("{step}ps")}),
            );
            time = stepped["time_ps"].as_u64().unwrap();
        }
        if let Some((_, act)) = acts.get(n) {
            ok(host, act.clone());
        }
    }
}

/// Picoseconds in a nanosecond, a microsecond, a millisecond.
const NS: u64 = 1_000;
const US: u64 = 1_000 * NS;
const MS: u64 = 1_000 * US;
/// A slice of a Raspberry Pi's time, and of an ESP32's, of which each of its
/// two processors has every other one: the first processor the first.
const SLICE: u64 = 5 * US;

/// Ways of cutting time into steps: in one piece, in slices of 5 us, and
/// in odd pieces, some of them shorter than an instruction.
const WHOLE: &[u64] = &[u64::MAX];
const EVERY_SLICE: &[u64] = &[SLICE];
const ODD: &[u64] = &[
    1_234_567_000,
    7,
    13_000,
    999_999_999,
    SLICE,
    SLICE,
    301_000_000,
    5_000_001,
    185_000_000,
    1,
];
/// And in slices of 5 us where it matters to the programs here: after a
/// piece of 299 ms, in which an ESP32's ROM looks at the chip and no
/// program has begun, four thousand of them, which is 20 ms.
const SLICES: &[u64] = &{
    let mut steps = [SLICE; 4001];
    steps[0] = 299 * MS;
    steps
};

/// What is on the board beside the ESP32 and makes the board stop it where
/// it would not have otherwise.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Beside {
    Nothing,
    /// A clock that drives nothing, its edges 13.5 us apart.
    Clock,
    /// A computer module that blinks an LED of its own. Its time is cut
    /// into slices as an ESP32's is, and they begin elsewhere.
    Module,
}

/// When what is beside an ESP32 begins: an odd moment a little before the
/// ESP32's ROM has done with the 300 ms that it takes, and the program
/// begins. (From the outset it would be the same, and take longer to try.)
const BESIDE_FROM: u64 = 299_234_567 * NS;

/// The ways of cutting time into steps in which a run of an ESP32 is
/// repeated, to see that it comes out the same.
fn cuts() -> Vec<(&'static [u64], Beside)> {
    [WHOLE, SLICES, ODD]
        .map(|cut| (cut, Beside::Nothing))
        .to_vec()
}

/// Those, and in one piece with this beside the ESP32, which makes the
/// board stop it where it would not have otherwise. (Where there is no
/// Spike to run a module in, a clock does for that.)
fn ways(beside: Beside) -> Vec<(&'static [u64], Beside)> {
    let mut ways = cuts();
    match beside {
        Beside::Module if !spike() => ways.push((WHOLE, Beside::Clock)),
        beside => ways.push((WHOLE, beside)),
    }
    ways
}

/// Put what is to be beside the ESP32 on its board, and add to `acts` what
/// sets it going.
fn put_beside(host: &mut Host, beside: Beside, acts: &mut Vec<(u64, Json)>) {
    let begin = match beside {
        Beside::Nothing => return,
        Beside::Clock => json!({"cmd": "clock", "target": "A60", "freq": "37kHz"}),
        Beside::Module => {
            for request in [
                json!({"cmd": "place", "kind": "power", "vcc": "T+1", "gnd": "T-1"}),
                json!({"cmd": "place", "kind": "computer", "at": "G47"}),
                json!({"cmd": "connect", "a": "CPU1.VCC", "b": "T+"}),
                json!({"cmd": "connect", "a": "CPU1.GND", "b": "T-"}),
            ] {
                ok(host, request);
            }
            json!({"cmd": "flash", "id": "CPU1", "elf": "examples/firmware/blink.elf"})
        }
    };
    acts.push((BESIDE_FROM, begin));
    acts.sort_by_key(|(at, _)| *at);
}

/// Run something in each of several ways at once, each on a board of its
/// own, and give what came of each, in their order. (An ESP32 takes more
/// than a second of real time to start, whatever it then does.)
fn each_at_once<I: Sync, T: Send>(of: &[I], run: impl Fn(&I) -> T + Sync) -> Vec<T> {
    std::thread::scope(|scope| {
        let running: Vec<_> = of.iter().map(|one| scope.spawn(|| run(one))).collect();
        running
            .into_iter()
            .map(|run| run.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
            .collect()
    })
}

/// All that can be seen of an ESP32 after a run: what every watched net
/// did and when, what it printed, and what is said of it.
fn seen(host: &mut Host) -> Json {
    let trace = ok(host, json!({"cmd": "trace"}))["probes"].take();
    json!({
        "trace": trace,
        "console": console(host, "ESP1"),
        "state": part(host, "ESP1")["state"],
    })
}

/// Run a program on an ESP32 in every one of `ways`, on the board that
/// `board` makes, doing `acts` and going on until `until`: the boards as
/// they are at the end, the first of them being the one that was run in
/// one piece with nothing beside it. What was seen of the ESP32 has to be
/// the same on all of them.
fn the_same_every_way(
    ways: Vec<(&'static [u64], Beside)>,
    board: impl Fn() -> Host + Sync,
    acts: &[(u64, Json)],
    until: u64,
) -> Vec<Host> {
    let mut boards = each_at_once(&ways, |(cut, beside)| {
        let mut host = board();
        let mut acts = acts.to_vec();
        put_beside(&mut host, *beside, &mut acts);
        play(&mut host, &acts, until, cut);
        host
    });
    let whole = seen(&mut boards[0]);
    for (host, way) in boards.iter_mut().zip(&ways).skip(1) {
        let other = seen(host);
        // (Said so that what differs can be found: all of it is long.)
        for what in ["console", "state", "trace"] {
            assert!(
                other[what] == whole[what],
                "the {what} is not the same in steps of {:?} with {:?} beside it:\n{}\nand in one piece:\n{}",
                &way.0[..way.0.len().min(3)],
                way.1,
                other[what],
                whole[what]
            );
        }
    }
    boards
}

#[test]
fn an_esp32_blinks_an_led_by_its_own_clock_and_a_button_changes_its_pace() {
    if !qemu_esp32() {
        return;
    }
    let mut host = esp32_board("examples/firmware/esp32/blink.elf");
    // Flashed, and no time has passed: nothing has run yet.
    assert_eq!(status(&mut host, "ESP1"), "ready");
    assert_eq!(console(&mut host, "ESP1"), "");

    // Its ROM takes 300 ms to look at the chip before it loads the program.
    ok(&mut host, json!({"cmd": "step", "duration": "302ms"}));
    let esp32 = part(&mut host, "ESP1")["state"].clone();
    assert_eq!(esp32["status"], "running");
    assert_eq!((&esp32["boot"], &esp32["since_ps"]), (&json!(1), &json!(0)));
    assert_eq!(
        said_once(&console(&mut host, "ESP1")),
        "blink: LED on GPIO2, button to ground on GPIO4\r\nslow\r\n"
    );
    assert_eq!(part(&mut host, "LED1")["state"]["lit"], true);
    // The pull-up that the program switched on shows on the board.
    assert_eq!(
        ok(&mut host, json!({"cmd": "read", "target": "ESP1.GPIO4"}))["code"],
        "H"
    );
    assert_eq!(ok(&mut host, json!({"cmd": "diagnostics"})), json!([]));

    // Pulled down as an ESP32's GPIO2 starts out; an output from the moment
    // the program says so, and then on and off a quarter of a second each,
    // by the processor's clock: to within a tick of it, which is 25 ns.
    // (The first of them is as much longer as it takes to say "slow".)
    ok(&mut host, json!({"cmd": "step", "duration": "800ms"}));
    let changes = changes_of(&mut host, "led");
    assert_eq!(levels_of(&changes), "L01010", "{changes:?}");
    assert!((300 * MS..301 * MS).contains(&changes[1].0), "{changes:?}");
    let halves = |changes: &[(u64, String)]| -> Vec<u64> {
        changes
            .windows(2)
            .map(|pair| pair[1].0 - pair[0].0)
            .collect()
    };
    let slow = halves(&changes[2..]);
    assert!(slow[0].abs_diff(250 * MS) < 300 * NS, "{slow:?}");
    assert!(
        slow[1..]
            .iter()
            .all(|half| half.abs_diff(250 * MS) < 25 * NS),
        "{slow:?}"
    );

    // With the switch closed, five times as fast, and it says so. It looks
    // at the switch when it next turns the LED over.
    ok(
        &mut host,
        json!({"cmd": "set_switch", "id": "SW1", "closed": true}),
    );
    ok(&mut host, json!({"cmd": "step", "duration": "500ms"}));
    assert!(console(&mut host, "ESP1").ends_with("slow\r\nfast\r\n"));
    let fast = halves(&changes_of(&mut host, "led")[6..]);
    assert!(fast.len() >= 5, "{fast:?}");
    assert!(fast[0].abs_diff(50 * MS) < 300 * NS, "{fast:?}");
    assert!(
        fast[1..]
            .iter()
            .all(|half| half.abs_diff(50 * MS) < 25 * NS),
        "{fast:?}"
    );
    // It has no picture to show, which is an answer and no error.
    let screen = ok(&mut host, json!({"cmd": "screen", "id": "ESP1"}));
    assert_eq!(screen["source"], Json::Null);
    assert!(host.frame("ESP1").unwrap().is_none());
}

#[test]
fn an_esp32_keeps_time_by_its_clock_however_the_boards_time_is_cut() {
    if !qemu_esp32() {
        return;
    }
    // GPIO2 high and low for lengths of time that the processor's clock
    // measures, from a moment T by that clock, which is 310 ms.
    let mut boards = the_same_every_way(
        ways(Beside::Clock),
        || esp32_board("tests/firmware/esp32/pulse.elf"),
        &[],
        413 * MS,
    );
    let host = &mut boards[0];
    assert_eq!(
        said_once(&console(host, "ESP1")),
        "pulse: from tick 12400000\r\ndone\r\n"
    );
    let changes = changes_of(host, "led");
    assert_eq!(levels_of(&changes), "L0101010", "{changes:?}");
    // Each change a few instructions after its moment, and none before it.
    let moments = [0, 300, 500, 510, 2000, 102_000].map(|us| 310 * MS + us * US);
    for ((time, _), moment) in changes[2..].iter().zip(moments) {
        assert!((moment..moment + 200 * NS).contains(time), "{changes:?}");
    }
    // And as long as it says, to within a tick of that clock: 25 ns.
    let lengths = [300 * US, 200 * US, 10 * US, 1490 * US, 100 * MS];
    for ((a, b), length) in changes[2..].iter().zip(&changes[3..]).zip(lengths) {
        assert!((b.0 - a.0).abs_diff(length) < 25 * NS, "{changes:?}");
    }
    // A program that has ended has not stopped anything: it sleeps.
    assert_eq!(status(host, "ESP1"), "running");
}

#[test]
fn an_instruction_of_an_esp32_takes_four_nanoseconds_of_the_boards_time() {
    if !qemu_esp32() {
        return;
    }
    // GPIO2 is turned over by instructions that are a known number apart:
    // 1, 2, 3, 10 and 100 of them, and then 250 twenty times.
    let mut boards = the_same_every_way(
        ways(Beside::Module),
        || esp32_board("tests/firmware/esp32/steps.elf"),
        &[],
        312 * MS,
    );
    let host = &mut boards[0];
    assert_eq!(said_once(&console(host, "ESP1")), "steps\r\ndone\r\n");
    let changes = changes_of(host, "led");
    assert_eq!(
        levels_of(&changes),
        format!("L0{}", "10".repeat(13)),
        "{changes:?}"
    );
    let times: Vec<u64> = changes[2..].iter().map(|(time, _)| *time).collect();
    assert!(
        (310 * MS..310 * MS + 200 * NS).contains(&times[0]),
        "{times:?}"
    );
    let gaps: Vec<u64> = times.windows(2).map(|pair| pair[1] - pair[0]).collect();
    assert_eq!(gaps[..5], [4, 8, 12, 40, 400].map(|ns| ns * NS), "{gaps:?}");
    // The first processor has every other slice of 5 us, and in one it
    // executes 1250 instructions: where its slice ends between two changes
    // that are 250 instructions apart, 5 us pass with none.
    let ticks = [1000, 1000, 1000, 1000, 6000].map(|ns| ns * NS).repeat(4);
    assert_eq!(gaps[5..], ticks, "{gaps:?}");
    assert!(times.iter().all(|time| time / SLICE % 2 == 0), "{times:?}");
}

#[test]
fn the_two_processors_of_an_esp32_take_the_same_turns_however_time_is_cut() {
    if !qemu_esp32() {
        return;
    }
    // Both at the same thing at once, with nothing to keep them out of
    // each other's way: what comes of it tells how the instructions of the
    // one fell between those of the other.
    let mut boards = the_same_every_way(
        ways(Beside::Clock),
        || {
            let mut host = esp32_board("tests/firmware/esp32/dual.elf");
            ok(
                &mut host,
                json!({"cmd": "watch", "target": "ESP1.GPIO4", "name": "second"}),
            );
            host
        },
        &[],
        312 * MS,
    );
    let host = &mut boards[0];
    // (These are the numbers of the dual.elf that is kept: of another build
    // they are others, and as much the same every time.)
    assert_eq!(
        said_once(&console(host, "ESP1")),
        "dual\r\ndual: 56968 of 80000, first 3331220832, second 2735871342\r\ndone\r\n"
    );
    // Each turns a pin of its own over as it goes: the first processor in
    // its slices of the machine's time, and the second in the others.
    for (name, turn) in [("led", 0), ("second", 1)] {
        let changes = changes_of(host, name);
        assert_eq!(levels_of(&changes), format!("L0{}", "10".repeat(78)));
        let slices = changes[2..].iter().map(|(time, _)| time / SLICE % 2);
        assert!(slices.into_iter().all(|slice| slice == turn), "{name}");
    }
}

#[test]
fn each_processor_of_an_esp32_reads_its_pins_at_the_same_moments_however_time_is_cut() {
    if !qemu_esp32() {
        return;
    }
    // The first processor has GPIO2 do what GPIO4 does, and the second has
    // GPIO33 do what GPIO5 does. Two switches take both inputs low at an
    // odd moment and let them go at another, and a full stop ends it.
    let switches = |closed: bool| {
        ["SW1", "SW2"].map(|id| json!({"cmd": "set_switch", "id": id, "closed": closed}))
    };
    let (close, open) = (switches(true), switches(false));
    let (closed, opened) = (301_234_567 * NS, 303_580_245 * NS);
    let acts = [
        (closed, close[0].clone()),
        (closed, close[1].clone()),
        (opened, open[0].clone()),
        (opened, open[1].clone()),
        (305 * MS, json!({"cmd": "type", "id": "ESP1", "text": "."})),
    ];
    let mut boards = the_same_every_way(
        ways(Beside::Module),
        || {
            let mut host = esp32_board("tests/firmware/esp32/follow2.elf");
            esp32_switch(&mut host, "switch", "SW2", "GPIO5", "B-", 32);
            ok(
                &mut host,
                json!({"cmd": "watch", "target": "ESP1.GPIO33", "name": "second"}),
            );
            host
        },
        &acts,
        306 * MS,
    );
    let host = &mut boards[0];
    assert_eq!(said_once(&console(host, "ESP1")), "follow2\r\ndone\r\n");
    let (first, second) = (changes_of(host, "led"), changes_of(host, "second"));
    assert_eq!(levels_of(&first), "L0101", "{first:?}");
    assert_eq!(levels_of(&second), "Z0101", "{second:?}");
    // What the board does at a moment, the machine has from the end of the
    // slice that the moment is in; and each processor sees it where its
    // own next slice begins, a few instructions into it. So the two see
    // the same change a slice apart.
    for (done, n) in [(closed, 3), (opened, 4)] {
        let from = done.div_ceil(SLICE);
        let (even, odd) = (from + from % 2, from + (from + 1) % 2);
        for (seen, slice) in [(first[n].0, even), (second[n].0, odd)] {
            let begins = slice * SLICE;
            assert!(
                (begins..begins + 100 * NS).contains(&seen),
                "{seen} ps for {done} ps"
            );
        }
    }
}

#[test]
fn an_esp32_reads_its_pins_at_the_same_moments_however_time_is_cut() {
    if !qemu_esp32() {
        return;
    }
    // GPIO2 does what GPIO4 does, as fast as the program can go round.
    let set = |closed: bool| json!({"cmd": "set_switch", "id": "SW1", "closed": closed});
    let (closed, opened) = (301_234_567 * NS, 303_580_245 * NS);
    let acts = [
        (closed, set(true)),
        (opened, set(false)),
        (305 * MS, json!({"cmd": "type", "id": "ESP1", "text": "."})),
    ];
    let mut boards = the_same_every_way(
        vec![(WHOLE, Beside::Nothing), (ODD, Beside::Nothing)],
        || {
            let mut host = esp32_board("tests/firmware/esp32/follow.elf");
            ok(
                &mut host,
                json!({"cmd": "watch", "target": "ESP1.GPIO4", "name": "input"}),
            );
            host
        },
        &acts,
        306 * MS,
    );
    let host = &mut boards[0];
    assert_eq!(said_once(&console(host, "ESP1")), "follow\r\ndone\r\n");
    let changes = changes_of(host, "led");
    assert_eq!(levels_of(&changes), "L0101", "{changes:?}");
    // Its own pull-up, which it sees a slice of its time after it switched
    // it on; and then the switch, closed and opened.
    let pulled = changes_of(host, "input");
    assert_eq!(levels_of(&pulled), "LH0H", "{pulled:?}");
    for (seen, done) in [
        (changes[2].0, pulled[1].0),
        (changes[3].0, closed),
        (changes[4].0, opened),
    ] {
        let from = done.div_ceil(SLICE);
        let begins = (from + from % 2) * SLICE;
        assert!(
            (begins..begins + 100 * NS).contains(&seen),
            "{seen} ps for {done} ps"
        );
    }
}

#[test]
fn a_pin_wakes_a_sleeping_esp32_at_the_same_moment_however_time_is_cut() {
    if !qemu_esp32() {
        return;
    }
    // Three pins, each with its interrupt on another kind of edge: GPIO4
    // when it rises, GPIO16 when it falls, GPIO35 on either. The processor
    // sleeps until one comes, and turns GPIO2 over each time it wakes.
    let switch = |id: &str, closed: bool| json!({"cmd": "set_switch", "id": id, "closed": closed});
    let drive = |value: u8| json!({"cmd": "drive", "target": "ESP1.GPIO35", "value": value});
    let acts = [
        // Both switches closed: GPIO16 falls. (And GPIO4, which is not
        // what it is waiting for.)
        (302 * MS, switch("SW1", true)),
        (302 * MS, switch("SW2", true)),
        (303_001 * US, drive(1)),
        // Both opened: GPIO4 rises.
        (304_004_900 * NS, switch("SW1", false)),
        (304_004_900 * NS, switch("SW2", false)),
        (305 * MS, drive(0)),
        // GPIO4 falls, which nobody notices, and rises again.
        (306 * MS, switch("SW1", true)),
        (307 * MS, switch("SW1", false)),
        // Two things at one moment make one waking.
        (308_005_100 * NS, switch("SW2", true)),
        (308_005_100 * NS, drive(1)),
    ];
    let woken_by = [
        302 * MS,
        303_001 * US,
        304_004_900 * NS,
        305 * MS,
        307 * MS,
        308_005_100 * NS,
    ];
    let mut boards = the_same_every_way(
        cuts(),
        || {
            let mut host = esp32_board("tests/firmware/esp32/edges.elf");
            esp32_switch(&mut host, "switch", "SW2", "GPIO16", "B-", 32);
            host
        },
        &acts,
        310 * MS,
    );
    let host = &mut boards[0];
    let counts = [
        (0, 1, 0),
        (0, 1, 1),
        (1, 1, 1),
        (1, 1, 2),
        (2, 1, 2),
        (2, 2, 3),
    ];
    let lines = counts.map(|(rising, falling, either)| {
        format!("rising {rising}, falling {falling}, either {either}\r\n")
    });
    assert_eq!(
        said_once(&console(host, "ESP1")),
        format!("edges\r\n{}", lines.concat())
    );
    // It is woken where the first processor's next slice begins, and has
    // looked at the three pins and turned GPIO2 over 200 ns later.
    let changes = changes_of(host, "led");
    assert_eq!(levels_of(&changes), "L0101010", "{changes:?}");
    for ((woke, _), done) in changes[2..].iter().zip(woken_by) {
        let from = done.div_ceil(SLICE);
        let begins = (from + from % 2) * SLICE;
        assert!(
            (begins..begins + 200 * NS).contains(woke),
            "{woke} ps for {done} ps"
        );
    }
}

#[test]
fn an_esp32_draws_the_same_random_numbers_however_time_is_cut() {
    if !qemu_esp32() {
        return;
    }
    let mut boards = the_same_every_way(
        vec![(WHOLE, Beside::Nothing), (ODD, Beside::Nothing)],
        || bare_esp32("tests/firmware/esp32/random.elf"),
        &[],
        302 * MS,
    );
    let drawn = said_once(&console(&mut boards[0], "ESP1"));
    let numbers: BTreeSet<&str> = drawn.lines().collect();
    assert_eq!(numbers.len(), 4, "no two of them alike: {drawn:?}");
}

#[test]
fn an_esp32_whose_program_goes_wrong_says_where_and_stops_there() {
    if !qemu_esp32() {
        return;
    }
    let mut host = esp32_board("tests/firmware/esp32/fault.elf");
    ok(&mut host, json!({"cmd": "step", "duration": "310ms"}));
    assert_eq!(
        said_once(&console(&mut host, "ESP1")),
        "fault\r\n\r\nfault 28 at 0x40080655, address 0x00000010\r\n"
    );
    assert_eq!(levels_of(&changes_of(&mut host, "led")), "L1");
    assert_eq!(status(&mut host, "ESP1"), "running");
}

#[test]
fn what_is_typed_at_an_esp32_arrives_at_the_same_moments_however_time_is_cut() {
    if !qemu_esp32() {
        return;
    }
    // Its serial port takes a byte in the time that a line of 115200 baud
    // brings one, and what is typed goes in on the beat of the machine's
    // own clock: so a byte every tenth of a millisecond.
    let typed = "The quick brown fox jumps over the lazy dog, twice over and then some.";
    let acts = [(
        301 * MS,
        json!({"cmd": "type", "id": "ESP1", "text": typed}),
    )];
    let mut boards = the_same_every_way(
        vec![(WHOLE, Beside::Nothing), (ODD, Beside::Nothing)],
        || esp32_board("tests/firmware/esp32/echo.elf"),
        &acts,
        309 * MS,
    );
    let host = &mut boards[0];
    assert_eq!(
        said_once(&console(host, "ESP1")),
        format!("echo\r\n{typed}\r\ngot {} bytes\r\ndone\r\n", typed.len())
    );
    // GPIO2 turned over once for every byte, each a few instructions after
    // its beat.
    let turns = changes_of(host, "led")[2..].to_vec();
    assert_eq!(turns.len(), typed.len(), "{turns:?}");
    for (n, (turn, _)) in turns.iter().enumerate() {
        let beat = 301 * MS + n as u64 * 100 * US;
        assert!((beat..beat + 100 * NS).contains(turn), "byte {n} at {turn}");
    }
}

#[test]
fn what_is_typed_at_an_esp32_while_its_rom_starts_it_is_lost() {
    if !qemu_esp32() {
        return;
    }
    // The ROM sets the serial port up as it starts, which empties it: as
    // on a chip, what came before that is gone. There is a machine to type
    // at from the moment time moves, all the same.
    let mut host = esp32_board("tests/firmware/esp32/echo.elf");
    let refused = host.execute(json!({"cmd": "type", "id": "ESP1", "text": "early"}));
    assert_eq!(refused.unwrap_err().code, "not_running");
    ok(&mut host, json!({"cmd": "step", "duration": "100ms"}));
    let typed = ok(
        &mut host,
        json!({"cmd": "type", "id": "ESP1", "text": "early"}),
    );
    assert_eq!(typed, json!({"id": "ESP1", "bytes": 5}));
    ok(&mut host, json!({"cmd": "step", "duration": "201ms"}));
    ok(
        &mut host,
        json!({"cmd": "type", "id": "ESP1", "text": "late."}),
    );
    ok(&mut host, json!({"cmd": "step", "duration": "2ms"}));
    assert_eq!(
        said_once(&console(&mut host, "ESP1")),
        "echo\r\nlate.\r\ngot 5 bytes\r\ndone\r\n"
    );
}

#[test]
fn the_pulls_of_an_esp32_are_on_the_board_as_its_firmware_sets_them() {
    if !qemu_esp32() {
        return;
    }
    // The program takes four pins in turn through seven steps of a
    // millisecond: pulled up, pulled down, pulled both ways at once, not
    // pulled, an open drain that drives low, the same let go with its
    // pull-up on, and an input again. At the end of each step it prints
    // what the pin reads.
    let mut host = esp32_board("tests/firmware/esp32/pulls.elf");
    // GPIO4 has a switch to ground on it that is open, and GPIO16 only a
    // wire that leads nowhere: there is nothing on either but the pin.
    ok(
        &mut host,
        json!({"cmd": "connect", "a": "ESP1.GPIO16", "b": "J36"}),
    );
    // GPIO32 is held at ground by a switch that is closed.
    esp32_switch(&mut host, "switch", "SW2", "GPIO32", "B-", 32);
    ok(
        &mut host,
        json!({"cmd": "set_switch", "id": "SW2", "closed": true}),
    );
    // GPIO34 can only be read, and has no pulls: a switch takes it to
    // 3.3 V while the program is at it, at the end of its third step.
    esp32_switch(&mut host, "switch", "SW3", "GPIO34", "B+", 34);
    for pin in [4, 16, 32, 34] {
        let target = format!("ESP1.GPIO{pin}");
        ok(
            &mut host,
            json!({"cmd": "watch", "target": target, "name": pin.to_string()}),
        );
    }
    let close = json!({"cmd": "set_switch", "id": "SW3", "closed": true});
    play(&mut host, &[(324_900 * US, close)], 330 * MS, WHOLE);

    let steps = [
        "up",
        "down",
        "both",
        "off",
        "open low",
        "open high",
        "input",
    ];
    let read = |pin: u32, reads: &str| -> String {
        let lines = steps.iter().zip(reads.chars());
        lines
            .map(|(step, read)| format!("GPIO{pin} {step} {read}\r\n"))
            .collect()
    };
    // A pin with nothing else on it reads its own pull, and low when it is
    // pulled both ways (on a chip it would be at neither level) or not at
    // all; one that the board holds reads that, whatever its pulls.
    let bare = "1000010";
    assert_eq!(
        said_once(&console(&mut host, "ESP1")),
        format!(
            "pulls\r\n{}{}{}{}done\r\n",
            read(4, bare),
            read(32, "0000000"),
            read(16, bare),
            read(34, "0001111")
        )
    );
    // And this is what the board made of it: pulled low and high, at
    // neither level (W), let go, driven low, pulled up, let go.
    let on_the_board = |host: &mut Host, pin: &str| levels_of(&changes_of(host, pin));
    assert_eq!(on_the_board(&mut host, "4"), "LHLWZ0HZ");
    assert_eq!(on_the_board(&mut host, "16"), "ZHLWZ0HZ");
    assert_eq!(on_the_board(&mut host, "32"), "0");
    assert_eq!(on_the_board(&mut host, "34"), "Z1");
    // Each step a millisecond, and the little that it takes to print.
    let steps = changes_of(&mut host, "16");
    for (a, b) in steps[1..].iter().zip(&steps[2..]) {
        assert!((MS..MS + 20 * US).contains(&(b.0 - a.0)), "{steps:?}");
    }
    assert_eq!(ok(&mut host, json!({"cmd": "diagnostics"})), json!([]));
}

#[test]
fn an_esp32_that_resets_itself_goes_on_in_the_same_machine() {
    if !qemu_esp32() {
        return;
    }
    // Three programs, each on a board of its own: one that starts again by
    // software, twice, another way each time; and one that a watchdog
    // resets while it sleeps, run in two ways of cutting time.
    let runs = [
        ("tests/firmware/esp32/again.elf", 906 * MS, WHOLE),
        ("tests/firmware/esp32/watchdog.elf", 622 * MS, WHOLE),
        ("tests/firmware/esp32/watchdog.elf", 622 * MS, ODD),
    ];
    let mut boards = each_at_once(&runs, |(elf, until, cut)| {
        let mut host = esp32_board(elf);
        ok(
            &mut host,
            json!({"cmd": "watch", "target": "ESP1.GPIO4", "name": "pull"}),
        );
        play(&mut host, &[], *until, cut);
        host
    });
    // A reset of the firmware's own making happens inside the machine: the
    // console goes on, and it is still the first start of this ESP32.
    for host in &mut boards {
        let state = part(host, "ESP1")["state"].clone();
        assert_eq!(state["status"], "running");
        assert_eq!((&state["boot"], &state["since_ps"]), (&json!(1), &json!(0)));
    }

    let host = &mut boards[0];
    let said = console(host, "ESP1");
    let line = |start: u32, reset: u32, pins: &str| {
        format!("again: start {start}, reset {reset}: {pins}\r\n")
    };
    let strapped = "boot:0x13 (SPI_FAST_FLASH_BOOT)";
    assert_eq!(
        starts(&said),
        [
            (
                format!("rst:0x1 (POWERON_RESET),{strapped}"),
                line(1, 1, "GPIO2 let go, GPIO4 pulled down")
            ),
            // A reset of the first processor alone leaves the pins as they
            // are: what was driven stays driven.
            (
                format!("rst:0xc (SW_CPU_RESET),{strapped}"),
                line(2, 12, "GPIO2 driven high, GPIO4 pulled up")
            ),
            // One of the chip lets go of every pin, and keeps the pulls of
            // the pins that have them where GPIO4 has its.
            (
                format!("rst:0x3 (SW_RESET),{strapped}"),
                line(3, 3, "GPIO2 let go, GPIO4 pulled up") + "done\r\n"
            ),
        ],
        "{said:?}"
    );
    let (led, pull) = (changes_of(host, "led"), changes_of(host, "pull"));
    // High through the first reset and the 300 ms that the ROM then takes,
    // and back to how a chip's GPIO2 starts out at the second.
    assert_eq!(levels_of(&led), "L1L", "{led:?}");
    let high = led[2].0 - led[1].0;
    assert!((301 * MS..303 * MS).contains(&high), "{led:?}");
    assert_eq!(levels_of(&pull), "LH", "{pull:?}");

    // The watchdog: set when GPIO2 went high, to reset the chip 20 ms on.
    let whole = seen(&mut boards[1]);
    assert_eq!(whole, seen(&mut boards[2]));
    let host = &mut boards[1];
    let said = console(host, "ESP1");
    assert_eq!(
        starts(&said),
        [
            (
                format!("rst:0x1 (POWERON_RESET),{strapped}"),
                "watchdog: set\r\n".to_string()
            ),
            (
                format!("rst:0x7 (TG0WDT_SYS_RESET),{strapped}"),
                "watchdog: reset 7\r\ndone\r\n".to_string()
            ),
        ],
        "{said:?}"
    );
    let led = changes_of(host, "led");
    assert_eq!(levels_of(&led), "L1L", "{led:?}");
    let high = led[2].0 - led[1].0;
    assert!((20 * MS..20 * MS + 250 * NS).contains(&high), "{led:?}");
}

#[test]
fn the_enable_button_of_an_esp32_starts_it_anew() {
    if !qemu_esp32() {
        return;
    }
    // The program counts its starts in a memory that only the power going
    // empties, and says which start it is before anything else.
    let mut host = esp32_board("tests/firmware/esp32/again.elf");
    let first = "again: start 1, reset 1: GPIO2 let go, GPIO4 pulled down\r\n";
    ok(&mut host, json!({"cmd": "step", "duration": "301ms"}));
    assert_eq!(said_once(&console(&mut host, "ESP1")), first);
    assert_eq!(part(&mut host, "LED1")["state"]["lit"], true);
    assert_eq!(part(&mut host, "ESP1")["state"]["boot"], 1);

    // Held, the button keeps the ESP32 in reset: it is off, its pins are
    // let go, and what ran is gone.
    ok(&mut host, json!({"cmd": "press", "id": "EN"}));
    let state = part(&mut host, "ESP1")["state"].clone();
    assert_eq!(
        state,
        json!({
            "powered": true, "reset": true, "on": false, "status": "off",
            "buttons": {"en": false, "boot": false},
        })
    );
    assert_eq!(part(&mut host, "LED1")["state"]["lit"], false);
    assert_eq!(console(&mut host, "ESP1"), "");
    let diagnostics = ok(&mut host, json!({"cmd": "diagnostics"}));
    assert_eq!(diagnostics[0]["code"], "in_reset", "{diagnostics}");
    assert_eq!(diagnostics.as_array().unwrap().len(), 1, "{diagnostics}");
    // However long that is, nothing is started.
    ok(&mut host, json!({"cmd": "step", "duration": "5ms"}));
    assert_eq!(status(&mut host, "ESP1"), "off");
    let refused = host.execute(json!({"cmd": "type", "id": "ESP1", "text": "x"}));
    assert_eq!(refused.unwrap_err().code, "not_running");

    // Let go, it starts again from the beginning: another start of this
    // ESP32, at that moment, and the first that its memory knows of.
    ok(&mut host, json!({"cmd": "release", "id": "EN"}));
    assert_eq!(status(&mut host, "ESP1"), "ready");
    ok(&mut host, json!({"cmd": "step", "duration": "301ms"}));
    let state = part(&mut host, "ESP1")["state"].clone();
    assert_eq!(state["status"], "running");
    assert_eq!(state["boot"], 2);
    assert_eq!(state["since_ps"], 306 * MS);
    assert_eq!(said_once(&console(&mut host, "ESP1")), first);
    // Its pins, from the first start on: pulled down as a chip's GPIO2
    // starts out, driven high by the program, let go while the button was
    // held, and the same again, as much later as the second start was.
    let led = changes_of(&mut host, "led");
    assert_eq!(levels_of(&led), "L1ZL1", "{led:?}");
    assert_eq!((led[2].0, led[3].0), (301 * MS, 306 * MS), "{led:?}");
    assert_eq!(led[4].0 - led[3].0, led[1].0, "{led:?}");
}

#[test]
fn an_esp32_starts_when_the_board_lets_go_of_its_enable_pin_not_when_the_step_ends() {
    if !qemu_esp32() {
        return;
    }
    // A square wave on the enable pin: low for the first millisecond of
    // every second. Nobody who looks at the end of a step sees any of that.
    let run = |cut: &&[u64]| {
        let mut host = esp32_board("examples/firmware/esp32/blink.elf");
        ok(
            &mut host,
            json!({"cmd": "clock", "target": "ESP1.EN", "period": "1s", "duty": 0.999}),
        );
        play(&mut host, &[], 303 * MS, cut);
        let first = seen(&mut host);
        // It is in reset again when a second has gone by, and starts over a
        // millisecond after that.
        play(&mut host, &[], 1001 * MS + 500 * US, cut);
        (first, part(&mut host, "ESP1")["state"].clone())
    };
    let seen = each_at_once(&[WHOLE, EVERY_SLICE], run);
    let (first, second) = &seen[0];
    assert_eq!(first["state"]["status"], "running");
    assert_eq!(first["state"]["boot"], 1);
    assert_eq!(
        first["state"]["since_ps"], MS,
        "started as its enable pin was let go, at 1 ms"
    );
    // And from there on it is as much later in everything that it does.
    let led = first["trace"][0]["changes"].as_array().unwrap();
    assert_eq!(led[1], json!([MS, "L"]), "{led:?}");
    assert_eq!(led[2], json!([MS + 300_322_960 * NS, "0"]), "{led:?}");
    assert_eq!(
        (&second["boot"], &second["since_ps"]),
        (&json!(2), &json!(1001 * MS))
    );
    assert_eq!(seen[0], seen[1]);
}

#[test]
fn every_pulse_on_the_enable_pin_of_an_esp32_starts_it_once_however_short_it_is() {
    if !qemu_esp32() {
        return;
    }
    // A clock on the enable pin: how long it is low, how long it is then
    // high, and how often. What starts as the pin goes high runs a slice
    // of 5 us at once, and the board has yet to get there: on its way the
    // pin goes low and high again.
    let clocks: [(u64, u64, u64); 5] = [
        // More than once in a slice.
        (US, US, 30),
        // Low for a nanosecond, long before the end of a slice.
        (NS, 3 * US - NS, 8),
        // Low at the very moment at which a slice ends.
        (US, SLICE, 8),
        // Low a little before that, and high at that very moment.
        (US, SLICE - US, 8),
        // High for a nanosecond: what is over then has only just started.
        (US - NS, NS, 8),
    ];
    // In one piece; in steps of which most end where the pin changes; and
    // in odd ones.
    let cuts: [&[u64]; 3] = [WHOLE, &[US], &[777 * NS, 1, 2_222_223, 13 * NS]];
    let ways: Vec<_> = clocks
        .iter()
        .flat_map(|clock| cuts.map(|cut| (*clock, cut)))
        .collect();
    let seen = each_at_once(&ways, |((low, high, times), cut)| {
        let mut host = bare_esp32("tests/firmware/esp32/pulse.elf");
        let period = low + high;
        let clock = json!({"cmd": "clock", "target": "ESP1.EN", "period": format!("{period}ps"),
                           "duty": *high as f64 / period as f64});
        ok(
            &mut host,
            json!({"cmd": "watch", "target": "ESP1.GPIO0", "name": "pulled"}),
        );
        ok(&mut host, clock);
        // To the middle of the last time that it is high.
        play(&mut host, &[], times * period - high / 2, cut);
        let state = part(&mut host, "ESP1")["state"].clone();
        (state, changes_of(&mut host, "pulled"))
    });
    for (((low, high, times), cut), (state, pulled)) in ways.iter().zip(seen) {
        let said = format!("low for {low} ps, high for {high} ps, in steps of {cut:?}");
        // Each time the pin goes high there is a start, at that moment, and
        // each time it goes low what was started is over: GPIO0, which the
        // chip pulls up, is pulled up in between and no longer.
        let goes_high = |n: u64| n * (low + high) + low;
        let mut expected = Vec::new();
        for n in 0..*times {
            expected.push((n * (low + high), "Z".to_string()));
            expected.push((goes_high(n), "H".to_string()));
        }
        assert_eq!(pulled, expected, "{said}");
        assert_eq!(state["status"], "running", "{said}");
        assert_eq!(state["boot"], *times, "{said}");
        assert_eq!(state["since_ps"], goes_high(times - 1), "{said}");
    }
}

#[test]
fn a_computer_starts_when_a_pin_of_another_lets_go_of_its_reset_pin_not_when_the_step_ends() {
    if !qemu_esp32() {
        return;
    }
    // GPIO2 of an ESP32 that blinks is wired to the enable pin of a second
    // ESP32 and, where there is a Spike, to the reset pin of a computer
    // module. The first drives it low when its program begins, 300 ms on,
    // and high a millisecond later, in the middle of a slice of its time:
    // that is when the other two start, however the board's time is cut.
    // (Until the program begins, the pin is pulled down by the first and
    // up by the others, which holds nobody in reset: they have all been
    // started once before.)
    let module = spike();
    let board = || {
        let mut host = bare_esp32("examples/firmware/esp32/blink.elf");
        let pulse = json!({"elf": "tests/firmware/esp32/pulse.elf"});
        for request in [
            json!({"cmd": "place", "kind": "esp32", "at": "I25", "firmware": pulse}),
            json!({"cmd": "connect", "a": "ESP1.GPIO2", "b": "ESP2.EN"}),
            json!({"cmd": "watch", "target": "ESP1.GPIO2", "name": "enable"}),
            json!({"cmd": "watch", "target": "ESP2.GPIO0", "name": "second"}),
        ] {
            ok(&mut host, request);
        }
        if module {
            let blink = json!({"elf": "examples/firmware/blink.elf"});
            for request in [
                json!({"cmd": "place", "kind": "power", "vcc": "T+1", "gnd": "T-1"}),
                json!({"cmd": "place", "kind": "computer", "at": "G47", "firmware": blink}),
                json!({"cmd": "connect", "a": "CPU1.VCC", "b": "T+"}),
                json!({"cmd": "connect", "a": "CPU1.GND", "b": "T-"}),
                json!({"cmd": "connect", "a": "ESP1.GPIO2", "b": "CPU1.RST"}),
                json!({"cmd": "watch", "target": "CPU1.GP0", "name": "module"}),
            ] {
                ok(&mut host, request);
            }
        }
        host
    };
    // In one piece, and in pieces of 777 ns from 301 ms on, of which two
    // end between the moment the pin goes high and the end of that slice.
    const ROUND: &[u64] = &{
        let mut steps = [777 * NS; 4001];
        steps[0] = 301 * MS;
        steps
    };
    let others: &[&str] = if module { &["ESP2", "CPU1"] } else { &["ESP2"] };
    let seen = each_at_once(&[WHOLE, ROUND], |cut| {
        let mut host = board();
        play(&mut host, &[], 303 * MS, cut);
        let said: Vec<String> = others.iter().map(|id| console(&mut host, id)).collect();
        let states: Vec<Json> = others
            .iter()
            .map(|id| part(&mut host, id)["state"].clone())
            .collect();
        let enable = changes_of(&mut host, "enable");
        (states, said, enable, seen(&mut host))
    });
    let (states, said, enable, _) = &seen[0];
    let (low, high) = (&enable[enable.len() - 2], &enable[enable.len() - 1]);
    assert_eq!(low, &(300_322_960 * NS, "0".to_string()), "{enable:?}");
    assert_eq!(high, &(301_323_412 * NS, "1".to_string()), "{enable:?}");
    for (id, state) in others.iter().zip(states) {
        assert_eq!(state["status"], "running", "{id}");
        assert_eq!(
            (&state["boot"], &state["since_ps"]),
            (&json!(2), &json!(high.0)),
            "{id} started when its reset pin was let go"
        );
    }
    // The module has had time to say that it has started anew.
    if module {
        assert!(said[1].starts_with("blink: LED on GP0"), "{:?}", said[1]);
    }
    assert!(seen[1] == seen[0], "in pieces it is not the same");
}

/// A full board with two computers of one kind on it, each with a program
/// that blinks an LED which is not there, and with an inverter and an OR
/// gate, `U1` and `U2`. An ESP32 supplies the rails; for two computer
/// modules there is a supply.
fn two_computers_and_two_gates(kind: &str) -> Host {
    let mut host = Host::default();
    host.set_dir(Some(top()));
    let connect = |a: &str, b: &str| json!({"cmd": "connect", "a": a, "b": b});
    let place = |kind: &str, at: &str| json!({"cmd": "place", "kind": kind, "at": at});
    let mut requests = vec![json!({"cmd": "new", "board": "full"})];
    match kind {
        "esp32" => requests.extend([
            place(kind, "I3"),
            place(kind, "I25"),
            json!({"cmd": "flash", "id": "ESP1", "elf": "examples/firmware/esp32/blink.elf"}),
            json!({"cmd": "flash", "id": "ESP2", "elf": "examples/firmware/esp32/blink.elf"}),
            connect("ESP1.3V3", "B+"),
            connect("ESP1.GND", "B-"),
        ]),
        _ => requests.extend([
            json!({"cmd": "place", "kind": "power", "vcc": "B+30", "gnd": "B-30"}),
            place(kind, "G3"),
            place(kind, "G25"),
            json!({"cmd": "flash", "id": "CPU1", "elf": "examples/firmware/blink.elf"}),
            json!({"cmd": "flash", "id": "CPU2", "elf": "examples/firmware/blink.elf"}),
            connect("CPU1.VCC", "B+"),
            connect("CPU1.GND", "B-"),
            connect("CPU2.VCC", "B+"),
            connect("CPU2.GND", "B-"),
        ]),
    }
    requests.extend([
        place("74HC04", "F47"),
        connect("U1.VCC", "B+"),
        connect("U1.GND", "B-"),
        place("74HC32", "F55"),
        connect("U2.VCC", "B+"),
        connect("U2.GND", "B-"),
    ]);
    for request in requests {
        ok(&mut host, request);
    }
    host
}

/// The kinds of computer that can be run here and that something else on
/// the board can put in reset: what the place command calls each, what
/// their ids begin with, their reset pin, and a pin that is high as soon as
/// one starts, whatever its program does.
fn resettable() -> Vec<[&'static str; 4]> {
    let mut kinds = Vec::new();
    if spike() {
        kinds.push(["computer", "CPU", "RST", "VIDEO"]);
    }
    if qemu_esp32() {
        kinds.push(["esp32", "ESP", "EN", "GPIO5"]);
    }
    kinds
}

#[test]
fn what_a_computer_does_to_its_pins_as_it_starts_acts_on_another_at_that_very_moment() {
    // A pin of the second computer that is high as soon as it starts, with
    // a resistor that has it low until then, and from there an OR gate to
    // the reset pin of the first: which would be low 9 ns after time
    // begins, if the second did not start. But it does, at once, and so the
    // first is not held in reset for a moment, and starts at once as well.
    // Not where the board next stops for whatever reason, which is where a
    // step ends.
    let cuts = [
        WHOLE,
        &[1, u64::MAX],
        &[2_500, u64::MAX],
        &[8 * NS, 2 * NS, 7 * US],
    ];
    for [kind, name, reset, high] in resettable() {
        let runs = each_at_once(&cuts, |cut| {
            let mut host = two_computers_and_two_gates(kind);
            let (first, second) = (format!("{name}1"), format!("{name}2"));
            for request in [
                json!({"cmd": "connect", "a": format!("{second}.{high}"), "b": "U2.1A"}),
                json!({"cmd": "connect", "a": "U2.1B", "b": "B-"}),
                json!({"cmd": "connect", "a": "U2.1A", "b": "J62"}),
                json!({"cmd": "place", "kind": "resistor", "a": "I62", "b": "I63", "ohms": 10_000}),
                json!({"cmd": "connect", "a": "J63", "b": "B-"}),
                json!({"cmd": "connect", "a": "U2.1Y", "b": format!("{first}.{reset}")}),
                json!({"cmd": "watch", "target": format!("{first}.{reset}"), "name": "reset"}),
            ] {
                ok(&mut host, request);
            }
            play(&mut host, &[], 20 * US, cut);
            let mut state = |id| part(&mut host, id)["state"].take();
            let states = [state(&first), state(&second)];
            (states, changes_of(&mut host, "reset"))
        });
        for (states, reset) in &runs {
            for state in states {
                assert_eq!(
                    (&state["status"], &state["boot"], &state["since_ps"]),
                    (&json!("running"), &json!(1), &json!(0)),
                    "{kind}: {states:?}"
                );
            }
            assert!(reset.iter().all(|(_, level)| level != "0"), "{reset:?}");
        }
        assert!(runs.iter().all(|run| *run == runs[0]), "{kind}: {runs:?}");
    }
}

#[test]
fn a_computer_that_holds_itself_in_reset_is_started_no_more_than_a_command_may_take() {
    // The same pin, and an inverter from there to the computer's own reset
    // pin: it is in reset a few nanoseconds after it starts, which lets go
    // of the pin, and it starts again. Time gets hardly anywhere, and each
    // start takes a program to be started.
    for [kind, name, reset, high] in resettable() {
        let mut host = two_computers_and_two_gates(kind);
        let id = format!("{name}1");
        for request in [
            json!({"cmd": "remove", "id": format!("{name}2")}),
            json!({"cmd": "connect", "a": format!("{id}.{high}"), "b": "U1.1A"}),
            json!({"cmd": "connect", "a": "U1.1Y", "b": format!("{id}.{reset}")}),
        ] {
            ok(&mut host, request);
        }
        for (request, code) in [
            (
                json!({"cmd": "settle", "max_events": 600_000}),
                "not_settled",
            ),
            (
                json!({"cmd": "step", "duration": "1ms", "max_events": 600_000}),
                "event_budget",
            ),
        ] {
            let refused = host.execute(request).unwrap_err();
            assert_eq!(refused.code, code, "{refused}");
            let expected = format!("{id} is started over and over, ");
            assert!(refused.message.contains(&expected), "{refused}");
        }
        let found = ok(&mut host, json!({"cmd": "diagnostics"}));
        let found = found.as_array().unwrap();
        let told = found.iter().find(|one| one["code"] == "reset_loop");
        assert_eq!(told.unwrap()["parts"], json!([id]), "{found:?}");
        // The first start of all, and twice one more than the twelve that
        // so many events are worth.
        assert_eq!(part(&mut host, &id)["state"]["boot"], 27);
        // With the inverter gone the last one goes on, and nothing is said
        // of it any more after a while.
        ok(&mut host, json!({"cmd": "remove", "id": "U1"}));
        ok(&mut host, json!({"cmd": "step", "duration": "200us"}));
        let state = part(&mut host, &id)["state"].take();
        assert_eq!(
            (&state["status"], &state["boot"]),
            (&json!("running"), &json!(27))
        );
        let found = ok(&mut host, json!({"cmd": "diagnostics"}));
        let found = found.as_array().unwrap();
        assert!(found.iter().all(|one| one["code"] != "reset_loop"));
    }
}

#[test]
fn a_command_that_could_not_end_names_the_computer_that_kept_it_and_none_put_right_before() {
    if !spike() {
        return;
    }
    // Two modules, of which the first holds itself in reset, until that is
    // put right; and then the second does. If the first was in reset just
    // then, it is started once more: one more than all of its starts before.
    let settle = json!({"cmd": "settle", "max_events": 500_000});
    let step = json!({"cmd": "step", "duration": "1ms", "max_events": 500_000});
    for (command, code, in_reset) in [
        (&settle, "not_settled", false),
        (&settle, "not_settled", true),
        (&step, "event_budget", false),
        (&step, "event_budget", true),
    ] {
        let mut host = two_computers_and_two_gates("computer");
        for (id, input, output) in [("CPU1", "U1.1A", "U1.1Y"), ("CPU2", "U1.2A", "U1.2Y")] {
            let connect = |a: &str, b: &str| json!({"cmd": "connect", "a": a, "b": b});
            ok(&mut host, connect(&format!("{id}.VIDEO"), input));
            let wire = ok(&mut host, connect(output, &format!("{id}.RST")))["id"].take();
            let refused = host.execute(command.clone()).unwrap_err();
            assert_eq!(refused.code, code, "{refused}");
            let expected = format!("{id} is started over and over, ");
            assert!(refused.message.contains(&expected), "{refused}");
            while in_reset && part(&mut host, id)["state"]["status"] == "running" {
                ok(&mut host, json!({"cmd": "step", "duration": "1ns"}));
            }
            ok(&mut host, json!({"cmd": "remove", "id": wire}));
        }
    }
}

#[test]
fn a_computer_that_came_to_rest_while_the_command_went_on_is_not_what_kept_it() {
    if !spike() {
        return;
    }
    // The first of two modules is reset every 3 us, and after 200 us never
    // again; the second every 150 us for good. When the command has had as
    // many such starts as it may take, most of them were of the first, and
    // that has been running for five milliseconds.
    let mut host = two_computers_and_two_gates("computer");
    for request in [
        json!({"cmd": "connect", "a": "U2.1Y", "b": "CPU1.RST"}),
        json!({"cmd": "clock", "target": "U2.1A", "period": "3us"}),
        json!({"cmd": "clock", "target": "U2.1B", "period": "50ms", "duty": 0.996}),
        json!({"cmd": "clock", "target": "CPU2.RST", "period": "150us"}),
    ] {
        ok(&mut host, request);
    }
    let step = json!({"cmd": "step", "duration": "40ms"});
    let refused = host.execute(step).unwrap_err();
    assert_eq!(refused.code, "event_budget", "{refused}");
    let expected = "CPU2 is started over and over, 35 times since the command began, each within \
                    200us of the last (and other computers 66 times). Pass max_events";
    assert!(refused.message.contains(expected), "{refused}");
}

#[test]
fn a_settle_names_the_computer_that_kept_it_also_after_other_events() {
    if !spike() {
        return;
    }
    // Two modules that switch each other off and on at one moment, as those
    // of the next test do; but from when the second of two gates in a row
    // has its output low. By then the settle has taken an event of those that
    // it may take, and it is still as many starts that it may take in all.
    let mut host = Host::default();
    host.set_dir(Some(top()));
    let blink = json!({"elf": "examples/firmware/blink.elf"});
    let connect = |a: &str, b: &str| json!({"cmd": "connect", "a": a, "b": b});
    for request in [
        json!({"cmd": "new", "board": "full"}),
        json!({"cmd": "place", "kind": "power", "vcc": "B+30", "gnd": "B-30"}),
        json!({"cmd": "place", "kind": "computer", "at": "G3", "firmware": blink}),
        json!({"cmd": "place", "kind": "computer", "at": "G25", "firmware": blink}),
        json!({"cmd": "place", "kind": "74HC04", "at": "F47"}),
        connect("U1.VCC", "B+"),
        connect("U1.GND", "B-"),
        connect("CPU1.VCC", "B+"),
        connect("CPU2.VCC", "CPU1.VIDEO"),
        connect("CPU2.VIDEO", "CPU1.GND"),
        connect("U1.1Y", "U1.2A"),
        connect("U1.2Y", "CPU2.GND"),
        json!({"cmd": "drive", "target": "CPU1.GND", "value": 0}),
        json!({"cmd": "drive", "target": "U1.1A", "value": 1}),
        json!({"cmd": "settle"}),
        json!({"cmd": "drive", "target": "U1.1A", "value": 0}),
    ] {
        ok(&mut host, request);
    }
    let settle = json!({"cmd": "settle", "max_events": 1_000_000});
    let refused = host.execute(settle).unwrap_err();
    assert_eq!(refused.code, "not_settled", "{refused}");
    let expected = "CPU1 is started over and over, 11 times since the command began, each within \
                    200us of the last (and other computers 10 times)";
    assert!(refused.message.ends_with(expected), "{refused}");
}

#[test]
fn computers_that_switch_each_other_off_and_on_at_one_moment_do_not_hold_a_command_for_ever() {
    if !spike() {
        return;
    }
    // The first of two modules supplies the second with its VIDEO pin,
    // which is high as soon as it starts. The second has its own on the
    // ground of the first: against what holds that low, it leaves the first
    // without a ground. So the first is off, and then the second, and so
    // the first is on again: with no chip in between that would take its
    // time, all of it at one moment.
    let mut host = Host::default();
    host.set_dir(Some(top()));
    let blink = json!({"elf": "examples/firmware/blink.elf"});
    for request in [
        json!({"cmd": "new", "board": "full"}),
        json!({"cmd": "place", "kind": "power", "vcc": "B+30", "gnd": "B-30"}),
        json!({"cmd": "place", "kind": "computer", "at": "G3", "firmware": blink}),
        json!({"cmd": "place", "kind": "computer", "at": "G25", "firmware": blink}),
        json!({"cmd": "connect", "a": "CPU1.VCC", "b": "B+"}),
        json!({"cmd": "drive", "target": "CPU1.GND", "value": 0}),
        json!({"cmd": "connect", "a": "CPU2.VCC", "b": "CPU1.VIDEO"}),
        json!({"cmd": "connect", "a": "CPU2.GND", "b": "B-"}),
        json!({"cmd": "place", "kind": "switch", "id": "SW1", "a": "A60", "b": "A62", "closed": true}),
        json!({"cmd": "connect", "a": "CPU2.VIDEO", "b": "A60"}),
        json!({"cmd": "connect", "a": "A62", "b": "CPU1.GND"}),
    ] {
        ok(&mut host, request);
    }
    for (request, code) in [
        (
            json!({"cmd": "step", "duration": "1us", "max_events": 0}),
            "event_budget",
        ),
        (json!({"cmd": "settle", "max_events": 0}), "not_settled"),
    ] {
        let refused = host.execute(request).unwrap_err();
        assert_eq!(refused.code, code, "{refused}");
        assert!(refused.message.contains("over and over"), "{refused}");
    }
    assert_eq!(ok(&mut host, json!({"cmd": "state"}))["time_ps"], 0);
    // It is not said to have got as far as it is, either: what is on the
    // board then is not what there is of computers.
    let ran = host.advance(0, 0, None);
    assert_eq!((ran.reached, ran.busy), (false, true));
    // With the switch open, both of them run.
    ok(
        &mut host,
        json!({"cmd": "set_switch", "id": "SW1", "closed": false}),
    );
    ok(&mut host, json!({"cmd": "step", "duration": "1us"}));
    for id in ["CPU1", "CPU2"] {
        let state = part(&mut host, id)["state"].take();
        assert_eq!(
            (&state["status"], &state["since_ps"]),
            (&json!("running"), &json!(0))
        );
    }
    // Nor do they at the last moment that there is. (With both of them off,
    // it is one step to there.)
    for request in [
        json!({"cmd": "drive", "target": "CPU1.GND", "value": 1}),
        json!({"cmd": "step", "duration": u64::MAX / 1000}),
        json!({"cmd": "drive", "target": "CPU1.GND", "value": 0}),
        json!({"cmd": "set_switch", "id": "SW1", "closed": true}),
    ] {
        ok(&mut host, request);
    }
    assert_eq!(host.session().sim().time(), u64::MAX);
    let ran = host.advance(u64::MAX, 0, None);
    assert_eq!((ran.reached, ran.busy), (false, true));
}

#[test]
fn what_an_esp32_writes_to_its_flash_is_kept_until_it_is_flashed_anew() {
    if !qemu_esp32() {
        return;
    }
    // The program keeps the number of its start in the flash: it reads the
    // one before, prints which start this is, and writes that.
    let elf = "tests/firmware/esp32/flash.elf";
    let start = |n: u32| format!("flash: start {n}\r\nflash: wrote {n}\r\ndone\r\n");
    // What is done between two starts, and which start the second then is.
    type Between = (&'static str, fn(&mut Host), u32);
    let between: [Between; 5] = [
        // The button on the enable pin starts the ESP32 again and leaves
        // its flash as it is, as on a board.
        (
            "the enable button",
            |host| {
                for request in ["press", "release"] {
                    ok(host, json!({"cmd": request, "id": "EN"}));
                }
            },
            2,
        ),
        // Flashed, it has what the file has, even when that is the same
        // file as before.
        (
            "flashed with the same file",
            |host| {
                let elf = "tests/firmware/esp32/flash.elf";
                ok(host, json!({"cmd": "flash", "id": "ESP1", "elf": elf}));
            },
            1,
        ),
        // A run from time zero starts from the file.
        (
            "reset",
            |host| {
                ok(host, json!({"cmd": "reset"}));
            },
            1,
        ),
        // Its firmware changed by any other edit, and changed back.
        (
            "other firmware and back",
            |host| {
                let other = json!({"elf": "tests/firmware/esp32/pulse.elf"});
                ok(
                    host,
                    json!({"cmd": "update", "id": "ESP1", "firmware": other}),
                );
                ok(host, json!({"cmd": "undo"}));
            },
            1,
        ),
        (
            "taken off the board and put back",
            |host| {
                ok(host, json!({"cmd": "remove", "id": "ESP1"}));
                ok(host, json!({"cmd": "undo"}));
            },
            1,
        ),
    ];
    each_at_once(&between, |(what, between, then)| {
        let mut host = esp32_board(elf);
        ok(&mut host, json!({"cmd": "step", "duration": "301ms"}));
        assert_eq!(said_once(&console(&mut host, "ESP1")), start(1), "{what}");
        between(&mut host);
        ok(&mut host, json!({"cmd": "step", "duration": "301ms"}));
        assert_eq!(
            said_once(&console(&mut host, "ESP1")),
            start(*then),
            "{what}"
        );
    });
}

#[test]
fn an_esp32_reads_the_same_from_its_flash_on_one_two_and_four_lines() {
    if !qemu_esp32() {
        return;
    }
    // The first word of the program's own image, read with each of the
    // flash's commands: with as many clock cycles between the address and
    // the data as the command wants, with one more and with two more,
    // which is what ESP-IDF adds for a flash at 40 and at 80 MHz. The
    // program says of each whether it gave what a plain read gives.
    let ways = [
        "plain",
        "fast",
        "dual output",
        "quad output",
        "dual",
        "quad",
        "dual by the ROM",
        "quad by the ROM",
        "quad with a long address",
    ];
    let mut host = esp32_board("tests/firmware/esp32/quad.elf");
    ok(&mut host, json!({"cmd": "step", "duration": "303ms"}));
    let said = said_once(&console(&mut host, "ESP1"));
    let (first, rest) = said.split_once("\r\n").unwrap();
    let word = first.strip_prefix("quad: the flash has ");
    let word: u32 = word.expect(first).parse().unwrap();
    assert_eq!(word & 0xff, 0xe9, "an image begins with 0xe9: {first}");
    let same: Vec<String> = ways
        .iter()
        .map(|way| format!("{way} same same same\r\n"))
        .collect();
    assert_eq!(rest, format!("{}done\r\n", same.concat()));
}

#[test]
fn what_an_esp32_receives_beyond_its_spi_buffer_goes_round_it_and_nowhere_else() {
    if !qemu_esp32() {
        return;
    }
    // A transfer can be told to have 2 MB, and the controller's buffer has
    // 64 bytes. What was over once went into QEMU's own memory, and a page
    // program sent what it found there, which was not the same in any two
    // runs. The program looks at other devices after each read, and goes
    // on to use one: so that a QEMU which got over it by luck is told from
    // one that is whole. Nor does an address go beyond the register that it
    // is sent from, or a length have more bits than its register.
    let mut boards = the_same_every_way(
        cuts(),
        || esp32_board("tests/firmware/esp32/beyond.elf"),
        &[],
        303 * MS,
    );
    let read: Vec<String> = [64, 100, 128, 4096, 65536, 2 << 20]
        .iter()
        .map(|bytes| format!("beyond: {bytes} bytes read: the last 64 of them\r\n"))
        .collect();
    assert_eq!(
        said_once(&console(&mut boards[0], "ESP1")),
        read.concat()
            + "beyond: the last sector is erased\r\n\
               beyond: 255 bytes written: the buffer four times\r\n\
               beyond: received while sending: zeros\r\n\
               beyond: 64 sent and 4 received: the first 4 are zeros\r\n\
               beyond: 4 sent and 8 received: 4 of them in the flash, and zeros\r\n\
               beyond: 40 bits of address: read, sector erased, block erased\r\n\
               beyond: 64 bits of address: the register, and zeros\r\n\
               beyond: the longest transfer: 16777215 16777215\r\n\
               done\r\n"
    );
}

#[test]
fn an_esp32_gets_over_what_its_registers_have_no_room_or_no_meaning_for() {
    if !qemu_esp32() {
        return;
    }
    // Lengths for the RSA accelerator with bits set that its registers do
    // not have, AES started before it was given a mode, an I2C controller
    // told to send more bytes than it has and given a seventeenth command
    // where it keeps sixteen, the flash encryption, which once took 32 bytes
    // out of 16, and a fourth clock where there are three. The two results
    // of RSA are 3 to the power of 5 and 27 times 9, that of AES is the
    // first word of a zero encrypted with a key of zeros, and 128 is the I2C
    // controller's word for being through. What is in the flash is what
    // Espressif's own tool makes of the same bytes.
    let mut boards = the_same_every_way(
        cuts(),
        || esp32_board("tests/firmware/esp32/registers.elf"),
        &[],
        303 * MS,
    );
    assert_eq!(
        said_once(&console(&mut boards[0], "ESP1")),
        "rsa: 243 243\r\naes: 3561744742\r\ni2c: 128 128 128 1\r\nseventeenth: 0 128\r\n\
         flash: 3455403936 173837065\r\nclocks: they go on\r\ndone\r\n"
    );
}

#[test]
fn a_write_to_a_register_that_a_chip_gets_over_neither_ends_qemu_nor_hangs_it() {
    if !qemu_esp32() {
        return;
    }
    // A write to the random number generator, which is only there to be
    // read, once jumped to address 0. RSA with a modulus of 0, which is
    // what its memory holds after a start, had a library end QEMU, or never
    // said that it was through. A list of data for an SD card that has no
    // end and no data was gone through for ever. And a watchdog with a
    // prescaler of 0 or with stages of no time was due again whenever it
    // fired. (These two are the last things the program does: a QEMU that
    // hangs there keeps the host waiting for ten minutes, and one that has
    // the other faults as well fails here at once.) The 42 is 6 times 7, and
    // the 10 are tenths of a millisecond, which is what the watchdog was set
    // to.
    let mut boards = the_same_every_way(
        cuts(),
        || esp32_board("tests/firmware/esp32/harmless.elf"),
        &[],
        303 * MS,
    );
    assert_eq!(
        said_once(&console(&mut boards[0], "ESP1")),
        "random: goes on\r\npower: 0 0\r\nproduct: 0 0 0 42\r\n\
         descriptors: 1 0 0\r\nwatchdog: 10 0\r\nround and round: 0\r\ndone\r\n"
    );
}

#[test]
fn an_esp32s_qemu_says_nothing_of_what_its_firmware_gets_wrong() {
    if !qemu_esp32() {
        return;
    }
    // The program makes one of each of the mistakes that this QEMU notices:
    // it reads the serial port when nothing has arrived, sends more over
    // I2C than there is room for, and the like. Each was a line on QEMU's
    // standard error once, sixty megabytes a second from a program that
    // did it in a loop. What QEMU says is not on the board to be seen, so
    // this runs it without one: for 200 ms after the ROM's 300, which is
    // what this QEMU takes to burn an eFuse and to read them again.
    let kept = kept_with("tests/firmware/esp32/mistakes.elf");
    let mut emulator = without_a_board(&kept, &esp32::locate().unwrap());
    let said = run_until_it_says(&mut emulator, "done\r\n", 502 * MS);
    assert_eq!(said_once(&said), "done\r\n");
    assert_eq!(emulator.complaints(), "");
}

#[test]
fn an_esp32_finds_in_its_memory_what_it_has_just_written_to_its_flash() {
    if !qemu_esp32() {
        return;
    }
    // QEMU sends what is written to the flash to a file, and shows the flash
    // in the processor's memory from that file: which it once read without
    // waiting, so that a slow disk had the program find what was there
    // before. Here the disk is slow every time: a script stands in for QEMU
    // and starts it with one word more. Erasing the sector goes through at
    // once, and the number that is then written takes most of a second.
    let kept = kept_with("tests/firmware/esp32/mapped.elf");
    let mut qemu = esp32::locate().unwrap();
    let binary = qemu.binary.display().to_string().replace('\'', r"'\''");
    let script = format!(
        r#"#!/bin/sh
for word; do
    shift
    case $word in *,if=mtd,format=raw) word=$word,throttling.bps-write=5000 ;; esac
    set -- "$@" "$word"
done
exec '{binary}' "$@"
"#
    );
    qemu.binary = kept.flash().with_file_name("slow-disk");
    // (A shell writes it. Were it this process, a machine that another test
    // starts meanwhile could still have it open, and it could not be run.)
    let written = std::process::Command::new("sh")
        .args(["-c", r#"printf %s "$1" > "$2" && chmod 700 "$2""#, "sh"])
        .args([script.as_ref(), qemu.binary.as_os_str()])
        .status();
    assert!(written.unwrap().success());
    let mut emulator = without_a_board(&kept, &qemu);
    let said = run_until_it_says(&mut emulator, "done\r\n", 310 * MS);
    assert_eq!(said_once(&said), "mapped: 12345678\r\ndone\r\n");
}

#[test]
fn an_esp32s_qemu_gives_back_the_memory_that_it_multiplies_in() {
    if !qemu_esp32() {
        return;
    }
    // One RSA multiplication after the other, and a dot for every thousand.
    // QEMU once kept some of the memory of each: a program that did nothing
    // else had it grow by more than 100 MB a second.
    let kept = kept_with("tests/firmware/esp32/products.elf");
    let mut emulator = without_a_board(&kept, &esp32::locate().unwrap());
    let drive = format!("file={},if=mtd,format=raw", kept.flash().display());
    let mut after = |thousands: usize| -> u64 {
        run_until_it_says(&mut emulator, &".".repeat(thousands), 400 * MS);
        let process = std::fs::read_dir("/proc")
            .unwrap()
            .flatten()
            .map(|process| process.path())
            .find(|process| {
                let command = std::fs::read(process.join("cmdline")).unwrap_or_default();
                let mut words = command.split(|&byte| byte == 0);
                words.any(|word| word == drive.as_bytes())
            })
            .expect("a process with that flash");
        let status = std::fs::read_to_string(process.join("status")).unwrap();
        let own = status
            .lines()
            .find_map(|line| line.strip_prefix("RssAnon:"));
        own.unwrap().trim_end_matches("kB").trim().parse().unwrap()
    };
    let (soon, late) = (after(2), after(60));
    assert!(
        late < soon + 1024,
        "{soon} kB after 2000 of them, {late} kB after 60000 more"
    );
}

/// What an ESP32 keeps, with this program in its flash. It is there until
/// it is dropped.
fn kept_with(elf: &str) -> esp32::Kept {
    let elf = std::fs::read(top().join(elf)).unwrap();
    esp32::Kept::new(&esp32::flash_of_elf(&elf).unwrap()).unwrap()
}

/// An ESP32's machine with no board around it, for what a board does not
/// show.
fn without_a_board(kept: &esp32::Kept, qemu: &Qemu) -> Emulator {
    let boot = esp32::Boot {
        flash: kept.flash(),
        efuses: kept.efuses(),
        strap: 0x13,
    };
    esp32::start(qemu, &boot).unwrap()
}

/// Let such a machine run until the last that it has printed is `text`, but
/// not longer than until `most` picoseconds: all that it has printed.
fn run_until_it_says(emulator: &mut Emulator, text: &str, most: u64) -> String {
    let mut console = Vec::new();
    while !console.ends_with(text.as_bytes()) {
        let time = emulator.time();
        let said = String::from_utf8_lossy(&console);
        assert!(time < most / NS, "{text:?} is not in {said:?}");
        let ran = emulator.run(time + 100 * US / NS, esp32::PULLED_UP);
        assert_eq!(ran.over, None, "{said:?}");
        emulator.read_console(&mut console);
    }
    String::from_utf8(console).unwrap()
}

/// What a program printed that the power started and that then restarted
/// the ESP32 once: before that, and after it.
fn said_twice(console: &str) -> [String; 2] {
    let starts = starts(console);
    let why = |reset| format!("rst:{reset},boot:0x13 (SPI_FAST_FLASH_BOOT)");
    assert_eq!(starts.len(), 2, "{console:?}");
    assert_eq!(starts[0].0, why("0x1 (POWERON_RESET)"));
    assert_eq!(starts[1].0, why("0x3 (SW_RESET)"));
    [starts[0].1.clone(), starts[1].1.clone()]
}

#[test]
fn an_esp32s_alarm_that_is_passed_when_it_is_set_comes_at_once() {
    if !qemu_esp32() {
        return;
    }
    // An alarm on a timer that is past it already never came, and a program
    // that waited for it waited for ever. Alarms that are centuries away came
    // at once. The numbers are how many microseconds alarms took to come that
    // are set late, on time, and put off or brought forward; what becomes of
    // an interrupt that is enabled after its alarm; and what a timer counts
    // while its settings are written over and over and its clock changes. A
    // restart leaves nothing of any of it.
    let mut boards = the_same_every_way(
        cuts(),
        || esp32_board("tests/firmware/esp32/alarms.elf"),
        &[],
        670 * MS,
    );
    assert_eq!(
        said_twice(&console(&mut boards[0], "ESP1")),
        [
            "late: 0 0 0 0 0 0 0 0\r\non time: 50 300 100\r\n\
             changed on the way: 200 90 150 900 500\r\nover the end: 100 100\r\n\
             a thousand of 7: 7000\r\nfar: none none none none none\r\ntold later: 0 1 0 0\r\n\
             ticks: 10\r\nclock: 10 10 30 2500\r\ndone\r\n",
            "after a restart: 0 0 0 0 0\r\ndone\r\n"
        ]
    );
}

#[test]
fn the_two_old_timers_of_an_esp32_count_as_fast_as_they_are_told_to() {
    if !qemu_esp32() {
        return;
    }
    // With a tick in 16 or 256 of their clock's they counted up to a hundred
    // times too fast, and twice too fast until something was written to the
    // clock's register; and the alarm of one that was off came all the same.
    // The numbers are microseconds, to the nearest 10: what each of the two
    // counts in 2000 before that and at each of its three rates, and after
    // how many its alarm comes; and the same with the count set back, the
    // alarm put off and the clock changed on the way. A restart leaves
    // nothing of it.
    let mut boards = the_same_every_way(
        cuts(),
        || esp32_board("tests/firmware/esp32/frc.elf"),
        &[],
        650 * MS,
    );
    assert_eq!(
        said_twice(&console(&mut boards[0], "ESP1")),
        [
            "at first: 2000 2000\r\ncounts: 2000 2000 2000 2000 2000 2000\r\n\
             alarms: 2000 2000 2000\r\noff: none\r\n\
             from 0 again: 600\r\nput off: 800\r\nclock: 160 160 2000\r\n",
            "after a restart: 0 0 0 0\r\ndone\r\n"
        ]
    );
}

#[test]
fn whatever_comes_within_a_slice_of_an_esp32_is_at_its_moment_and_moves_no_turn() {
    if !qemu_esp32() {
        return;
    }
    // The first processor sleeps over and over in the middle of its turns,
    // while the second is busy. Then a watchdog resets the chip, where a
    // slice of the second's begins. The program that this starts asks for a
    // restart with the last instruction of a slice.
    let board = || {
        let mut host = esp32_board("tests/firmware/esp32/turns.elf");
        let request = json!({"cmd": "watch", "target": "ESP1.GPIO4", "name": "second"});
        ok(&mut host, request);
        host
    };
    let mut boards = the_same_every_way(cuts(), board, &[], 905 * MS);
    let host = &mut boards[0];
    let starts = starts(&console(host, "ESP1"));
    let said: Vec<&str> = starts.iter().map(|(_, said)| said.as_str()).collect();
    assert_eq!(said, ["turns\r\n", "", "done\r\n"], "{starts:?}");

    // Each processor turns a pin over, in slices of its own alone. (What the
    // last instruction of a slice does is where the slice ends.)
    let (first, second) = (changes_of(host, "led"), changes_of(host, "second"));
    let (turned, resets) = first.split_at(first.len() - 4);
    for (changes, turn) in [(turned, 0), (&second[..], 1)] {
        let slices = changes[1..].iter().map(|(time, _)| (time - 1) / SLICE % 2);
        assert!(slices.clone().all(|slice| slice == turn), "{changes:?}");
        assert!(slices.count() > 300, "{changes:?}");
    }

    // Each reset lets go of a pin that was driven high: the watchdog's 1005
    // us later, and the program's own at the very end of a slice.
    assert_eq!(levels_of(resets), "1L1L");
    let [(set, _), (reset, _), _, (restart, _)] = resets else {
        unreachable!()
    };
    assert_eq!(reset / SLICE % 2, 1);
    assert!((1005 * US..1005 * US + 250 * NS).contains(&(reset - set)));
    assert_eq!(restart % SLICE, 0, "not with the last instruction");
    // A board that is stopped there finds the pin let go already.
    let mut host = board();
    let lit = |host: &mut Host| part(host, "LED1")["state"]["lit"] == true;
    play(&mut host, &[], restart - NS, WHOLE);
    assert!(lit(&mut host));
    play(&mut host, &[], *restart, WHOLE);
    assert!(!lit(&mut host));
}

#[test]
fn what_the_last_instruction_of_a_slice_does_to_a_pin_is_seen_in_the_next_slice() {
    if !qemu_esp32() {
        return;
    }
    // The first processor turns GPIO2 over 1250 times, each time one
    // instruction later in a slice of its time than the time before; a
    // wire takes that to GPIO32, and the second processor has GPIO33 do
    // what GPIO32 does.
    let mut boards = the_same_every_way(
        cuts(),
        || {
            let mut host = esp32_board("tests/firmware/esp32/sweep.elf");
            for request in [
                json!({"cmd": "connect", "a": "ESP1.GPIO2", "b": "ESP1.GPIO32"}),
                json!({"cmd": "watch", "target": "ESP1.GPIO33", "name": "second"}),
            ] {
                ok(&mut host, request);
            }
            host
        },
        &[],
        316 * MS,
    );
    let host = &mut boards[0];
    assert_eq!(said_once(&console(host, "ESP1")), "sweep\r\ndone\r\n");
    let (first, second) = (changes_of(host, "led"), changes_of(host, "second"));
    let turns = "10".repeat(625);
    assert_eq!(levels_of(&first), format!("L0{turns}"));
    assert_eq!(levels_of(&second), format!("Z0{turns}"));
    // The second processor sees each change where its own next slice
    // begins, which is where the slice of the change ends: so up to 5 us
    // later, and at once when the change was made by the last instruction
    // of a slice, whose end is the end of the slice. (There is one such
    // among them. Told to the board a slice late, it would be seen two
    // slices late, or not at all.)
    let mut at_an_end = 0;
    for ((made, _), (seen, _)) in first[2..].iter().zip(&second[2..]) {
        let ends = made.div_ceil(SLICE) * SLICE;
        assert!(
            (ends..ends + 100 * NS).contains(seen),
            "made at {made} ps, seen at {seen} ps"
        );
        at_an_end += u32::from(*made == ends);
    }
    assert_eq!(at_an_end, 1);
}

/// The line that strap.elf prints: what the chip is strapped to, as it
/// reads it in its own register.
fn strapped_to(strap: u8) -> String {
    let pins = ["GPIO12", "GPIO0", "GPIO2", "GPIO4", "GPIO15", "GPIO5"];
    let bits = (0..6).map(|n| format!("{} {}", pins[n], strap >> (5 - n) & 1));
    let bits: Vec<String> = bits.collect();
    format!("strap {strap:#04x}: {}\r\n", bits.join(", "))
}

#[test]
fn an_esp32_is_strapped_by_what_is_on_six_of_its_pins_as_it_starts() {
    if !qemu_esp32() {
        return;
    }
    // What is on the board, and what that straps the chip to.
    type Board = (fn(&mut Host), u8);
    let boards: [Board; 4] = [
        // Nothing but a button from GPIO0 to ground that nobody presses:
        // the chip's own pulls decide, as on a bare board.
        (
            |host| esp32_switch(host, "button", "BOOT", "GPIO0", "B-", 24),
            0x13,
        ),
        // Each of the six but GPIO0 held the other way: by wires, by
        // switches that are closed, by a button that is held.
        (
            |host| {
                esp32_switch(host, "switch", "S2", "GPIO2", "B+", 24);
                esp32_switch(host, "button", "S4", "GPIO4", "B+", 26);
                esp32_switch(host, "switch", "S5", "GPIO5", "B-", 28);
                for request in [
                    json!({"cmd": "connect", "a": "ESP1.GPIO12", "b": "B+"}),
                    json!({"cmd": "connect", "a": "ESP1.GPIO15", "b": "B-"}),
                    json!({"cmd": "set_switch", "id": "S2", "closed": true}),
                    json!({"cmd": "set_switch", "id": "S5", "closed": true}),
                    json!({"cmd": "press", "id": "S4"}),
                ] {
                    ok(host, request);
                }
            },
            0x3c,
        ),
        // GPIO5, which the chip pulls up, wired to GPIO4, which it pulls
        // down, and to nothing else: each is read as the chip pulls it.
        (
            |host| {
                ok(
                    host,
                    json!({"cmd": "connect", "a": "ESP1.GPIO5", "b": "ESP1.GPIO4"}),
                );
            },
            0x13,
        ),
        // GPIO0 held low, by a button, and GPIO2 high: with GPIO0 low a
        // chip waits for a program, as a rule, but with these two its ROM
        // starts the one in the flash all the same.
        (
            |host| {
                esp32_switch(host, "button", "BOOT", "GPIO0", "B-", 24);
                for request in [
                    json!({"cmd": "connect", "a": "ESP1.GPIO2", "b": "B+"}),
                    json!({"cmd": "press", "id": "BOOT"}),
                ] {
                    ok(host, request);
                }
            },
            0x0b,
        ),
    ];
    let mut seen = each_at_once(&boards, |(wire, strap)| {
        let mut host = bare_esp32("tests/firmware/esp32/strap.elf");
        wire(&mut host);
        ok(&mut host, json!({"cmd": "step", "duration": "301ms"}));
        // The board says what it strapped the chip to, and the chip what
        // it finds itself strapped to.
        let state = part(&mut host, "ESP1")["state"].clone();
        assert_eq!(
            (&state["status"], &state["strap"]),
            (&json!("running"), &json!(strap))
        );
        let said = console(&mut host, "ESP1");
        assert!(said.ends_with(&strapped_to(*strap)), "{said:?}");
        (said, ok(&mut host, json!({"cmd": "diagnostics"})))
    });
    // The ROM says how it was strapped as well.
    let said = starts(&seen[0].0);
    assert_eq!(
        said[0].0,
        "rst:0x1 (POWERON_RESET),boot:0x13 (SPI_FAST_FLASH_BOOT)"
    );
    assert_eq!(seen[0].1, json!([]));
    let said = starts(&seen[2].0);
    assert_eq!(
        said[0].0,
        "rst:0x1 (POWERON_RESET),boot:0x13 (SPI_FAST_FLASH_BOOT)"
    );
    assert_eq!(seen[2].1, json!([]));
    // With GPIO15 low it says nothing at all as it starts: the program's
    // line is the first on the console. And GPIO12 high is something to
    // know of.
    assert_eq!(seen[1].0, strapped_to(0x3c));
    let found = seen[1].1.take();
    assert_eq!(found.as_array().unwrap().len(), 1, "{found}");
    assert_eq!(
        found[0],
        json!({
            "severity": "warning",
            "code": "flash_voltage",
            "message": "ESP1 (ESP32) started with GPIO12 high: on a real ESP32-WROOM-32E that \
                        sets the supply of the flash to 1.8 V, and the module does not start. \
                        Here it starts all the same",
            "parts": ["ESP1"],
        })
    );
    // With GPIO0 low and GPIO2 high the ROM names another way of starting
    // from the flash, and the program has run: nothing is said of a chip
    // that waits for a program, because this one does not.
    let said = starts(&seen[3].0);
    assert_eq!(
        said[0].0,
        "rst:0x1 (POWERON_RESET),boot:0xb (HSPI_FLASH_BOOT)"
    );
    assert_eq!(seen[3].1, json!([]));
}

#[test]
fn a_resistor_straps_an_esp32_against_the_pull_of_the_chip_itself() {
    if !qemu_esp32() {
        return;
    }
    // Resistors of 10 kOhm from pads to a rail, what they strap the chip
    // to, and what is said of that. The chip's own pulls are weaker than any
    // resistor that a circuit has, and do not count where there is one.
    type Board = (
        &'static [(&'static str, &'static str)],
        u8,
        Option<&'static str>,
    );
    let boards: [Board; 5] = [
        // Each of the six against the chip's pull. (GPIO0 low and GPIO2
        // high start the program in the flash.)
        (
            &[
                ("GPIO12", "B+"),
                ("GPIO0", "B-"),
                ("GPIO2", "B+"),
                ("GPIO4", "B+"),
                ("GPIO15", "B-"),
                ("GPIO5", "B-"),
            ],
            0x2c,
            Some("flash_voltage"),
        ),
        // Each of the six with it, which is what is there without them.
        (
            &[
                ("GPIO12", "B-"),
                ("GPIO0", "B+"),
                ("GPIO2", "B-"),
                ("GPIO4", "B-"),
                ("GPIO15", "B+"),
                ("GPIO5", "B+"),
            ],
            0x13,
            None,
        ),
        // A pull-up on GPIO12, the well-known way to have a real module not
        // start.
        (&[("GPIO12", "B+")], 0x33, Some("flash_voltage")),
        // One from GPIO0 to ground does what a button there does that is
        // held.
        (&[("GPIO0", "B-")], 0x03, Some("download_mode")),
        // A pull-up on GPIO2, for a card or a sensor: seen, and harmless
        // as long as GPIO0 is high.
        (&[("GPIO2", "B+")], 0x1b, None),
    ];
    each_at_once(&boards, |(resistors, strap, warned)| {
        let mut host = bare_esp32("tests/firmware/esp32/strap.elf");
        for ((pin, rail), column) in resistors.iter().zip((24..).step_by(2)) {
            for request in [
                json!({"cmd": "connect", "a": format!("ESP1.{pin}"), "b": format!("J{column}")}),
                json!({"cmd": "place", "kind": "resistor", "a": format!("I{column}"),
                       "b": format!("{rail}{}", column - 20), "ohms": 10_000}),
            ] {
                ok(&mut host, request);
            }
        }
        ok(&mut host, json!({"cmd": "step", "duration": "301ms"}));
        let state = part(&mut host, "ESP1")["state"].clone();
        assert_eq!(
            (&state["status"], &state["strap"]),
            (&json!("running"), &json!(strap)),
            "{resistors:?}"
        );
        // The chip finds itself strapped so, if its program runs.
        let said = console(&mut host, "ESP1");
        match warned {
            Some("download_mode") => assert_eq!(said, "", "{resistors:?}"),
            _ => assert!(said.ends_with(&strapped_to(*strap)), "{said:?}"),
        }
        let found = ok(&mut host, json!({"cmd": "diagnostics"}));
        let codes: Vec<&str> = found
            .as_array()
            .unwrap()
            .iter()
            .map(|found| found["code"].as_str().unwrap())
            .collect();
        assert_eq!(codes, Vec::from_iter(*warned), "{resistors:?}");
    });
}

#[test]
fn an_esp32_that_starts_with_gpio0_low_waits_for_a_program_that_cannot_come() {
    if !qemu_esp32() {
        return;
    }
    // The button that a board calls BOOT: from GPIO0 to ground.
    let mut host = esp32_board("tests/firmware/esp32/strap.elf");
    esp32_switch(&mut host, "button", "BOOT", "GPIO0", "B-", 32);
    ok(&mut host, json!({"cmd": "press", "id": "BOOT"}));
    let told = host.changes();
    ok(&mut host, json!({"cmd": "step", "duration": "301ms"}));
    // It runs, and its ROM waits for a program on the serial port: nothing
    // is printed, and the program in its flash is not started.
    let state = part(&mut host, "ESP1")["state"].clone();
    assert_eq!(
        (&state["status"], &state["strap"]),
        (&json!("running"), &json!(0x03))
    );
    assert_eq!(console(&mut host, "ESP1"), "");
    assert_ne!(host.changes(), told, "nobody is told");
    let waiting = json!([{
        "severity": "warning",
        "code": "download_mode",
        "message": "ESP1 (ESP32) started with GPIO0 low: in that mode it waits for a program to \
                    be sent to it over its serial port and starts none of its own, and nothing \
                    can be sent to it that way here. Have GPIO0 high when EN goes high, or when \
                    time starts",
        "parts": ["ESP1"],
    }]);
    assert_eq!(ok(&mut host, json!({"cmd": "diagnostics"})), waiting);
    assert_eq!(
        ok(&mut host, json!({"cmd": "state"}))["diagnostics"],
        waiting
    );

    // The straps are read once, as it starts: letting go of the button now
    // changes nothing.
    ok(&mut host, json!({"cmd": "release", "id": "BOOT"}));
    ok(&mut host, json!({"cmd": "step", "duration": "1ms"}));
    assert_eq!(part(&mut host, "ESP1")["state"]["strap"], 0x03);
    assert_eq!(ok(&mut host, json!({"cmd": "diagnostics"})), waiting);
    // Started again with the button let go, it starts its program.
    for request in ["press", "release"] {
        ok(&mut host, json!({"cmd": request, "id": "EN"}));
    }
    assert_eq!(ok(&mut host, json!({"cmd": "diagnostics"})), json!([]));
    ok(&mut host, json!({"cmd": "step", "duration": "301ms"}));
    assert_eq!(part(&mut host, "ESP1")["state"]["strap"], 0x13);
    assert_eq!(said_once(&console(&mut host, "ESP1")), strapped_to(0x13));
    assert_eq!(ok(&mut host, json!({"cmd": "diagnostics"})), json!([]));
}

#[test]
fn an_esp32_is_strapped_from_the_start_by_what_a_chip_holds_its_pads_at() {
    if !qemu_esp32() {
        return;
    }
    // A hex inverter beside the ESP32, fed from the ESP32's own supply:
    // each of its inputs is at one of the rails, so each of its outputs is
    // at the other from the start, as far as a chip is, which takes 8 ns
    // to say anything at all. `holds` wires outputs to pads. What a pad is
    // held at when time begins is what the ESP32 is strapped to as time
    // begins, and the same as at every start after that.
    type Board = (&'static [(&'static str, &'static str)], u8, &'static str);
    let boards: [Board; 2] = [
        // GPIO12 high and GPIO15 low: the flash would get 1.8 V, and the
        // ROM says nothing as it starts.
        (&[("2Y", "GPIO12"), ("1Y", "GPIO15")], 0x31, "flash_voltage"),
        // GPIO0 low: it waits for a program.
        (&[("1Y", "GPIO0")], 0x03, "download_mode"),
    ];
    each_at_once(&boards, |(holds, strap, warned)| {
        let mut host = bare_esp32("tests/firmware/esp32/strap.elf");
        esp32_switch(&mut host, "button", "EN", "EN", "B-", 30);
        ok(
            &mut host,
            json!({"cmd": "place", "kind": "74HC04", "at": "F45"}),
        );
        let high = ["1A"];
        let low = ["2A", "3A", "4A", "5A", "6A"];
        for (pin, to) in [("VCC", "B+"), ("GND", "B-")]
            .into_iter()
            .chain(high.map(|input| (input, "B+")))
            .chain(low.map(|input| (input, "B-")))
        {
            ok(
                &mut host,
                json!({"cmd": "connect", "a": format!("U1.{pin}"), "b": to}),
            );
        }
        for (output, pad) in *holds {
            let (a, b) = (format!("U1.{output}"), format!("ESP1.{pad}"));
            ok(&mut host, json!({"cmd": "connect", "a": a, "b": b}));
        }
        let strapped = |host: &mut Host| {
            let state = part(host, "ESP1")["state"].clone();
            let found = ok(host, json!({"cmd": "diagnostics"}));
            let codes: Vec<Json> = found
                .as_array()
                .unwrap()
                .iter()
                .map(|found| found["code"].clone())
                .collect();
            (state["status"].clone(), state["strap"].clone(), codes)
        };
        let expected = (json!("running"), json!(strap), vec![json!(warned)]);
        // From the start: the chip has not said anything when time begins.
        ok(&mut host, json!({"cmd": "step", "duration": "1us"}));
        assert_eq!(strapped(&mut host), expected, "from the start");
        if *strap & 0x10 != 0 {
            // The chip finds itself strapped so, too, and its ROM has
            // nothing to say with GPIO15 low: the program's line is all.
            ok(&mut host, json!({"cmd": "step", "duration": "301ms"}));
            assert_eq!(console(&mut host, "ESP1"), strapped_to(*strap));
        }
        // And at a start that the enable button makes, long after.
        for request in ["press", "release"] {
            ok(&mut host, json!({"cmd": request, "id": "EN"}));
        }
        ok(&mut host, json!({"cmd": "step", "duration": "1us"}));
        assert_eq!(part(&mut host, "ESP1")["state"]["boot"], 2);
        assert_eq!(strapped(&mut host), expected, "after the enable button");
    });
}

#[test]
fn what_an_esp32_is_strapped_to_does_not_go_by_the_order_of_the_parts() {
    if !qemu_esp32() {
        return;
    }
    // Two ESP32s that start at the same moment, GPIO0 of the one wired to
    // GPIO2 of the other: the one pulls it up and the other down. Each is
    // strapped by what the other does to it, as by anything else on the
    // board, and its own pull does not count: the first finds GPIO0 low,
    // and waits for a program, and the second finds GPIO2 high, whichever
    // of the two the project lists first.
    let seen = each_at_once(&[["ESP1", "ESP2"], ["ESP2", "ESP1"]], |order| {
        let mut host = Host::default();
        host.set_dir(Some(top()));
        ok(&mut host, json!({"cmd": "new", "board": "full"}));
        let firmware = json!({"elf": "tests/firmware/esp32/strap.elf"});
        for id in order {
            let at = if *id == "ESP1" { "I3" } else { "I25" };
            let place = json!({"cmd": "place", "kind": "esp32", "id": id, "at": at,
                               "firmware": firmware});
            ok(&mut host, place);
        }
        ok(
            &mut host,
            json!({"cmd": "connect", "a": "ESP1.GPIO0", "b": "ESP2.GPIO2"}),
        );
        ok(&mut host, json!({"cmd": "step", "duration": "1us"}));
        let listed: Vec<Json> = ok(&mut host, json!({"cmd": "state"}))["parts"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|part| part["kind"] == "esp32")
            .map(|part| part["id"].clone())
            .collect();
        assert_eq!(listed, *order);
        let read = ok(&mut host, json!({"cmd": "read", "target": "ESP1.GPIO0"}));
        assert_eq!(read["code"], "W");
        ["ESP1", "ESP2"].map(|id| part(&mut host, id)["state"]["strap"].clone())
    });
    assert_eq!(seen[0], [json!(0x03), json!(0x1b)]);
    assert_eq!(seen[1], seen[0]);
}

#[test]
fn an_esp32_starts_from_the_images_that_the_tools_make() {
    if !qemu_esp32() {
        return;
    }
    let dir = Scratch::new("images");
    // pulse.bin is what Espressif's esptool makes of pulse.elf: an image
    // for offset 0x1000 of the flash, as MicroPython's release files are.
    // And the same in a file that is the whole flash from its beginning,
    // as `esptool merge-bin` and `idf.py merge-bin` write one: here one of
    // 8 MB, for which the ESP32 gets a flash of that size.
    let image = std::fs::read(top().join("tests/firmware/esp32/pulse.bin")).unwrap();
    let mut whole = vec![0xff; 8 << 20];
    whole[0x1000..][..image.len()].copy_from_slice(&image);
    let merged = dir.0.join("merged.bin");
    std::fs::write(&merged, whole).unwrap();
    let files = [json!("tests/firmware/esp32/pulse.bin"), json!(merged)];
    let mut seen = each_at_once(&files, |file| {
        let mut host = esp32_board("");
        ok(
            &mut host,
            json!({"cmd": "flash", "id": "ESP1", "image": file}),
        );
        ok(&mut host, json!({"cmd": "step", "duration": "311ms"}));
        seen(&mut host)
    });
    // Either does what the program does when highball makes the image of
    // it: says from when, and raises GPIO2 at that moment.
    assert_eq!(seen[0], seen[1]);
    let said = seen[0]["console"].as_str().unwrap();
    assert_eq!(said_once(said), "pulse: from tick 12400000\r\n");
    let led = seen[0]["trace"][0]["changes"].take();
    assert_eq!(led[2], json!([310_000_064 * NS, "1"]), "{led}");
}

#[test]
fn a_file_that_an_esp32_cannot_start_from_is_refused_for_what_it_is() {
    // No simulator is needed for this: the file is looked at before
    // anything is started.
    let dir = Scratch::new("refused");
    let file = |name: &str, bytes: &[u8]| -> String {
        std::fs::write(dir.0.join(name), bytes).unwrap();
        dir.0.join(name).to_str().unwrap().to_string()
    };
    let image = std::fs::read(top().join("tests/firmware/esp32/pulse.bin")).unwrap();
    // An application as ESP-IDF builds one: an image with the word that
    // marks its description after the header and the first segment's
    // address and length. And an image for another chip: the ESP32-C3.
    let mut application = image.clone();
    application[0x20..0x24].copy_from_slice(&0xabcd_5432_u32.to_le_bytes());
    let mut other_chip = image.clone();
    other_chip[12..14].copy_from_slice(&5_u16.to_le_bytes());
    // And a whole flash that is a byte longer than the most there is.
    let mut huge = vec![0xff; (16 << 20) + 1];
    huge[0x1000..][..image.len()].copy_from_slice(&image);
    let pulse = "tests/firmware/esp32/pulse";
    for (firmware, says) in [
        (
            json!({"elf": "tests/firmware/esp32/no-such.elf"}),
            "the firmware file \"tests/firmware/esp32/no-such.elf\" was not found (looked for ",
        ),
        (
            json!({"image": "no/such.bin"}),
            "the firmware file \"no/such.bin\" was not found (looked for ",
        ),
        // A program for the computer module and one for a Raspberry Pi,
        // and an image where a program belongs, and the other way round.
        (
            json!({"elf": "examples/firmware/blink.elf"}),
            "the firmware file \"examples/firmware/blink.elf\" is not a program for an ESP32, \
             whose processors are Xtensa: it is for a RISC-V processor",
        ),
        (
            json!({"elf": "examples/firmware/pi/blink.elf"}),
            "is not a program for an ESP32, whose processors are Xtensa: it is for a 64-bit ARM \
             processor",
        ),
        (
            json!({"elf": format!("{pulse}.bin")}),
            "is not an ELF file: an ESP32's \"elf\" is a program with nothing under it",
        ),
        (
            json!({"image": format!("{pulse}.elf")}),
            "is an ELF file, not the image of a flash: a program with nothing under it goes in \
             as \"elf\"",
        ),
        (
            json!({"image": file("empty.bin", b"")}),
            "is an empty file: an ESP32's \"image\" is the image of the whole flash",
        ),
        (
            json!({"image": file("app.bin", &application)}),
            "is an application on its own: a bootloader starts that from 0x10000 of the flash, \
             and there is none in this file. Give the image of the whole flash",
        ),
        (
            json!({"image": file("c3.bin", &other_chip)}),
            "is an image for an ESP32-C3, not for an ESP32 (its header names chip 5, and an \
             ESP32 is chip 0)",
        ),
        (
            json!({"image": file("notes.txt", b"not an image at all")}),
            "is not the image of an ESP32's flash: it does not begin as an image does (with \
             the byte 0xE9), and taken for a whole flash it has no image at 0x1000",
        ),
        (
            json!({"image": file("huge.bin", &huge)}),
            "needs a flash of more than 16 MiB (it is 16777217 bytes, from offset 0x0 on)",
        ),
        // The beginning of an image and no more, as a download that was
        // cut off leaves it: the ESP32's ROM would look for the rest of the
        // header without end.
        (
            json!({"image": file("stump.bin", &image[..8])}),
            "is cut short: the image that an ESP32 starts from begins with a header of 24 \
             bytes, and the file ends after 8 of them",
        ),
        // And what is no file at all: the directory that the files are in.
        (
            json!({"image": dir.0.to_str().unwrap()}),
            "is a directory, not a file (",
        ),
    ] {
        let mut host = esp32_board("");
        ok(
            &mut host,
            json!({"cmd": "update", "id": "ESP1", "firmware": firmware}),
        );
        ok(&mut host, json!({"cmd": "step", "duration": "1ms"}));
        let state = part(&mut host, "ESP1")["state"].clone();
        assert_eq!(state["status"], "failed", "{firmware}");
        let message = state["message"].as_str().unwrap();
        assert!(message.contains(says), "{firmware}: {message}");
        let name = firmware["elf"].as_str().or(firmware["image"].as_str());
        assert!(
            message.starts_with(&format!("the firmware file {:?} ", name.unwrap())),
            "{firmware}: {message}"
        );
        let diagnostics = ok(&mut host, json!({"cmd": "diagnostics"}));
        assert_eq!(diagnostics[0]["code"], "emulator_failed");
        assert_eq!(
            diagnostics[0]["message"],
            format!("ESP1 (ESP32) cannot run: {message}")
        );
        // The board goes on without it. Its supply is there all the same,
        // and it pulls on none of its pins.
        let read = |host: &mut Host, pin: &str| {
            ok(host, json!({"cmd": "read", "target": pin}))["code"].clone()
        };
        assert_eq!(read(&mut host, "ESP1.3V3"), "1");
        assert_eq!(read(&mut host, "ESP1.GPIO0"), "Z");
        assert_eq!(ok(&mut host, json!({"cmd": "state"}))["time_ps"], MS);
    }
}

#[test]
fn an_esp32_that_is_wiped_or_reflashed_lets_go_of_its_pins() {
    if !qemu_esp32() {
        return;
    }
    // From the moment it starts, the chip pulls on some of its pins:
    // GPIO0 up and GPIO2 down, among others.
    let blink = "examples/firmware/esp32/blink.elf";
    let mut host = esp32_board(blink);
    let read = |host: &mut Host, pin: &str| {
        ok(host, json!({"cmd": "read", "target": pin}))["code"].clone()
    };
    let pulls = |host: &mut Host| [read(host, "ESP1.GPIO0"), read(host, "ESP1.GPIO2")];
    assert_eq!(pulls(&mut host), ["Z", "Z"], "nothing has started yet");
    ok(&mut host, json!({"cmd": "step", "duration": "1ms"}));
    assert_eq!(pulls(&mut host), ["H", "L"]);

    // Wiped: nothing runs, so nothing pulls, from that moment on.
    ok(&mut host, json!({"cmd": "flash", "id": "ESP1"}));
    assert_eq!(status(&mut host, "ESP1"), "blank");
    assert_eq!(pulls(&mut host), ["Z", "Z"]);

    // Flashed with something else by an edit (here, undone): the pins of
    // the machine that ran do not outlive it, before any time has passed.
    ok(
        &mut host,
        json!({"cmd": "flash", "id": "ESP1", "elf": blink}),
    );
    ok(&mut host, json!({"cmd": "step", "duration": "1ms"}));
    assert_eq!(pulls(&mut host), ["H", "L"]);
    let other = json!({"elf": "tests/firmware/esp32/pulse.elf"});
    ok(
        &mut host,
        json!({"cmd": "update", "id": "ESP1", "firmware": other}),
    );
    assert_eq!(pulls(&mut host), ["Z", "Z"]);
    ok(&mut host, json!({"cmd": "undo"}));
    assert_eq!(status(&mut host, "ESP1"), "ready");
    assert_eq!(pulls(&mut host), ["Z", "Z"]);

    // And when what it is flashed with cannot be started.
    ok(&mut host, json!({"cmd": "step", "duration": "1ms"}));
    assert_eq!(pulls(&mut host), ["H", "L"]);
    ok(
        &mut host,
        json!({"cmd": "flash", "id": "ESP1", "elf": "no-such.elf"}),
    );
    ok(&mut host, json!({"cmd": "step", "duration": "1ms"}));
    assert_eq!(status(&mut host, "ESP1"), "failed");
    assert_eq!(pulls(&mut host), ["Z", "Z"]);
}

#[test]
fn an_esp32_saved_somewhere_else_names_its_firmware_from_there() {
    let dir = Scratch::new("esp32-files");
    let copy = dir.0.join("copy");
    std::fs::create_dir(&copy).unwrap();
    for name in ["blink.elf", "flash.bin"] {
        std::fs::write(dir.0.join(name), "").unwrap();
    }
    let mut host = Host::default();
    host.set_dir(Some(dir.0.clone()));
    ok(
        &mut host,
        json!({"cmd": "place", "kind": "esp32", "at": "I3"}),
    );
    for (what, name) in [("elf", "blink.elf"), ("image", "flash.bin")] {
        let mut flash = json!({"cmd": "flash", "id": "ESP1"});
        flash[what] = json!(name);
        ok(&mut host, flash);
        let saved = ok(&mut host, json!({"cmd": "save", "dir": copy}));
        let mut named = json!({});
        named[what] = json!(format!("../{name}"));
        assert_eq!(saved["project"]["parts"][0]["firmware"], named);
    }
}

#[test]
fn an_esp32_a_raspberry_pi_and_a_module_on_one_board_are_the_same_every_time() {
    if !(spike() && qemu() && qemu_esp32()) {
        return;
    }
    // Wired in a ring: the module's GP0 is the input of the ESP32, whose
    // program has GPIO2 do what GPIO4 does; that is the input of the Pi,
    // whose program has GPIO17 do what GPIO27 does; and that is GP1 of the
    // module, which reads it when it is told to.
    let board = || {
        let mut host = Host::default();
        host.set_dir(Some(top()));
        for request in [
            json!({"cmd": "new", "board": "full"}),
            json!({"cmd": "place", "kind": "power", "vcc": "T+1", "gnd": "T-1"}),
            json!({"cmd": "place", "kind": "esp32", "at": "I3",
                   "firmware": {"elf": "tests/firmware/esp32/follow.elf"}}),
            json!({"cmd": "place", "kind": "raspberry_pi", "at": "G25"}),
            json!({"cmd": "place", "kind": "computer", "at": "G47"}),
            json!({"cmd": "connect", "a": "CPU1.VCC", "b": "T+"}),
            json!({"cmd": "connect", "a": "CPU1.GND", "b": "T-"}),
            json!({"cmd": "connect", "a": "CPU1.GP0", "b": "ESP1.GPIO4"}),
            json!({"cmd": "connect", "a": "ESP1.GPIO2", "b": "PI1.GPIO27"}),
            json!({"cmd": "connect", "a": "PI1.GPIO17", "b": "CPU1.GP1"}),
            json!({"cmd": "watch", "target": "CPU1.GP0", "name": "module"}),
            json!({"cmd": "watch", "target": "ESP1.GPIO2", "name": "esp32"}),
            json!({"cmd": "watch", "target": "PI1.GPIO17", "name": "pi"}),
        ] {
            ok(&mut host, request);
        }
        host
    };
    // The other two are started when the ESP32's ROM has all but done with
    // the 300 ms that it takes, each at an odd moment of its own. Then the
    // module is told, at its console, to drive its pin low, to read what
    // comes back, to drive it high, and to read again.
    let flash = |id: &str, elf: &str| json!({"cmd": "flash", "id": id, "elf": elf});
    let tell = |text: &str| json!({"cmd": "type", "id": "CPU1", "text": text});
    let acts = [
        (
            299_234_567 * NS,
            flash("PI1", "tests/firmware/pi/follow.elf"),
        ),
        (
            299_500_001 * NS,
            flash("CPU1", "examples/firmware/shell.elf"),
        ),
        (302 * MS, tell("in 1\roff 0\r")),
        (304 * MS, tell("read 1\ron 0\r")),
        (306 * MS, tell("read 1\r")),
    ];
    let seen = each_at_once(&[WHOLE, ODD], |cut| {
        let mut host = board();
        play(&mut host, &acts, 308 * MS, cut);
        let said = ["ESP1", "PI1", "CPU1"].map(|id| console(&mut host, id));
        let states = ["ESP1", "PI1", "CPU1"].map(|id| part(&mut host, id)["state"].clone());
        let trace = ok(&mut host, json!({"cmd": "trace"}))["probes"].take();
        let level = |name: &str| changes_of(&mut host, name);
        let changes = ["module", "esp32", "pi"].map(level);
        (said, states, trace, changes)
    });
    assert!(seen[0] == seen[1], "in odd pieces it is not the same");

    let (said, states, _, [module, esp32, pi]) = &seen[0];
    assert!(states.iter().all(|state| state["status"] == "running"));
    assert_eq!(said_once(&said[0]), "follow\r\n");
    // What the module did went round the ring, a slice or two of each
    // machine's time at every stop, and came back to it.
    assert!(
        said[2].contains("> read 1\r\nGP1 reads 0\r\n"),
        "{:?}",
        said[2]
    );
    assert!(
        said[2].ends_with("> read 1\r\nGP1 reads 1\r\n> "),
        "{:?}",
        said[2]
    );
    let last = |changes: &[(u64, String)], n: usize| changes[changes.len() - n].clone();
    for n in [2, 1] {
        let (driven, level) = last(module, n);
        assert_eq!(level, if n == 2 { "0" } else { "1" }, "{module:?}");
        let (followed, followed_to) = last(esp32, n);
        let (answered, answered_to) = last(pi, n);
        assert_eq!((&followed_to, &answered_to), (&level, &level));
        // The ESP32's first processor has every other slice of 5 us, and
        // the Pi's one processor every one.
        assert!((driven..driven + 11 * US).contains(&followed), "{esp32:?}");
        assert!((followed..followed + 6 * US).contains(&answered), "{pi:?}");
    }
}

// ------------------------------------ the two buttons on an ESP32's own board

/// Press one of the two, or let it go.
fn own_button(cmd: &str, button: &str) -> Json {
    json!({"cmd": cmd, "id": "ESP1", "button": button})
}

/// The codes of all that there is to say of a board.
fn codes(host: &mut Host) -> Vec<String> {
    let diagnostics = ok(host, json!({"cmd": "diagnostics"}));
    let codes = diagnostics.as_array().unwrap().iter();
    codes
        .map(|found| found["code"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn the_en_button_on_an_esp32s_board_starts_its_firmware_again_and_keeps_its_flash() {
    if !qemu_esp32() {
        return;
    }
    // Two programs that count their starts and print which one it is: the
    // first in a memory that EN empties, as the power going does, and the
    // second in the flash.
    let again = "again: start 1, reset 1: GPIO2 let go, GPIO4 pulled down\r\n";
    let flash = |n: u32| format!("flash: start {n}\r\nflash: wrote {n}\r\ndone\r\n");
    let programs = [
        (
            "tests/firmware/esp32/again.elf",
            [again.to_string(), again.to_string()],
        ),
        ("tests/firmware/esp32/flash.elf", [flash(1), flash(2)]),
    ];
    // Pressed and let go in the middle of a slice of its time, which is to
    // come out the same however the board's time is cut.
    let (pressed, let_go) = (301_001_234 * NS, 304_567_890 * NS);
    let runs: Vec<_> = programs
        .iter()
        .flat_map(|program| [(program, WHOLE), (program, ODD)])
        .collect();
    let ran = each_at_once(&runs, |((elf, says), cut)| {
        let mut host = bare_esp32(elf);
        for pin in ["EN", "GPIO2"] {
            ok(
                &mut host,
                json!({"cmd": "watch", "target": format!("ESP1.{pin}"), "name": pin}),
            );
        }
        play(&mut host, &[], pressed, cut);
        assert_eq!(said_once(&console(&mut host, "ESP1")), says[0], "{elf}");
        let state = part(&mut host, "ESP1")["state"].clone();
        assert_eq!(state["status"], "running");
        assert_eq!(state["boot"], 1);
        assert_eq!(state["buttons"], json!({"en": false, "boot": false}));

        // Held, it is off, and what ran is gone with its console.
        ok(&mut host, own_button("press", "en"));
        let off = json!({
            "powered": true, "reset": true, "on": false, "status": "off",
            "buttons": {"en": true, "boot": false},
        });
        for until in [pressed, let_go] {
            play(&mut host, &[], until, cut);
            assert_eq!(part(&mut host, "ESP1")["state"], off, "{elf}");
            assert_eq!(console(&mut host, "ESP1"), "");
            assert_eq!(codes(&mut host), ["in_reset"]);
        }

        // Let go, it starts once more, and it is the second start of this
        // ESP32: what the program finds says which of its memories is left.
        ok(&mut host, own_button("release", "en"));
        assert_eq!(status(&mut host, "ESP1"), "ready");
        play(&mut host, &[], let_go + 301 * MS, cut);
        let state = part(&mut host, "ESP1")["state"].clone();
        assert_eq!(state["status"], "running");
        assert_eq!(state["boot"], 2);
        assert_eq!(state["buttons"], json!({"en": false, "boot": false}));
        assert_eq!(said_once(&console(&mut host, "ESP1")), says[1], "{elf}");
        assert_eq!(codes(&mut host), Vec::<String>::new());
        let enable = changes_of(&mut host, "EN");
        assert_eq!(
            enable,
            [
                (0, "H".to_string()),
                (pressed, "0".to_string()),
                (let_go, "H".to_string())
            ]
        );
        seen(&mut host)
    });
    for (n, elf) in [(0, "again.elf"), (2, "flash.elf")] {
        assert!(
            ran[n] == ran[n + 1],
            "{elf}: in odd pieces it is not the same"
        );
    }
}

#[test]
fn the_boot_button_held_as_an_esp32_comes_out_of_reset_has_it_wait_for_a_program() {
    if !qemu_esp32() {
        return;
    }
    let mut host = bare_esp32("tests/firmware/esp32/button.elf");
    // Both are held before time has begun: nothing starts.
    for button in ["en", "boot"] {
        ok(&mut host, own_button("press", button));
    }
    ok(&mut host, json!({"cmd": "step", "duration": "5ms"}));
    let state = part(&mut host, "ESP1")["state"].clone();
    assert_eq!(state["status"], "off");
    assert_eq!(state["buttons"], json!({"en": true, "boot": true}));
    assert_eq!(state.get("boot"), None, "{state}");

    // EN let go with Boot held: its ROM waits for a program to be sent to
    // it, says nothing, and starts none.
    ok(&mut host, own_button("release", "en"));
    ok(&mut host, json!({"cmd": "step", "duration": "301ms"}));
    assert_eq!(status(&mut host, "ESP1"), "running");
    assert_eq!(console(&mut host, "ESP1"), "");
    assert_eq!(codes(&mut host), ["download_mode"]);
    // Boot let go after that is too late to matter.
    ok(&mut host, own_button("release", "boot"));
    ok(&mut host, json!({"cmd": "step", "duration": "5ms"}));
    assert_eq!(console(&mut host, "ESP1"), "");
    assert_eq!(codes(&mut host), ["download_mode"]);

    // EN once more, and with nobody on Boot the program starts.
    ok(&mut host, own_button("press", "en"));
    ok(&mut host, json!({"cmd": "step", "duration": "5ms"}));
    assert_eq!(codes(&mut host), ["in_reset"]);
    ok(&mut host, own_button("release", "en"));
    ok(&mut host, json!({"cmd": "step", "duration": "301ms"}));
    assert_eq!(said_once(&console(&mut host, "ESP1")), "button\r\n");
    assert_eq!(codes(&mut host), Vec::<String>::new());
    assert_eq!(part(&mut host, "ESP1")["state"]["boot"], 2);
}

#[test]
fn a_program_sees_the_boot_button_at_the_same_moments_however_time_is_cut() {
    if !qemu_esp32() {
        return;
    }
    // Once the ESP32 has started, GPIO0 is a pin like any other, and the
    // button is one of the program's. This one has GPIO2 do what GPIO0
    // does, as fast as it can go round, and says what it sees.
    let presses = [
        (301_234_567 * NS, "press"),
        (303_580_245 * NS, "release"),
        (304_123_456 * NS, "press"),
        (305 * MS, "release"),
    ];
    let mut acts = presses
        .map(|(at, cmd)| (at, own_button(cmd, "boot")))
        .to_vec();
    acts.push((306 * MS, json!({"cmd": "type", "id": "ESP1", "text": "."})));
    let mut boards = the_same_every_way(
        ways(Beside::Clock),
        || {
            let mut host = bare_esp32("tests/firmware/esp32/button.elf");
            for (pin, name) in [("GPIO0", "button"), ("GPIO2", "seen")] {
                ok(
                    &mut host,
                    json!({"cmd": "watch", "target": format!("ESP1.{pin}"), "name": name}),
                );
            }
            host
        },
        &acts,
        307 * MS,
    );
    let host = &mut boards[0];
    assert_eq!(
        said_once(&console(host, "ESP1")),
        "button\r\npressed\r\nlet go\r\npressed\r\nlet go\r\ndone\r\n"
    );
    assert_eq!(codes(host), Vec::<String>::new());
    assert_eq!(part(host, "ESP1")["state"]["boot"], 1);
    // On the board the pin goes where the button takes it the moment that
    // happens, and to the pull-up when the button is let go.
    let button = changes_of(host, "button");
    assert_eq!(levels_of(&button), "H0H0H", "{button:?}");
    // The program, which has driven its output high by then, sees it when
    // the first processor next has its turn: every other slice of its time.
    let seen = changes_of(host, "seen");
    assert_eq!(levels_of(&seen), "L010101", "{seen:?}");
    for (n, (at, _)) in presses.into_iter().enumerate() {
        assert_eq!(button[n + 1].0, at);
        assert!((at..at + 11 * US).contains(&seen[n + 3].0), "{seen:?}");
    }
}
