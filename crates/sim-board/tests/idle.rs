//! Skipping the rounds of an idle loop must not change anything. Each program runs with and without
//! it, and in slices of random length. The snapshots hold registers, memory, devices, edges, trace,
//! and the count of every instruction, and must be equal byte for byte.
//!
//! Reference: Req: TIME-004, TIME-011, SNAP-001, plans/20261230_215228_e200-sim-parallel-build.md
mod support;
use sim_board::Bench;
use sim_kernel::SimTime;
use sim_mcu::control::*;
use sim_nets::Drive;
use std::path::{Path, PathBuf};
use support::*;

/// Xorshift, 64 bits.
struct Random(u64);
impl Random {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
}

/// Drives a switch at times that fit no instruction.
fn switch(b: &mut Bench, end: SimTime) {
    let known = |name| b.observe(name).is_ok();
    let switch = if known("dut.SW1") {
        "dut.SW1"
    } else {
        "dut.SW2"
    };
    let mut random = Random(0x5EED);
    let mut t = 0;
    for n in 0..12 {
        t += random.below(end.0 / 8);
        b.drive(
            "finger",
            switch,
            Drive::strong(n % 2 == 0),
            Some(SimTime(t)),
        )
        .unwrap();
    }
}

/// Drives the inputs of the PWM programs as their scenario files do, with a change at 60 ms.
fn pwm_inputs(b: &mut Bench) {
    for (pin, before, after) in [
        (
            "dut.J4-11",
            Drive::analog(1_650_000),
            Drive::analog(2_000_000),
        ),
        ("dut.J6-17", Drive::strong(true), Drive::strong(false)),
        ("dut.J6-11", Drive::strong(true), Drive::strong(false)),
        ("dut.J6-19", Drive::strong(false), Drive::strong(true)),
    ] {
        b.drive("input", pin, before, None).unwrap();
        b.drive("input", pin, after, Some(SimTime(ms(60).0 + 77)))
            .unwrap();
    }
}

/// Some programs have no boot header.
fn with(config: SimConfig, image: &Image) -> Bench {
    let mut b = Bench::new(config).unwrap();
    if b.load("dut", image, BootMode::BootHeader).is_err() {
        b.load("dut", image, BootMode::Entry).unwrap();
    }
    b
}

fn compare(name: &str, config: &SimConfig, image: &Image, pins: &[&str], end: SimTime) -> Bench {
    compare_with(name, config, image, pins, end, &|_| ())
}

fn compare_with(
    name: &str,
    config: &SimConfig,
    image: &Image,
    pins: &[&str],
    end: SimTime,
    prepare: &dyn Fn(&mut Bench),
) -> Bench {
    let start = |skip| {
        let mut b = with(config.clone(), image);
        b.skip_idle(skip);
        b.set_trace(TraceSelect {
            interrupts: true,
            ..TraceSelect::default()
        });
        let pins: Vec<String> = pins.iter().map(|p| format!("dut.{p}")).collect();
        b.capture(&pins).unwrap();
        switch(&mut b, end);
        if name.starts_with("pwm") {
            pwm_inputs(&mut b);
        }
        prepare(&mut b);
        b
    };
    let mut plain = start(false);
    assert_eq!(plain.run_until(end), Ok(StopReason::TimeReached), "{name}");
    let expected = plain.snapshot().unwrap();

    let mut skipping = start(true);
    skipping.run_until(end).unwrap();
    assert!(skipping.snapshot().unwrap() == expected, "{name}: skipping");
    assert_eq!(skipping.coverage(), plain.coverage(), "{name}");

    for seed in 1..=2 {
        let mut random = Random(seed * 0x9E37_79B9);
        let mut sliced = start(true);
        while sliced.now() < end {
            // From picoseconds to milliseconds.
            let longest = 10u64.pow(random.below(10) as u32 + 1);
            let next = sliced.now().0 + random.below(longest) + 1;
            // Now and then the slice is a number of instructions.
            if random.below(4) == 0 {
                let core = CoreRef {
                    device: "dut".into(),
                    core: 0,
                };
                let n = random.below(3000) + 1;
                let before = sliced.retired(&core).unwrap();
                let stop = sliced.run_instructions(&core, n, end).unwrap();
                let done = sliced.retired(&core).unwrap() - before;
                match stop {
                    StopReason::InstructionLimit => assert_eq!(done, n, "{name}"),
                    _ => assert_eq!((stop, sliced.now()), (StopReason::TimeReached, end)),
                }
            } else {
                sliced.run_until(SimTime(next).min(end)).unwrap();
            }
        }
        assert!(
            sliced.snapshot().unwrap() == expected,
            "{name}: slices {seed}"
        );
    }
    plain
}

fn small(words: &[u32]) -> Image {
    Image {
        entry: 0x0100_0000,
        segments: vec![Segment {
            address: 0x0100_0000,
            data: words.iter().flat_map(|w| w.to_be_bytes()).collect(),
            zero_fill: 0,
        }],
        sha256: [7; 32],
    }
}

/// The words come from powerpc-eabivle-as 4.9. With `branch` = 0xE806 the program calls a function
/// that writes the same words to its stack each time. With 0xE80E it counts down in memory.
fn memory(branch: u32) -> [u32; 14] {
    [
        0x7028_E000,           // e_lis r1,0x4000
        0x7020_C100,           // e_or2i r1,0x0100
        0x1B01_0900,           // e_stmw r24,0(r1)
        branch << 16 | 0x1821, // se_b main or delay; same: e_stwu r1,-16(r1)
        0x06F0_5021,           // e_lwz r1,0(r1)
        0x0000_0004,           // se_blr
        0x1C21_0010,           // main: e_add16i r1,r1,16
        0x79FF_FFF3,           // idle: e_bl same
        0x5081_FFF8,           // e_lwz r4,-8(r1)
        0xD041_E8FB,           // se_stw r4,0(r1); se_b idle
        0x70C0_0064,           // delay: e_li r6,100
        0xD161_2406,           // again: se_stw r6,4(r1); se_subi r6,1
        0x2A06_E2FD,           // se_cmpi r6,0; se_bne again
        0xE8FA_4400,           // se_b delay; se_nop
    ]
}

#[test]
fn small_loops() {
    loops(&devkit(), ms(3), &|_| ());
}

/// Verifies TIME-024. The checker and its queue are in the snapshots too.
#[test]
fn small_loops_in_lockstep() {
    std::thread::scope(|s| {
        for delay in [0, 1, 2, 100] {
            s.spawn(move || {
                let mut config = devkit();
                let mode = LockstepMode::On;
                config.devices[0].lockstep = Lockstep { mode, delay };
                loops(&config, ms(2), &|_| ());
            });
        }
    });
}

/// Verifies TIME-024, SAFE-012. A fault that stays hidden keeps the loops from being skipped, one
/// without a trace does not, and one that waits begins at the same instruction.
#[test]
fn small_loops_with_faults() {
    let all = [
        (CoreSide::Checker, "r29", CoreFaultMode::Flip, None),
        (CoreSide::Main, "r29", CoreFaultMode::Flip, Some(20_000)),
        (CoreSide::Main, "read_data", CoreFaultMode::Flip, None),
        (CoreSide::Checker, "r30", CoreFaultMode::StuckHigh, None),
    ];
    std::thread::scope(|s| {
        for (side, target, mode, after) in all {
            s.spawn(move || {
                let mut config = devkit();
                config.devices[0].lockstep.mode = LockstepMode::On;
                loops(&config, ms(1), &|b| {
                    let fault = CoreFault {
                        side,
                        target: target.parse().unwrap(),
                        mask: 1 << 5,
                        mode,
                        after,
                    };
                    let device = "dut".into();
                    let spec = FaultSpec::Core { device, fault };
                    b.fault("f", Some(spec), Some(SimTime(ms(1).0 / 3)))
                        .unwrap();
                });
            });
        }
    });
}

fn loops(config: &SimConfig, end: SimTime, prepare: &dyn Fn(&mut Bench)) {
    // Built to break the search. While bit 8 of the timer is 0, the loop leaves all registers as
    // they were, but each round reads another time.
    let timer = [
        0x707F_E406, // e_lis r3,0xFC06
        0x7070_C000, // e_or2i r3,0x8000         STM_0
        0x4814_5483, // se_li r4,1; e_stw r4,0(r3)   CR: TEN
        0x0000_5083, // loop: e_lwz r4,4(r3)     CNT
        0x0004_1884, // e_andi. r4,r4,0x100
        0xC901_E602, // se_beq over
        0x200E_4804, // se_addi r30,1; over: se_li r4,0
        0x2A04_E8F8, // se_cmpi r4,0; se_b loop
    ];
    // The switch changes in the middle of a round, and the loop writes the same level each time.
    let pin = [
        0x707F_E7FC, // e_lis r3,0xFFFC          SIUL2
        0x7080_E200, // e_lis r4,0x0200          OBE
        0x5483_02EC, // e_stw r4,0x2EC(r3)       MSCR43 = PC11
        0x70A0_E008, // e_lis r5,0x0008          IBE
        0x54A3_03B0, // e_stw r5,0x3B0(r3)       MSCR92 = PF12
        0x30C3_155C, // loop: e_lbz r6,0x155C(r3)  GPDI92
        0x34C3_132B, // e_stb r6,0x132B(r3)      GPDO43
        0xE8FC_4400, // se_b loop; se_nop
    ];
    // Counts in memory, with the same registers after each round.
    let count = [
        0x7028_E000, // e_lis r1,0x4000
        0x1B81_0900, // e_stmw r28,0(r1)
        0xC041_2004, // loop: se_lwz r4,0(r1); se_addi r4,1
        0xD041_4804, // se_stw r4,0(r1); se_li r4,0
        0xE8FC_4400, // se_b loop; se_nop
    ];
    // Waits for a timer flag, clears it and counts. The flag changes only through an event.
    let poll = [
        0x707F_E406, // e_lis r3,0xFC06
        0x7070_C000, // e_or2i r3,0x8000         STM_0
        0x70A0_0001, // e_li r5,1
        0x54A3_0010, // e_stw r5,0x10(r3)        CCR0: CEN
        0x70C0_07FF, // e_li r6,0x7FF
        0x54C3_0018, // e_stw r6,0x18(r3)        CMP0
        0x54A3_0000, // e_stw r5,0(r3)           CR: TEN
        0x5083_0014, // loop: e_lwz r4,0x14(r3)  CIR0
        0x1884_C801, // e_andi. r4,r4,1
        0xE6FC_200E, // se_beq loop; se_addi r30,1
        0x54A3_0014, // e_stw r5,0x14(r3)
        0x1CC6_07FF, // e_add16i r6,r6,0x7FF
        0x54C3_0018, // e_stw r6,0x18(r3)
        0xE8F4_4400, // se_b loop; se_nop
    ];
    let (idle, delay) = (memory(0xE806), memory(0xE80E));
    let programs: [(&str, &[u32]); 6] = [
        ("idle", &idle),
        ("delay", &delay),
        ("timer", &timer),
        ("poll", &poll),
        ("pin", &pin),
        ("count", &count),
    ];
    // The same count, run from SRAM with a wait state for each read.
    let waiting = Image {
        entry: 0x4000_0000,
        segments: vec![Segment {
            address: 0x4000_0000,
            data: [
                0x707F_E402_u32, // e_lis r3,0xFC02
                0x70A0_0001,     // e_li r5,1
                0x54A3_0000,     // e_stw r5,0(r3)   PRCR1: FT_DIS
                0x7088_E000,     // e_lis r4,0x4000
                0x1BC4_0940,     // e_stmw r30,0x40(r4)   sets the ECC bits
                0x50C4_0040,     // loop: e_lwz r6,0x40(r4)
                0x1CC6_0001,     // e_add16i r6,r6,1
                0x54C4_0040,     // e_stw r6,0x40(r4)
                0x70C0_0000,     // e_li r6,0
                0x79FF_FFF0,     // e_b loop
            ]
            .iter()
            .flat_map(|w| w.to_be_bytes())
            .collect(),
            zero_fill: 0,
        }],
        sha256: [7; 32],
    };
    let b = compare_with("waiting", config, &waiting, &["PC11"], end, prepare);
    let core = b.describe().cores[0].0.clone();
    let count = b.read_memory(&core, 0x4000_0040, 4).unwrap();
    let faulty = !b.core_faults().is_empty();
    assert!(faulty || u32::from_be_bytes(count.try_into().unwrap()) > 1000);
    for (name, words) in programs {
        for fidelity in [Fidelity::Functional, Fidelity::InstructionTimed] {
            let mut config = config.clone();
            config.fidelity = fidelity;
            let b = compare_with(name, &config, &small(words), &["PC11"], end, prepare);
            if faulty {
                continue;
            }
            let core = b.describe().cores[0].0.clone();
            let pc = b.read_register(&core, Register::Pc).unwrap();
            assert!(
                (0x0100_0000..0x0100_0040).contains(&pc),
                "{name}: an exception"
            );
            let counted = b.read_register(&core, Register::Gpr(30)).unwrap();
            assert_eq!(counted > 0, ["timer", "poll"].contains(&name), "{name}");
            assert_eq!(b.edges(0, 100).edges.len() > 5, name == "pin", "{name}");
            assert!(b.lockstep().iter().all(|l| l.mismatch.is_none()), "{name}");
        }
    }
}

/// Two cores of the MPC5748G share port 0 of the flash controller, the Z4a for its code and the Z4b
/// for its data. Core 0 loops through five lines, and core 1 reads three lines of one set. So both
/// need the array again and again, and the order of their accesses decides how long each takes.
#[test]
fn two_cores_share_a_flash_port() {
    let segment = |address, words: &[u32]| Segment {
        address,
        data: words.iter().flat_map(|w| w.to_be_bytes()).collect(),
        zero_fill: 0,
    };
    let mut first = vec![
        0x707F_E403, // e_lis r3,0xFC03          PFLASH
        0x70A0_0603, // e_li r5,0x603
        0x54A3_0000, // e_stw r5,0(r3)           PFCR1: PFLIM = 1
    ];
    first.extend([0x1D08_0001; 35]); // loop: e_add16i r8,r8,1
    first.push(0x7100_0000); // e_li r8,0
    first.push(0x79FF_FF70); // e_b loop
    let second = [
        0x7080_E100, // e_lis r4,0x0100
        0x50C4_0400, // loop: e_lwz r6,0x400(r4)
        0x50C4_0480, // e_lwz r6,0x480(r4)
        0x50C4_0500, // e_lwz r6,0x500(r4)
        0x79FF_FFF4, // e_b loop
    ];
    let image = Image {
        entry: 0x0100_0000,
        segments: vec![
            // MPC5748GRM Table 57-5: the header starts CPU0 and CPU1.
            segment(
                0x00FA_0000,
                &[0x005A_000A, 0, 0, 0, 0x0100_0000, 0x0100_0200],
            ),
            segment(0x0100_0000, &first),
            segment(0x0100_0200, &second),
            segment(0x0100_0400, &[1; 72]),
        ],
        sha256: [7; 32],
    };
    let config = config(vec![device("dut", "DEVKIT-MPC5748G-rev-D")]);
    let b = compare("shared", &config, &image, &[], ms(2));
    for (core, pc) in [(0, 0x0100_0000..0x0100_00A0), (1, 0x0100_0200..0x0100_0214)] {
        let core = b.describe().cores[core].0.clone();
        let at = b.read_register(&core, Register::Pc).unwrap() as u32;
        assert!(pc.contains(&at), "{at:X}");
        assert!(b.retired(&core).unwrap() > 1000);
    }
}

/// Without skipping, an hour of an idle loop would take an hour or more.
#[test]
fn an_idle_hour_is_short() {
    for mode in [LockstepMode::Off, LockstepMode::On] {
        an_idle_hour(mode);
    }
}
fn an_idle_hour(mode: LockstepMode) {
    let mut config = devkit();
    config.fidelity = Fidelity::Functional;
    config.devices[0].lockstep.mode = mode;
    let mut b = with(config, &small(&memory(0xE806)));
    b.run_until(ms(3_600_000)).unwrap();
    let core = b.describe().cores[0].0.clone();
    // One instruction in each cycle of 16 MHz.
    assert_eq!(b.retired(&core), Ok(3_600 * 16_000_000));
}

/// A loop that counts in memory up or down to a limit, and then starts again. In turn: up to 700;
/// down below 0; in steps of 3 to exactly 0; past the largest signed number; past the largest
/// unsigned number; up to a register, which is the first operand.
///
/// Reference: Req: TIME-004, IMPL-011, plans/20261231_111250_simulation-speed.md
#[test]
fn counts_with_a_limit() {
    // e_lis r4,0x4000; e_stmw r28,0(r4); e_lis r7,0x1000
    // outer: set r5; se_stw r5,0(r4)
    // loop: se_lwz r5,0(r4); e_add16i r5,r5,step; se_stw r5,0(r4); se_lwz r6,0(r4)
    // compare r6; branch to loop; e_add16i r30,r30,1; e_b outer
    let programs: [(&str, &[u32]); 6] = [
        (
            "up",
            &[
                0x7088_E000,
                0x1B84_0900,
                0x70E2_E000,
                0x70A0_0000,
                0xD054_C054,
                0x1CA5_0001,
                0xD054_C064,
                0x7006_9ABC,
                0xE4F9_1FDE,
                0x0001_79FF,
                0xFFE6_4400,
            ],
        ),
        (
            "down",
            &[
                0x7088_E000,
                0x1B84_0900,
                0x70E2_E000,
                0x70A0_01F4,
                0xD054_C054,
                0x1CA5_FFFF,
                0xD054_C064,
                0x7006_9800,
                0xE0F9_1FDE,
                0x0001_79FF,
                0xFFE6_4400,
            ],
        ),
        (
            "equal",
            &[
                0x7088_E000,
                0x1B84_0900,
                0x70E2_E000,
                0x70BF_7C7C,
                0xD054_C054,
                0x1CA5_0003,
                0xD054_C064,
                0x7006_9800,
                0xE2F9_1FDE,
                0x0001_79FF,
                0xFFE6_4400,
            ],
        ),
        (
            "wrap",
            &[
                0x7088_E000,
                0x1B84_0900,
                0x70E2_E000,
                0x70AF_E700,
                0xD054_C054,
                0x1CA5_7000,
                0xD054_C064,
                0x73E6_9FFB,
                0xE5F9_1FDE,
                0x0001_79FF,
                0xFFE6_4400,
            ],
        ),
        (
            "unsigned",
            &[
                0x7088_E000,
                0x1B84_0900,
                0x70E2_E000,
                0x70BF_E780,
                0xD054_C054,
                0x1CA5_4000,
                0xD054_C064,
                0x7006_A864,
                0xE5F9_1FDE,
                0x0001_79FF,
                0xFFE6_4400,
            ],
        ),
        (
            "register",
            &[
                0x7088_E000,
                0x1B84_0900,
                0x70E2_E000,
                0x70A1_E7F0,
                0xD054_C054,
                0x1CA5_0700,
                0xD054_C064,
                0x0D67_E5FA,
                0x1FDE_0001,
                0x79FF_FFE8,
            ],
        ),
    ];
    for (name, words) in programs {
        for fidelity in [Fidelity::Functional, Fidelity::InstructionTimed] {
            let mut config = devkit();
            config.fidelity = fidelity;
            let b = compare(name, &config, &small(words), &[], ms(3));
            let core = b.describe().cores[0].0.clone();
            let rounds = b.read_register(&core, Register::Gpr(30)).unwrap();
            assert!(rounds > 1, "{name}: {rounds} times at the limit");
        }
    }
}

/// Core 0 counts in memory while core 1 leaves that word alone, reads it, writes it, or writes one
/// byte of it. In the last case the loop of core 0 is in SRAM, and core 1 changes its step.
///
/// Reference: Req: TIME-004, IMPL-011, plans/20261231_111250_simulation-speed.md
#[test]
fn another_core_uses_the_counter() {
    let segment = |address, words: &[u32]| Segment {
        address,
        data: words.iter().flat_map(|w| w.to_be_bytes()).collect(),
        zero_fill: 0,
    };
    // e_lis r4,0x4000; e_stmw r28,0(r4); loop: se_lwz; se_addi r5,1; se_stw; se_b loop
    let count: &[u32] = &[0x7088_E000, 0x1B84_0900, 0xC054_2005, 0xD054_E8FD];
    // e_lis r4,0x4000; e_stmw r28,0(r4); e_add16i r6,r4,0x200; se_mtctr r6; se_bctr
    let to_ram: &[u32] = &[0x7088_E000, 0x1B84_0900, 0x1CC4_0200, 0x00B6_0006];
    // e_lwz r5,0(r4); e_add16i r5,r5,1; e_stw r5,0(r4); e_b back
    let in_ram = [0x50A4_0000, 0x1CA5_0001, 0x54A4_0000, 0x79FF_FFF4];
    // Each waits for core 0 to set the ECC bits first.
    let cases: [(&str, &[u32], &[u32]); 5] = [
        (
            "own",
            count,
            &[
                0x7088_E000,
                0x1B84_0940,
                0x70C0_0064,
                0x2406_2A06,
                0xE2FE_50A4,
                0x0040_1CA5,
                0x0003_54A4,
                0x0040_79FF,
                0xFFF4_4400,
            ],
        ),
        (
            "read",
            count,
            &[
                0x7088_E000,
                0x1B84_0940,
                0x70C0_0064,
                0x2406_2A06,
                0xE2FE_50A4,
                0x0000_1CA5,
                0x0003_54A4,
                0x0040_79FF,
                0xFFF4_4400,
            ],
        ),
        (
            "write",
            count,
            &[
                0x7088_E000,
                0x1B84_0940,
                0x70C0_0064,
                0x2406_2A06,
                0xE2FE_70C0,
                0x01F4_2406,
                0x2A06_E2FE,
                0x54C4_0000,
                0x79FF_FFF2,
            ],
        ),
        (
            "byte",
            count,
            &[
                0x7088_E000,
                0x1B84_0940,
                0x70C0_0064,
                0x2406_2A06,
                0xE2FE_70C0,
                0x0384_2406,
                0x2A06_E2FE,
                0x34C4_0002,
                0x79FF_FFF2,
            ],
        ),
        (
            "patch",
            to_ram,
            &[
                0x7088_E000,
                0x1B84_0940,
                0x70C0_0064,
                0x2406_2A06,
                0xE2FE_70C0,
                0x02BC_2406,
                0x2A06_E2FE,
                0x50E4_0204,
                0x18E7_E006,
                0x54E4_0204,
                0x79FF_FFEA,
            ],
        ),
    ];
    for (name, first, second) in cases {
        for fidelity in [Fidelity::Functional, Fidelity::InstructionTimed] {
            let image = Image {
                entry: 0x0100_0000,
                segments: vec![
                    segment(
                        0x00FA_0000,
                        &[0x005A_000A, 0, 0, 0, 0x0100_0000, 0x0100_0200],
                    ),
                    segment(0x0100_0000, first),
                    segment(0x0100_0200, second),
                    segment(0x4000_0200, &in_ram),
                ],
                sha256: [7; 32],
            };
            let mut config = config(vec![device("dut", "DEVKIT-MPC5748G-rev-D")]);
            config.fidelity = fidelity;
            let b = compare(name, &config, &image, &[], ms(2));
            let core = |n: usize| b.describe().cores[n].0.clone();
            let at = |n| b.read_register(&core(n), Register::Pc).unwrap() as u32;
            let start = if name == "patch" {
                0x4000_0200
            } else {
                0x0100_0000
            };
            assert!(
                (start..start + 0x40).contains(&at(0)),
                "{name}: {:X}",
                at(0)
            );
            assert!(
                (0x0100_0200..0x0100_0240).contains(&at(1)),
                "{name}: {:X}",
                at(1)
            );
        }
    }
}

/// The counter wraps many times. The program has two instructions before its loop of four.
#[test]
fn an_hour_of_counting_is_short() {
    let mut config = devkit();
    config.fidelity = Fidelity::Functional;
    let mut b = with(
        config,
        &small(&[0x7088_E000, 0x1B84_0900, 0xC054_2005, 0xD054_E8FD]),
    );
    b.run_until(ms(3_600_000)).unwrap();
    let core = b.describe().cores[0].0.clone();
    let retired: u64 = 3_600 * 16_000_000;
    assert_eq!(b.retired(&core), Ok(retired));
    // The third instruction of a round stores.
    let count = b.read_memory(&core, 0x4000_0000, 4).unwrap();
    let count = u32::from_be_bytes(count.try_into().unwrap());
    assert_eq!(count, ((retired - 2 + 1) / 4) as u32);
}

#[test]
fn every_tracked_program() {
    for path in elf_files() {
        on_the_devkit(&path);
    }
}

/// Programs that tools/firmware/build.sh builds. The FreeRTOS one spends its time in an idle loop.
#[test]
fn built_programs() {
    for name in [
        "HeartBeatCAN",
        "Hello_World",
        "Hello_World_FreeRTOS",
        "Hello_World_PLL_Interrupt",
        "RGB_LED_Blink",
        "pwm-adc-loop",
        "pwm-fault-clearing",
    ] {
        if let Some(path) = built(&format!("elf/{name}.elf")) {
            on_the_devkit(&path);
        }
    }
}

/// Purpose: No program makes the cores differ, and skipping changes nothing, not even with a hidden
/// fault.
/// Constraints: Several threads and a shorter time, because each instruction runs twice.
/// Verifies MCU-034, TIME-024.
#[test]
fn programs_in_lockstep() {
    let names = ["Hello_World_FreeRTOS", "HeartBeatCAN", "pwm-adc-loop"];
    let others = names.iter().filter_map(|n| built(&format!("elf/{n}.elf")));
    let all: Vec<PathBuf> = elf_files().into_iter().chain(others).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                while let Some(path) = {
                    let n = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    all.get(n)
                } {
                    in_lockstep(path);
                }
            });
        }
    });
}
fn in_lockstep(path: &Path) {
    let name = path.file_name().unwrap().to_string_lossy().into_owned();
    let image = program(path);
    for (fidelity, faulty) in [
        (Fidelity::Functional, false),
        (Fidelity::InstructionTimed, false),
        (Fidelity::Functional, true),
    ] {
        let mut config = devkit();
        config.fidelity = fidelity;
        config.devices[0].lockstep.mode = LockstepMode::On;
        let fault = FaultSpec::Core {
            device: "dut".into(),
            fault: CoreFault {
                side: CoreSide::Checker,
                target: "r2".parse().unwrap(),
                mask: 1,
                mode: CoreFaultMode::Flip,
                after: None,
            },
        };
        let b = compare_with(&name, &config, &image, &["LED_RED"], ms(15), &|b| {
            if faulty {
                b.fault("f", Some(fault.clone()), Some(ms(5))).unwrap();
            }
        });
        let state = &b.lockstep()[0];
        assert!(faulty || state.mismatch.is_none(), "{name}: {state:?}");
    }
}

fn on_the_devkit(path: &Path) {
    let name = path.file_name().unwrap().to_string_lossy().into_owned();
    let pins = ["LED_RED", "LED_GREEN", "LED_BLUE", "PD9"];
    compare(&name, &devkit(), &program(path), &pins, ms(100));
}

#[test]
fn programs_with_three_cores() {
    let config = config(vec![device("dut", "DEVKIT-MPC5748G-rev-D")]);
    for name in [
        "hello",
        "hello_pll",
        "sema4",
        "bctu_pit_adc",
        "emios",
        "adc",
    ] {
        if let Some(path) = built(&format!("mpc5748g/{name}.elf")) {
            let pins = ["DS4", "DS6", "DS8", "DS11"];
            // Beyond the first watchdog reset of hello.
            compare(name, &config, &program(&path), &pins, ms(23));
        }
    }
}

fn built(name: &str) -> Option<PathBuf> {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/firmware");
    let path = Path::new(root).join(name);
    if !path.exists() {
        not_run(&format!("{} was not built", path.display()));
        return None;
    }
    Some(path)
}

/// A breakpoint or watchpoint in the loop stops at the same instruction and time.
#[test]
fn breakpoints_in_an_idle_loop() {
    // The call, and the word that `same` stores.
    for (kind, address) in [
        (BreakKind::Execute, 0x0100_001C),
        (BreakKind::Write, 0x4000_0100),
        (BreakKind::Read, 0x4000_0108),
    ] {
        let stops = [false, true].map(|skip| {
            let mut b = with(devkit(), &small(&memory(0xE806)));
            b.skip_idle(skip);
            b.run_until(ms(1)).unwrap();
            let core = b.describe().cores[0].0.clone();
            b.set_breakpoint(&core, kind, address, 4).unwrap();
            [2, 3].map(|t| (b.run_until(ms(t)), b.now(), b.retired(&core)))
        });
        assert_eq!(stops[0], stops[1]);
        for (stop, ..) in &stops[0] {
            let stop = stop.as_ref().unwrap();
            let execute = matches!(stop, StopReason::Breakpoint { .. });
            let access = matches!(stop, StopReason::Watchpoint { .. });
            assert!(
                if kind == BreakKind::Execute {
                    execute
                } else {
                    access
                },
                "{stop:?}"
            );
        }
    }
}
