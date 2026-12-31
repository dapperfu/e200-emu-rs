//! Whole runs against the scripted simulator.
mod common;

use common::{FIRMWARE, Fake, at};
use sim_mcu::control::{SimControl, StopReason};
use sim_mcu::fake::FakeSim;
use sim_nets::Drive;
use sim_scenario::{Report, Verdict, run, to_junit};

const PINS: &[&str] = &["dut.PA11", "dut.PA9", "dut.PA0", "net:pwm", "net:fault"];

fn play(
    text: &str,
    endpoints: &'static [&'static str],
    script: impl FnMut(&mut FakeSim),
) -> Report {
    let mut files = |path: &str| match path {
        "fw.elf" => Ok(FIRMWARE.to_vec()),
        "bad.elf" => Ok(b"bad".to_vec()),
        _ => Err("no such file".to_owned()),
    };
    run(
        "file.yaml",
        text,
        &mut files,
        &mut Fake { endpoints, script },
    )
}

fn header(duration: &str) -> String {
    format!(
        "schema: 1\nname: t\nduration: {duration}\n\
         devices: {{dut: {{device: MPC5744P, revision: \"1\", firmware: {{path: fw.elf}}}}}}\n"
    )
}

fn verdicts(r: &Report) -> Vec<(&str, Verdict)> {
    r.assertions
        .iter()
        .map(|a| (a.id.as_str(), a.verdict))
        .collect()
}

/// A 1 kHz output with 400 us high that stops `reaction` after the fault at 50 ms.
fn pwm(sim: &mut FakeSim, reaction: &str) {
    let off = at("50ms").0 + at(reaction).0;
    for ms in 0..50 {
        let rise = ms * at("1ms").0;
        for (t, high) in [(rise, true), (rise + at("400us").0, false)] {
            let time = sim_kernel::SimTime(t);
            sim.script_output(time, "net:pwm", Drive::strong(high))
                .unwrap();
        }
    }
    // The 51st pulse begins with the fault and is cut off by the reaction.
    sim.script_output(at("50ms"), "net:pwm", Drive::strong(true))
        .unwrap();
    let end = sim_kernel::SimTime(off);
    sim.script_output(end, "net:pwm", Drive::strong(false))
        .unwrap();
}

const PWM_FAULT: &str = "
nets:
  pwm: {connect: [dut.PA11]}
  fault: {connect: [dut.PA9]}
stimuli:
  - {at: 0ms, drive: {signal: fault, value: high}}
  - {id: trip, at: 50ms, drive: {signal: fault, value: low}}
assertions:
  - {id: frequency, frequency: {signal: pwm, between: [10ms, 49ms], equals: 1kHz, tolerance: 1%}}
  - {id: duty, duty: {signal: pwm, between: [10ms, 49ms], equals: 40%, tolerance: 1%}}
  - {id: shutdown, response: {after: {stimulus: trip}, within: 100us, signal: pwm, becomes: low, stays_until: 100ms}}
  - {id: stays off, level_throughout: {signal: pwm, between: [50.1ms, 100ms], equals: low}}
";

/// Reference: Req: SCN-015, SCN-010, plans/20261230_215228_e200-sim-parallel-build.md
/// Verifies SCN-001.
#[test]
fn pwm_fault_shutdown_at_its_deadline() {
    let text = header("100ms") + PWM_FAULT;
    let r = play(&text, PINS, |s| pwm(s, "100us"));
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.to_json());
    assert_eq!(r.assertions[2].observed, "100 us after 50 ms");
    let r = play(&text, PINS, |s| pwm(s, "100.001us"));
    use Verdict::{Fail, Pass};
    let want = [
        ("frequency", Pass),
        ("duty", Pass),
        ("shutdown", Fail),
        ("stays off", Fail),
    ];
    assert_eq!(verdicts(&r), want);
    assert_eq!((r.verdict, r.completion.verdict), (Fail, Pass));
}

/// Reference: Req: SAFE-009, SCN-014, plans/20261230_215228_e200-sim-parallel-build.md
/// Verifies SAFE-003.
#[test]
fn a_run_that_stops_early_never_passes() {
    let text = header("100ms") + PWM_FAULT;
    for (reason, verdict) in [
        (
            StopReason::Unsupported {
                message: "SGEN_0".into(),
            },
            Verdict::Error,
        ),
        (
            StopReason::Internal {
                message: "bug".into(),
            },
            Verdict::Error,
        ),
        (
            StopReason::ResourceLimit {
                message: "events".into(),
            },
            Verdict::Inconclusive,
        ),
        (StopReason::PauseRequested, Verdict::Inconclusive),
        (StopReason::InstructionLimit, Verdict::Inconclusive),
    ] {
        let r = play(&text, PINS, |s| {
            pwm(s, "10us");
            s.script_stop(at("49.5ms"), reason.clone()).unwrap();
        });
        assert_eq!(
            (r.verdict, r.completion.verdict),
            (verdict, verdict),
            "{reason:?}"
        );
        // What was fully observed before the stop keeps its own verdict.
        assert_eq!(r.assertions[0].verdict, Verdict::Pass);
        assert_eq!(r.assertions[2].verdict, Verdict::Inconclusive);
        assert_eq!(r.assertions[3].verdict, Verdict::Inconclusive);
        assert!(!to_junit(&[r]).contains("errors=\"0\""));
    }
}

#[test]
fn the_stop_time_itself_is_not_observed_after_an_early_stop() {
    let text = header("10ms")
        + "assertions: [{id: a, level_at: {signal: dut.PA0, at: 5ms, equals: high-z}}]";
    let stop = StopReason::PauseRequested;
    let r = play(&text, PINS, |s| {
        s.script_stop(at("5ms"), stop.clone()).unwrap()
    });
    assert_eq!(r.assertions[0].verdict, Verdict::Inconclusive);
    let r = play(&text, PINS, |s| {
        s.script_stop(at("5.001ms"), stop.clone()).unwrap()
    });
    assert_eq!(r.assertions[0].verdict, Verdict::Pass);
    assert_eq!(r.verdict, Verdict::Inconclusive);
}

#[test]
fn a_change_at_the_end_of_the_run_is_observed() {
    let text = header("10ms")
        + "assertions: [{id: a, level_at: {signal: dut.PA0, at: 10ms, equals: high}}]";
    let r = play(&text, PINS, |s| {
        s.script_output(at("10ms"), "dut.PA0", Drive::strong(true))
            .unwrap();
    });
    assert_eq!(r.verdict, Verdict::Pass);
}

/// Reference: Req: MODE-011, SAFE-005, plans/20261230_215228_e200-sim-parallel-build.md
/// Verifies CFG-004, SCN-002.
#[test]
fn problems_before_the_run_are_errors() {
    let base = header("10ms");
    let check = "assertions: [{id: a, no_edge: {signal: dut.PA0, between: [0ms, 1ms]}}]\n";
    let sha = "firmware: {path: fw.elf, sha256: 00000000000000000000000000000000\
               00000000000000000000000000000000}";
    for (text, part) in [
        (
            format!("{base}{check}timing: cycle-accurate\n"),
            "asks for CycleAccurate timing and only InstructionTimed is available",
        ),
        (
            base.replace("fw.elf", "none.elf") + check,
            "firmware none.elf of dut: no such file",
        ),
        (
            base.replace("fw.elf", "bad.elf") + check,
            "firmware bad.elf of dut: not a firmware file",
        ),
        (
            // FIPS 180-2 gives this digest for `abc`.
            base.replace("firmware: {path: fw.elf}", sha) + check,
            "SHA-256 is ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        ),
        (
            format!("{base}{check}capture: [dut.PA1]\n"),
            "capture: unknown name 'dut.PA1'",
        ),
        (
            format!(
                "{base}assertions: [{{id: a, can_frames: {{network: can9, id: 1, \
                 between: [0ms, 1ms]}}}}]\n"
            ),
            "unknown name 'can9'",
        ),
        (
            format!(
                "{base}{check}stimuli: [{{at: 1ms, drive: {{signal: dut.PA1, value: low}}}}]\n"
            ),
            "stimulus at 1 ms: unknown name 'dut.PA1'",
        ),
    ] {
        let r = play(&text, PINS, |_| {});
        assert_eq!(r.verdict, Verdict::Error, "{text}");
        assert_eq!(r.completion.verdict, Verdict::Error);
        let reason = &r.completion.reason;
        assert!(reason.contains(part), "{reason}");
        assert_ne!(r.assertions[0].verdict, Verdict::Pass);
    }
    let r = play("schema: 1\nname: [\n", PINS, |_| {});
    assert_eq!((r.verdict, r.name.as_str()), (Verdict::Error, "file.yaml"));
}

#[test]
fn a_scenario_without_assertions_is_inconclusive() {
    let r = play(&header("1ms"), PINS, |_| {});
    assert_eq!(r.verdict, Verdict::Inconclusive);
    assert_eq!(r.completion.verdict, Verdict::Pass);
    let xml = to_junit(&[r]);
    assert!(
        xml.contains("errors=\"1\"") && xml.contains("the scenario has no assertion"),
        "{xml}"
    );
}

/// Verifies SAFE-002.
#[test]
fn a_debugger_change_is_not_qualifying() {
    let text = header("1ms").replace("name: t", "name: t\nstrict: false")
        + "assertions: [{id: a, no_edge: {signal: dut.PA0, between: [0ms, 1ms]}}]";
    let weak = |s: &mut FakeSim| {
        s.script_output(at("0ms"), "dut.PA0", Drive::weak(false))
            .unwrap();
        let core = sim_mcu::control::CoreRef {
            device: "dut".into(),
            core: 0,
        };
        s.write_memory(&core, 0, &[1]).unwrap();
    };
    let r = play(&text, PINS, weak);
    assert!(!r.evidence.as_ref().unwrap().qualifying);
    assert_eq!(r.completion.verdict, Verdict::Inconclusive);
    assert_ne!(r.verdict, Verdict::Pass);
}

/// More actions than one batch holds, many of them at one time.
#[test]
fn long_stimuli_are_applied_in_full() {
    let text = header("1s")
        + "stimuli:\n  - {at: 0ms, periodic: {signal: dut.PA0, period: 200us, high: 100us}}\n\
           assertions:\n  - {id: n, edge_count: {signal: dut.PA0, between: [1us, 1s], edge: any, count: 9999}}\n";
    // Two edges in each of 5000 periods, without the first one at 0 and the last one at 1 s.
    let r = play(&text, PINS, |_| {});
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.assertions[0].observed);
    assert_eq!(r.assertions[0].evidence.len(), 32);
    assert_eq!(r.assertions[0].evidence_omitted, 9999 - 32);
}

#[test]
fn can_frames_go_out_and_are_seen() {
    let text = header("100ms")
        + "stimuli:\n  - {at: 10ms, can: {network: dut.CAN0, id: 0x123, data: 01 02, repeat: {period: 10ms, count: 3}}}\n\
           assertions:\n  - {id: c, can_frames: {network: dut.CAN0, id: 0x123, data: 01 02, between: [0ms, 35ms], count: 3, period: 10ms, tolerance: 0%}}\n";
    let r = play(&text, PINS, |_| {});
    assert_eq!(
        r.assertions[0].verdict,
        Verdict::Pass,
        "{}",
        r.assertions[0].observed
    );
    assert_eq!(r.assertions[0].evidence[2].value, "123#0102");
    assert_eq!(r.assertions[0].evidence[2].time_ps, "30000000000");
}

/// Reference: Req: CFG-008, FILE-005, SAFE-004, plans/20261230_215228_e200-sim-parallel-build.md
/// Verifies CFG-004, DATA-009, SCN-002.
#[test]
fn evidence_and_contention_are_reported() {
    let text = header("10ms")
        + "stimuli: [{at: 2ms, drive: {signal: dut.PA0, value: low}}]\n\
           assertions: [{id: a, level_at: {signal: dut.PA0, at: 3ms, equals: low}}]\n";
    let high = |s: &mut FakeSim| {
        s.script_output(at("1ms"), "dut.PA0", Drive::strong(true))
            .unwrap();
    };
    let r = play(&text, PINS, high);
    assert_eq!(r.verdict, Verdict::Inconclusive);
    assert_eq!(r.contention.len(), 1);
    assert_eq!(r.contention[0].time_ps, "2000000000");
    let e = r.evidence.as_ref().unwrap();
    assert_eq!(e.firmware[0].sha256.len(), 64);
    assert!(e.strict && e.qualifying);
    let setting = |path: &str| {
        let found = e.settings.iter().find(|s| s.path == path);
        let found = found.unwrap_or_else(|| panic!("{path} is missing"));
        (found.value.as_str(), found.default)
    };
    assert_eq!(setting("strict"), ("true", true));
    assert_eq!(setting("timing"), ("Functional", true));
    assert_eq!(setting("duration"), ("10 ms", false));
    assert_eq!(setting("devices.dut.boot"), ("BootHeader", true));
    assert_eq!(setting("devices.dut.board"), ("none", true));
    assert_eq!(setting("stimuli[0].drive.source"), ("stimulus", true));
    assert_eq!(r.to_json(), play(&text, PINS, high).to_json());
}

/// Reference: Req: SCN-017, SCN-018, SCN-020, plans/20261230_215228_e200-sim-parallel-build.md
/// Verifies SCN-002.
#[test]
fn outputs_match_the_hand_written_files() {
    let text = "schema: 1\nname: mixed <1>\nduration: 4us\ntiming: functional\nstrict: true\n\
        devices: {dut: {device: MPC5744P, revision: \"1\", firmware: {path: fw.elf}}}\n\
        assertions:\n\
        - {id: good, requirements: [SYS-1], level_at: {signal: dut.PA0, at: 1us, equals: high}}\n\
        - {id: bad, level_at: {signal: dut.PA0, at: 2us, equals: high}}\n\
        - {id: open, level_at: {signal: dut.PA0, at: 3us, equals: high}}\n";
    let script = |s: &mut FakeSim| {
        for (t, d) in [
            ("1us", Drive::strong(true)),
            ("2us", Drive::strong(false)),
            (
                "3us",
                Drive::Active {
                    level: sim_nets::Level::Unknown,
                    strength: sim_nets::Strength::Strong,
                },
            ),
        ] {
            s.script_output(at(t), "dut.PA0", d).unwrap();
        }
    };
    let done = play(text, &["dut.PA0"], script);
    assert_eq!(done.to_vcd(), include_str!("expected/mixed.vcd"));
    let mut json: serde_json::Value = serde_json::from_str(&done.to_json()).unwrap();
    // The evidence depends on the scenario text and has its own test.
    json.as_object_mut().unwrap().remove("evidence");
    let want: serde_json::Value =
        serde_json::from_str(include_str!("expected/mixed.json")).unwrap();
    assert_eq!(json, want);
    let stop = StopReason::Unsupported {
        message: "\"SGEN_0\" & more".into(),
    };
    let stopped = play(text, &["dut.PA0"], |s| {
        s.script_stop(at("0.5us"), stop.clone()).unwrap()
    });
    let invalid = play("schema: 2\n", &[], |_| {});
    let xml = to_junit(&[done, stopped, invalid]);
    assert_eq!(xml, include_str!("expected/mixed.xml"));
}
