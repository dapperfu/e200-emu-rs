//! Tells the tests whether the example firmware is there, so that a test without it is listed as
//! ignored and not as passed.
//!
//! The firmware is a submodule. `E200_FIRMWARE` names another checkout of it.
use std::path::PathBuf;

fn main() {
    let root = std::env::var_os("E200_FIRMWARE").map_or("../../firmware".into(), PathBuf::from);
    let blink = root.join("DEVKIT-MPC5744P-Examples/examples/basics/Blink5/Blink5.elf");
    println!("cargo::rustc-check-cfg=cfg(firmware)");
    println!("cargo::rerun-if-env-changed=E200_FIRMWARE");
    println!("cargo::rerun-if-changed={}", blink.display());
    if let Ok(path) = blink.canonicalize() {
        println!("cargo::rustc-cfg=firmware");
        println!("cargo::rustc-env=BLINK5={}", path.display());
    }
}
