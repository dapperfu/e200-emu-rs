//! Runs the built program: exit status, error text, JSON and wrong input.
//!
//! Verifies CLI-001, CLI-002, CLI-003, CLI-004, CLI-005, CLI-007, CLI-008.

use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

const PROGRAM: &str = env!("CARGO_BIN_EXE_e200-sim");
/// A VLE program without peripherals. Its source is next to it.
const ELF: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../e200-debug/tests/data/inline.elf"
);
const PROFILE: &str = "e200z4251n3";

fn command(line: &str) -> Command {
    let mut c = Command::new(PROGRAM);
    c.args(
        line.split_whitespace()
            .map(|w| if w == "ELF" { ELF } else { w }),
    );
    c.current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."));
    c
}

/// Exit status, standard output and standard error.
fn run(line: &str) -> (i32, String, String) {
    let o = command(line).output().unwrap();
    let text = |b| String::from_utf8(b).unwrap();
    (o.status.code().unwrap(), text(o.stdout), text(o.stderr))
}

fn json(line: &str) -> Value {
    let (code, out, err) = run(line);
    assert_eq!((code, err.as_str()), (0, ""), "{line}");
    serde_json::from_str(&out).unwrap()
}

/// Writes a file for one test, named after it.
fn file(name: &str, content: &[u8]) -> PathBuf {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    std::fs::write(&path, content).unwrap();
    path
}

#[test]
fn help_covers_every_command() {
    let (code, out, _) = run("--help");
    assert_eq!(code, 0);
    let commands = out.split("Commands:\n").nth(1).unwrap();
    let names: Vec<_> = commands
        .lines()
        .take_while(|l| !l.is_empty())
        .map(|l| l.split_whitespace().next().unwrap())
        .collect();
    assert_eq!(names.len(), 10, "{names:?}");
    for n in names {
        let (code, out, err) = run(&format!("{n} --help"));
        assert_eq!((code, err.as_str()), (0, ""));
        assert!(out.contains(&format!("Usage: e200-sim {n}")), "{out}");
        assert_eq!(run(&format!("help {n}")).1, out);
    }
    let version = concat!("e200-sim ", env!("CARGO_PKG_VERSION"), "\n");
    assert_eq!(run("--version"), (0, version.into(), String::new()));
}

/// Verifies CFG-001, CFG-002, ISA-019.
#[test]
fn wrong_input_gives_status_2_and_names_the_problem() {
    let native = file("native.elf", &std::fs::read(PROGRAM).unwrap()[..4096]);
    let text = file("text.elf", b"hello");
    let native = native.display();
    let text = text.display();
    let on_board = "--board DEVKIT-MPC5744P --time 1ms";
    let core = format!("core ELF --profile {PROFILE}");
    for (line, expected) in [
        ("", "no command"),
        ("fly", "unknown command 'fly'"),
        ("run", "missing argument"),
        ("run ELF --time 1ms", "--board"),
        (
            "run ELF --board DEVKIT-MPC5744P",
            "--time or --instructions",
        ),
        (
            "run ELF --board nothing --time 1ms",
            "The boards are DEVKIT-MPC5744P-rev-E1",
        ),
        (
            "run ELF --board DEVKIT-MPC5748G --time 1ms",
            "revisions B and D",
        ),
        ("run ELF --device MPC9 --time 1ms", "unknown device 'MPC9'"),
        (
            "run ELF --device MPC5744P --revision 1 --time 1ms",
            "only '2'",
        ),
        (
            "run ELF --package MPC5744P-QFP9 --time 1ms",
            "unknown package",
        ),
        (
            "run ELF --board DEVKIT-MPC5744P --device MPC5748G --time 1ms",
            "belongs to MPC5744P",
        ),
        (
            "run ELF --board DEVKIT-MPC5744P --package MPC5744P-MAPBGA257 --time 1ms",
            "carries",
        ),
        (
            "run ELF --board DEVKIT-MPC5744P --jumper J1=1-2 --time 1ms",
            "a jumper of",
        ),
        (
            &format!("run ELF {on_board} --crystal XOSC=41MHz"),
            "outside the range of XOSC",
        ),
        (&format!("run ELF {on_board} --crystal XOSC"), "CLOCK=HZ"),
        (
            &format!("run ELF {on_board} --crystal XOSC=20MHz --crystal XOSC=20MHz"),
            "each crystal once",
        ),
        (
            &format!("run ELF {on_board} --environment adc_reference=6V"),
            "outside the range of adc_reference",
        ),
        (
            &format!("run ELF {on_board} --environment temperature=25V"),
            "only adc_reference",
        ),
        (
            &format!("run ELF {on_board} --environment adc_reference=5"),
            "a voltage, such as 5V",
        ),
        (
            &format!("run /no/such.elf {on_board}"),
            "/no/such.elf: No such file",
        ),
        (&format!("run {native} {on_board}"), "64-bit ELF"),
        (&format!("run {text} {on_board}"), "not an ELF file"),
        (
            &format!("run ELF {on_board} --timing cycle-accurate"),
            "not available",
        ),
        (
            &format!("run ELF {on_board} --strict --no-strict"),
            "exclude",
        ),
        (
            &format!("run ELF {on_board} --allow-unmodeled 0-3"),
            "--no-strict",
        ),
        (
            &format!("run ELF {on_board} --no-strict --allow-unmodeled 4-3"),
            "both included",
        ),
        (&format!("run ELF {on_board} --time 2ms"), "twice"),
        (&format!("{core} --time 5"), "a time such as 10ms"),
        (
            &format!("{core} --instructions 5 --memory 1:0"),
            "BASE:SIZE",
        ),
        (
            &format!("{core} --instructions 5 --max-memory 10"),
            "the limit is 10",
        ),
        (
            &format!("{core} --instructions 5 --memory 0xFFFFFFF0:0x20"),
            "no memory can be placed",
        ),
        (&format!("{core} --instructions 5 --core 3"), "Cores: 0"),
        (
            &format!("{core} --instructions 5 --halt-on-reset"),
            "needs --gdb",
        ),
        (
            &format!("{core} --instructions 5 --gdb 0.0.0.0:0"),
            "--expose-to-network",
        ),
        ("core ELF --profile e200z6 --instructions 5", "VLE"),
        (
            "core ELF --profile z99 --instructions 5",
            "unknown core profile",
        ),
        ("core ELF --instructions 5", "--profile"),
        ("disasm ELF", "--profile or --device"),
        (
            "disasm ELF --device MPC5744P --start nowhere",
            "a symbol of the file",
        ),
        ("test /no/such.yaml", "/no/such.yaml"),
        (
            "test crates/e200-cli/tests/data/missing-firmware.yaml",
            "no/such/program.elf: No such file",
        ),
        ("test a b --json", "one scenario"),
        ("serve ELF", "needs a target"),
        ("serve --can dut.CAN0=vcan0", "needs a target"),
        ("serve --origin http://localhost", "needs --websocket"),
        ("boards nothing", "no board"),
    ] {
        let (code, _, err) = run(line);
        assert_eq!(code, 2, "{line}: {err}");
        assert!(
            err.starts_with("e200-sim: ") && err.contains(expected),
            "{line}: {err}"
        );
    }
}

/// Blink5 as its authors built it. The build script finds it. Without it, the tests that use it
/// are ignored.
#[cfg(firmware)]
const BLINK5: &str = env!("BLINK5");
#[cfg(not(firmware))]
const BLINK5: &str = "missing";

/// Verifies CLI-002, FW-001. No code of the firmware changes.
/// Verifies ISA-020.
#[test]
#[cfg_attr(not(firmware), ignore = "not run: the Blink5 firmware is missing")]
fn unmodified_firmware_runs_on_the_board() {
    let line = format!("run {} --board devkit-mpc5744p --time 2ms --json", BLINK5);
    let r = json(&line);
    assert_eq!(r["outcome"], "completed");
    assert_eq!(r["time_ps"], "2000000000");
    let device = &r["configuration"]["devices"][0];
    assert_eq!(device["board"], "DEVKIT-MPC5744P-rev-E1");
    assert_eq!(r["cores"][0]["profile"], "e200z4251n3");
    assert_ne!(r["cores"][0]["retired"], "0");
    assert_eq!(r["firmware"]["sha256"].as_str().unwrap(), BLINK5_SHA256);
    let covered = &r["coverage"]["registers"];
    assert!(!covered.as_array().unwrap().is_empty());
    let parts = r["capabilities"].as_array().unwrap();
    assert!(parts.iter().any(|c| c["status"] == "unsupported"));
    assert_eq!(run(&line), run(&line));

    let changed = json(&format!(
        "{line} --crystal XOSC=20MHz --environment adc_reference=5V"
    ));
    let device = &changed["configuration"]["devices"][0];
    assert_eq!(device["crystals"][0]["hz"], 20_000_000);
    assert_eq!(device["environment"][0]["microvolts"], "5000000");

    let (code, out, err) = run(&format!(
        "run {} --board devkit-mpc5744p --instructions 1000",
        BLINK5
    ));
    assert_eq!((code, err.as_str()), (0, ""));
    assert!(out.contains("1000 instructions"), "{out}");
}

/// From the header of scenarios/blink5.yaml.
const BLINK5_SHA256: &str = "e6117f91ec1b0a447d536428a2cc1203d15bc6a4b76b513ff0c58c2e2833e870";

/// The LED on PA4 is dark for the first half of its period of 31.25 ms (main.c of Blink5), so it
/// is low after 1 ms.
#[test]
#[cfg_attr(not(firmware), ignore = "not run: the Blink5 firmware is missing")]
fn a_scenario_on_the_board_passes_or_fails() {
    for (level, expected) in [("low", 0), ("high", 1)] {
        let text = format!(
            "schema: 1\nname: {level}\ndevices:\n  dut:\n    device: MPC5744P\n    \
             revision: \"2\"\n    board: DEVKIT-MPC5744P\n    firmware: {{path: \"{}\"}}\n\
             duration: 2ms\nassertions:\n  - {{id: led, level_at: {{signal: dut.PA4, at: 1ms, \
             equals: {level}}}}}\n",
            BLINK5
        );
        let scenario = file(&format!("{level}.yaml"), text.as_bytes());
        let (code, out, err) = run(&format!("test {}", scenario.display()));
        assert_eq!(code, expected, "{out}{err}");
    }
}

/// Verifies CLI-005 on a device: reset, step, breakpoint, memory, detach.
#[test]
#[cfg_attr(not(firmware), ignore = "not run: the Blink5 firmware is missing")]
fn gdb_debugs_firmware_on_the_board() {
    let symbols = json(&format!("inspect {} --json", BLINK5));
    let symbols = symbols["symbols"].as_array().unwrap();
    let main = symbols.iter().find(|s| s["name"] == "main").unwrap();
    let main = main["address"].as_u64().unwrap();
    let (child, mut s) = debugged(&format!(
        "gdb {} --board devkit-mpc5744p --listen 127.0.0.1:0 --json",
        BLINK5
    ));
    let start = ask(&mut s, "p20");
    assert!(ask(&mut s, "s").starts_with("T05"));
    assert_ne!(ask(&mut s, "p20"), start);
    assert_eq!(ask(&mut s, &format!("Z0,{main:x},2")), "OK");
    assert!(ask(&mut s, "c").starts_with("T05"));
    assert_eq!(ask(&mut s, "p20"), format!("{main:08x}"));
    assert_eq!(ask(&mut s, "m40000000,8").len(), 16);
    assert!(ask(&mut s, "P3=00000001").starts_with('E'));
    assert_eq!(ask(&mut s, "D"), "OK");
    let (code, r) = finish(child);
    assert_eq!((code, &r["outcome"]), (0, &"debugged".into()));
    assert_eq!(r["qualifying"], true);
}

/// Verifies CLI-006 on the board without a frame: the example does not use CAN.
/// Verifies CFG-006, SNAP-011.
#[test]
#[cfg_attr(not(firmware), ignore = "not run: the Blink5 firmware is missing")]
fn can_networks_have_the_names_of_the_device() {
    if !Path::new("/sys/class/net/vcan0").exists() {
        eprintln!("not run: there is no vcan0");
        return;
    }
    let line = format!("run {} --board devkit-mpc5744p --time 100us", BLINK5);
    let (code, _, err) = run(&format!("{line} --can dut.CAN9=vcan0"));
    assert_eq!(code, 2);
    assert!(err.contains("dut.CAN9"), "{err}");
    let r = json(&format!("{line} --can dut.CAN0=vcan0 --json"));
    assert_eq!(r["reproducible"], false);
}

/// The server steps the real device for a client, which also puts a fault into its checker core.
/// Verifies SIL-029, SAFE-012, MCU-034.
#[test]
#[cfg_attr(not(firmware), ignore = "not run: the Blink5 firmware is missing")]
fn a_client_runs_the_served_board() {
    let mut child = command(&format!(
        "serve {} --board devkit-mpc5744p --lockstep on --once",
        BLINK5
    ))
    .stderr(Stdio::piped())
    .spawn()
    .unwrap();
    let mut first = String::new();
    let mut err = BufReader::new(child.stderr.take().unwrap());
    err.read_line(&mut first).unwrap();
    let at = first.split_whitespace().last().unwrap();
    assert!(at.starts_with("127.0.0.1:"), "{first}");
    let mut s = TcpStream::connect(at).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let mut replies = BufReader::new(s.try_clone().unwrap());
    let mut ask = |op: &str, params: &str| -> Value {
        let line = format!("{{\"v\":1,\"id\":\"x\",\"op\":\"{op}\",\"params\":{params}}}\n");
        s.write_all(line.as_bytes()).unwrap();
        let mut reply = String::new();
        replies.read_line(&mut reply).unwrap();
        let reply: Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(reply["ok"], true, "{reply}");
        reply["result"].clone()
    };
    ask("HELLO", r#"{"versions":[1]}"#);
    ask("READY", "{}");
    ask("RUN_UNTIL", r#"{"until":"1000000000"}"#);
    let seen = ask("OBSERVE", r#"{"endpoints":["dut.PA4"]}"#);
    assert_eq!(seen["time"], "1000000000");
    assert_eq!(seen["observations"][0]["state"], "low");
    let state = ask("READY", "{}");
    assert_eq!(state["lockstep"][0]["mode"], "on");
    assert!(state["lockstep"][0].get("mismatch").is_none(), "{state}");
    let fault = r#"{"kind":"core","device":"dut","core":"checker","target":"address","mask":"64"}"#;
    ask("FAULT", &format!(r#"{{"name":"f","fault":{fault}}}"#));
    ask("RUN_UNTIL", r#"{"until":"1001000000"}"#);
    let state = ask("READY", "{}");
    let f = &state["core_faults"][0];
    assert_eq!((&f["name"], &f["mode"]), (&"f".into(), &"flip".into()));
    assert_eq!(f["outcome"]["kind"], "detected", "{state}");
    assert_eq!(
        f["outcome"]["cause"],
        state["lockstep"][0]["mismatch"]["cause"]
    );
    s.shutdown(std::net::Shutdown::Both).unwrap();
    assert!(child.wait().unwrap().success());
}

/// Expected counts: every instruction costs one cycle in functional timing, so 100 of them take
/// 100 periods of the 100 MHz default clock.
/// Verifies FW-005.
#[test]
fn a_bare_core_runs_to_its_limit_with_equal_reports() {
    let line = format!("core ELF --profile {PROFILE} --instructions 100 --json");
    let r = json(&line);
    assert_eq!(r["outcome"], "completed");
    assert_eq!(r["stop"]["reason"], "instruction_limit");
    assert_eq!(r["cores"][0]["retired"], "100");
    assert_eq!(r["time_ps"], "1000000");
    assert_eq!(r["configuration"]["strict"], true);
    assert_eq!(r["reproducible"], true);
    assert_eq!(r["coverage"], Value::Null);
    let sha = r["firmware"]["sha256"].as_str().unwrap();
    assert_eq!(sha.len(), 64);
    assert_eq!(run(&line), run(&line));
    // The end in time comes first here.
    let r = json(&format!(
        "core ELF --profile {PROFILE} --instructions 100 --time 0.05us --clock 1_000_000_000 --json"
    ));
    assert_eq!(r["stop"]["reason"], "time_reached");
    assert_eq!(r["cores"][0]["retired"], "50");
}

/// At 1 kHz a million instructions need 1000 s, more than the default limit of one second.
/// Verifies RES-002.
#[test]
fn a_stop_before_the_requested_end_gives_status_3() {
    let line = format!("core ELF --profile {PROFILE} --instructions 1000000000 --time 1us");
    let (code, out, _) = run(&line);
    assert_eq!(code, 0, "{out}");
    let default = format!("core ELF --profile {PROFILE} --instructions 1000000 --clock 1000");
    let (code, out, err) = run(&default);
    assert_eq!(code, 3, "{out}");
    assert!(err.contains("the default time limit"), "{err}");
}

#[test]
#[cfg_attr(not(firmware), ignore = "not run: the Blink5 firmware is missing")]
fn firmware_that_needs_a_device_stops_on_a_bare_core() {
    let elf = BLINK5;
    let (code, out, err) = run(&format!(
        "core {elf} --profile {PROFILE} --memory 0x40000000:0x60000 --instructions 1000000"
    ));
    // The start-up code first writes to SWT_0 of the MPC5744P, at 0xFC050000.
    assert_eq!(code, 3, "{out}");
    assert!(err.contains("no memory or device at 0xFC0500"), "{err}");
    assert!(out.contains("<_start+"), "{out}");
    let r = json(&format!("inspect {elf} --device MPC5744P --json"));
    assert_eq!(r["entry_symbol"], "_start");
    assert_eq!(r["check"]["runs"], true);
}

/// Addresses and encodings from powerpc-eabivle-objdump, as in the tests of e200-debug.
#[test]
fn inspect_and_disasm_show_the_file() {
    let r = json("inspect ELF --json");
    assert_eq!(
        (r["entry"].as_u64(), &r["entry_symbol"]),
        (Some(0x0100_0028), &"_start".into())
    );
    assert_eq!(r["check"], Value::Null);
    let (code, out, err) = run("inspect ELF --profile e200z6");
    assert_eq!(code, 2);
    assert!(out.contains("sha256") && err.contains("VLE"));
    let (_, out, _) = run("inspect ELF --sections --symbols");
    assert!(out.contains(" .text\n") && out.contains(" work\n"), "{out}");

    let r = json(&format!(
        "disasm ELF --profile {PROFILE} --start work --json"
    ));
    let lines = r["lines"].as_array().unwrap();
    assert_eq!(lines[0]["symbol"], "work");
    assert_eq!(lines[0]["source"]["file"], "/src/inline.c");
    assert!(
        lines
            .iter()
            .all(|l| l["address"].as_u64().unwrap() < 0x0100_0028)
    );
    let (_, out, _) = run(&format!(
        "disasm ELF --profile {PROFILE} --start 0x1000028 --end 0x100002c"
    ));
    assert!(out.starts_with("01000028 <_start>:\n"), "{out}");
    assert_eq!(
        out.lines().filter(|l| l.contains(":  ")).count(),
        1,
        "{out}"
    );
    assert_eq!(
        run(&format!("disasm ELF --profile {PROFILE} --start 0x10")).0,
        2
    );
}

/// Verifies SAFE-011.
#[test]
fn catalogs_name_what_is_not_modeled() {
    let r = json("devices --json");
    let names: Vec<_> = r["devices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| &d["name"])
        .collect();
    assert_eq!(names, ["MPC5744P", "MPC5748G"]);
    let r = json("boards --json");
    assert_eq!(r["boards"][2]["name"], "DEVKIT-MPC5748G-rev-D");
    let r = json("boards DEVKIT-MPC5744P --json");
    let pins = r["board"]["pins"].as_array().unwrap();
    assert!(pins.iter().any(|p| p["name"] == "LED_RED"));
    let status = |line: &str, feature: &str| {
        let r = json(line);
        let rows = r["capabilities"].as_array().unwrap().clone();
        // No qualification evidence exists, so nothing may claim to be supported.
        assert!(rows.iter().all(|r| r["status"] != "supported"));
        let row = rows.into_iter().find(|r| r["feature"] == feature);
        row.unwrap_or_else(|| panic!("{feature}"))["status"].clone()
    };
    assert_eq!(
        status("capabilities --json", "cycle-accurate timing"),
        "unsupported"
    );
    let device = "capabilities --json --device MPC5744P";
    assert_eq!(status(device, "core 0 e200z4251n3"), "unverified");
    assert_eq!(status(device, "PBRIDGE_1: registers only"), "partial");
    assert_eq!(status(device, "SENT_1"), "unsupported");
    status("capabilities --json --profile e200z6", "group booke");
}

#[test]
fn correct_scenarios_pass_the_check_in_silence() {
    let (code, out, err) = run("test --check scenarios/blink5.yaml scenarios/turn-signal.yaml");
    assert_eq!((code, out.as_str(), err.as_str()), (0, "", ""));
    let other = file("version.yaml", b"schema: 99\nname: x\n");
    let (code, _, err) = run(&format!("test --check {}", other.display()));
    assert_eq!(code, 2);
    assert!(
        err.contains("version.yaml: line 1") && err.contains("99"),
        "{err}"
    );
}

/// Starts a program that listens, and connects to the port it reports.
fn debugged(line: &str) -> (Child, TcpStream) {
    let (child, at) = listening(line);
    let s = TcpStream::connect(at).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    (child, s)
}

fn listening(line: &str) -> (Child, String) {
    let mut child = command(line)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut first = String::new();
    let mut err = BufReader::new(child.stderr.take().unwrap());
    err.read_line(&mut first).unwrap();
    let at = first.trim_end().strip_prefix("gdb: listening on ");
    let at = at.unwrap_or_else(|| panic!("{first}"));
    assert!(at.starts_with("127.0.0.1:"));
    (child, at.to_owned())
}

/// Sends one packet and returns the body of the reply.
fn ask(s: &mut TcpStream, body: &str) -> String {
    let sum = body.bytes().fold(0u8, |a, b| a.wrapping_add(b));
    write!(s, "${body}#{sum:02x}").unwrap();
    let mut text = String::new();
    let mut byte = [0];
    while byte != *b"#" {
        s.read_exact(&mut byte).unwrap();
        text.push(byte[0].into());
    }
    s.read_exact(&mut [0; 2]).unwrap();
    s.write_all(b"+").unwrap();
    text[text.find('$').unwrap() + 1..text.len() - 1].into()
}

fn finish(child: Child) -> (i32, Value) {
    let o = child.wait_with_output().unwrap();
    let report = serde_json::from_slice(&o.stdout).unwrap();
    (o.status.code().unwrap(), report)
}

/// Register 32 is the program counter in the numbering of docs/debugging.html.
#[test]
fn a_debugger_finds_the_core_at_reset_and_ends_the_run() {
    let base = format!("core ELF --profile {PROFILE} --gdb 127.0.0.1:0 --halt-on-reset --json");
    let (child, mut s) = debugged(&base);
    assert_eq!(ask(&mut s, "p20"), "01000028");
    assert!(ask(&mut s, "Z0,1000036,2").starts_with("OK"));
    assert!(ask(&mut s, "c").starts_with("T05"));
    assert_eq!(ask(&mut s, "p20"), "01000036");
    // Strict mode refuses a register write.
    assert!(ask(&mut s, "P3=00000001").starts_with('E'));
    assert_eq!(ask(&mut s, "D"), "OK");
    let (code, r) = finish(child);
    assert_eq!((code, &r["outcome"]), (0, &"debugged".into()));
    assert_eq!(
        (&r["debugger"], &r["qualifying"]),
        (&true.into(), &true.into())
    );
}

#[test]
fn a_run_goes_on_after_the_debugger_and_remembers_its_writes() {
    let base = format!(
        "core ELF --profile {PROFILE} --gdb 127.0.0.1:0 --halt-on-reset --no-strict --json \
         --instructions 50"
    );
    let (child, mut s) = debugged(&base);
    assert_eq!(ask(&mut s, "P3=00000001"), "OK");
    assert_eq!(ask(&mut s, "D"), "OK");
    let (code, r) = finish(child);
    assert_eq!((code, &r["cores"][0]["retired"]), (0, &"50".into()));
    assert_eq!(
        (&r["qualifying"], &r["reproducible"]),
        (&false.into(), &false.into())
    );

    let (child, mut s) = debugged(&base);
    s.write_all(b"$k#6b").unwrap();
    let (code, r) = finish(child);
    assert_eq!((code, &r["outcome"]), (3, &"stopped".into()));
}

/// Without --halt-on-reset the program does not wait for a debugger. One that comes finds a
/// stopped core, perhaps before its first instruction.
#[test]
fn a_debugger_is_optional_without_halt_on_reset() {
    let base = format!("core ELF --profile {PROFILE} --gdb 127.0.0.1:0 --json");
    let (code, out, _) = run(&format!("{base} --instructions 50"));
    let r: Value = serde_json::from_str(&out).unwrap();
    assert_eq!((code, &r["cores"][0]["retired"]), (0, &"50".into()));
    assert_eq!(r["debugger"], false);

    let (child, mut s) = debugged(&format!("{base} --time 1000s"));
    assert!(ask(&mut s, "?").starts_with(['T', 'S']));
    s.write_all(b"$k#6b").unwrap();
    let (code, r) = finish(child);
    assert_eq!((code, &r["debugger"]), (3, &true.into()));
}

/// A big-endian PowerPC ELF with one segment, which is also the entry.
fn elf(name: &str, address: u32, words: &[u32]) -> PathBuf {
    let size = 4 * words.len() as u32;
    let mut b = vec![0x7F, b'E', b'L', b'F', 1, 2, 1];
    b.resize(16, 0);
    let half = |b: &mut Vec<u8>, list: &[u16]| list.iter().for_each(|h| b.extend(h.to_be_bytes()));
    let word = |b: &mut Vec<u8>, list: &[u32]| list.iter().for_each(|w| b.extend(w.to_be_bytes()));
    half(&mut b, &[2, 20]); // Executable, PowerPC.
    word(&mut b, &[1, address, 52, 0, 0]);
    half(&mut b, &[52, 32, 1, 40, 0, 0]);
    // One loadable segment, readable and executable. The flag marks VLE code.
    word(
        &mut b,
        &[1, 84, address, address, size, size, 0x1000_0005, 4],
    );
    word(&mut b, words);
    file(name, &b)
}

/// The report names the true reason why a run is no evidence. A run without outside influence
/// can be repeated, also when it is no evidence.
/// Verifies MODE-013, SAFE-008.
#[test]
fn an_allowed_register_without_a_model_is_named_as_the_reason() {
    let program = elf(
        "unmodeled.elf",
        0x0100_0000,
        &[
            0x707F_E403, // e_lis r3,0xFC03
            0x5083_8000, // e_lwz r4,-0x8000(r3)     PCM
            0xE800_4400, // se_b .; se_nop
        ],
    );
    let line = format!(
        "run {} --device MPC5744P --boot entry --time 1us --no-strict --allow-unmodeled \
         0xFC028000-0xFC02BFFF",
        program.display()
    );
    let (code, text, _) = run(&line);
    assert_eq!(code, 0, "{text}");
    assert!(
        text.contains("not evidence: the program used a part without a model"),
        "{text}"
    );
    assert!(!text.contains("debugger"), "{text}");
    let r = json(&format!("{line} --json"));
    assert_eq!(
        (&r["qualifying"], &r["reproducible"]),
        (&false.into(), &true.into())
    );
    assert!(!r["limitations"].to_string().contains("debugger"));
}

/// The small debugger client names a refused read, goes on with the next command and fails.
#[test]
fn the_python_debugger_client_prints_a_refusal() {
    let (mut child, at) = listening(&format!(
        "core ELF --profile {PROFILE} --gdb 127.0.0.1:0 --halt-on-reset"
    ));
    let o = Command::new("python3")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tools/firmware/rsp.py"
        ))
        .args([&at, "mem=0xFFFF0000,4", "regs"])
        .output();
    let Ok(o) = o else {
        eprintln!("NOT RUN: there is no python3");
        child.kill().unwrap();
        return;
    };
    let _ = child.wait_with_output();
    let (out, err) = (
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr),
    );
    assert!(!err.contains("Traceback"), "{err}");
    assert!(
        err.contains("mem=0xFFFF0000,4: the simulator refuses it with E"),
        "{err}"
    );
    assert!(out.contains("pc "), "{out}");
    assert_eq!(o.status.code(), Some(1));
}
