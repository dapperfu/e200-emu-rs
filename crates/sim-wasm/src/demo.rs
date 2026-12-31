//! A scripted demonstration for the page. It shows made-up activity and simulates no firmware.
//!
//! Purpose: Let the page be shown and tested without a device model.
//! Constraints: Every view that uses it says that the data is scripted.
//! Reference: Req: QUAL-005, plans/20261230_215228_e200-sim-parallel-build.md

use crate::backend::{Line, Program, Symbol};
use crate::board::BoardView;
use crate::lab::DEVICE;
use sim_board::board;
use sim_board::definition::Endpoint;
use sim_kernel::SimTime;
use sim_mcu::control::*;
use sim_mcu::fake::FakeSim;
use sim_nets::{Drive, Level, Strength};

pub const BOARD: &str = "DEVKIT-MPC5744P-rev-E1";
const BASE: u32 = 0x0100_0000;
/// The script ends with a stop for unmodeled behavior.
const END_US: u64 = 2_000_000;
const SOURCE: &str = "\
# Scripted demo listing. The demo does not execute it.
start:
    e_lis    r3, 0x4000
    e_or2i   r3, 0x0100
    e_li     r4, 0
loop:
    e_add16i r4, r4, 1
    e_stw    r4, 0(r3)
    e_b      loop
";
/// The listing above, assembled with powerpc-eabivle-as. Source line and encoding.
const CODE: [(u32, u32); 6] = [
    (3, 0x7068_E000),
    (4, 0x7060_C100),
    (5, 0x7080_0000),
    (7, 0x1C84_0001),
    (8, 0x5483_0000),
    (9, 0x79FF_FFF8),
];

fn us(t: u64) -> SimTime {
    SimTime(t.saturating_mul(1_000_000))
}

fn program() -> Program {
    let symbol = |name: &str, first: u32, count: u32| Symbol {
        address: BASE + first * 4,
        size: count * 4,
        name: name.to_owned(),
    };
    Program {
        image: Image {
            entry: BASE,
            segments: vec![
                Segment {
                    address: BASE,
                    data: CODE.iter().flat_map(|c| c.1.to_be_bytes()).collect(),
                    zero_fill: 0,
                },
                Segment {
                    address: 0x4000_0000,
                    data: (0..=255).collect(),
                    zero_fill: 0,
                },
            ],
            sha256: [0; 32],
        },
        elf: None,
        symbols: vec![symbol("start", 0, 3), symbol("loop", 3, 3)],
        lines: (0u32..)
            .zip(CODE)
            .map(|(i, (line, _))| Line {
                address: BASE + i * 4,
                file: "demo.s".into(),
                line,
            })
            .collect(),
        sources: vec![("demo.s".into(), SOURCE.into())],
    }
}

pub fn create(strict: bool) -> Control<(FakeSim, Program, BoardView)> {
    let board = board(BOARD)?;
    let mut config = FakeSim::config(strict);
    if let Some(d) = config.devices.first_mut() {
        d.name = DEVICE.into();
        d.board = Some(BOARD.into());
        d.package = Some(board.file.package.clone());
    }
    let names: Vec<(String, String)> = board
        .endpoint_names()
        .into_iter()
        .chain((1..=144).map(|n| format!("MCU-{n}")))
        .filter_map(|n| match board.resolve(&n) {
            Ok(Endpoint::Pad(p)) => Some((format!("{DEVICE}.{n}"), p.name.clone())),
            Ok(Endpoint::Dedicated(d)) => Some((format!("{DEVICE}.{n}"), d.name.clone())),
            _ => None,
        })
        .collect();
    let endpoints: Vec<&str> = names.iter().map(|n| n.0.as_str()).collect();
    let mut sim = FakeSim::new(config, &endpoints);

    // The double keeps each name apart, so the script drives every name of a pad.
    let mut out = |t: u64, pad: &str, drive: Drive| -> Control<()> {
        names
            .iter()
            .filter(|n| n.1 == pad)
            .try_for_each(|n| sim.script_output(us(t), &n.0, drive))
    };
    for (i, pad) in (0u64..).zip(["PC11", "PC12", "PC13"]) {
        for (step, t) in (0u64..).zip((0..END_US).step_by(100_000)) {
            // Active low: one color at a time.
            out(t, pad, Drive::strong(step % 3 != i))?;
        }
    }
    // Two complementary 1 kHz outputs with 20 us between them.
    for t in (0..END_US).step_by(1000) {
        let duty = 200 + t / 1000 % 500;
        out(t + 20, "PA11", Drive::strong(true))?;
        out(t + duty, "PA11", Drive::strong(false))?;
        out(t + duty + 20, "PA10", Drive::strong(true))?;
        out(t + 999, "PA10", Drive::strong(false))?;
    }
    // One pad that shows every state in turn.
    let unknown = Drive::Active {
        level: Level::Unknown,
        strength: Strength::Strong,
    };
    for t in (0..END_US).step_by(5000) {
        out(t, "PA3", Drive::strong(true))?;
        out(t + 1000, "PA3", Drive::Released)?;
        out(t + 2000, "PA3", unknown)?;
        out(t + 3000, "PA3", Drive::strong(false))?;
    }
    for t in (0..END_US).step_by(500) {
        let ramp = i64::try_from(t / 500 % 34).unwrap_or(0) * 100_000;
        out(t, "PE0", Drive::analog(ramp))?;
    }
    for t in (0..END_US).step_by(5000) {
        let contending = if t / 5000 % 2 == 0 {
            Drive::strong(false)
        } else {
            Drive::Released
        };
        let j1 = format!("{DEVICE}.J1-2");
        sim.drive("second scripted driver", &j1, contending, Some(us(t + 500)))?;
    }
    for t in (10_000..END_US).step_by(10_000) {
        let n = t / 10_000;
        let frame = CanFrame {
            time: us(t),
            id: if n % 5 == 0 { 0x18FF_0102 } else { 0x123 },
            extended: n % 5 == 0,
            remote: false,
            fd: false,
            brs: false,
            esi: false,
            data: n.to_be_bytes().to_vec(),
            source: format!("{DEVICE}.scripted"),
        };
        sim.can_send("dut.CAN0", frame)?;
    }
    let message = "scripted example: a read of an unmodeled register would stop here".into();
    sim.script_stop(us(END_US), StopReason::Unsupported { message })?;
    let program = program();
    sim.load(DEVICE, &program.image, BootMode::Entry)?;
    Ok((sim, program, BoardView::of_board(BOARD)?))
}
