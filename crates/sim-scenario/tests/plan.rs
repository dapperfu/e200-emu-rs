//! What the parser and the checks refuse, and what stimuli expand to.
use sim_mcu::control::{
    CanFrame, CoreFault, CoreFaultMode, CoreSide, CoreTarget, FaultSpec, LockstepMode,
};
use sim_nets::{Drive, Level, Strength};
use sim_scenario::*;

const HEAD: &str = "schema: 1
name: t
duration: 100ms
devices:
  dut:
    device: MPC5744P
    revision: \"1\"
    board: DEVKIT-MPC5744P
    firmware: {path: fw.elf}
";

fn plan(rest: &str) -> Plan {
    let scenario = Scenario::parse(&format!("{HEAD}{rest}")).unwrap_or_else(|e| panic!("{e}"));
    scenario.plan().unwrap_or_else(|e| panic!("{e:?}"))
}

fn errors(text: &str) -> Vec<ScenarioError> {
    match Scenario::parse(text) {
        Err(e) => vec![e],
        Ok(s) => s.plan().err().unwrap_or_default(),
    }
}

/// The one error of `HEAD` with `rest`, as text.
#[track_caller]
fn refused(rest: &str, want: &str) {
    let all = errors(&format!("{HEAD}{rest}"));
    let all: Vec<_> = all.iter().map(ToString::to_string).collect();
    assert_eq!(all.len(), 1, "{rest}: {all:?}");
    assert!(all[0].contains(want), "{rest}: {}", all[0]);
}

/// Reference: Req: SCN-006, FILE-003, FILE-004, plans/20261230_215228_e200-sim-parallel-build.md
#[test]
fn the_parser_names_the_place() {
    let bad = |rest: &str, line: u64, want: &str| {
        let e = &errors(&format!("{HEAD}{rest}"))[0];
        assert_eq!(e.position.map(|p| p.0), Some(line), "{e}");
        assert!(e.message.contains(want), "{e}");
    };
    bad("zz: 1\n", 10, "unknown field `zz`");
    bad("name: again\n", 10, "duplicate");
    bad(
        "assertions:\n  - {id: a, period: {signal: dut.PA0, between: [1ms, 2ms], equals: 5, tolerance: 1%}}\n",
        11,
        "`5` needs a unit",
    );
    bad(
        "assertions:\n  - {id: a, duty: {signal: dut.PA0, between: [1ms, 2ms], equals: 40%, tolerance: 1ms}}\n",
        11,
        "`1ms` does not end in one of the units %",
    );
    bad(
        "assertions:\n  - {id: a, period: {signal: dut.PA0, between: [1ms, 2ms], equals: 5ms}}\n",
        11,
        "missing field `tolerance`",
    );
    bad(
        "assertions:\n  - id: a\n    period: {signal: dut.PA0, betwen: [1ms, 2ms]}\n",
        12,
        "unknown field `betwen`",
    );
    bad(
        "assertions:\n  - {id: a}\n",
        11,
        "one of these keys is missing: level_at",
    );
    bad(
        "stimuli:\n  - {at: 1ms, open: {part: dut.SW1}, press: {part: dut.SW1}}\n",
        11,
        "`press` cannot stand next to `open`",
    );
    bad(
        "stimuli:\n  - {open: {part: dut.SW1}}\n",
        11,
        "missing field `at`",
    );
    bad(
        "stimuli:\n  - {at: 1ms, opne: {part: dut.SW1}}\n",
        11,
        "unknown field `opne`",
    );
    bad(
        "stimuli:\n  - {at: 1ms, drive: {signal: dut.PA0, value: hi}}\n",
        11,
        "Other values are low, high, unknown and release",
    );
    bad(
        "assertions:\n  - {id: a, level_at: {signal: dut.PA0, at: 1ms, equals: unknown}}\n",
        11,
        "Other values are low, high, high-z, lit and dark",
    );
    bad(
        "assertions:\n  - {id: a, no_edge: {signal: dut.PA0, between: [1ms]}}\n",
        11,
        "invalid length 1",
    );
    let newer = &errors("name: t\nschema: 2\nnew_field: 1\n")[0];
    assert_eq!(
        newer.to_string(),
        "line 2 column 9: schema: version 2 is not supported, this simulator reads version 1"
    );
    assert!(
        errors("name: t\n")[0]
            .message
            .contains("missing field `schema`")
    );
}

/// Reference: Req: SCN-006, CFG-007, CFG-009, plans/20261230_215228_e200-sim-parallel-build.md
/// Verifies SCN-002.
#[test]
fn references_and_ranges_are_checked() {
    let stimulus = |text: &str, want: &str| refused(&format!("stimuli:\n  - {{{text}}}\n"), want);
    stimulus(
        "at: 101ms, open: {part: dut.SW1}",
        "101 ms is past the duration 100 ms",
    );
    stimulus(
        "at: 1ms, drive: {signal: nowhere, value: low}",
        "neither a net of this scenario",
    );
    stimulus(
        "at: 1ms, drive: {signal: dut.PQ9, value: low}",
        "is not a pad, pin or component",
    );
    stimulus(
        "at: 1ms, drive: {signal: dut.J3-1, value: low}",
        "it is the supply EXT_HV_PWR",
    );
    stimulus(
        "at: 1ms, drive: {signal: dut.J6-15, value: low}",
        "disconnected by jumper J174",
    );
    stimulus(
        "at: 1ms, press: {part: dut.RV1}",
        "`dut.RV1` is a potentiometer, not a switch",
    );
    stimulus(
        "at: 1ms, turn: {part: dut.SW1, to: 5%}",
        "`dut.SW1` is a switch",
    );
    stimulus(
        "at: 1ms, press: {part: door}",
        "neither a component of this scenario",
    );
    stimulus("at: 1ms, turn: {part: dut.RV1, to: 101%}", "above 100 %");
    stimulus(
        "at: 90ms, press: {part: dut.SW1, for: 11ms}",
        "past the duration",
    );
    stimulus(
        "at: 1ms, drive: {signal: dut.PA0, value: low, source: a.b}",
        "cannot contain `.`",
    );
    stimulus(
        "at: 1ms, periodic: {signal: dut.PA0, period: 1ms, high: 1ms}",
        "above zero and below the period",
    );
    stimulus(
        "at: 90ms, periodic: {signal: dut.PA0, period: 10ms, high: 1ms, count: 3}",
        "only 2 of 3 periods start inside the duration",
    );
    stimulus(
        "at: 0ms, periodic: {signal: dut.PA0, period: 1ns, high: 1ps}",
        "expand to more than",
    );
    stimulus(
        "at: 1ms, waveform: {signal: dut.PA0, points: [{after: 1ms, value: low}, {after: 1ms, value: high}]}",
        "rising time order",
    );
    stimulus(
        "at: 1ms, can: {network: dut.CAN0, id: 0x800}",
        "largest standard identifier 0x7FF",
    );
    stimulus(
        "at: 1ms, can: {network: dut.CAN0, id: 1, data: 00 01 02 03 04 05 06 07 08}",
        "a CAN frame cannot carry 9 bytes",
    );
    stimulus(
        "at: 1ms, can: {network: dut.CAN0, id: 1, fd: true, data: 00 01 02 03 04 05 06 07 08}",
        "a CAN FD frame cannot carry 9 bytes",
    );
    for flag in ["brs", "esi"] {
        stimulus(
            &format!("at: 1ms, can: {{network: dut.CAN0, id: 1, {flag}: true}}"),
            "brs and esi exist only in CAN FD frames",
        );
    }
    stimulus(
        "at: 1ms, can: {network: dut.CAN0, id: 1, remote: true, data: 00}",
        "has no data",
    );
    stimulus(
        "at: 2ms, fault: {stuck_low: dut.PA0, until: 2ms}",
        "ends before it begins",
    );

    let assertion = |text: &str, want: &str| {
        refused(&format!("assertions:\n  - {{id: a, {text}}}\n"), want);
    };
    assertion(
        "no_edge: {signal: dut.PA0, between: [2ms, 2ms]}",
        "is empty",
    );
    assertion(
        "no_edge: {signal: dut.PA0, between: [2ms, 101ms]}",
        "past the duration",
    );
    assertion(
        "level_at: {signal: dut.PA0, at: 1ms, equals: 1V}",
        "a voltage needs a tolerance",
    );
    assertion(
        "level_at: {signal: dut.PA0, at: 1ms, equals: low, tolerance: 1%}",
        "only a voltage has a tolerance",
    );
    assertion(
        "duty: {signal: dut.PA0, between: [1ms, 2ms], equals: 0%, tolerance: 1%}",
        "Use level_throughout",
    );
    assertion(
        "response: {after: {stimulus: x}, within: 1ms, signal: dut.PA0, edge: any}",
        "no stimulus with the id `x`",
    );
    assertion(
        "response: {after: {time: 1ms}, within: 1ms, signal: dut.PA0}",
        "either becomes or edge",
    );
    assertion(
        "response: {after: {time: 1ms}, within: 1ms, signal: dut.PA0, becomes: low, stays_until: 2ms}",
        "not after the deadline",
    );
    assertion(
        "never_together: {signals: [dut.PA0, dut.PA0], level: high, between: [1ms, 2ms]}",
        "two or more different signals",
    );
    assertion(
        "can_frames: {network: dut.CAN0, id: 1, data: 00, mask: 00 00, between: [1ms, 2ms]}",
        "differ in length",
    );
    assertion(
        "can_frames: {network: dut.CAN0, id: 1, period: 1ms, between: [1ms, 2ms]}",
        "period and tolerance belong together",
    );
    assertion(
        "edge_count: {signal: dut.PA0, between: [1ms, 2ms], edge: any, count: {min: 2, max: 1}}",
        "max is below min",
    );
    let text = |what: &str| format!("uart_text: {{signal: dut.PA0, between: [1ms, 2ms], {what}}}");
    assertion(&text("baud: 0, lines: [a]"), "above zero");
    assertion(&text("baud: 9600, lines: []"), "at least one line");
    assertion(&text("baud: 9600, lines: ['a[23']"), "a `[` has no `]`");
    assertion(&text("baud: 9600, lines: ['a[]']"), "allows no character");
    assertion(
        &text(r#"baud: 9600, lines: ["a\n"]"#),
        "no control characters",
    );

    refused(
        "nets: {a: {connect: [dut.PA0]}, b: {connect: [dut.PA0]}}\n",
        "already on a net",
    );
    refused(
        "allow_unmodeled: [{first: 0, last: 1, reason: r}]\n",
        "strict mode allows no unmodeled registers",
    );
    let twice = "{id: a, no_edge: {signal: dut.PA0, between: [1ms, 2ms]}}";
    refused(&format!("assertions: [{twice}, {twice}]\n"), "used twice");
    let board = |name: &str| HEAD.replace("DEVKIT-MPC5744P", name);
    let one = |text: String| errors(&text)[0].to_string();
    assert!(one(board("DEVKIT-MPC5748G")).contains("has the revisions B and D"));
    assert!(one(board("DEVKIT-MPC5748G-rev-D")).contains("the board carries MPC5748G"));
    assert!(one(board("OTHER")).contains("no board 'OTHER'"));
    assert!(one(HEAD.replace("100ms", "0ms")).contains("duration must be above zero"));
}

#[test]
fn all_errors_of_a_scenario_are_reported_with_their_lines() {
    let text = format!(
        "{HEAD}stimuli:\n  - {{at: 101ms, open: {{part: dut.SW1}}}}\nassertions:\n  \
         - {{id: a, no_edge: {{signal: x, between: [1ms, 2ms]}}}}\n"
    );
    let all: Vec<_> = errors(&text).iter().map(ToString::to_string).collect();
    assert_eq!(all.len(), 2, "{all:?}");
    assert!(
        all[0].starts_with("line 11 column 5: stimuli[0].open: "),
        "{}",
        all[0]
    );
    assert!(
        all[1].starts_with("line 13 column 5: assertions[0].no_edge: "),
        "{}",
        all[1]
    );
}

/// Time in microseconds, source, endpoint and drive of every action.
fn drives(rest: &str) -> Vec<(u64, String, String, Drive)> {
    let row = |t: Timed| match t.action {
        Action::Drive {
            source,
            endpoint,
            drive,
        } => (t.at.0 / 1_000_000, source, endpoint, drive),
        other => panic!("{other:?}"),
    };
    plan(rest).actions.into_iter().map(row).collect()
}

#[track_caller]
fn expect(rest: &str, want: &[(u64, &str, &str, Drive)]) {
    let got = drives(rest);
    let got: Vec<_> = got
        .iter()
        .map(|(t, s, e, d)| (*t, s.as_str(), e.as_str(), *d))
        .collect();
    assert_eq!(got, want);
}

/// Reference: Req: SCN-004, SCN-005, BOARD-006, plans/20261230_215228_e200-sim-parallel-build.md
#[test]
fn stimuli_become_drives() {
    let (low, high) = (Drive::strong(false), Drive::strong(true));
    let open = Drive::Released;
    // SW1 connects its pin to the supply, against a pull-down (board definition).
    expect(
        "stimuli: [{at: 1ms, press: {part: dut.SW1, for: 2ms}}]\n",
        &[
            (1000, "part.dut.SW1", "dut.SW1", high),
            (3000, "part.dut.SW1", "dut.SW1", open),
        ],
    );
    // RV1 spans 0 V to 3.3 V as delivered.
    expect(
        "stimuli: [{at: 0ms, turn: {part: dut.RV1, to: 25%}}]\n",
        &[(0, "part.dut.RV1", "dut.RV1", Drive::analog(825_000))],
    );
    expect(
        "stimuli: [{at: 99ms, periodic: {signal: dut.PA0, period: 1ms, high: 300us}}]\n",
        &[
            (99_000, "stimulus", "dut.PA0", high),
            (99_300, "stimulus", "dut.PA0", low),
            (100_000, "stimulus", "dut.PA0", high),
        ],
    );
    expect(
        "stimuli:\n  - at: 1ms\n    waveform:\n      signal: dut.PA0\n      source: w\n      \
         points: [{after: 0ms, value: 1V}, {after: 1ms, value: release}]\n      \
         repeat: {period: 2ms, count: 2}\n",
        &[
            (1000, "w", "dut.PA0", Drive::analog(1_000_000)),
            (2000, "w", "dut.PA0", open),
            (3000, "w", "dut.PA0", Drive::analog(1_000_000)),
            (4000, "w", "dut.PA0", open),
        ],
    );
    let unknown = Drive::Active {
        level: Level::Unknown,
        strength: Strength::Weak,
    };
    // Actions at one time keep the order of the file.
    expect(
        "stimuli:\n  - {at: 2ms, drive: {signal: dut.PA0, value: unknown, strength: weak}}\n  \
         - {at: 1ms, drive: {signal: dut.PA0, value: low}}\n  \
         - {at: 1ms, release: {signal: dut.PA0}}\n",
        &[
            (1000, "stimulus", "dut.PA0", low),
            (1000, "stimulus", "dut.PA0", open),
            (2000, "stimulus", "dut.PA0", unknown),
        ],
    );
}

/// Reference: Req: SCN-003, CFG-003, plans/20261230_215228_e200-sim-parallel-build.md
#[test]
fn components_act_from_the_start() {
    expect(
        "nets: {n: {connect: [dut.PA0]}}\ncomponents:\n  \
         door: {switch: {signal: n, closes_to: low, pull: high}}\n  \
         down: {pull: {signal: dut.PA1, to: low}}\n  \
         rail: {source: {signal: dut.PB9, voltage: 1.2V}}\n\
         stimuli: [{at: 1ms, press: {part: door}}, {at: 2ms, open: {part: door}}]\n",
        &[
            (0, "door.pull", "net:n", Drive::resistor(true)),
            (0, "down", "dut.PA1", Drive::resistor(false)),
            (0, "rail", "dut.PB9", Drive::analog(1_200_000)),
            (1000, "part.door", "net:n", Drive::strong(false)),
            (2000, "part.door", "net:n", Drive::Released),
        ],
    );
}

#[test]
fn faults_and_frames() {
    let p = plan(
        "stimuli:\n  - {id: cut, at: 1ms, fault: {disconnect: dut.PA0, until: 2ms}}\n  \
         - {at: 3ms, can: {network: dut.CAN0, id: 0x12, data: ab cd}}\n",
    );
    let disconnect = FaultSpec::Disconnect {
        endpoint: "dut.PA0".into(),
    };
    let ms = |n: u64| sim_kernel::SimTime(n * 1_000_000_000);
    let want = [
        Timed {
            at: ms(1),
            action: Action::Fault {
                name: "cut".into(),
                fault: Some(disconnect),
            },
        },
        Timed {
            at: ms(2),
            action: Action::Fault {
                name: "cut".into(),
                fault: None,
            },
        },
        Timed {
            at: ms(3),
            action: Action::Can {
                network: "dut.CAN0".into(),
                frame: CanFrame {
                    time: ms(3),
                    id: 0x12,
                    extended: false,
                    remote: false,
                    fd: false,
                    brs: false,
                    esi: false,
                    data: vec![0xAB, 0xCD],
                    source: "external".into(),
                },
            },
        },
    ];
    assert_eq!(p.actions, want);
}

#[test]
fn signals_of_assertions_are_captured_once() {
    let p = plan(
        "nets: {n: {connect: [dut.PA0]}}\ncapture: [n, dut.LED_RED]\nassertions:\n  \
         - {id: a, no_edge: {signal: n, between: [1ms, 2ms]}}\n  \
         - {id: b, no_edge: {signal: \"net:n\", between: [1ms, 2ms]}}\n",
    );
    assert_eq!(p.capture, ["net:n", "dut.LED_RED"]);
}

/// Verifies MEM-012, CFG-007.
#[test]
fn a_faulty_memory_cell_is_checked_against_the_device() {
    let text = |device: &str, address: &str, bits: u8, more: &str| {
        let cell = format!("{{device: {device}, address: {address}, wrong_bits: {bits}}}");
        format!("stimuli: [{{at: 1ms, fault: {{memory_cell: {cell}{more}}}}}]\n")
    };
    let p = plan(&text("dut", "0x40000004", 2, ""));
    let Action::Fault { fault, .. } = &p.actions[0].action else {
        panic!("{:?}", p.actions);
    };
    let want = FaultSpec::MemoryCell {
        device: "dut".into(),
        address: 0x4000_0004,
        wrong_bits: 2,
    };
    assert_eq!((p.actions.len(), fault), (1, &Some(want)));
    let nothing = "no memory with ECC at 0xFFF50000 on MPC5744P";
    refused(&text("dut", "0xFFF50000", 1, ""), nothing);
    refused(&text("dut", "0x40000000", 3, ""), "3 wrong bits");
    refused(&text("ecu", "0x40000000", 1, ""), "no device `ecu`");
    refused(&text("dut", "0x40000000", 1, ", until: 2ms"), "no `until`");
}

/// Verifies BOARD-005.
#[test]
fn lit_takes_the_polarity_of_the_board() {
    let p = plan(
        "assertions:\n  - {id: a, level_at: {signal: dut.LED_RED, at: 1ms, equals: lit}}\n  \
         - {id: b, response: {after: {time: 0ms}, within: 1ms, signal: dut.LED_RED, \
         becomes: dark}}\n",
    );
    let by = Some(Digital::Low);
    let Check::LevelAt(c) = &p.assertions[0].kind else {
        panic!("{:?}", p.assertions[0]);
    };
    assert_eq!(c.equals, Expect::Led { lit: true, by });
    let Check::Response(c) = &p.assertions[1].kind else {
        panic!("{:?}", p.assertions[1]);
    };
    assert_eq!(c.becomes, Some(Expect::Led { lit: false, by }));
    refused(
        "assertions: [{id: a, level_at: {signal: dut.PC11, at: 1ms, equals: lit}}]\n",
        "`dut.PC11` is no LED",
    );
}

/// Verifies CFG-002, CFG-007, CFG-008.
#[test]
fn crystals_and_voltages_are_checked_and_recorded() {
    let with = |fields: &str| HEAD.replace("    firmware", &format!("    {fields}\n    firmware"));
    let text = with("crystals: {XOSC: 20MHz}\n    environment: {adc_reference: 5V}");
    let p = Scenario::parse(&text).unwrap().plan().unwrap();
    let d = &p.config.devices[0];
    assert_eq!(d.crystals, [("XOSC".to_owned(), 20_000_000)]);
    assert_eq!(d.environment, [("adc_reference".to_owned(), 5_000_000)]);
    let given = |path: &str| {
        let mut all = p.settings.iter();
        all.find(|s| s.path == path && !s.default)
            .map(|s| s.value.as_str())
    };
    assert_eq!(given("devices.dut.crystals.XOSC"), Some("20 MHz"));
    let reference = given("devices.dut.environment.adc_reference");
    assert_eq!(reference, Some("5 V"));

    for (fields, want) in [
        ("crystals: {XOSC: 41MHz}", "outside the range of XOSC"),
        ("crystals: {XOSC: 8000000.5Hz}", "whole Hz"),
        ("crystals: {XOSC: 5000MHz}", "whole Hz"),
        ("crystals: {Y1: 8MHz}", "no crystal oscillator 'Y1'"),
        (
            "environment: {adc_reference: 3.1V}",
            "outside the range of adc_reference",
        ),
        ("environment: {temperature: 25V}", "only adc_reference"),
    ] {
        let e = errors(&with(fields));
        assert!(e[0].message.contains(want), "{fields}: {}", e[0].message);
    }
    let text = with("environment: {adc_reference: 5V}")
        + "stimuli: [{at: 1ms, turn: {part: dut.RV1, to: 5%}}]\n";
    let e = errors(&text);
    assert!(e[0].message.contains("changes the voltage of `RV1`"));
}

#[test]
fn a_changed_jumper_that_sets_a_voltage_needs_an_explicit_one() {
    let text = HEAD.replace("    firmware", "    jumpers: {J19: [2-3]}\n    firmware")
        + "stimuli: [{at: 1ms, turn: {part: dut.RV1, to: 5%}}]\n";
    assert!(
        errors(&text)[0]
            .message
            .contains("jumper J19 changes the voltage of `RV1`")
    );
}

/// Verifies PAD-013. A pull that could lose against the pull of a pad, or win against an output,
/// is refused.
#[test]
fn a_pull_outside_the_model_is_refused() {
    let pull =
        |rest: &str| format!("components: {{p: {{pull: {{signal: dut.PA1, to: low{rest}}}}}}}\n");
    let wanted = [(0, "p", "dut.PA1", Drive::resistor(false))];
    expect(&pull(""), &wanted);
    expect(&pull(", ohms: 2200"), &wanted);
    expect(&pull(", ohms: 10000"), &wanted);
    for ohms in ["2199", "10001", "0", "4294967295"] {
        let text = pull(&format!(", ohms: {ohms}"));
        refused(&text, &format!("a pull of {ohms} Ohm"));
    }
    refused(
        "components: {s: {switch: {signal: dut.PA1, closes_to: low, ohms: 4700}}}\n",
        "belongs to a `pull`",
    );
}

/// Verifies SCN-023, SAFE-012.
#[test]
fn core_faults_are_checked_against_the_device() {
    let text = |core: &str, target: &str, mask: &str, more: &str| {
        let f = format!("{{device: dut, core: {core}, target: {target}, mask: {mask}{more}}}");
        format!("stimuli: [{{id: f, at: 1ms, fault: {{core: {f}}}}}]\n")
    };
    let p = plan(&text(
        "main",
        "write_data",
        "0x8000000000000000",
        ", mode: stuck_low",
    ));
    let Action::Fault { name, fault } = &p.actions[0].action else {
        panic!("{:?}", p.actions);
    };
    let want = CoreFault {
        side: CoreSide::Main,
        target: CoreTarget::WriteData,
        mask: 1 << 63,
        mode: CoreFaultMode::StuckLow,
        after: None,
    };
    let device = "dut".into();
    let want = FaultSpec::Core {
        device,
        fault: want,
    };
    assert_eq!((name.as_str(), fault), ("f", &Some(want)));
    refused(&text("checker", "r3", "1", ""), "needs `lockstep: on`");
    refused(&text("main", "r32", "1", ""), "no fault target 'r32'");
    refused(
        &text("main", "pc", "1", ""),
        "the mask must have bits of pc",
    );
    let ends = text("main", "r3", "1", "").replace("}}}]", "}, until: 2ms}}]");
    refused(&ends, "takes no `until`");
    let check = |c: &str| {
        let a = format!("assertions: [{{id: a, core_fault: {{{c}}}}}]\n");
        text("main", "r3", "1", "") + &a
    };
    plan(&check("fault: f, outcome: detected, within: 1ms"));
    refused(
        &check("fault: g, outcome: detected"),
        "no core fault has the id `g`",
    );
    refused(
        &check("fault: f, outcome: hidden, within: 1ms"),
        "needs `outcome: detected`",
    );
}

/// Verifies MCU-034, CFG-007.
#[test]
fn lockstep_settings_are_recorded() {
    let p = plan("    lockstep: on\n");
    let l = p.config.devices[0].lockstep;
    assert_eq!((l.mode, l.delay), (LockstepMode::On, 2));
    let p = plan("    lockstep: on\n    lockstep_delay: 0\n");
    assert_eq!(p.config.devices[0].lockstep.delay, 0);
    let record = p.settings.iter().find(|s| s.path == "devices.dut.lockstep");
    assert_eq!(record.unwrap().value, "on");
    refused("    lockstep_delay: 5\n", "needs `lockstep: on`");
    refused("    lockstep: on\n    lockstep_delay: 1001\n", "0 to 1000");
}
