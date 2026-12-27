//! Boot firmware on a bare board and print what it says: a quick look at a
//! program or a kernel without a browser.
//!
//!   cargo run -p highball-cosim --example boot -- 3s ELF [KERNEL [INITRD [BOOTARGS]]]

use std::time::Instant;

use highball_cosim::Host;
use serde_json::json;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        eprintln!("usage: boot DURATION ELF [KERNEL [INITRD [BOOTARGS]]]");
        std::process::exit(2);
    }
    let arg = |i: usize| args.get(i).cloned().unwrap_or_default();
    let mut host = Host::default();
    let run = |host: &mut Host, request| host.execute(request).unwrap_or_else(|e| panic!("{e}"));
    for request in [
        json!({"cmd": "place", "kind": "power", "vcc": "T+1", "gnd": "T-1"}),
        json!({"cmd": "place", "kind": "computer", "at": "G3"}),
        json!({"cmd": "connect", "a": "CPU1.VCC", "b": "T+"}),
        json!({"cmd": "connect", "a": "CPU1.GND", "b": "T-"}),
        json!({"cmd": "flash", "id": "CPU1", "elf": arg(1), "kernel": arg(2), "initrd": arg(3), "bootargs": arg(4)}),
    ] {
        run(&mut host, request);
    }
    let started = Instant::now();
    let stepped = run(&mut host, json!({"cmd": "step", "duration": args[0]}));
    let wall = started.elapsed().as_secs_f64();
    let console = run(&mut host, json!({"cmd": "console", "id": "CPU1"}));
    print!("{}", console["text"].as_str().unwrap_or_default());
    let state = run(&mut host, json!({"cmd": "state"}));
    let computer = state["parts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|part| part["id"] == "CPU1")
        .unwrap();
    eprintln!(
        "\n-- {} simulated in {wall:.2} s; CPU1 is {}",
        stepped["time"], computer["state"]
    );
}
