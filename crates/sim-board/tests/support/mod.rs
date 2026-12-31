//! Helpers shared by the bench tests.
#![allow(dead_code)]
use e200_debug::Firmware;
use sim_board::Bench;
use sim_kernel::SimTime;
use sim_mcu::control::*;
use std::io::Write;
use std::path::{Path, PathBuf};

pub const MS: u64 = 1_000_000_000;

pub fn ms(n: u64) -> SimTime {
    SimTime(n * MS)
}

pub fn device(name: &str, board: &str) -> DeviceConfig {
    DeviceConfig {
        name: name.into(),
        device: if board.contains("5748") {
            "MPC5748G".into()
        } else {
            "MPC5744P".into()
        },
        revision: String::new(),
        package: None,
        board: Some(board.into()),
        jumpers: vec![],
        watchdog: true,
        crystals: vec![],
        environment: vec![],
        lockstep: Default::default(),
    }
}

pub fn config(devices: Vec<DeviceConfig>) -> SimConfig {
    SimConfig {
        devices,
        fidelity: Fidelity::InstructionTimed,
        strict: false,
        allow_unmodeled: vec![],
        limits: Limits::default(),
    }
}

/// One DEVKIT-MPC5744P named `dut`.
pub fn devkit() -> SimConfig {
    config(vec![device("dut", "DEVKIT-MPC5744P-rev-E1")])
}

/// Purpose: Make a skipped test visible although the test itself passes.
/// Rationale: The test harness hides `eprintln!` of a passing test, but not a direct write.
/// Constraints: The line starts with `NOT RUN:`, so that a tool can find it.
pub fn not_run(why: &str) {
    let _ = writeln!(std::io::stderr(), "\nNOT RUN: {why}");
}

/// Folder of the firmware submodules. `E200_FIRMWARE` names another checkout of them.
pub fn firmware_root() -> PathBuf {
    std::env::var_os("E200_FIRMWARE").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../firmware"),
        PathBuf::from,
    )
}

/// The tracked programs, or none with a message when the submodules are absent.
pub fn elf_files() -> Vec<PathBuf> {
    let root = firmware_root();
    let mut found = vec![];
    let mut open = vec![root.clone()];
    while let Some(dir) = open.pop() {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                open.push(path);
            } else if path.extension().is_some_and(|e| e == "elf") {
                found.push(path);
            }
        }
    }
    found.sort();
    if found.is_empty() {
        not_run(&format!("no ELF file under {}", root.display()));
    }
    found
}

pub fn program(path: &Path) -> Image {
    Firmware::parse(&std::fs::read(path).unwrap())
        .unwrap()
        .image
}

/// The program whose path contains `name`.
pub fn firmware(name: &str) -> Option<Image> {
    let all = elf_files();
    let path = all.iter().find(|p| p.to_string_lossy().contains(name));
    if path.is_none() {
        not_run(&format!("the program {name} is missing"));
    }
    path.map(|p| program(p))
}

/// A bench that has loaded one program into `dut`.
pub fn loaded(config: SimConfig, image: &Image) -> Bench {
    let mut b = Bench::new(config).unwrap();
    b.load("dut", image, BootMode::BootHeader).unwrap();
    b
}
