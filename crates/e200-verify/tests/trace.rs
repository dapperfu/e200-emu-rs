//! Verifies VFY-001, VFY-003, LOG-004, QUAL-017: link parsing and the status rules.
use e200_verify::programs;
use e200_verify::record::{self, Check, Outcome, ProgramRun};
use e200_verify::trace::*;
use std::collections::BTreeSet;

const SRS_TEXT: &str = "\
### 3.2.1 First\n\n- **ARCH-001** : One. [Qualification: I,T; Parent: P1]\n\n\
### 3.2.2 Second\n\n**Trace parents:** ARCH-001. **Qualification:** T.\n\n\
- **CPU-001** : Two.\n- **CPU-002:** Three.\n- **CPU-001** : Again.\n";

#[test]
fn requirements_carry_their_methods_and_duplicates_fail() {
    let (all, errors) = requirements(SRS_TEXT);
    let methods = |id: &str| all[id].methods.iter().cloned().collect::<String>();
    assert_eq!(
        all.keys().collect::<Vec<_>>(),
        ["ARCH-001", "CPU-001", "CPU-002"]
    );
    assert_eq!(
        (methods("ARCH-001"), methods("CPU-002")),
        ("IT".into(), "T".into())
    );
    assert_eq!(all["CPU-002"].text, "Three.");
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("CPU-001 is defined twice"));
}

#[test]
fn id_lists_expand_ranges_and_stop_at_prose() {
    assert_eq!(
        id_list("CPU-001, CPU-008 to CPU-010 and MEM-001: see CPU-020"),
        ["CPU-001", "CPU-008", "CPU-009", "CPU-010", "MEM-001"]
    );
    assert_eq!(id_list("CPU-001, plans/x.md, CPU-002"), ["CPU-001"]);
    assert!(id_list("the MSR-abc rule").is_empty());
}

#[test]
fn comments_link_files_and_single_tests() {
    // One string per line, so that no line here starts like a comment itself.
    let text = [
        "//! Thing. Verifies CPU-001,",
        "//! CPU-002. Other CPU-003",
        "",
        "/// Verifies MEM-001.",
        "#[test]",
        "fn one() {}",
        "/// Reference: Req: INT-001, plans/p.md",
        "fn two() {}",
        "let s = \"Req: CPU-009\";",
    ]
    .join("\n");
    let found = mentions("crates/x/src/lib.rs", &text);
    let summary: Vec<_> = found
        .iter()
        .map(|m| (m.line, m.ids.join(" "), m.verifies, m.test.as_deref()))
        .collect();
    assert_eq!(
        summary,
        [
            (1, "CPU-001 CPU-002".to_string(), true, None),
            (4, "MEM-001".to_string(), true, Some("one")),
            (7, "INT-001".to_string(), false, Some("two")),
        ]
    );
    let toml = mentions(
        "definitions/a.toml",
        "{ id = \"x\", requirement = \"ISA-022, ISA-024\" }\n",
    );
    assert_eq!(toml[0].ids, ["ISA-022", "ISA-024"]);
}

#[test]
fn commit_lines_are_corrected_or_rejected() {
    let log =
        "aaa\nText.\nRequirements: CPU-001, N/A\n\0bbb\nText.\nRequirements: CPU001\n\0ccc\nNone\n";
    let (list, errors) = commits(log, "commit = []").unwrap();
    assert_eq!((list.len(), errors.len()), (2, 1));
    let fix = "[[commit]]\nid = \"bbb\"\nreason = \"hyphen\"\nrequirements = [\"CPU-001\"]\n";
    let (list, errors) = commits(log, fix).unwrap();
    assert_eq!(list[1].requirements, ["CPU-001"]);
    assert!(errors.is_empty());
    let (_, errors) = commits("", fix).unwrap();
    assert_eq!(errors.len(), 1, "a correction for an unknown commit");
}

#[test]
fn unit_tests_belong_to_the_file_of_their_module() {
    let lib = |name, path| in_file("crates/x/src/lib.rs", name, path);
    assert!(lib("a::b::tests::one", "crates/x/src/a/b.rs"));
    assert!(lib("a::tests::one", "crates/x/src/a/mod.rs"));
    assert!(lib("check::tests::one", "crates/x/src/check_tests.rs"));
    assert!(!lib("check::other::one", "crates/x/src/check_tests.rs"));
    assert!(!lib("check::tests::one", "crates/y/src/check_tests.rs"));
}

fn requirement(methods: &str) -> Requirement {
    Requirement {
        text: String::new(),
        methods: methods.chars().map(String::from).collect::<BTreeSet<_>>(),
    }
}

/// Verifies QPV-007: missing or incomplete evidence never becomes Passed.
#[test]
fn status_never_exceeds_the_evidence() {
    use Outcome::{Failed, Inconclusive, NotRun, Passed};
    let review = |text: &str| {
        let file = format!("reviewer = \"x\"\n[requirement.CPU-001]\nreason = \"r\"\n{text}");
        reviews(&file).unwrap().remove("CPU-001").unwrap()
    };
    let full = review("coverage = \"full\"");
    let partial = review("coverage = \"partial\"");
    let inspected = review("coverage = \"full\"\nevidence = { I = [\"LICENSE\"] }");
    let absent = review("coverage = \"not-applicable\"");
    let cases = [
        ("T", vec![], None, Status::NotRun),
        ("T", vec![], Some(&full), Status::NotRun),
        ("T", vec![NotRun], Some(&full), Status::NotRun),
        ("T", vec![Passed], None, Status::Inconclusive),
        ("T", vec![Passed], Some(&partial), Status::Inconclusive),
        ("T", vec![Passed, NotRun], Some(&full), Status::Inconclusive),
        ("T", vec![Passed], Some(&full), Status::Passed),
        ("T", vec![Inconclusive], None, Status::Inconclusive),
        ("T", vec![Inconclusive], Some(&full), Status::Inconclusive),
        (
            "T",
            vec![Passed, Inconclusive],
            Some(&full),
            Status::Inconclusive,
        ),
        ("T", vec![Passed, Failed], Some(&full), Status::Failed),
        ("T", vec![Failed], Some(&absent), Status::Failed),
        ("T", vec![], Some(&absent), Status::NotApplicable),
        ("IT", vec![Passed], Some(&full), Status::Inconclusive),
        ("IT", vec![Passed], Some(&inspected), Status::Passed),
        ("IT", vec![], Some(&inspected), Status::Inconclusive),
        ("I", vec![], Some(&inspected), Status::Passed),
    ];
    for (i, (methods, outcomes, review, want)) in cases.into_iter().enumerate() {
        let (got, reason) = judge(&requirement(methods), &outcomes, review);
        assert_eq!(got, want, "case {i}: {reason}");
    }
}

/// Verifies VFY-004: the outcomes of a test binary, including tests without their inputs.
#[test]
fn recorded_output_keeps_every_outcome() {
    let text = "\nrunning 4 tests\ntest a::b ... ok\ntest c ... FAILED\ntest d ... ignored, slow\n\
        test e ... ok\n\nsuccesses:\n\n---- a::b stdout ----\nfine\n\n---- e stdout ----\n\
        NOT RUN: no firmware\n\ntest result: FAILED. 2 passed\n";
    let got: Vec<_> = record::parse("s.rs", text)
        .into_iter()
        .map(|t| (t.name, t.outcome))
        .collect();
    let want = [
        ("a::b", Outcome::Passed),
        ("c", Outcome::Failed),
        ("d", Outcome::NotRun),
        ("e", Outcome::NotRun),
    ];
    assert_eq!(got, want.map(|(n, o)| (n.to_string(), o)));
}

/// A line on standard error has no test name, so each test runs alone.
/// Verifies VFY-004.
#[test]
fn a_missing_input_on_standard_error_finds_its_test() {
    let test = |name: &str, outcome| record::TestResult {
        source: "s.rs".into(),
        name: name.into(),
        outcome,
    };
    let mut tests = ["real", "missing", "broken"].map(|n| test(n, Outcome::Passed));
    tests[2].outcome = Outcome::Failed;
    record::attribute(&mut tests, |name| {
        assert_ne!(name, "broken", "a failure needs no second run");
        Ok(match name {
            "missing" => b"\nNOT RUN: no ELF file\n".to_vec(),
            _ => b"why it is not run is another matter\n".to_vec(),
        })
    })
    .unwrap();
    let outcomes = tests.map(|t| t.outcome);
    assert_eq!(
        outcomes,
        [Outcome::Passed, Outcome::NotRun, Outcome::Failed]
    );
}

/// A result counts only for the content of the scenario that gave it.
#[test]
fn a_changed_scenario_has_no_result() {
    let run = ProgramRun {
        source: "s.yaml".into(),
        inputs: [("s.yaml".to_string(), "aa".to_string())].into(),
        checks: vec![
            Check::new("one", Outcome::Passed, ""),
            Check::new("two", Outcome::Failed, ""),
        ],
    };
    let claim = |hash: &str, check: Option<&str>| Claim {
        source: "s.yaml".into(),
        sha256: Some(hash.into()),
        check: check.map(String::from),
        requirements: vec![],
    };
    let runs = [run];
    let all = [Outcome::Passed, Outcome::Failed];
    assert_eq!(claim("aa", None).outcomes(&runs), all);
    assert_eq!(claim("aa", Some("one")).outcomes(&runs), all[..1]);
    assert_eq!(claim("bb", None).outcomes(&runs), []);
}

/// The links of this repository are consistent.
#[test]
fn repository_links_are_consistent() {
    let root = e200_verify::repo::root();
    let (matrix, errors) = build(&root, None, &programs::claims(&root).unwrap()).unwrap();
    assert!(errors.is_empty(), "{}", errors.join("\n"));
    assert!(matrix.requirements.len() > 300);
    assert!(
        matrix
            .requirements
            .iter()
            .all(|r| r.status != Status::Passed || !r.methods.contains("T"))
    );
}
