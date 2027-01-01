//! Verifies IMPL-002, IMPL-003, BOARD-018: the dependency list, its `unsafe` counts and the lint of our crates.

use e200_verify::{audit, repo};
use std::collections::BTreeSet;

#[test]
fn unsafe_is_counted_in_code_only() {
    let source = r##"
        #![forbid(unsafe_code)]
        // unsafe in a comment
        /* unsafe /* nested unsafe */ unsafe */
        const A: &str = "unsafe \" unsafe";
        const B: &str = r#"unsafe " unsafe"#;
        const Q: char = '"';
        fn f<'a>(x: &'a str) { unsafe { g() } }
        unsafe fn g() {}
    "##;
    assert_eq!(audit::unsafe_uses(source), 2);
}

fn row(name: &str, uses: usize) -> audit::Row {
    audit::Row {
        name: name.into(),
        version: "1.0.0".into(),
        license: "MIT".into(),
        unsafe_uses: Some(uses),
        used_by: BTreeSet::from(["sim-a".to_string()]),
        development: false,
    }
}

#[test]
fn a_license_cannot_add_markup() {
    let mut odd = row("a", 0);
    odd.license = "<b>&".into();
    assert!(audit::table(&[odd]).contains("<td>&lt;b&gt;&amp;</td>"));
}

#[test]
fn an_update_replaces_only_the_generated_part() {
    let first = audit::updated("# Title\n\ntext\n", &[row("a", 1)]);
    assert!(first.starts_with("# Title\n\ntext\n"));
    let second = audit::updated(&(first + "\nafter\n"), &[row("b", 0)]);
    assert!(
        second.contains("<code>b</code></th><td>1.0.0</td><td>MIT</td><td>0</td><td>sim-a</td>")
    );
    assert!(!second.contains("<code>a</code>") && second.ends_with("\nafter\n"));
}

#[test]
fn reviewed_crates_end_where_the_native_list_starts() {
    let row = |name| format!("<tr><th scope=\"row\"><code>{name}</code> 1.0</th><td>x</td></tr>\n");
    let native = "<p><code>sim-native</code> is not portable.</p>\n";
    let text = row("a") + &row("b") + native + &row("c");
    let expected = BTreeSet::from(["a".to_string(), "b".to_string()]);
    assert_eq!(audit::reviewed(&text), expected);
}

#[test]
fn this_repository_uses_only_reviewed_dependencies() {
    let root = repo::root();
    let meta = audit::metadata(&root).expect("cargo metadata");
    let document = std::fs::read_to_string(root.join(audit::DOCUMENT)).expect("document");
    let wrong = audit::problems(&root, &meta, &document).expect("check");
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn the_main_workspace_does_not_know_the_spice_solver() {
    let meta = audit::metadata(&repo::root()).expect("cargo metadata");
    for name in ["sim-spice", "spice-rs", "sparse-rs"] {
        assert!(meta.packages.iter().all(|p| p.name != name), "{name}");
    }
}
