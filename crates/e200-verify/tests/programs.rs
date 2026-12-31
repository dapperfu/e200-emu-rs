//! Verifies QPV-007, VFY-005: only a decided check of a complete, qualifying run is Passed.
use e200_verify::programs::{loop_checks, record_check, scenario_checks};
use e200_verify::record::{Check, Outcome};
use serde_json::json;

fn outcomes(checks: &[Check]) -> Vec<(&str, Outcome)> {
    checks
        .iter()
        .map(|c| (c.name.as_str(), c.outcome))
        .collect()
}

#[test]
fn a_scenario_passes_only_in_a_run_that_counts() {
    use Outcome::{Failed, Inconclusive, Passed};
    let report = |end: &str, qualifying: bool| {
        let verdicts = [
            ("a", "pass"),
            ("b", "fail"),
            ("c", "inconclusive"),
            ("d", "error"),
        ];
        json!({
            "completion": {"verdict": end, "reason": "stopped"},
            "evidence": {"qualifying": qualifying},
            "assertions": verdicts.map(|(id, v)| json!({"id": id, "verdict": v})),
        })
    };
    let rest = [("b", Failed), ("c", Inconclusive), ("d", Failed)];
    let good = scenario_checks(&report("pass", true));
    assert_eq!(outcomes(&good), [&[("a", Passed)], &rest[..]].concat());
    for (end, qualifying) in [("error", true), ("pass", false)] {
        let run = scenario_checks(&report(end, qualifying));
        let want = [
            &[("a", Inconclusive)],
            &rest[..],
            &[("(run)", Inconclusive)],
        ]
        .concat();
        assert_eq!(outcomes(&run), want);
    }
    assert_eq!(
        outcomes(&scenario_checks(&json!({}))),
        [("(run)", Inconclusive)]
    );
}

#[test]
fn the_control_loop_needs_lines_and_status_that_agree() {
    use Outcome::{Failed, Passed};
    let text = "pass  period: 100 us\nFAIL  mean: 3\non times: 1 2\n";
    let both = [("period", Passed), ("mean", Failed)];
    assert_eq!(outcomes(&loop_checks(text, false)), both);
    let broken = [("(run)", Failed)];
    assert_eq!(outcomes(&loop_checks("", true)), broken);
    assert_eq!(
        outcomes(&loop_checks(text, true)),
        [&both[..], &broken].concat()
    );
    let good = "pass  period: 100 us\n";
    assert_eq!(outcomes(&loop_checks(good, true)), [("period", Passed)]);
    assert_eq!(outcomes(&loop_checks(good, false)).last(), Some(&broken[0]));
}

#[test]
fn a_report_must_name_its_inputs() {
    let report = json!({
        "evidence": {
            "scenario_sha256": "aa",
            "firmware": [{"sha256": "bb"}],
            "devices": [{"board": "DEVKIT-MPC5744P-rev-E1"}],
            "fidelity": "InstructionTimed",
        },
        "assertions": [{"expected": "1 kHz ± 1 %"}],
    });
    let check = |r: &serde_json::Value, elf: &str| record_check(r, "aa", &[elf.to_string()]);
    assert_eq!(check(&report, "bb").outcome, Outcome::Passed);
    assert_eq!(check(&report, "cc").detail, "wrong or absent: firmware");
    for key in ["scenario_sha256", "firmware", "devices", "fidelity"] {
        let mut less = report.clone();
        less["evidence"][key].take();
        assert_eq!(check(&less, "bb").outcome, Outcome::Failed, "{key}");
    }
    let mut less = report.clone();
    less["assertions"][0]["expected"].take();
    assert_eq!(check(&less, "bb").detail, "wrong or absent: tolerances");
}
