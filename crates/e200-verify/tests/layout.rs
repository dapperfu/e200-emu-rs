//! Verifies SNAP-005: a change of the stored types needs a new snapshot version.
use e200_verify::{layout, repo};

#[test]
fn stored_types_change_only_with_the_snapshot_version() {
    let root = repo::root();
    let recorded = std::fs::read_to_string(root.join(layout::RECORD)).unwrap();
    if let Err(message) = layout::compare(&recorded, &layout::current(&root).unwrap()) {
        panic!("{message}");
    }
}

const BASE: &str = r#"
const LANES: usize = 4;
const LIMIT: u32 = 7;
type Word = u32;
#[derive(Clone, Serialize, Deserialize)]
struct State { a: Word, b: [u8; LANES], #[serde(with = "text")] c: Name }
#[derive(Serialize, Deserialize)]
enum Mode { On, Off }
#[derive(Clone)]
struct Runtime { x: u8 }
mod text { fn save() { one() } }
impl Serialize for Pages { fn serialize() { two() } }
fn f() -> State { State { a: 1, b: [0; LANES] } }
"#;

#[test]
fn only_a_change_of_layout_changes_the_record() {
    let of = |s: &str| layout::lines([("x.rs", s)]);
    let changed = |from: &str, to: &str| {
        assert!(BASE.contains(from), "{from}");
        of(&BASE.replace(from, to)) != of(BASE)
    };
    assert_eq!(of(BASE).len(), 3, "State, Mode and Pages");
    for (from, to) in [
        ("a: Word, b: [u8; LANES]", "b: [u8; LANES], a: Word"),
        ("a: Word", "a: u64"),
        ("LANES: usize = 4", "LANES: usize = 5"),
        ("type Word = u32", "type Word = u16"),
        ("On, Off", "Off, On"),
        ("On, Off", "On, Off, Idle"),
        ("#[serde(with = \"text\")] ", ""),
        ("one()", "three()"),
        ("two()", "three()"),
    ] {
        assert!(changed(from, to), "{from} -> {to}");
    }
    for (from, to) in [
        ("a: 1", "a: 2"),
        ("LIMIT: u32 = 7", "LIMIT: u32 = 8"),
        ("mod text", "mod b;\nmod text"),
        ("x: u8", "x: u16"),
        (
            "struct State {",
            "/// A comment { \npub(crate) struct State {\n",
        ),
        ("On, Off", "On, #[default] Off,"),
        ("Clone, Serialize", "Debug, Serialize"),
    ] {
        assert!(!changed(from, to), "{from} -> {to}");
    }
}

#[test]
fn the_message_tells_which_step_is_missing() {
    let old = "version 3\nx A 1\nx B 1\n";
    assert_eq!(layout::compare(old, old), Ok(()));
    let same = layout::compare(old, "version 3\nx A 2\nx B 1\n").unwrap_err();
    assert!(
        same.contains("x A.") && same.contains("Raise VERSION"),
        "{same}"
    );
    let raised = layout::compare(old, "version 4\nx A 2\nx B 1\n").unwrap_err();
    assert!(raised.contains("the snapshot version changed"), "{raised}");
}
