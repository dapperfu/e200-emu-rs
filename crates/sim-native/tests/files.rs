//! Reference: Req: SEC-002, SAFE-009, plans/20261230_215228_e200-sim-parallel-build.md

use sim_native::files::*;
use std::io::ErrorKind;

#[test]
fn reads_are_bounded_and_writes_are_atomic() {
    let dir = std::env::temp_dir().join(format!("sim-files-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("result.json");
    write_atomic(&path, b"one").unwrap();
    write_atomic(&path, b"second").unwrap();
    assert_eq!(read(&path, 6).unwrap(), b"second");
    assert_eq!(read_text(&path, 6).unwrap(), "second");
    let e = read(&path, 5).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::FileTooLarge);
    assert!(e.to_string().contains("result.json"));
    // Only the result is left.
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    // A failed write keeps the directory clean. The target here is a directory.
    std::fs::create_dir(dir.join("d")).unwrap();
    assert!(write_atomic(&dir.join("d"), b"x").is_err());
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
    assert_eq!(
        read(&dir.join("none"), 5).unwrap_err().kind(),
        ErrorKind::NotFound
    );
    std::fs::write(&path, [0xFF]).unwrap();
    assert_eq!(
        read_text(&path, 5).unwrap_err().kind(),
        ErrorKind::InvalidData
    );
    std::fs::remove_dir_all(&dir).unwrap();
}
