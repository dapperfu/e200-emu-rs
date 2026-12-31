//! The browser session on the scripted double.

use serde_json::{Value, json};
use sim_mcu::control::ControlError;
use sim_wasm::board::BoardView;
use sim_wasm::lab::{Lab, catalog, wide};

const MS: u64 = 1_000_000_000;

fn demo() -> Lab {
    Lab::demo(false).expect("the demo starts")
}

fn run(lab: &mut Lab, until: u64) {
    while !lab.run_slice(&until.to_string(), "250000000").unwrap() {}
}

/// Verifies API-005, WEB-004.
#[test]
fn wide_integers_stay_exact() {
    assert_eq!(wide("18446744073709551615"), Ok(u64::MAX));
    for bad in ["18446744073709551616", "-1", "+1", "1.0", "", " 1", "1e3"] {
        assert!(wide(bad).is_err(), "{bad}");
    }
    let mut lab = demo();
    // 2^53 + 1 ps is the first time a JavaScript number cannot hold.
    lab.run_slice("2000000000001", "9007199254740993").unwrap();
    assert_eq!(
        lab.status()["time"],
        "2000000000000",
        "the scripted stop comes first"
    );
    lab.reset().unwrap();
    assert!(
        lab.run_slice("9007199254740993", "9007199254740993")
            .unwrap()
    );
    assert_eq!(lab.status()["time"], "9007199254740993");
}

#[test]
fn a_run_does_not_depend_on_its_slices() {
    let (mut whole, mut parts) = (demo(), demo());
    let names = ["dut.PA11".to_owned(), "dut.J1-2".to_owned()];
    whole.capture(&names).unwrap();
    parts.capture(&names).unwrap();
    let end = (10 * MS).to_string();
    assert!(whole.run_slice(&end, &end).unwrap());
    while !parts.run_slice(&end, "777777777").unwrap() {}
    assert_eq!(whole.edges(0, 9999), parts.edges(0, 9999));
    assert_eq!(whole.status(), parts.status());
}

/// Verifies WEB-004.
#[test]
fn pause_is_reported_as_the_reason() {
    let mut lab = demo();
    assert!(!lab.run_slice("5000000000", "1000000").unwrap());
    lab.pause();
    assert_eq!(lab.status()["stop"]["kind"], "pause");
    assert_eq!(lab.status()["state"], "Paused");
    assert_eq!(lab.status()["time"], "1000000");
}

/// Verifies SAFE-010.
#[test]
fn the_demo_is_never_evidence() {
    let lab = demo();
    let s = lab.status();
    assert_eq!(
        (&s["demo"], &s["qualifying"]),
        (&true.into(), &false.into())
    );
    let report: Value = serde_json::from_str(&lab.results()).unwrap();
    assert_eq!(report["scripted_demo"], true);
}

#[test]
fn unsupported_behavior_stops_with_its_message() {
    let mut lab = demo();
    run(&mut lab, 3000 * MS);
    let s = lab.status();
    assert_eq!(
        (&s["state"], &s["stop"]["kind"]),
        (&"Error".into(), &"unsupported".into())
    );
    assert!(matches!(
        lab.run_slice("4000000000000", "1"),
        Err(ControlError::State { .. })
    ));
}

/// Verifies WEB-004, WEB-006.
#[test]
fn listing_shows_symbols_source_and_breakpoints() {
    let mut lab = demo();
    lab.set_breakpoint(0, "execute", 0x0100_0010, 4).unwrap();
    for _ in 0..4 {
        lab.step(0).unwrap();
    }
    assert_eq!(lab.status()["stop"]["kind"], "breakpoint");
    let v = lab.disassembly(0, None, 6).unwrap();
    assert_eq!(v["pc"], 0x0100_0010);
    let rows = v["rows"].as_array().unwrap();
    // GNU objdump of the demo listing. The symbol `loop` gives the start before the PC.
    assert_eq!(rows[0]["address"], 0x0100_000C);
    assert_eq!(rows[0]["symbol"], "loop");
    assert_eq!(rows[0]["bytes"], "1C840001");
    assert!(rows[0]["text"].as_str().unwrap().starts_with("e_add16i"));
    assert!(rows[1]["text"].as_str().unwrap().starts_with("e_stw"));
    assert_eq!(
        (&rows[1]["breakpoint"], &rows[1]["line"]),
        (&true.into(), &8.into())
    );
    assert!(rows[2]["text"].as_str().unwrap().contains("100000c"));
    assert_eq!(rows[3]["text"], "(no memory at 0x01000018)");
    assert_eq!(rows.len(), 4, "the listing ends where memory ends");
    let s = lab.source(0).unwrap();
    assert_eq!(
        (&s["file"], &s["line"], &s["symbol"]),
        (&"demo.s".into(), &8.into(), &"loop".into())
    );
}

#[test]
fn a_listing_ends_at_the_top_of_memory() {
    let v = demo().disassembly(0, Some(0xFFFF_FFFC), 100).unwrap();
    assert_eq!(v["rows"].as_array().unwrap().len(), 1);
    assert_eq!(
        demo()
            .memory(0, 0xFFFF_FFF0, 64)
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

/// Verifies USER-004.
#[test]
fn debugger_writes_need_confirmation() {
    let mut lab = demo();
    assert!(lab.write_memory(0, 0x4000_0000, &[1], false).is_err());
    assert!(lab.write_register(0, "r3", "5", false).is_err());
    assert_eq!(lab.status()["flaws"], json!([]));
    lab.write_memory(0, 0x4000_0000, &[0xAA], true).unwrap();
    assert_eq!(lab.status()["flaws"].as_array().map(Vec::len), Some(1));
    assert_eq!(lab.memory(0, 0x4000_0000, 16).unwrap()[0]["bytes"][0], 0xAA);
    lab.write_register(0, "r3", "0xFFFFFFFFFFFFFFFF", true)
        .unwrap();
    assert!(lab.write_register(0, "r32", "0", true).is_err());

    let mut strict = Lab::demo(true).unwrap();
    let refused = strict.write_memory(0, 0x4000_0000, &[1], true);
    assert!(matches!(refused, Err(ControlError::Strict { .. })));
    assert_eq!(strict.status()["flaws"], json!([]));
}

/// Verifies WEB-008, WEB-011.
#[test]
fn states_keep_high_z_unknown_and_contention_apart() {
    let mut lab = demo();
    let ch = lab
        .capture(&["dut.PA3".into(), "dut.J1-2".into(), "dut.PE0".into()])
        .unwrap();
    assert_eq!(ch, [0, 1, 2]);
    run(&mut lab, 4 * MS);
    let e = lab.edges(0, 9999);
    let of = |c: u32| -> Vec<(u64, u8)> {
        (0..e.times.len())
            .filter(|i| e.channels[*i] == c)
            .map(|i| (e.times[i] / 1_000_000, e.states[i]))
            .collect()
    };
    // High at 0, released at 1 ms, unknown at 2 ms, low at 3 ms.
    assert_eq!(of(0), [(0, 1), (1000, 2), (2000, 3), (3000, 0)]);
    // The second driver pulls low from 0.5 ms on. An unknown driver may agree with it, so that
    // is an unknown net and not contention.
    assert_eq!(
        of(1),
        [(0, 1), (500, 0x83), (1000, 0), (2000, 3), (3000, 0)]
    );
    assert_eq!(of(2).last(), Some(&(4000, 4)));
    assert_eq!(e.microvolts.last(), Some(&800_000));

    // A cursor returns each edge once.
    let head = lab.edges(0, 3);
    let tail = lab.edges(head.next, 9999);
    assert_eq!(head.times.len() + tail.times.len(), e.times.len());
}

/// Verifies WEB-014.
#[test]
fn vcd_has_every_kind_of_value() {
    let mut lab = demo();
    lab.capture(&["dut.PA3".into(), "dut.J1-2".into(), "dut.PE0".into()])
        .unwrap();
    run(&mut lab, 4 * MS);
    let vcd = lab.vcd();
    for line in [
        "$timescale 1 ps $end",
        "$scope module dut $end",
        "$var wire 1 ! PA3 $end",
        " PE0_volts $end",
        "#1000000000\nz!",
        "r0.800000 ",
    ] {
        assert!(vcd.contains(line), "{line}");
    }
    assert!(!vcd.contains("PA3_volts"), "no voltage was seen on it");
}

/// Verifies WEB-014.
#[test]
fn a_snapshot_continues_the_same_run() {
    let mut lab = demo();
    lab.capture(&["dut.PA11".into()]).unwrap();
    run(&mut lab, 3 * MS);
    let saved = lab.snapshot().unwrap();
    run(&mut lab, 9 * MS);
    let (first, status) = (lab.edges(0, 9999), lab.status());
    lab.restore(&saved).unwrap();
    assert_eq!(lab.status()["time"], (3 * MS).to_string());
    run(&mut lab, 9 * MS);
    assert_eq!((lab.edges(0, 9999), lab.status()), (first, status));
    assert!(matches!(
        lab.restore(&saved[..9]),
        Err(ControlError::Snapshot { .. })
    ));
}

/// Verifies WEB-012.
#[test]
fn can_frames_are_checked_and_listed_once() {
    let mut lab = demo();
    let mut send = |id, data: &[u8], flags: &[&str]| {
        let flags: Vec<String> = flags.iter().map(|f| f.to_string()).collect();
        lab.can_send("dut.CAN0", id, data, &flags)
    };
    assert!(send(0x800, &[], &[]).is_err());
    assert!(send(0x800, &[0; 9], &["extended"]).is_err());
    assert!(send(1, &[1], &["remote"]).is_err());
    assert!(send(1, &[], &["remote", "fd"]).is_err());
    assert!(send(1, &[0; 9], &["fd"]).is_err());
    assert!(send(1, &[], &["brs"]).is_err());
    assert!(send(1, &[], &["fast"]).is_err());
    send(0x7FF, &[1, 2], &[]).unwrap();
    send(1, &[3; 12], &["fd", "brs"]).unwrap();
    run(&mut lab, 10 * MS);
    let mut v = lab.can_frames("dut.CAN0", "0").unwrap();
    assert_eq!(v["next"], "3");
    let fd = v["frames"].as_array_mut().unwrap().remove(1);
    assert_eq!(fd["data"].as_array().unwrap().len(), 12);
    let flags = ["fd", "brs", "esi"].map(|k| fd[k].as_bool().unwrap());
    assert_eq!(flags, [true, true, false]);
    assert_eq!(
        (&v["frames"][0]["id"], &v["frames"][0]["source"]),
        (&0x7FF.into(), &"external".into())
    );
    assert_eq!(
        (&v["frames"][1]["id"], &v["frames"][1]["time"]),
        (&0x123.into(), &"10000000000".into())
    );
    assert_eq!(
        lab.can_frames("dut.CAN0", "3").unwrap()["frames"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    assert!(lab.can_frames("can9", "0").is_err());
}

/// Verifies WEB-010.
#[test]
fn stimulus_reaches_the_endpoint() {
    let mut lab = demo();
    let sw = "dut.SW1".to_owned();
    lab.run_slice("1", "1").unwrap();
    lab.drive(&sw, "high").unwrap();
    assert_eq!(
        lab.observe(std::slice::from_ref(&sw)).unwrap()[0]["logic"],
        "high"
    );
    for (level, logic) in [("resistor-low", "low"), ("resistor-high", "high")] {
        lab.drive(&sw, level).unwrap();
        let o = lab.observe(std::slice::from_ref(&sw)).unwrap();
        assert_eq!(o[0]["logic"], logic);
    }
    lab.drive(&sw, "release").unwrap();
    assert_eq!(lab.observe(&[sw]).unwrap()[0]["logic"], "high-z");
    lab.drive("dut.RV1", "uv:1650000").unwrap();
    let o = lab.observe(&["dut.RV1".into(), "dut.none".into()]).unwrap();
    assert_eq!(o[0]["microvolts"], "1650000");
    assert_eq!(o[1]["error"], "unknown name 'dut.none'");
    assert!(lab.drive("dut.SW1", "uv:x").is_err());
    assert!(lab.connect("n", &["dut.SW1".into()]).is_err());
}

/// Verifies WEB-008.
#[test]
fn boards_and_packages_load() {
    let c = catalog();
    for b in c["boards"].as_array().unwrap() {
        let v = BoardView::of_board(b.as_str().unwrap()).unwrap();
        assert!(!v.leds.is_empty() && !v.switches.is_empty());
    }
    for p in c["packages"].as_array().unwrap() {
        let v = BoardView::of_package(p.as_str().unwrap()).unwrap();
        assert!(v.groups[0].pins.iter().any(|p| p.kind == "pad"));
    }
    // DEVKIT-MPC5744P schematic Rev E1: J2-1 is PD2, cut off by J178. The RGB LED is active low.
    let v = BoardView::of_board("DEVKIT-MPC5744P-rev-E1").unwrap();
    let j2 = v.groups.iter().find(|g| g.name == "J2").unwrap();
    let pins: Vec<&str> = j2.pins.iter().map(|p| p.number.as_str()).collect();
    assert_eq!(pins[..3], ["1", "2", "3"]);
    assert_eq!(
        (
            j2.pins[0].signal.as_str(),
            j2.pins[0].open_jumper.as_deref()
        ),
        ("PD2", Some("J178"))
    );
    assert!(!v.leds[0].active_high);
}

/// Verifies CFG-002.
#[test]
fn the_setup_takes_a_crystal_and_a_voltage() {
    let with = |hz: u32, uv: u32| {
        let more =
            format!(r#","crystals":[["XOSC",{hz}]],"environment":[["adc_reference",{uv}]]}}"#);
        Lab::create(&DEVKIT.replace('}', &more))
    };
    let lab = with(20_000_000, 5_000_000).unwrap();
    let seen = lab.observe(&["dut.RV1".into()]).unwrap().to_string();
    assert!(seen.contains("2500000"), "{seen}");
    for (hz, uv, name) in [
        (7_999_999, 5_000_000, "XOSC"),
        (8_000_000, 1, "adc_reference"),
    ] {
        let e = with(hz, uv).err().unwrap().to_string();
        assert!(e.contains(&format!("outside the range of {name}")), "{e}");
    }
}

const DEVKIT: &str = r#"{"board":"DEVKIT-MPC5744P-rev-E1","package":null,"fidelity":"InstructionTimed","strict":true}"#;

/// What the page shows of a board before any program: the knob in the middle and no reset.
#[test]
fn a_board_starts_with_its_knob_in_the_middle() {
    let setup = DEVKIT.replace('}', r#","watchdog":false}"#);
    for setup in [DEVKIT, &setup] {
        let lab = Lab::create(setup).unwrap();
        let seen = lab.observe(&["dut.RV1".into()]).unwrap();
        assert_eq!(seen[0]["microvolts"], "1650000");
        assert_eq!(lab.status()["resets"], json!([]));
        assert_eq!(lab.status()["strict"], true);
    }
}

#[test]
fn wrong_input_is_an_error_and_not_a_result() {
    assert!(matches!(
        Lab::create("{"),
        Err(ControlError::Invalid { .. })
    ));
    let ambiguous = DEVKIT.replace("5744P-rev-E1", "5748G");
    let e = Lab::create(&ambiguous).err().unwrap();
    assert!(e.to_string().contains("B and D"), "{e}");
    let mut lab = Lab::create(DEVKIT).unwrap();
    assert_eq!(lab.status()["state"], "Unconfigured");
    assert!(lab.load_elf(b"\x7fELF", false).is_err());
    assert!(demo().load_elf(b"\x7fELF", false).is_err());

    let problems = lab.check_scenario("schema: 1\nnonsense: 2\n").unwrap();
    assert!(!problems.as_array().unwrap().is_empty());
    let text = std::fs::read_to_string("../../scenarios/blink5.yaml").unwrap();
    assert_eq!(lab.check_scenario(&text).unwrap(), json!([]));
    let results = lab.run_scenario(&text).unwrap();
    assert_eq!(results[0]["verdict"], "error");
    let detail = results[0]["detail"].as_str().unwrap();
    assert!(detail.contains("load the program"), "{detail}");
}

/// Unmodified Blink5 in the session of the page.
///
/// Reference: Req: WEB-001, WEB-003, WEB-007, WEB-013, plans/20261230_215228_e200-sim-parallel-build.md
#[test]
fn firmware_runs() {
    let root = std::env::var("E200_FIRMWARE").unwrap_or("../../firmware".into());
    let path = format!("{root}/DEVKIT-MPC5744P-Examples/examples/basics/Blink5/Blink5.elf");
    let Ok(elf) = std::fs::read(&path) else {
        let line = format!("\nNOT RUN: {path} is missing\n");
        std::io::Write::write_all(&mut std::io::stderr(), line.as_bytes()).unwrap();
        return;
    };
    let mut lab = Lab::create(DEVKIT).unwrap();
    lab.load_elf(&elf, false).unwrap();
    lab.capture(&["dut.PA4".into()]).unwrap();
    // PA4 blinks at 32 Hz, so it has an edge every 15.625 ms: four in 62.5 ms. The start-up time
    // is not known, so the run is as long as the start of the checks in scenarios/blink5.yaml.
    run(&mut lab, 200 * MS);
    let status = lab.status();
    assert_eq!(
        (&status["state"], &status["qualifying"]),
        (&"Paused".into(), &true.into())
    );
    assert!(lab.edges(0, 99).times.len() >= 4);
    assert!(lab.vcd().contains("$var wire 1 ! PA4 $end"));
    let source = lab.source(0).unwrap();
    assert_eq!(source["available"], true);
    let rows = lab.disassembly(0, None, 20).unwrap();
    let rows = rows["rows"].as_array().unwrap();
    assert!(rows.iter().any(|r| r["line"].is_u64()), "{rows:?}");
}

/// Verifies MEM-012, SAFE-002.
#[test]
fn a_faulty_memory_cell_shows_in_the_status() {
    let mut lab = demo();
    assert_eq!(lab.status()["memoryCellFaults"], serde_json::json!([]));
    assert!(lab.fault_memory_cell(0x4000_0000, 3).is_err());
    lab.fault_memory_cell(0x4000_0004, 1).unwrap();
    run(&mut lab, MS);
    assert_eq!(
        lab.status()["memoryCellFaults"],
        serde_json::json!([{"time": "0", "device": "dut", "address": 0x4000_0004, "wrongBits": 1}])
    );
}
