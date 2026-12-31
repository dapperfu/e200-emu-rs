//! Verifies QUAL-013: the comparison with QEMU, and the rules that judge a difference.

use e200_verify::differential::{self, Difference, Judgment, KNOWN, Known, TARGETS};
use e200_verify::{gdb, repo};
use std::collections::BTreeSet;

fn entries() -> Vec<Known> {
    let root = repo::root();
    let text = std::fs::read_to_string(root.join(KNOWN)).expect("list of differences");
    differential::known(&text).expect("valid list")
}

fn item(name: &str, ours: u64, theirs: u64) -> Difference {
    (name.to_string(), ours, theirs)
}

const RULES: &str = r#"
[[difference]]
forms = ["a.div*"]
when = ["divisor=0"]
items = { gpr = 0xFFFF_FFFF, cr = 0xE000_0000 }
verdict = "undefined"
note = "n"
passage = "p"
reference = "r"
"#;

#[test]
fn an_entry_explains_only_its_form_condition_and_bits() {
    let known = differential::known(RULES).expect("rules");
    let zero = BTreeSet::from(["divisor=0"]);
    let explain = |form: &str, when: &BTreeSet<&str>, found: &[Difference]| {
        let found: Vec<_> = found.iter().map(|d| (d.clone(), when.clone())).collect();
        differential::explain(&known, "p", form, &found).is_some()
    };
    let quotient = item("r5", 0, 7);
    assert!(explain("a.divw", &zero, std::slice::from_ref(&quotient)));
    assert!(!explain("a.mul", &zero, std::slice::from_ref(&quotient)));
    assert!(!explain(
        "a.divw",
        &BTreeSet::new(),
        std::slice::from_ref(&quotient)
    ));
    // CR0[SO] is outside the mask, and one open item leaves the whole case open.
    assert!(!explain(
        "a.divw",
        &zero,
        &[quotient.clone(), item("cr", 0x1000_0000, 0)]
    ));
    assert!(!explain("a.divw", &zero, &[quotient, item("lr", 1, 0)]));
}

#[test]
fn every_judgment_cites_a_manual_and_names_known_profiles() {
    let known = entries();
    assert!(!known.is_empty());
    for k in &known {
        assert!(
            !k.note.is_empty() && !k.passage.is_empty() && !k.reference.is_empty(),
            "{k:?}"
        );
        for p in &k.profiles {
            assert!(TARGETS.iter().any(|t| t.profile == p), "{p}");
        }
    }
}

#[test]
fn the_doubtful_cases_are_listed() {
    let known = entries();
    let listed = |form: &str, when: &str, verdict: Judgment| {
        known.iter().any(|k| {
            k.verdict == verdict
                && k.when.iter().any(|w| w == when)
                && k.forms.iter().any(|f| {
                    form.ends_with(f.trim_matches('*')) || form.starts_with(f.trim_matches('*'))
                })
        })
    };
    assert!(listed("booke.divw", "divisor=0", Judgment::Undefined));
    assert!(listed(
        "booke.divw",
        "quotient-overflow",
        Judgment::Undefined
    ));
    assert!(listed("booke.lwzu", "ra=0", Judgment::QemuWrong));
    assert!(listed("booke.bcctr", "ctr-decrement", Judgment::QemuWrong));
}

#[test]
fn random_instructions_match_qemu_or_a_judged_difference() {
    if gdb::binary().is_none() {
        println!("not run: no QEMU binary at {} or in E200_QEMU", gdb::QEMU);
        return;
    }
    let known = entries();
    for t in TARGETS {
        let s = differential::campaign(*t, 42, 2, &known, None).expect("comparison");
        let (_, open) = differential::report(&s, &known);
        assert!(open.is_empty(), "{open:#?}");
        assert!(s.equal > 0);
    }
}

#[test]
fn a_pattern_that_matches_nothing_is_refused() {
    let entry = |form: &str| {
        format!(
            "[[difference]]\nforms = [\"{form}\"]\nitems = {{ cr = 1 }}\nverdict = \"unresolved\"\n\
             note = \"n\"\npassage = \"p\"\nreference = \"r\"\n"
        )
    };
    for form in ["*", "*u", "spe.*", "booke.add"] {
        assert!(differential::known(&entry(form)).is_ok(), "{form}");
    }
    assert!(differential::known(&entry("efpu.*add")).is_err());
}
