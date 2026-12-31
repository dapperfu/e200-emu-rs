//! Every operation, its results and its errors.
//!
//! Reference: Req: SIL-002, SIL-003, SIL-004, SIL-005, SIL-006, SIL-007, SIL-008, SIL-009, SIL-010, SIL-011, SIL-012, SIL-013, SIL-014, SIL-015, SIL-016, SIL-017, SIL-019, SIL-020, plans/20261230_215228_e200-sim-parallel-build.md

mod common;
use common::*;
use serde_json::{Value, json};
use sim_kernel::SimTime;
use sim_mcu::control::*;
use sim_mcu::fake::FakeSim;
use sim_nets::Drive;
use sim_protocol::{Configurable, OPERATIONS, Options, Session};
use std::rc::Rc;

/// 2^53 + 1, the first integer a JavaScript number cannot hold.
const BIG: u64 = (1 << 53) + 1;

/// Verifies SIL-001.
#[test]
fn hello_and_limits_report_the_server() {
    let mut c = Client::new();
    let h = c.ok("HELLO", json!({"versions": [7, 1], "client": "test"}));
    assert_eq!(h["version"], 1);
    assert_eq!(h["operations"], json!(OPERATIONS));
    assert_eq!(h["load_file"], false);
    let l = c.ok("LIMITS", json!({}));
    assert_eq!(l["server"], h["limits"]);
    assert_eq!(l["simulation"]["queued_events"], "1048576");
    c.fails("HELLO", json!({"versions": [2]}), "unsupported_version");
}

#[test]
fn describe_and_ready_report_the_simulation() {
    let mut c = Client::new();
    let d = c.ok("DESCRIBE", json!({}));
    assert_eq!(d["config"]["devices"][0]["device"], "MPC5744P");
    assert_eq!(d["config"]["fidelity"], "functional");
    assert_eq!(d["cores"][0]["device"], "dut");
    assert_eq!(d["endpoints"][1]["name"], "dut.PA1");
    assert_eq!(d["can_networks"], json!(["dut.CAN0"]));
    let r = c.ok("READY", json!({}));
    assert_eq!(r["state"], "ready");
    assert_eq!(r["time"], "0");
    assert_eq!(r["qualifying"], true);
    assert_eq!(r["reproducible"], true);
    assert_eq!(r["instructions"][0]["retired"], "0");
    let core = CoreRef {
        device: "dut".into(),
        core: 0,
    };
    c.sim.write_register(&core, Register::Lr, 1).unwrap();
    assert_eq!(c.ok("READY", json!({}))["qualifying"], false);
}

/// Verifies SNAP-011.
#[test]
fn a_live_interface_is_reported() {
    let mut c = Client::with(Options {
        live_interfaces: vec!["dut.CAN0=vcan0".into()],
        ..Options::default()
    });
    assert_eq!(c.ok("READY", json!({}))["reproducible"], false);
    let h = c.ok("HELLO", json!({"versions": [1]}));
    assert_eq!(h["live_interfaces"], json!(["dut.CAN0=vcan0"]));
}

#[test]
fn load_checks_the_image() {
    let load = |segments: Value| json!({"device": "dut", "boot": "entry", "image": {"entry": 4096, "segments": segments}});
    let mut c = Client::raw(fake(true), Options::default());
    c.ok("HELLO", json!({"versions": [1]}));
    c.fails("RUN_UNTIL", json!({"until": "5"}), "invalid_state");
    // "3q2+7w==" is DE AD BE EF in base64.
    c.ok(
        "LOAD",
        load(json!([{"address": 4096, "data": "3q2+7w==", "zero_fill": 4}])),
    );
    let core = CoreRef {
        device: "dut".into(),
        core: 0,
    };
    let read = c.sim.read_memory(&core, 4096, 4).unwrap();
    assert_eq!(read, [0xDE, 0xAD, 0xBE, 0xEF]);
    c.fails(
        "LOAD",
        load(json!([{"address": 4294967295u32, "data": "3q2+7w=="}])),
        "invalid_params",
    );
    c.fails(
        "LOAD",
        load(json!([{"address": 0, "data": "", "zero_fill": 268435457}])),
        "limit_exceeded",
    );
    c.fails(
        "LOAD",
        load(json!([{"address": 0, "data": "3q2+7w"}])),
        "invalid_params",
    );
    c.fails(
        "LOAD",
        json!({"device": "dut", "boot": "entry"}),
        "invalid_params",
    );
    c.fails(
        "LOAD",
        json!({"device": "dut", "boot": "entry", "image": {"entry": 0, "segments": [], "sha256": "00"}}),
        "invalid_params",
    );
    c.fails(
        "LOAD",
        json!({"device": "x", "boot": "entry", "image": {"entry": 0, "segments": []}}),
        "unknown_name",
    );
    c.fails(
        "LOAD",
        json!({"device": "dut", "boot": "entry", "file": ""}),
        "unavailable",
    );
    // Firmware cannot be replaced under a running guest.
    c.ok("RUN_UNTIL", json!({"until": "5"}));
    c.fails("LOAD", load(json!([])), "invalid_state");
    c.ok("RESET", json!({}));
    c.ok("LOAD", load(json!([])));
}

#[test]
fn a_loader_reads_files() {
    let mut c = Client::with(Options {
        loader: Some(Box::new(|b| match b {
            b"good" => Ok(image()),
            _ => Err("not firmware".into()),
        })),
        ..Options::default()
    });
    assert_eq!(c.ok("HELLO", json!({"versions": [1]}))["load_file"], true);
    let load = |f: &str| json!({"device": "dut", "boot": "boot_header", "file": f});
    c.ok("LOAD", load("Z29vZA=="));
    let e = c.fails("LOAD", load("YmFk"), "invalid_params");
    assert_eq!(e["message"], "not firmware");
}

#[test]
fn reset_returns_to_ready() {
    let mut c = Client::new();
    c.ok("RUN_UNTIL", json!({"until": "1000"}));
    assert_eq!(c.ok("RESET", json!({"device": "dut"}))["time"], "1000");
    assert_eq!(c.ok("READY", json!({}))["state"], "ready");
    let mut c = Client::raw(fake(false), Options::default());
    c.ok("HELLO", json!({"versions": [1]}));
    c.fails("RESET", json!({}), "invalid_state");
}

#[test]
fn connections_name_known_endpoints() {
    let mut c = Client::new();
    c.ok(
        "CONNECT",
        json!({"net": "a", "endpoints": ["dut.PA0", "dut.PA1"]}),
    );
    c.ok("DISCONNECT", json!({"endpoint": "dut.PA0"}));
    c.fails(
        "CONNECT",
        json!({"net": "a", "endpoints": ["dut.PZ9"]}),
        "unknown_name",
    );
    c.fails(
        "CONNECT",
        json!({"net": "a", "endpoints": []}),
        "invalid_params",
    );
    c.fails(
        "CONNECT",
        json!({"net": "", "endpoints": ["dut.PA0"]}),
        "invalid_params",
    );
    c.fails("DISCONNECT", json!({"endpoint": "dut.PZ9"}), "unknown_name");
}

#[test]
fn drives_have_explicit_states() {
    let mut c = Client::new();
    let state = |c: &mut Client| {
        let o = c.ok("OBSERVE", json!({"endpoints": ["dut.PA0"]}));
        o["observations"][0].clone()
    };
    assert_eq!(state(&mut c)["state"], "high_z");
    let drive = |s: &str, d: Value| json!({"source": s, "endpoint": "dut.PA0", "drive": d});
    c.ok("DRIVE", drive("a", json!({"state": "high"})));
    assert_eq!(state(&mut c)["state"], "high");
    c.ok(
        "DRIVE",
        drive("b", json!({"state": "low", "strength": "weak"})),
    );
    assert_eq!(state(&mut c)["state"], "high");
    c.ok("RELEASE", json!({"source": "a", "endpoint": "dut.PA0"}));
    assert_eq!(state(&mut c)["state"], "low");
    // A resistor outside the chip wins against the pull of a pad and loses against an output.
    let resistor = json!({"state": "high", "strength": "resistor"});
    c.ok("DRIVE", drive("a", resistor));
    assert_eq!(state(&mut c)["state"], "high");
    c.ok("DRIVE", drive("b", json!({"state": "low"})));
    assert_eq!(state(&mut c)["state"], "low");
    c.ok("RELEASE", json!({"source": "a", "endpoint": "dut.PA0"}));
    c.ok("DRIVE", drive("b", json!({"state": "unknown"})));
    assert_eq!(state(&mut c)["state"], "unknown");
    c.ok("DRIVE", drive("b", json!({"state": "low"})));
    c.ok("DRIVE", drive("a", json!({"state": "high"})));
    assert_eq!(state(&mut c)["contention"], true);
    c.ok("DRIVE", drive("a", json!({"state": "released"})));
    c.ok(
        "DRIVE",
        drive(
            "b",
            json!({"state": "analog", "microvolts": "-9007199254740993"}),
        ),
    );
    assert_eq!(state(&mut c)["microvolts"], "-9007199254740993");
}

/// LED_RED of the stand-in is lit by a low level.
/// Verifies BOARD-005.
#[test]
fn an_led_has_a_light() {
    let mut sim = FakeSim::new(FakeSim::config(false), &["dut.LED_RED", "dut.PA0"]);
    sim.load("dut", &image(), BootMode::Entry).unwrap();
    let mut c = Client::raw(sim, Options::default());
    c.ok("HELLO", json!({"versions": [1]}));
    for (state, led) in [("low", "on"), ("high", "off"), ("unknown", "unknown")] {
        let drive = json!({"source": "a", "endpoint": "dut.LED_RED", "drive": {"state": state}});
        c.ok("DRIVE", drive);
        let r = c.ok("OBSERVE", json!({"endpoints": ["dut.LED_RED", "dut.PA0"]}));
        assert_eq!(r["observations"][0]["led"], led);
        assert!(r["observations"][1].get("led").is_none());
    }
}

#[test]
fn bad_drives_change_nothing() {
    let mut c = Client::new();
    c.ok("RUN_UNTIL", json!({"until": "100"}));
    let p =
        |d: Value, at: Value| json!({"source": "a", "endpoint": "dut.PA0", "drive": d, "at": at});
    c.fails(
        "DRIVE",
        p(json!({"state": "high"}), json!("99")),
        "time_in_past",
    );
    for bad in [
        json!({"state": "up"}),
        json!({"state": "released", "strength": "weak"}),
        json!({"state": "high", "volts": 3}),
        json!({"state": "analog"}),
        json!({"state": "analog", "microvolts": 5}),
        json!({}),
        json!("high"),
    ] {
        c.fails("DRIVE", p(bad, json!("200")), "invalid_params");
    }
    c.fails(
        "DRIVE",
        json!({"source": "", "endpoint": "dut.PA0", "drive": {"state": "low"}}),
        "invalid_params",
    );
    c.fails(
        "RELEASE",
        json!({"source": "a", "endpoint": "dut.PZ9"}),
        "unknown_name",
    );
    c.fails(
        "RELEASE",
        json!({"source": "a", "endpoint": "dut.PA0", "at": "1"}),
        "time_in_past",
    );
    c.fails(
        "OBSERVE",
        json!({"endpoints": ["dut.PA0", "no"]}),
        "unknown_name",
    );
}

#[test]
fn steps_report_time_and_counts() {
    let mut c = Client::with(Options {
        slice_instructions: 3,
        ..Options::default()
    });
    let r = c.ok("STEP", json!({"device": "dut", "core": 0}));
    assert_eq!(
        r["stop"],
        json!({"reason": "step_done", "device": "dut", "core": 0})
    );
    assert_eq!(
        (&r["time"], &r["state"]),
        (&json!("1000"), &json!("paused"))
    );
    // Ten instructions take four slices.
    let r = c.ok("STEP", json!({"device": "dut", "core": 0, "count": "10"}));
    assert_eq!(r["stop"]["reason"], "step_done");
    assert_eq!(r["instructions"][0]["retired"], "11");
    let r = c.ok(
        "STEP",
        json!({"device": "dut", "core": 0, "count": "10", "until": "15000"}),
    );
    assert_eq!(r["stop"]["reason"], "time_reached");
    assert_eq!(r["instructions"][0]["retired"], "15");
    let core = |d: &str, n: u8, count: &str| json!({"device": d, "core": n, "count": count});
    c.fails("STEP", core("dut", 1, "1"), "unknown_name");
    c.fails("STEP", core("dut", 0, "0"), "invalid_params");
    c.fails(
        "STEP",
        json!({"device": "dut", "core": 0, "until": "1"}),
        "time_in_past",
    );
}

#[test]
fn a_breakpoint_ends_a_counted_step() {
    let mut c = Client::new();
    let core = CoreRef {
        device: "dut".into(),
        core: 0,
    };
    // The entry is 0x1000 and an instruction adds 4.
    c.sim
        .set_breakpoint(&core, BreakKind::Execute, 0x100C, 4)
        .unwrap();
    let r = c.ok("STEP", json!({"device": "dut", "core": 0, "count": "10"}));
    assert_eq!(
        r["stop"],
        json!({"reason": "breakpoint", "device": "dut", "core": 0, "pc": 0x100C})
    );
    assert_eq!(r["state"], "halted");
    assert_eq!(r["instructions"][0]["retired"], "3");
}

#[test]
fn run_until_is_absolute_or_relative() {
    let mut c = Client::new();
    let r = c.ok("RUN_UNTIL", json!({"until": "2500000000"}));
    assert_eq!(
        (&r["time"], &r["stop"]["reason"]),
        (&json!("2500000000"), &json!("time_reached"))
    );
    assert_eq!(c.ok("RUN_UNTIL", json!({"for": "7"}))["time"], "2500000007");
    // Running to the current time is allowed.
    c.ok("RUN_UNTIL", json!({"until": "2500000007"}));
    c.fails("RUN_UNTIL", json!({"until": "1"}), "time_in_past");
    c.fails("RUN_UNTIL", json!({}), "invalid_params");
    c.fails(
        "RUN_UNTIL",
        json!({"until": "1", "for": "1"}),
        "invalid_params",
    );
    c.fails(
        "RUN_UNTIL",
        json!({"for": u64::MAX.to_string()}),
        "invalid_params",
    );
}

#[test]
fn stops_are_reported() {
    let mut c = Client::new();
    let stop = |m: &str| StopReason::Unsupported { message: m.into() };
    c.sim.script_stop(SimTime(5000), stop("no model")).unwrap();
    let r = c.ok("RUN_UNTIL", json!({"until": "9000"}));
    assert_eq!(r["time"], "5000");
    assert_eq!(r["state"], "error");
    assert_eq!(
        r["stop"],
        json!({"reason": "unsupported", "message": "no model"})
    );
    assert_eq!(c.ok("READY", json!({}))["stop"], r["stop"]);
    c.fails("RUN_UNTIL", json!({"until": "9000"}), "invalid_state");
    c.fails("STEP", json!({"device": "dut", "core": 0}), "invalid_state");
}

/// Verifies RES-002.
#[test]
fn a_run_that_ends_early_does_not_look_complete() {
    let mut c = Client::new();
    c.sim
        .script_stop(SimTime(5000), StopReason::TimeReached)
        .unwrap();
    let r = c.ok("RUN_UNTIL", json!({"until": "9000"}));
    assert_eq!(
        (&r["time"], &r["stop"]["reason"]),
        (&json!("5000"), &json!("resource_limit"))
    );
}

/// Verifies MODE-001, RES-002.
#[test]
fn a_configured_limit_is_named_and_completes_the_simulation() {
    let mut c = Client::new();
    let stop = StopReason::limit("instructions", 5);
    c.sim.script_stop(SimTime(5000), stop).unwrap();
    let r = c.ok("RUN_UNTIL", json!({"until": "9000"}));
    assert_eq!(
        (&r["time"], &r["state"]),
        (&json!("5000"), &json!("completed"))
    );
    let message = "the configured limit `instructions` of 5 is reached";
    let want = json!({"reason": "resource_limit", "message": message});
    assert_eq!(r["stop"], want);
    c.fails("RUN_UNTIL", json!({"until": "9000"}), "invalid_state");
    c.ok("RESET", json!({}));
    assert_eq!(c.ok("READY", json!({}))["state"], "ready");
}

/// Verifies SIL-024, TIME-002.
#[test]
fn edges_keep_order_and_precision() {
    let mut c = Client::new();
    let r = c.ok("CAPTURE", json!({"endpoints": ["dut.PB0", "dut.PA0"]}));
    assert_eq!(
        r["channels"][1],
        json!({"endpoint": "dut.PA0", "channel": 1})
    );
    for (at, high) in [(BIG, true), (BIG + 1, false), (BIG + 5, true)] {
        c.sim
            .script_output(SimTime(at), "dut.PA0", Drive::strong(high))
            .unwrap();
    }
    c.ok("RUN_UNTIL", json!({"until": (BIG + 9).to_string()}));
    let r = c.ok("EDGE_BATCH", json!({"cursor": "0", "max": "2"}));
    assert_eq!(
        r["edges"][0],
        json!({"seq": "0", "time": "9007199254740993", "endpoint": "dut.PA0", "state": "high", "contention": false})
    );
    assert_eq!(r["edges"][1]["time"], "9007199254740994");
    assert_eq!(
        (&r["next"], &r["lost"], &r["more"]),
        (&json!("2"), &json!("0"), &json!(true))
    );
    let r = c.ok("EDGE_BATCH", json!({"cursor": r["next"]}));
    assert_eq!(r["edges"][0]["time"], "9007199254740998");
    assert_eq!((&r["next"], &r["more"]), (&json!("3"), &json!(false)));
    // A window keeps the cursor in front of the first edge after it.
    let from = (BIG + 1).to_string();
    let to = (BIG + 4).to_string();
    let r = c.ok(
        "EDGE_BATCH",
        json!({"cursor": "0", "max": "1", "from": from, "to": to}),
    );
    assert_eq!(r["edges"].as_array().unwrap().len(), 1);
    assert_eq!(
        (&r["edges"][0]["seq"], &r["next"]),
        (&json!("1"), &json!("2"))
    );
    assert_eq!(r["more"], false);
    c.fails(
        "EDGE_BATCH",
        json!({"cursor": "0", "max": "0"}),
        "invalid_params",
    );
    c.fails(
        "EDGE_BATCH",
        json!({"cursor": "0", "max": "16385"}),
        "limit_exceeded",
    );
    c.fails(
        "CAPTURE",
        json!({"endpoints": ["dut.PA1", "no"]}),
        "unknown_name",
    );
}

fn point(at: u64, state: &str) -> Value {
    json!({"at": at.to_string(), "drive": {"state": state}})
}

#[test]
fn a_wave_is_checked_before_it_is_scheduled() {
    let mut c = Client::with(Options {
        max_points: 4,
        ..Options::default()
    });
    c.ok("CAPTURE", json!({"endpoints": ["dut.PA0", "dut.PA1"]}));
    c.ok("RUN_UNTIL", json!({"until": "10"}));
    let wave = |tracks: Value| json!({"source": "w", "tracks": tracks});
    let good = json!({"endpoint": "dut.PA0", "points": [point(20, "high"), point(30, "low")]});
    for (second, code) in [
        (
            json!({"endpoint": "no", "points": [point(20, "high")]}),
            "unknown_name",
        ),
        (
            json!({"endpoint": "dut.PA1", "points": [point(5, "high")]}),
            "time_in_past",
        ),
        (
            json!({"endpoint": "dut.PA1", "points": [point(30, "high"), point(30, "low")]}),
            "invalid_params",
        ),
        (
            json!({"endpoint": "dut.PA1", "points": [point(30, "up")]}),
            "invalid_params",
        ),
        (
            json!({"endpoint": "dut.PA0", "points": [point(30, "low")]}),
            "invalid_params",
        ),
        (
            json!({"endpoint": "dut.PA1", "points": [point(1000, "low"), point(1001, "low"), point(1002, "low")]}),
            "limit_exceeded",
        ),
    ] {
        c.fails("WAVE", wave(json!([good, second])), code);
    }
    c.fails("WAVE", wave(json!([])), "invalid_params");
    c.ok(
        "WAVE",
        wave(json!([good, {"endpoint": "dut.PA1", "points": [point(25, "high")]}])),
    );
    c.ok("RUN_UNTIL", json!({"until": "40"}));
    let r = c.ok("EDGE_BATCH", json!({"cursor": "0"}));
    let seen: Vec<_> = r["edges"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| (e["time"].as_str().unwrap(), e["endpoint"].as_str().unwrap()))
        .collect();
    assert_eq!(
        seen,
        [("20", "dut.PA0"), ("25", "dut.PA1"), ("30", "dut.PA0")]
    );
}

#[test]
fn a_wave_that_does_not_fit_the_queue_is_refused() {
    let mut config = FakeSim::config(false);
    config.limits.queued_events = 2;
    let mut sim = FakeSim::new(config, &["dut.PA0"]);
    sim.load("dut", &image(), BootMode::Entry).unwrap();
    let mut c = Client::raw(sim, Options::default());
    c.ok("HELLO", json!({"versions": [1]}));
    let points = [point(1, "high"), point(2, "low"), point(3, "high")];
    let wave = |n: usize| json!({"source": "w", "tracks": [{"endpoint": "dut.PA0", "points": points[..n]}]});
    c.fails("WAVE", wave(3), "limit_exceeded");
    c.ok("WAVE", wave(2));
    c.fails("WAVE", wave(1), "limit_exceeded");
}

#[test]
fn faults_are_named() {
    let mut c = Client::new();
    let fault = |f: Value| json!({"name": "f", "fault": f});
    for f in [
        json!({"kind": "stuck_high", "endpoint": "dut.PA0"}),
        json!({"kind": "stuck_low", "endpoint": "dut.PA0"}),
        json!({"kind": "disconnect", "endpoint": "dut.PA0"}),
        json!({"kind": "short", "a": "dut.PA0", "b": "dut.PA1"}),
    ] {
        c.ok("FAULT", fault(f));
        assert_eq!(c.sim.active_faults().len(), 1);
    }
    c.ok("FAULT", fault(json!({"kind": "clear"})));
    assert!(c.sim.active_faults().is_empty());
    c.ok(
        "FAULT",
        json!({"name": "f", "fault": {"kind": "stuck_low", "endpoint": "dut.PA0"}, "at": "50"}),
    );
    c.ok("RUN_UNTIL", json!({"until": "60"}));
    assert_eq!(c.sim.active_faults().len(), 1);
    c.fails(
        "FAULT",
        json!({"name": "f", "fault": {"kind": "clear"}, "at": "50"}),
        "time_in_past",
    );
    // A forgotten fault is an error, not a clear.
    c.fails("FAULT", json!({"name": "f"}), "invalid_params");
    c.fails("FAULT", fault(json!({"kind": "melt"})), "invalid_params");
    c.fails(
        "FAULT",
        fault(json!({"kind": "short", "a": "dut.PA0", "b": "no"})),
        "unknown_name",
    );
}

/// Verifies MEM-012, SAFE-002.
#[test]
fn a_faulty_memory_cell_is_declared() {
    let mut c = Client::new();
    let fault = |device: &str, bits: u32, at: &str| {
        let f = json!({"kind": "memory_cell", "device": device, "address": 0x4000_0004, "wrong_bits": bits});
        json!({"name": "cell", "fault": f, "at": at})
    };
    c.fails("FAULT", fault("no", 1, "50"), "unknown_name");
    c.fails("FAULT", fault("dut", 3, "50"), "invalid_params");
    c.ok("FAULT", fault("dut", 1, "50"));
    let r = c.ok("READY", json!({}));
    assert!(r.get("memory_cell_faults").is_none(), "not yet");
    c.ok("RUN_UNTIL", json!({"until": "60"}));
    let r = c.ok("READY", json!({}));
    let seen = json!([{"time": "50", "device": "dut", "address": 0x4000_0004, "wrong_bits": 1}]);
    assert_eq!(r["memory_cell_faults"], seen);
    assert_eq!(r["qualifying"], true);
}

#[test]
fn can_frames_go_in_and_out() {
    let mut c = Client::new();
    c.ok(
        "CAN_SEND",
        json!({"network": "dut.CAN0", "id": 0x123, "data": "0aFF", "at": BIG.to_string()}),
    );
    let fd = "00".repeat(64);
    c.ok(
        "CAN_SEND",
        json!({"network": "dut.CAN0", "id": 0x1FFFFFFF, "extended": true, "fd": true, "brs": true, "data": fd, "at": (BIG + 1).to_string()}),
    );
    c.ok("RUN_UNTIL", json!({"until": (BIG + 2).to_string()}));
    let r = c.ok(
        "CAN_RECEIVE",
        json!({"network": "dut.CAN0", "cursor": "0", "max": "1"}),
    );
    assert_eq!(
        r["frames"],
        json!([{"time": "9007199254740993", "id": 0x123, "data": "0aff", "source": "external"}])
    );
    let r = c.ok(
        "CAN_RECEIVE",
        json!({"network": "dut.CAN0", "cursor": r["next"]}),
    );
    assert_eq!(r["frames"][0]["extended"], true);
    // A flag that is not set is left out.
    assert_eq!(r["frames"][0]["brs"], true);
    assert!(r["frames"][0].get("esi").is_none());
    assert_eq!(r["next"], "2");
    let send = |id: u32, x: Value| {
        let mut p = json!({"network": "dut.CAN0", "id": id, "data": ""});
        p.as_object_mut()
            .unwrap()
            .extend(x.as_object().unwrap().clone());
        p
    };
    for bad in [
        send(0x800, json!({})),
        send(0x20000000, json!({"extended": true})),
        send(1, json!({"data": "000000000000000000"})),
        send(1, json!({"data": "00".repeat(9), "fd": true})),
        send(1, json!({"data": "0"})),
        send(1, json!({"data": "zz"})),
        send(1, json!({"remote": true, "fd": true})),
        send(1, json!({"brs": true})),
        send(1, json!({"esi": true})),
        send(1, json!({"remote": true, "data": "01"})),
    ] {
        c.fails("CAN_SEND", bad, "invalid_params");
    }
    c.ok("CAN_SEND", send(1, json!({"remote": true, "data": "0000"})));
    c.fails(
        "CAN_SEND",
        send(1, json!({"network": "no"})),
        "unknown_name",
    );
    c.fails("CAN_SEND", send(1, json!({"at": "1"})), "time_in_past");
    c.fails(
        "CAN_RECEIVE",
        json!({"network": "no", "cursor": "0"}),
        "unknown_name",
    );
}

#[test]
fn snapshots_restore_the_state() {
    let mut c = Client::with(Options {
        max_kept_snapshots: 1,
        ..Options::default()
    });
    c.ok("RUN_UNTIL", json!({"until": "100"}));
    let s = c.ok("SNAPSHOT", json!({}));
    let k = c.ok("SNAPSHOT", json!({"keep": "a"}));
    assert_eq!((&k["kept"], &k["size"]), (&json!("a"), &s["size"]));
    assert!(k.get("data").is_none());
    c.fails("SNAPSHOT", json!({"keep": "b"}), "limit_exceeded");
    for restore in [json!({"data": s["data"]}), json!({"kept": "a"})] {
        c.ok("RUN_UNTIL", json!({"for": "100"}));
        assert_eq!(c.ok("RESTORE", restore)["time"], "100");
    }
    c.fails("RESTORE", json!({"kept": "b"}), "unknown_name");
    c.fails("RESTORE", json!({"data": "AAAA"}), "snapshot_rejected");
    c.fails("RESTORE", json!({}), "invalid_params");
}

#[test]
fn coverage_and_trace() {
    let mut c = Client::new();
    c.ok("STEP", json!({"device": "dut", "core": 0}));
    let r = c.ok("COVERAGE", json!({"categories": ["instructions"]}));
    assert_eq!(
        r,
        json!({"instructions": [{"instruction": "fake.nop", "count": "1"}]})
    );
    let r = c.ok("COVERAGE", json!({"categories": ["registers"]}));
    assert_eq!(r, json!({"registers": []}));
    c.fails(
        "COVERAGE",
        json!({"categories": ["lines"]}),
        "invalid_params",
    );
    c.ok(
        "TRACE_SELECT",
        json!({"instructions": true, "registers": false, "interrupts": false}),
    );
    c.fails(
        "TRACE_SELECT",
        json!({"instructions": true}),
        "invalid_params",
    );
    let r = c.ok("TRACE", json!({"cursor": "3"}));
    assert_eq!(r, json!({"events": [], "next": "3", "lost": "0"}));
}

/// Verifies CFG-002.
#[test]
fn configure_builds_a_simulation() {
    let mut target = Configurable {
        sim: None,
        build: Box::new(|config| {
            if config.devices[0].device != "MPC5744P" {
                return Err(ControlError::UnknownName {
                    name: config.devices[0].device.clone(),
                });
            }
            Ok(Box::new(FakeSim::new(config, &["dut.PA0"])))
        }),
    };
    let mut s = Session::new(Rc::new(Options::default()), None);
    let mut call = |op: &str, params: Value| -> Value {
        let line = json!({"v": 1, "id": "a", "op": op, "params": params}).to_string();
        serde_json::from_str(&s.request(&mut target, &line)[0]).unwrap()
    };
    call("HELLO", json!({"versions": [1]}));
    assert_eq!(call("READY", json!({}))["error"]["code"], "invalid_state");
    assert!(
        call("LIMITS", json!({}))["result"]
            .get("simulation")
            .is_none()
    );
    let config = |device: &str| {
        json!({"config": {
            "devices": [{"name": "dut", "device": device, "revision": "2"}],
            "fidelity": "instruction_timed", "strict": true,
            "limits": {"time": "9007199254740993", "queued_events": "9"},
        }})
    };
    assert_eq!(call("CONFIGURE", config("MPC5744P"))["ok"], true);
    assert_eq!(
        call("CONFIGURE", config("Z80"))["error"]["code"],
        "unknown_name"
    );
    let c = &call("DESCRIBE", json!({}))["result"]["config"];
    assert_eq!(c["fidelity"], "instruction_timed");
    assert_eq!(c["strict"], true);
    assert_eq!(c["limits"]["time"], "9007199254740993");
    assert_eq!(c["limits"]["queued_events"], "9");
    // Nothing shows a crystal or a voltage that the client did not set.
    assert!(c["devices"][0].get("crystals").is_none());
    assert!(c["devices"][0].get("environment").is_none());
    let mut changed = config("MPC5744P");
    let device = &mut changed["config"]["devices"][0];
    device["crystals"] = json!([{"clock": "XOSC", "hz": 20_000_000}]);
    device["environment"] = json!([{"name": "adc_reference", "microvolts": "5000000"}]);
    let want = device.clone();
    assert_eq!(call("CONFIGURE", changed)["ok"], true);
    let got = &call("DESCRIBE", json!({}))["result"]["config"]["devices"][0];
    for field in ["crystals", "environment"] {
        assert_eq!(got[field], want[field]);
    }
    // A fixed server refuses.
    let mut fixed = Client::new();
    fixed.fails("CONFIGURE", config("MPC5744P"), "unavailable");
}

/// Verifies SIL-029, SAFE-012. The fake device has no checker, so its answers are fixed.
#[test]
fn core_faults_are_checked_by_the_protocol() {
    let mut c = Client::new();
    let fault = |target: &str, more: serde_json::Value| {
        let mut f =
            json!({"kind": "core", "device": "dut", "core": "main", "target": target, "mask": "1"});
        f.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        json!({"name": "f", "fault": f})
    };
    c.fails("FAULT", fault("r32", json!({})), "invalid_params");
    c.fails(
        "FAULT",
        fault("r3", json!({"core": "third"})),
        "invalid_params",
    );
    c.fails(
        "FAULT",
        fault("r3", json!({"mode": "up"})),
        "invalid_params",
    );
    let r = c.ok("READY", json!({}));
    assert!(r.get("core_faults").is_none() && r.get("lockstep").is_none());
}
