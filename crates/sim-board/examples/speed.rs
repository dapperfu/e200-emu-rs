//! Measures how fast programs run on the DEVKIT-MPC5744P, and prints a digest of the final
//! state, so that a change for speed can be shown to change nothing else.
//!
//! `cargo run --release -p sim-board --example speed -- MILLISECONDS FILE...`
use e200_debug::Firmware;
use sim_board::Bench;
use sim_kernel::SimTime;
use sim_mcu::control::*;
use std::error::Error;
use std::time::Instant;

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let time: u64 = args.next().ok_or("how many milliseconds?")?.parse()?;
    for path in args {
        let mut b = Bench::new(SimConfig {
            devices: vec![DeviceConfig {
                name: "dut".into(),
                device: "MPC5744P".into(),
                revision: String::new(),
                package: None,
                board: Some("DEVKIT-MPC5744P-rev-E1".into()),
                jumpers: vec![],
                watchdog: true,
                crystals: vec![],
                environment: vec![],
                lockstep: Default::default(),
            }],
            fidelity: Fidelity::InstructionTimed,
            strict: true,
            allow_unmodeled: vec![],
            limits: Limits::default(),
        })?;
        let image = Firmware::parse(&std::fs::read(&path)?)
            .map_err(|e| e.to_string())?
            .image;
        b.load("dut", &image, BootMode::BootHeader)?;
        let start = Instant::now();
        let stop = b.run_until(SimTime(time * 1_000_000_000))?;
        let host = start.elapsed().as_secs_f64();
        let core = CoreRef {
            device: "dut".into(),
            core: 0,
        };
        let retired = b.retired(&core)?;
        // FNV-1a, 64 bits.
        let digest = b.snapshot()?.iter().fold(0xCBF2_9CE4_8422_2325, |h, b| {
            (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01B3)
        });
        let name = path.rsplit('/').next().unwrap_or(&path);
        println!(
            "{name}: {stop:?}, {retired} instructions, {:.1} M/s, {:.2} host s per s, state {digest:016x}",
            retired as f64 / host / 1e6,
            host * 1000.0 / time as f64
        );
    }
    Ok(())
}
