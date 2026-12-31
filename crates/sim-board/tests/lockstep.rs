//! The checker core of the MPC5744P behind core 0, and faults in either of them.
//!
//! Sources: MPC5744PRM Rev. 6, 7.2, 7.11.1.2 and 11.3; Addendum Rev. 2, Table 2-22
//! Reference: Req: MCU-034, MCU-035, SAFE-012, TIME-024, plans/20261231_155226_lockstep-and-fault-injection.md
mod support;
use sim_board::Bench;
use sim_kernel::SimTime;
use sim_mcu::control::*;
use support::*;

const FCCU: u32 = 0xFBF5_8000;
const RCCU_STAT: u32 = 0xFFC0_C004;
const SSCM_UOPS: u32 = 0xFFFF_8020;

fn us(n: u64) -> SimTime {
    SimTime(n * 1_000_000)
}
fn core() -> CoreRef {
    CoreRef {
        device: "dut".into(),
        core: 0,
    }
}
fn with(mode: LockstepMode, delay: u32, fidelity: Fidelity) -> SimConfig {
    let mut c = devkit();
    c.fidelity = fidelity;
    c.devices[0].lockstep = Lockstep { mode, delay };
    c
}
fn on() -> SimConfig {
    with(LockstepMode::On, 2, Fidelity::InstructionTimed)
}
fn program_of(words: &[u32]) -> Image {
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
fn started(config: SimConfig, words: &[u32]) -> Bench {
    let mut b = Bench::new(config).unwrap();
    b.load("dut", &program_of(words), BootMode::Entry).unwrap();
    b
}
fn word(b: &Bench, address: u32) -> u32 {
    let bytes = b.read_memory(&core(), address, 4).unwrap();
    u32::from_be_bytes(bytes.try_into().unwrap())
}

/// Counts in r4, and stores the count to `base` each round. r7 is never used.
/// The words are those of `count` in `idle.rs`, with other registers.
fn counter(base_high: u32) -> [u32; 7] {
    [
        0x7060_E000 | (base_high & 0x7FF) | (base_high & 0xF800) << 5, // e_lis r3,base
        0x1BC3_0900, // e_stmw r30,0(r3)   sets the ECC bits
        0x7080_0000, // e_li r4,0
        0x5483_0000, // loop: e_stw r4,0(r3)
        0x50A3_0000, // e_lwz r5,0(r3)
        0x1C84_0001, // e_add16i r4,r4,1
        0x79FF_FFF4, // e_b loop
    ]
}
fn fault(side: CoreSide, target: &str, mask: u64) -> CoreFault {
    CoreFault {
        side,
        target: target.parse().unwrap(),
        mask,
        mode: CoreFaultMode::Flip,
        after: None,
    }
}
fn inject(b: &mut Bench, name: &str, fault: CoreFault, at: Option<SimTime>) {
    let device = "dut".into();
    b.fault(name, Some(FaultSpec::Core { device, fault }), at)
        .unwrap();
}
fn outcome(b: &Bench, name: &str) -> CoreFaultOutcome {
    let all = b.core_faults();
    all.into_iter().find(|f| f.name == name).unwrap().outcome
}
fn mismatch(b: &Bench) -> Option<Mismatch> {
    b.lockstep()[0].mismatch.clone()
}

/// Verifies MCU-034, MCU-035. A core without a fault never differs, and the registers of the chip
/// tell what the checker does.
#[test]
fn the_registers_show_the_checker() {
    use LockstepMode::*;
    for (mode, status, options, faults) in [(On, 1 << 31, 1 << 29, 0), (Disabled, 0, 0, 1 << 13)] {
        let mut b = started(with(mode, 2, Fidelity::Functional), &counter(0x4000));
        b.run_until(us(100)).unwrap();
        assert_eq!(word(&b, RCCU_STAT), status);
        assert_eq!(word(&b, SSCM_UOPS), options);
        assert_eq!(word(&b, FCCU + 0x84), faults, "NCF[45]");
        assert_eq!(mismatch(&b), None);
    }
    let b = started(devkit(), &counter(0x4000));
    assert!(b.read_memory(&core(), RCCU_STAT, 4).is_err());
    assert!(b.lockstep().is_empty());
}

/// Verifies MCU-034, MCU-035, SAFE-012. A flipped bit is seen when it reaches the bus, after the
/// delay, and the data memory has its own fault.
#[test]
fn a_flipped_bit_reaches_the_fccu() {
    for (base, ncf) in [(0x4000, 11), (0x5080, 12)] {
        for side in [CoreSide::Main, CoreSide::Checker] {
            for (target, mask) in [("r4", 8), ("address", 0x10), ("write_data", 1), ("pc", 4)] {
                let name = format!("{side:?} {target} 0x{base:X}");
                let mut b = started(on(), &counter(base));
                b.run_until(us(50)).unwrap();
                inject(&mut b, "f", fault(side, target, mask), None);
                b.run_until(us(60)).unwrap();
                let CoreFaultOutcome::Detected {
                    instructions, time, ..
                } = outcome(&b, "f")
                else {
                    panic!("{name}: {:?}", outcome(&b, "f"));
                };
                assert!(instructions <= 4 && time > us(50), "{name}");
                let expected = if target == "pc" { 11 } else { ncf };
                assert_eq!(mismatch(&b).unwrap().fault, expected, "{name}");
                // A wrong address of core 0 also meets RAM without contents.
                assert!(word(&b, FCCU + 0x80) >> expected & 1 == 1, "{name}");
            }
        }
    }
}

/// Verifies SAFE-012. The answer of the bus is not compared, but what the core does with it is.
#[test]
fn outcomes_of_faults_that_nobody_sees() {
    let mut b = started(on(), &counter(0x4000));
    b.run_until(us(50)).unwrap();
    inject(&mut b, "hidden", fault(CoreSide::Checker, "r7", 1), None);
    // The next round reads r5 again.
    inject(
        &mut b,
        "waiting",
        CoreFault {
            after: Some(1 << 40),
            ..fault(CoreSide::Main, "r7", 1)
        },
        None,
    );
    b.run_until(us(60)).unwrap();
    assert_eq!(outcome(&b, "hidden"), CoreFaultOutcome::Hidden);
    assert_eq!(outcome(&b, "waiting"), CoreFaultOutcome::Waiting);
    assert_eq!(mismatch(&b), None);

    let mut b = started(on(), &counter(0x4000));
    b.run_until(us(50)).unwrap();
    inject(&mut b, "gone", fault(CoreSide::Main, "read_data", 1), None);
    b.run_until(us(60)).unwrap();
    assert_eq!(outcome(&b, "gone"), CoreFaultOutcome::NoEffect);
    // It is gone, so the next fault is found alone.
    inject(&mut b, "next", fault(CoreSide::Main, "r4", 1), None);
    b.run_until(us(70)).unwrap();
    assert_eq!(outcome(&b, "gone"), CoreFaultOutcome::NoEffect);
    assert!(matches!(
        outcome(&b, "next"),
        CoreFaultOutcome::Detected { .. }
    ));

    // Without a checker the main core still can fail.
    let mut b = started(devkit(), &counter(0x4000));
    b.run_until(us(50)).unwrap();
    inject(&mut b, "alone", fault(CoreSide::Main, "r4", 1 << 31), None);
    b.run_until(us(60)).unwrap();
    assert_eq!(outcome(&b, "alone"), CoreFaultOutcome::NotCompared);
    assert!(word(&b, 0x4000_0000) >> 31 == 1);
}

/// Verifies SAFE-012. A fault that sticks outlives a reset, and one that is cleared does not.
#[test]
fn a_reset_brings_the_cores_together_again() {
    let mut b = started(on(), &counter(0x4000));
    let stuck = CoreFault {
        mode: CoreFaultMode::StuckHigh,
        ..fault(CoreSide::Checker, "r4", 1 << 20)
    };
    inject(&mut b, "stuck", stuck, Some(us(50)));
    b.run_until(us(60)).unwrap();
    assert!(mismatch(&b).is_some());
    b.reset(None).unwrap();
    assert_eq!(mismatch(&b), None);
    b.run_until(us(120)).unwrap();
    assert!(mismatch(&b).is_some());
    b.fault("stuck", None, None).unwrap();
    b.reset(None).unwrap();
    b.run_until(us(180)).unwrap();
    assert_eq!(mismatch(&b), None);
    assert!(matches!(
        outcome(&b, "stuck"),
        CoreFaultOutcome::Detected { .. }
    ));
}

/// Verifies SAFE-012, MCU-034. A debugger writes both cores, stops core 0 and steps it, and none of
/// that is a difference.
#[test]
fn a_debugger_is_no_fault() {
    for delay in [0, 2, 100] {
        let config = with(LockstepMode::On, delay, Fidelity::InstructionTimed);
        let mut b = started(config, &counter(0x4000));
        b.run_until(us(50)).unwrap();
        let all = [
            (Register::Gpr(4), 1000),
            (Register::Ctr, 5),
            (Register::Pc, 0x0100_000C),
        ];
        for (register, value) in all {
            b.write_register(&core(), register, value).unwrap();
        }
        b.set_breakpoint(&core(), BreakKind::Execute, 0x0100_0010, 4)
            .unwrap();
        for _ in 0..5 {
            let stop = b.run_until(us(70)).unwrap();
            assert!(matches!(stop, StopReason::Breakpoint { .. }), "{stop:?}");
            b.write_register(&core(), Register::Gpr(7), 9).unwrap();
            for _ in 0..3 {
                b.step(&core()).unwrap();
            }
        }
        b.clear_breakpoint(&core(), BreakKind::Execute, 0x0100_0010)
            .unwrap();
        b.run_until(us(70)).unwrap();
        assert_eq!(mismatch(&b), None);
        assert!(word(&b, 0x4000_0000) > 1000);
    }
}

/// Verifies SAFE-012. A fault that can change nothing is refused.
#[test]
fn faults_are_checked() {
    let refused = |config: SimConfig, f: CoreFault| {
        let mut b = started(config, &counter(0x4000));
        let device = "dut".into();
        let r = b.fault("f", Some(FaultSpec::Core { device, fault: f }), None);
        r.unwrap_err().to_string()
    };
    let main = |target, mask| fault(CoreSide::Main, target, mask);
    assert!(refused(on(), main("r3", 0)).contains("mask"));
    assert!(refused(on(), main("pc", 1)).contains("mask"));
    assert!(refused(on(), main("spr1023", 1)).contains("spr1023"));
    let checker = fault(CoreSide::Checker, "r3", 1);
    assert!(refused(devkit(), checker).contains("Turn lockstep on"));
    assert!("r32".parse::<CoreTarget>().is_err());

    let mut other = config(vec![device("dut", "DEVKIT-MPC5748G-rev-D")]);
    other.devices[0].lockstep.mode = LockstepMode::On;
    assert!(
        Bench::new(other)
            .err()
            .unwrap()
            .to_string()
            .contains("no lockstep")
    );
    let long = with(LockstepMode::On, 1001, Fidelity::Functional);
    assert!(
        Bench::new(long)
            .err()
            .unwrap()
            .to_string()
            .contains("0 to 1000")
    );
}

/// Verifies MCU-034, SAFE-012, SNAP-001. A run goes on from a snapshot as if nothing had happened,
/// with steps under way to the checker and with faults that wait, stick and are found.
#[test]
fn a_snapshot_keeps_the_checker() {
    let config = with(LockstepMode::On, 100, Fidelity::InstructionTimed);
    let begin = || {
        let mut b = started(config.clone(), &counter(0x4000));
        let stuck = CoreFault {
            mode: CoreFaultMode::StuckHigh,
            ..fault(CoreSide::Main, "r9", 1)
        };
        let late = CoreFault {
            after: Some(1000),
            ..fault(CoreSide::Checker, "r4", 1)
        };
        inject(&mut b, "stuck", stuck, Some(us(20)));
        inject(&mut b, "late", late, Some(us(30)));
        b
    };
    let mut whole = begin();
    whole.run_until(us(500)).unwrap();
    assert!(matches!(
        outcome(&whole, "late"),
        CoreFaultOutcome::Detected { .. }
    ));
    let end = whole.snapshot().unwrap();
    for at in [1, 25, 40, 400] {
        let mut b = begin();
        b.run_until(SimTime(us(at).0 + 12_345)).unwrap();
        let state = b.snapshot().unwrap();
        let mut other = Bench::new(config.clone()).unwrap();
        other.restore(&state).unwrap();
        other.run_until(us(500)).unwrap();
        assert!(other.snapshot().unwrap() == end, "from {at} us");
    }
}

/// Verifies DBG-006, SAFE-012. GDB puts faults into the cores of a strict run, which stays evidence.
#[test]
fn a_debugger_injects_faults() {
    let mut config = on();
    config.strict = true;
    let mut b = started(config, &counter(0x4000));
    b.run_until(us(50)).unwrap();
    let mut stub = e200_debug::gdb::GdbStub::new(&b, "dut").unwrap();
    let mut monitor = |b: &mut Bench, line: &str| {
        let hex: String = line.bytes().map(|c| format!("{c:02x}")).collect();
        let body = format!("qRcmd,{hex}");
        let sum = body.bytes().fold(0u8, u8::wrapping_add);
        let mut out = stub.receive(b, format!("${body}#{sum:02x}").as_bytes());
        out.extend(stub.poll(b));
        let text = String::from_utf8_lossy(&out).into_owned();
        let packets = text.split('$').filter_map(|p| p.strip_prefix('O'));
        let digits = packets
            .filter_map(|p| p.split('#').next())
            .collect::<String>();
        let bytes = digits.as_bytes().as_chunks::<2>().0;
        let byte = |p: &[u8]| u8::from_str_radix(std::str::from_utf8(p).ok()?, 16).ok();
        String::from_utf8(bytes.iter().filter_map(|p| byte(p)).collect()).unwrap()
    };
    assert!(monitor(&mut b, "lockstep").contains("in lockstep, 2 cycles behind"));
    for (line, text) in [
        ("inject other r3 1", "only main and checker"),
        ("inject main r3", "monitor inject CORE"),
        ("inject main r99 1", "no fault target"),
        ("inject main r3 x", "no mask"),
        ("inject main r3 1 up", "the mode is"),
        ("inject main r3 0", "mask"),
    ] {
        let answer = monitor(&mut b, line);
        assert!(answer.contains(text), "{line}: {answer}");
    }
    let injected = monitor(&mut b, "inject checker r4 0x10 stuck_high");
    assert!(injected.contains("injected as 'gdb 1'"), "{injected}");
    b.run_until(us(60)).unwrap();
    let state = monitor(&mut b, "lockstep");
    assert!(
        state.contains("out of lockstep") && state.contains("NCF[11]"),
        "{state}"
    );
    assert!(
        state.contains("r4 of the checker") && state.contains("detected"),
        "{state}"
    );
    assert!(b.qualifying());
    monitor(&mut b, "inject clear");
    b.reset(None).unwrap();
    b.run_until(us(120)).unwrap();
    assert_eq!(mismatch(&b), None);
}

/// Verifies MCU-034. The delay counts cycles of the core clock, so it is longer with a slow clock.
#[test]
fn the_delay_is_in_core_cycles() {
    let found = |delay| {
        let config = with(LockstepMode::On, delay, Fidelity::InstructionTimed);
        let mut b = started(config, &counter(0x4000));
        b.run_until(us(50)).unwrap();
        inject(&mut b, "f", fault(CoreSide::Main, "write_data", 1), None);
        b.run_until(us(70)).unwrap();
        mismatch(&b).unwrap().time.0
    };
    // The IRCOSC of 16 MHz clocks the core after a reset.
    assert_eq!(found(100) - found(2), 98 * 62_500);
    assert_eq!(found(2) - found(0), 2 * 62_500);
}

/// Verifies SAFE-012. A register that a program stores shows its fault, and so does a value from the
/// bus. The loop is: read the register to r6, store r6.
#[test]
fn a_fault_in_each_register_can_be_detected() {
    let mfspr = |n: u32| 0x7CC0_02A6 | (n & 31) << 16 | n >> 5 << 11;
    for (target, mask, read) in [
        ("lr", 4, mfspr(8)),
        ("ctr", 1, mfspr(9)),
        ("xer", 1 << 31, mfspr(1)),
        ("spefscr", 1, mfspr(512)),
        ("spr272", 1, mfspr(272)),
        ("cr", 1, 0x7CC0_0026),        // mfcr r6
        ("msr", 0x200, 0x7CC0_00A6),   // mfmsr r6, the bit is DE
        ("read_data", 1, 0x50C3_0008), // e_lwz r6,8(r3)
        ("r31", 1, 0x7FE6_FB78),       // mr r6,r31
    ] {
        for side in [CoreSide::Main, CoreSide::Checker] {
            let mut words = counter(0x4000);
            words[1] = 0x1B03_0900; // e_stmw r24,0(r3)
            words[4] = read;
            words[5] = 0x54C3_0000; // e_stw r6,0(r3)
            let mut b = started(on(), &words);
            b.run_until(us(50)).unwrap();
            assert_eq!(mismatch(&b), None, "{target}");
            inject(&mut b, "f", fault(side, target, mask), None);
            b.run_until(us(60)).unwrap();
            let found = outcome(&b, "f");
            let detected = matches!(found, CoreFaultOutcome::Detected { .. });
            assert!(detected, "{side:?} {target}: {found:?}");
        }
    }
}
