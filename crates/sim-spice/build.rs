//! Gives the Microsoft linker the library `m` that spice-rs asks for.
//!
//! Rationale: spice-rs takes `pow`, `logb` and `scalbn` from `m`. The C runtime of Windows has them,
//! but no file with that name. The calls are imports, `__imp_pow`, which only the runtime as a DLL
//! has. With the runtime linked in, this library provides them.
//! Reference: Req: PKG-009, plans/20261231_183701_bundle-e200-spice.md

use std::error::Error;
use std::path::Path;
use std::process::Command;

const EMPTY: &str = "#![no_std]\n";
/// An import is a pointer to the function.
const IMPORTS: &str = r#"#![no_std]
unsafe extern "C" {
    fn pow(base: f64, exponent: f64) -> f64;
    fn logb(x: f64) -> f64;
    fn scalbn(x: f64, n: i32) -> f64;
}
#[unsafe(export_name = "__imp_pow")]
pub static POW: unsafe extern "C" fn(f64, f64) -> f64 = pow;
#[unsafe(export_name = "__imp_logb")]
pub static LOGB: unsafe extern "C" fn(f64) -> f64 = logb;
#[unsafe(export_name = "__imp_scalbn")]
pub static SCALBN: unsafe extern "C" fn(f64, i32) -> f64 = scalbn;
"#;

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo::rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_ENV")? != "msvc" {
        return Ok(());
    }
    let out = std::env::var("OUT_DIR")?;
    let source = Path::new(&out).join("m.rs");
    let features = std::env::var("CARGO_CFG_TARGET_FEATURE").unwrap_or_default();
    let linked_in = features.split(',').any(|f| f == "crt-static");
    std::fs::write(&source, if linked_in { IMPORTS } else { EMPTY })?;
    let done = Command::new(std::env::var("RUSTC")?)
        .args([
            "--crate-name",
            "m",
            "--crate-type",
            "rlib",
            "--edition",
            "2024",
            "--target",
        ])
        .arg(std::env::var("TARGET")?)
        .arg("-o")
        .arg(Path::new(&out).join("m.lib"))
        .arg(&source)
        .status()?;
    if !done.success() {
        return Err("the library m could not be built".into());
    }
    println!("cargo::rustc-link-search=native={out}");
    Ok(())
}
