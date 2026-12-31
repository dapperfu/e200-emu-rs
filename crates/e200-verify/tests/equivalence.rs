//! Verifies QPV-002, QUAL-004, VFY-009: native and WebAssembly runs give equal records.

use e200_verify::{equivalence, repo, workload};
use std::process::Command;

#[test]
fn a_record_is_repeatable_and_depends_on_its_input() {
    let record = |seed| workload::run(0, seed, 50).expect("run");
    assert_eq!(record(1), record(1));
    assert_ne!(record(1), record(2));
    assert!(record(1).contains("\ncore {"));
    assert!(workload::run(workload::cases(), 1, 1).is_err());
}

#[test]
fn the_first_different_line_is_reported() {
    let found = |a, b| equivalence::first_difference(a, b);
    assert_eq!(found("a\nb\n", "a\nb\n"), None);
    let text = found("a\nb\n", "a\nc\n").expect("difference");
    assert!(text.starts_with("line 2:"), "{text}");
    let text = found("a\n", "a\nc\n").expect("difference");
    assert!(text.starts_with("line 2: native None"), "{text}");
}

#[test]
fn native_and_wasm_records_are_equal() {
    let out = Command::new("rustc")
        .args([
            "--print",
            "target-libdir",
            "--target=wasm32-unknown-unknown",
        ])
        .output()
        .expect("rustc");
    let dir = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !std::path::Path::new(&dir).is_dir() {
        println!("not run: the target wasm32-unknown-unknown is not installed");
        return;
    }
    let module = equivalence::build(&repo::root()).expect("wasm build");
    let module = std::fs::read(module).expect("module");
    let mut guest = equivalence::Guest::new(&module).expect("guest");
    let (bytes, wrong) = equivalence::compare(&mut guest, 3, 100).expect("comparison");
    assert!(bytes > 0 && wrong.is_empty(), "{wrong:#?}");
    // Only the start of Blink5, because the interpreter is slow in a debug build.
    // `e200-verify equivalence` continues to the first pin change.
    let Some(elf) = equivalence::blink5(&repo::root()) else {
        println!("not run: Blink5 is missing, set E200_FIRMWARE");
        return;
    };
    let (record, found) = equivalence::compare_bench(&mut guest, &elf, 500).expect("bench");
    assert_eq!(found, None);
    assert!(record.contains("TraceEvent {"), "no register access");
    // Another seed on one side must show up, so equal records are not an accident.
    let native = workload::run(0, 4, 20).expect("run");
    assert_ne!(guest.run(0, 5, 20).expect("run"), native.as_bytes());
}
