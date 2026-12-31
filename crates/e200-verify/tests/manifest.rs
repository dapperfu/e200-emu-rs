//! Verifies LOG-001, MCU-032, DATA-007, QUAL-017: the manifest keeps every state of the program
//! and the open questions.

use e200_verify::{manifest, repo};

const LIST: &str = r#"{"format":"e200-sim-capabilities","schema":1,"capabilities":[
    {"feature":"core 0 e200z4251n3","status":"unverified","note":""},
    {"feature":"SIPI_0","status":"unsupported","note":"no model"}]}"#;

#[test]
fn capability_lists_are_read_and_checked() {
    let list = manifest::capabilities(LIST).expect("list");
    assert_eq!(list.len(), 2);
    assert_eq!(list[1].status, "unsupported");
    for (from, to) in [
        ("unsupported", "passed"),
        ("\"schema\":1", "\"schema\":2"),
        ("e200-sim-capabilities", "other"),
    ] {
        assert!(manifest::capabilities(&LIST.replace(from, to)).is_err());
    }
    let empty = r#"{"format":"e200-sim-capabilities","schema":1,"capabilities":[]}"#;
    assert!(manifest::capabilities(empty).is_err());
}

#[test]
fn an_unfinished_run_is_no_coverage() {
    let run = |outcome: &str| {
        format!(
            r#"{{"format":"e200-sim-run","schema":1,"outcome":"{outcome}","time_ps":"5",
            "firmware":{{"sha256":"ab"}},"configuration":{{"devices":[{{"device":"MPC5744P"}}]}},
            "coverage":{{"instructions":[{{"form":"booke.add","count":"2"}}],
            "registers":[{{"peripheral":"dut.SIUL2","offset":16,"reads":"1","writes":"0"}}]}}}}"#
        )
    };
    let e = manifest::exercised(&run("completed")).expect("report");
    assert_eq!(e.forms, ["booke.add"]);
    assert_eq!(e.registers, ["SIUL2+0x10"]);
    assert_eq!((e.device.as_str(), e.time_ps.as_str()), ("MPC5744P", "5"));
    assert!(manifest::exercised(&run("stopped")).is_err());
}

#[test]
fn open_questions_are_complete_and_reported() {
    let text = std::fs::read_to_string(repo::root().join(manifest::QUESTIONS)).expect("file");
    let questions = manifest::questions(&text).expect("questions");
    assert!(
        questions
            .iter()
            .any(|q| q.profile == "e200z7260n3" && q.feature.contains("MSR[SPE]"))
    );
    assert!(manifest::questions(&text.replace("e200z7260n3", "e200z9")).is_err());
    let list = manifest::capabilities(LIST).expect("list");
    let text = manifest::report(&manifest::Manifest {
        revision: "r".into(),
        toolchain: "t".into(),
        devices: [("MPC5744P".into(), list)].into(),
        profiles: Default::default(),
        questions,
        exercised: vec![],
    });
    assert!(text.contains("### unsupported (1)\n\n- SIPI_0: no model"));
    assert!(text.contains("MSR[SPE]") && text.contains("Not run: the firmware is missing."));
}
