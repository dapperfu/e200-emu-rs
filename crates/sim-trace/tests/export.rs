//! Exports of a small trace, compared with files written by hand.
use sim_kernel::SimTime;
use sim_nets::Logic::{self, *};
use sim_trace::*;

fn volts(microvolts: i64) -> Option<State> {
    Some(State {
        logic: Unknown,
        microvolts: Some(microvolts),
        contention: false,
    })
}

fn channel(name: &str, initial: Option<State>, points: &[(u64, u64, Option<State>)]) -> Channel {
    let point = |&(ps, seq, state): &(u64, u64, Option<State>)| Point {
        time: SimTime(ps),
        seq,
        state,
    };
    Channel {
        name: name.into(),
        wave: Wave {
            start: SimTime::ZERO,
            end: SimTime(5000),
            initial,
            points: points.iter().map(point).collect(),
        },
    }
}

fn mixed() -> Trace {
    let d = |l: Logic| Some(State::digital(l));
    let fight = Some(State {
        contention: true,
        ..State::digital(Unknown)
    });
    Trace {
        channels: vec![
            channel(
                "dut.PA4",
                d(HighZ),
                &[(1000, 0, d(Low)), (2000, 1, d(High)), (4000, 5, None)],
            ),
            channel("dut.PE[12]", volts(1_650_000), &[(2500, 3, volts(-250))]),
            channel("net:bus", None, &[(2000, 2, d(Low)), (3000, 4, fight)]),
        ],
    }
}

/// Reference: Req: SCN-018, SCN-007, plans/20261230_215228_e200-sim-parallel-build.md
#[test]
fn vcd_matches_the_hand_written_file() {
    let vcd = to_vcd(&mixed(), "e200-sim test");
    assert_eq!(vcd, include_str!("expected/mixed.vcd"));
    assert_eq!(vcd, to_vcd(&mixed(), "e200-sim test"));
}

#[test]
fn csv_and_json_lines_match_the_hand_written_files() {
    assert_eq!(to_csv(&mixed()), include_str!("expected/mixed.csv"));
    let lines = to_json_lines(&mixed());
    assert_eq!(lines, include_str!("expected/mixed.jsonl"));
}

#[test]
fn vcd_identifiers_and_names_stay_unique() {
    let mut trace = Trace::default();
    for name in ["dut.A[1]", "dut.A_1_", "dut.A 1 "] {
        trace.channels.push(channel(name, None, &[]));
    }
    for i in 0..100 {
        trace.channels.push(channel(&format!("n{i}"), None, &[]));
    }
    let vcd = to_vcd(&trace, "$end");
    let mut ids = std::collections::BTreeSet::new();
    let mut names = std::collections::BTreeSet::new();
    for line in vcd.lines().filter(|l| l.starts_with("$var")) {
        let field: Vec<_> = line.split(' ').collect();
        assert_eq!(field.len(), 6, "{line}");
        assert!(ids.insert(field[3]) && names.insert(field[4]), "{line}");
    }
    assert_eq!(ids.len(), 206);
    assert!(vcd.starts_with("$version _end $end\n"));
}

#[test]
fn csv_quotes_names() {
    let trace = Trace {
        channels: vec![channel("a,\"b\"", None, &[])],
    };
    assert!(to_csv(&trace).ends_with("0,,\"a,\"\"b\"\"\",missing,,0\n"));
}

#[test]
fn an_empty_trace_is_a_valid_file() {
    let vcd = to_vcd(&Trace::default(), "v");
    assert!(vcd.ends_with("$enddefinitions $end\n#0\n$dumpvars\n$end\n"));
}
