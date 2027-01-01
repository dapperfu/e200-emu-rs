//! Verifies PKG-010: the license texts that go into the packages.

use e200_verify::audit::{self, Metadata};
use e200_verify::{notices, repo};

/// `None` without access to spice-rs, which is optional.
fn metadata() -> Option<Metadata> {
    let host = notices::host().unwrap();
    let meta = audit::metadata_with_spice(&repo::root(), &["--filter-platform", &host]);
    meta.inspect_err(|e| eprintln!("NOT RUN: {e}")).ok()
}

#[test]
fn every_linked_crate_is_listed_and_has_a_text() {
    let Some(meta) = metadata() else { return };
    let text = notices::notices(&repo::root(), &meta).unwrap();
    let rule = "=".repeat(80);
    let blocks: Vec<&str> = text.split(&rule).collect();
    let linked = notices::linked(&meta).unwrap();
    for name in ["serde", "tungstenite", "spice-rs", "sparse-rs"] {
        assert!(linked.iter().any(|p| p.name == name), "{name}");
    }
    for p in linked {
        let name = format!("{} {}", p.name, p.version);
        assert!(blocks[0].contains(&format!("\n{name}\n")), "{name}");
        // The names of the crates stand between two rules.
        let mut heads = blocks.iter().skip(1).step_by(2);
        assert!(
            heads.any(|h| h.trim().split(", ").any(|n| n == name)),
            "{name}"
        );
    }
}

#[test]
fn the_copyleft_part_has_its_license_and_source() {
    let Some(meta) = metadata() else { return };
    let text = notices::notices(&repo::root(), &meta).unwrap();
    assert!(text.contains("GNU LESSER GENERAL PUBLIC LICENSE"));
    assert!(text.contains("by Kenneth S. Kundert and the University of California."));
    let linked = notices::linked(&meta).unwrap();
    let sparse = linked.iter().find(|p| p.name == "sparse-rs").unwrap();
    let (_, commit) = sparse.source.as_ref().unwrap().split_once('#').unwrap();
    let source = format!("https://github.com/dapperfu/spice-rs.git at commit {commit}");
    assert!(text.contains(&source));
}

#[test]
fn a_crate_without_a_text_is_an_error() {
    let Some(mut meta) = metadata() else { return };
    let serde = meta.packages.iter_mut().find(|p| p.name == "serde");
    let dir = repo::root().join("crates/e200-verify/src/Cargo.toml");
    serde.unwrap().manifest_path = dir.display().to_string();
    let e = notices::notices(&repo::root(), &meta).unwrap_err();
    assert!(e.to_string().contains("serde"), "{e}");
}
