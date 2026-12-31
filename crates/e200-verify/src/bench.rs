//! A whole simulated board that runs a firmware file, with a complete record.
//!
//! Purpose: Extend the comparison of the native and the WebAssembly build from single cores to
//! clocks, peripherals, pads and nets.
//! Reference: Req: QPV-002, QUAL-004, VFY-009, plans/20261230_215228_e200-sim-parallel-build.md

use e200_debug::Firmware;
use sim_board::Bench;
use sim_kernel::SimTime;
use sim_mcu::control::{
    BootMode, DeviceConfig, Fidelity, Limits, SimConfig, SimControl, TraceSelect,
};
use std::fmt::Write;

/// The program of the comparison, relative to the firmware directory.
pub const BLINK5: &str = "DEVKIT-MPC5744P-Examples/examples/basics/Blink5/Blink5.elf";

/// Virtual time between two readings, short enough that no trace event is dropped.
const PART: u64 = 1_000_000_000;

/// Register accesses are recorded until here. Later the ADC polling of Blink5 fills the record.
const START_UP: u64 = 20 * PART;

const PINS: [&str; 5] = ["dut.PA8", "dut.PA7", "dut.PA6", "dut.PA5", "dut.PA4"];

/// One DEVKIT-MPC5744P named `dut`.
pub fn configuration() -> SimConfig {
    SimConfig {
        devices: vec![DeviceConfig {
            watchdog: true,
            crystals: vec![],
            environment: vec![],
            lockstep: Default::default(),
            name: "dut".into(),
            device: "MPC5744P".into(),
            revision: String::new(),
            package: None,
            board: Some("DEVKIT-MPC5744P-rev-E1".into()),
            jumpers: vec![],
        }],
        fidelity: Fidelity::InstructionTimed,
        strict: false,
        allow_unmodeled: vec![],
        limits: Limits::default(),
    }
}

/// Runs an ELF file on the DEVKIT-MPC5744P for `micros` of virtual time. The record holds the
/// events, the edges of five pins, the coverage and the snapshot of the final state.
pub fn run(elf: &[u8], micros: u32) -> Result<String, String> {
    let image = Firmware::parse(elf).map_err(|e| format!("{e:?}"))?.image;
    let mut bench = Bench::new(configuration()).map_err(|e| format!("{e:?}"))?;
    let fail = |e| format!("{e:?}");
    bench
        .load("dut", &image, BootMode::BootHeader)
        .map_err(fail)?;
    bench.capture(&PINS.map(String::from)).map_err(fail)?;
    let mut record = String::new();
    let mut line = |text: std::fmt::Arguments| {
        // Writing to a string cannot fail.
        let _ = writeln!(record, "{text}");
    };
    let end = u64::from(micros) * 1_000_000;
    let (mut now, mut event, mut edge) = (0, 0, 0);
    while now < end {
        bench.set_trace(TraceSelect {
            instructions: false,
            registers: now < START_UP,
            interrupts: true,
        });
        now = (now + PART).min(end);
        let reason = bench.run_until(SimTime(now)).map_err(fail)?;
        line(format_args!("{} {reason:?}", bench.now().0));
        loop {
            let batch = bench.trace(event, 1000);
            if batch.lost != 0 {
                return Err(format!("{} trace events were lost", batch.lost));
            }
            if batch.events.is_empty() {
                break;
            }
            batch
                .events
                .iter()
                .for_each(|e| line(format_args!("{e:?}")));
            event = batch.next;
        }
        loop {
            let batch = bench.edges(edge, 1000);
            if batch.lost != 0 {
                return Err(format!("{} edges were lost", batch.lost));
            }
            if batch.edges.is_empty() {
                break;
            }
            batch.edges.iter().for_each(|e| line(format_args!("{e:?}")));
            edge = batch.next;
        }
    }
    line(format_args!("{:?}", bench.coverage()));
    for (n, bytes) in bench.snapshot().map_err(fail)?.chunks(120).enumerate() {
        line(format_args!("state {n} {}", bytes.escape_ascii()));
    }
    Ok(record)
}
