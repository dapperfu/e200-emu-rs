//! Gives the Microsoft linker the library `m` that spice-rs asks for.
//!
//! Rationale: spice-rs takes `pow`, `logb` and `scalbn` from `m`. The C runtime of Windows has them,
//! but no file with that name, so an empty one satisfies the linker.
//! Reference: Req: PKG-009, plans/20261231_183701_bundle-e200-spice.md

use std::error::Error;
use std::path::Path;
use std::process::Command;

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo::rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_ENV")? != "msvc" {
        return Ok(());
    }
    let out = std::env::var("OUT_DIR")?;
    let source = Path::new(&out).join("m.rs");
    std::fs::write(&source, "#![no_std]\npub static EMPTY: u8 = 0;\n")?;
    let done = Command::new(std::env::var("RUSTC")?)
        .args(["--crate-name", "m", "--crate-type", "rlib", "--target"])
        .arg(std::env::var("TARGET")?)
        .arg("-o")
        .arg(Path::new(&out).join("m.lib"))
        .arg(&source)
        .status()?;
    if !done.success() {
        return Err("the empty library m could not be built".into());
    }
    println!("cargo::rustc-link-search=native={out}");
    Ok(())
}
