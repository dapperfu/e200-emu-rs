//! The bench with small programs. Their words come from powerpc-eabivle-as 4.9.
mod support;
use sim_board::{Bench, board};
use sim_kernel::SimTime;
use sim_mcu::control::*;
use sim_nets::{Drive, Logic};
use support::*;

const FLASH: u32 = 0x0100_0000;
const US: u64 = 1_000_000;

fn us(n: u64) -> SimTime {
    SimTime(n * US)
}

/// Copies switch SW1 (PF12) to the red LED (PC11).
const ECHO: [u32; 8] = [
    0x707F_E7FC, // e_lis r3,0xFFFC          SIUL2
    0x7080_E200, // e_lis r4,0x0200          OBE
    0x5483_02EC, // e_stw r4,0x2EC(r3)       MSCR43 = PC11
    0x70A0_E008, // e_lis r5,0x0008          IBE
    0x54A3_03B0, // e_stw r5,0x3B0(r3)       MSCR92 = PF12
    0x30C3_155C, // loop: e_lbz r6,0x155C(r3)  GPDI92
    0x34C3_132B, // e_stb r6,0x132B(r3)      GPDO43
    0xE8FC_4400, // se_b loop; se_nop
];

/// A software interrupt, whose handler makes a pulse on PC11. Entry at 0x100. The handler of
/// vector 5 is at 0x14 in hardware vector mode and at 0x40 in software vector mode.
fn interrupts(hardware: bool) -> Vec<Segment> {
    vec![
        // e_b handler
        code(0x14, &[0x7800_0030]),
        code(
            0x40,
            &[
                0x53E7_0020, // e_lwz r31,0x20(r7)     IACKR0
                0x4816_34C3, // handler: se_li r6,1; e_stb r6,0x132B(r3)   GPDO43 = 1
                0x132B_34C7, // e_stb r6,0x45(r7)      SSCIR5: clear
                0x0045_4806, // se_li r6,0
                0x54C7_0030, // e_stw r6,0x30(r7)      EOIR0
                0x34C3_132B, // e_stb r6,0x132B(r3)    GPDO43 = 0
                0x0008_4400, // se_rfi; se_nop
            ],
        ),
        code(
            0x100,
            &[
                0x707F_E7FC,                       // e_lis r3,0xFFFC        SIUL2
                0x70FF_E404,                       // e_lis r7,0xFC04        INTC
                0x7080_E200,                       // e_lis r4,0x0200
                0x5483_02EC,                       // e_stw r4,0x2EC(r3)     PC11 is an output
                0x70A0_E100,                       // e_lis r5,0x0100
                0x7CBF_0BA6,                       // mtivpr r5
                0x7100_0000 | u32::from(hardware), // e_li r8,HVEN0
                0x5507_0000,                       // e_stw r8,0(r7)         BCR
                0x70A0_E000,                       // e_lis r5,0
                0x70B0_C001, // e_or2i r5,0x8001       to processor 0, priority 1
                0x5CA7_006A, // e_sth r5,0x6A(r7)      PSR5
                0x4806_54C7, // se_li r6,0; e_stw r6,0x10(r7)   CPR0
                0x0010_7C00, // wrteei 1
                0x8146_4826, // se_li r6,2
                0x34C7_0045, // e_stb r6,0x45(r7)      SSCIR5: set
                0x200E_E8FF, // loop: se_addi r30,1; se_b loop
            ],
        ),
    ]
}

/// Counts r3 to 3, waits, and would count on.
const WAIT: [u32; 3] = [
    0x4813_2003, // se_li r3,1; se_addi r3,1
    0x2003_7C00, // se_addi r3,1; wait
    0x007C_2003, // se_addi r3,1
];

fn code(offset: u32, words: &[u32]) -> Segment {
    Segment {
        address: FLASH + offset,
        data: words.iter().flat_map(|w| w.to_be_bytes()).collect(),
        zero_fill: 0,
    }
}
fn image(entry: u32, segments: Vec<Segment>) -> Image {
    Image {
        entry: FLASH + entry,
        segments,
        sha256: [7; 32],
    }
}
fn echo() -> Image {
    image(0, vec![code(0, &ECHO)])
}
fn start(config: SimConfig, image: &Image) -> Bench {
    let mut b = Bench::new(config).unwrap();
    b.load("dut", image, BootMode::Entry).unwrap();
    b
}
fn core() -> CoreRef {
    CoreRef {
        device: "dut".into(),
        core: 0,
    }
}
fn run(b: &mut Bench, t: SimTime) {
    assert_eq!(b.run_until(t), Ok(StopReason::TimeReached));
    assert_eq!(b.state(), SimState::Paused);
}
fn logic(b: &Bench, name: &str) -> Logic {
    b.observe(name).unwrap().logic
}
fn press(b: &mut Bench, at: u64) {
    b.drive("finger", "dut.SW1", Drive::strong(true), Some(us(at)))
        .unwrap();
}

/// Verifies CFG-001.
#[test]
fn board_names_never_choose_a_revision() {
    assert_eq!(board("devkit-MPC5744p-REV-e1").unwrap().file.revision, "E1");
    assert_eq!(board("DEVKIT-MPC5744P").unwrap().file.revision, "E1");
    assert_eq!(board("DEVKIT-MPC5748G-rev-D").unwrap().file.revision, "D");
    let e = board("DEVKIT-MPC5748G").unwrap_err().to_string();
    assert!(e.contains("revisions B and D"), "{e}");
    assert!(board("DEVKIT-MPC5744P Rev E1").is_err());
    let b = Bench::new(config(vec![device("dut", "devkit-mpc5744p")])).unwrap();
    let resolved = b.config().devices[0].board.as_deref();
    assert_eq!(resolved, Some("DEVKIT-MPC5744P-rev-E1"));
}

/// Reference: Req: FW-004, plans/20261230_215228_e200-sim-parallel-build.md
/// Verifies MCU-007.
#[test]
fn boot_header_search() {
    // MPC5744PRM Rev. 6: 0x5A and the VLE bit, then the start address.
    let device = sim_mcu::definition::mpc5744p().unwrap();
    let boot = &device.silicon.boot;
    let vector = &boot.vector[0];
    let at = boot.locations[2];
    let mut words = vec![0u8; 0x40];
    let header = boot.value | boot.vle_mask.unwrap() | vector.enable_mask.unwrap_or(0);
    words[..4].copy_from_slice(&header.to_be_bytes());
    let o = vector.offset as usize;
    words[o..o + 4].copy_from_slice(&FLASH.to_be_bytes());
    let mut with = echo();
    with.entry = 0;
    with.segments.push(Segment {
        address: at,
        data: words,
        zero_fill: 0,
    });
    let mut b = Bench::new(devkit()).unwrap();
    let e = b.load("dut", &echo(), BootMode::BootHeader).unwrap_err();
    assert!(e.to_string().contains("no boot header"), "{e}");
    assert_eq!(
        b.state(),
        SimState::Unconfigured,
        "a failed load changes nothing"
    );
    b.load("dut", &with, BootMode::BootHeader).unwrap();
    press(&mut b, 100);
    run(&mut b, us(200));
    assert_eq!(logic(&b, "dut.LED_RED"), Logic::High);
}

/// Reference: Req: PAD-018, BOARD-006, TIME-010, plans/20261230_215228_e200-sim-parallel-build.md
/// Verifies API-001, ARCH-006, BOARD-009, MEM-008, TIME-006.
#[test]
fn switch_to_led_and_contention() {
    let mut b = start(devkit(), &echo());
    b.capture(&["dut.LED_RED".into(), "dut.SW1".into()])
        .unwrap();
    // The pull-down of the board holds the switch net.
    assert_eq!(logic(&b, "dut.SW1"), Logic::Low);
    press(&mut b, 100);
    b.drive("finger", "dut.SW1", Drive::Released, Some(us(300)))
        .unwrap();
    run(&mut b, us(100));
    assert_eq!(
        logic(&b, "dut.SW1"),
        Logic::High,
        "an event at the end is included"
    );
    assert_eq!(logic(&b, "dut.LED_RED"), Logic::Low);
    run(&mut b, us(200));
    assert_eq!(logic(&b, "dut.LED_RED"), Logic::High);
    b.drive("short", "dut.LED_RED", Drive::strong(false), None)
        .unwrap();
    let seen = b.observe("dut.LED_RED").unwrap();
    assert!(seen.contention && seen.logic == Logic::Unknown);
    assert_eq!(seen.pad_drive, Some(Drive::strong(true)));
    b.drive("short", "dut.LED_RED", Drive::Released, None)
        .unwrap();
    run(&mut b, us(400));
    assert_eq!(logic(&b, "dut.SW1"), Logic::Low);
    assert_eq!(logic(&b, "dut.LED_RED"), Logic::Low);
    let batch = b.edges(0, 100);
    let led: Vec<_> = batch.edges.iter().filter(|e| e.channel == 0).collect();
    // Output enabled, pressed, contention, no contention, released.
    let levels: Vec<Logic> = led.iter().map(|e| e.logic).collect();
    use Logic::{High, Low, Unknown};
    assert_eq!(levels, [Low, High, Unknown, High, Low]);
    // RWSC is 6 after a reset and nothing is buffered, so a read of the array has 7 wait states.
    // On the Z4 the load, at 0x14, takes 2 + 7 clocks, the store 2 + 7 and the taken branch 3 (MPC5744P RM
    // Rev. 6, 15.4), because the store fetched the doubleword of the branch. The switch can
    // change just after a load. The next load begins a round of 21 clocks later, and its store 9
    // clocks after that. The core runs at 16 MHz.
    let clock = US / 16;
    let delay = led[1].time.0 - 100 * US;
    assert!(
        delay > 0 && delay <= (21 + 9) * clock,
        "the program copies the level: {delay} ps"
    );
}

/// Reference: Req: PAD-018, plans/20261230_215228_e200-sim-parallel-build.md
/// Verifies BOARD-009.
#[test]
fn nets_links_and_faults() {
    let mut b = start(devkit(), &echo());
    // The LED output drives the switch of its own program through a wire.
    b.connect("wire", &["dut.LED_RED".into(), "dut.SW1".into()])
        .unwrap();
    press(&mut b, 100);
    b.drive("finger", "dut.SW1", Drive::Released, Some(us(200)))
        .unwrap();
    run(&mut b, us(50));
    assert_eq!(logic(&b, "net:wire"), Logic::Low);
    b.disconnect("dut.SW1").unwrap();
    run(&mut b, us(150));
    assert_eq!(logic(&b, "net:wire"), Logic::High);
    b.fault(
        "broken pin",
        Some(FaultSpec::StuckLow {
            endpoint: "dut.LED_RED".into(),
        }),
        Some(us(160)),
    )
    .unwrap();
    run(&mut b, us(170));
    assert_eq!(logic(&b, "dut.LED_RED"), Logic::Low);
    b.fault("broken pin", None, None).unwrap();
    assert_eq!(logic(&b, "dut.LED_RED"), Logic::High);
    assert!(b.connect("x", &["dut.NOPE".into()]).is_err());
    assert!(b.drive("s", "dut.J1-1", Drive::strong(true), None).is_ok());
}

/// Reference: Req: MCU-012, plans/20261230_215228_e200-sim-parallel-build.md
#[test]
fn software_interrupt_in_both_vector_modes() {
    for hardware in [false, true] {
        let mut b = start(devkit(), &image(0x100, interrupts(hardware)));
        b.capture(&["dut.LED_RED".into()]).unwrap();
        run(&mut b, us(50));
        let edges = b.edges(0, 10).edges;
        let levels: Vec<Logic> = edges.iter().map(|e| e.logic).collect();
        assert_eq!(levels, [Logic::Low, Logic::High, Logic::Low], "{hardware}");
        let iack = b.read_register(&core(), Register::Gpr(31)).unwrap();
        // Software mode reads vector 5, times 4, from IACKR0.
        assert_eq!(iack, if hardware { 0 } else { 5 * 4 });
        let count = b.read_register(&core(), Register::Gpr(30)).unwrap();
        assert!(count > 10, "the program goes on after the interrupt");
    }
}

/// Reference: Req: SNAP-001, SNAP-005, SNAP-006, SNAP-007, TIME-011, plans/20261230_215228_e200-sim-parallel-build.md
/// Verifies API-001, ARCH-004, ARCH-010, DATA-009, MODE-004, SNAP-002, SNAP-003, SNAP-004.
#[test]
fn snapshot_continues_and_slices_change_nothing() {
    let mut whole = start(devkit(), &echo());
    let prepare = |b: &mut Bench| {
        b.capture(&["dut.LED_RED".into()]).unwrap();
        for k in 0..20 {
            let drive = Drive::strong(k % 2 == 0);
            b.drive(
                "finger",
                "dut.SW1",
                drive,
                Some(SimTime(us(10 * k + 5).0 + 7)),
            )
            .unwrap();
        }
    };
    prepare(&mut whole);
    run(&mut whole, us(300));
    let end = whole.snapshot().unwrap();
    assert!(whole.edges(0, 100).edges.len() >= 20);
    for slice in [333, 12_345, 1_000_003, 47 * US] {
        let mut b = start(devkit(), &echo());
        prepare(&mut b);
        let mut t = if slice < 10_000 { us(299).0 } else { 0 };
        while t < us(300).0 {
            t = (t + slice).min(us(300).0);
            run(&mut b, SimTime(t));
        }
        assert!(b.snapshot().unwrap() == end, "slices of {slice} ps");
    }

    let mut a = start(devkit(), &echo());
    prepare(&mut a);
    run(&mut a, SimTime(us(100).0 + 1234));
    let middle = a.snapshot().unwrap();
    let mut other = Bench::new(devkit()).unwrap();
    other.restore(&middle).unwrap();
    assert!(other.snapshot().unwrap() == middle);
    run(&mut other, us(300));
    assert!(other.snapshot().unwrap() == end);

    // A bad snapshot leaves the simulation as it is.
    let before = a.snapshot().unwrap();
    let mut bad = middle.clone();
    *bad.last_mut().unwrap() ^= 1;
    for wrong in [
        &bad[..],
        &middle[..10],
        &middle[..middle.len() - 1],
        b"E2SNx",
    ] {
        assert!(matches!(
            a.restore(wrong),
            Err(ControlError::Snapshot { .. })
        ));
    }
    let mut config = devkit();
    config.strict = true;
    let mut strict = Bench::new(config).unwrap();
    assert!(strict.restore(&middle).is_err());
    assert!(a.snapshot().unwrap() == before);
}

/// Reference: Req: SIL-008, DBG-001, plans/20261230_215228_e200-sim-parallel-build.md
/// Verifies FW-005, MODE-001, MODE-003, MODE-005, TIME-021.
#[test]
fn stepping_and_breakpoints() {
    let mut b = start(devkit(), &echo());
    let pc = |b: &Bench| b.read_register(&core(), Register::Pc).unwrap() as u32;
    for k in 1..=3 {
        let done = StopReason::StepDone { core: core() };
        assert_eq!(b.step(&core()), Ok(done));
        assert_eq!(
            (pc(&b), b.retired(&core())),
            (FLASH + 4 * k, Ok(u64::from(k)))
        );
        assert_eq!(b.state(), SimState::Paused);
    }
    // Clearing a breakpoint that does not exist is harmless.
    b.clear_breakpoint(&core(), BreakKind::Execute, FLASH)
        .unwrap();
    let top = FLASH + 0x14;
    b.set_breakpoint(&core(), BreakKind::Execute, top, 2)
        .unwrap();
    let hit = Ok(StopReason::Breakpoint {
        core: core(),
        pc: top,
    });
    assert_eq!(b.run_until(ms(1)), hit);
    assert_eq!(
        (b.state(), pc(&b), b.retired(&core())),
        (SimState::Halted, top, Ok(5))
    );
    // The next stop is one loop later, not at once.
    assert_eq!(b.run_until(ms(1)), hit);
    assert_eq!(b.retired(&core()), Ok(8));
    // Breakpoints survive a reset, and the first pass stops again.
    b.reset(None).unwrap();
    assert_eq!(b.state(), SimState::Ready);
    assert_eq!(b.run_until(ms(1)), hit);
    assert_eq!(b.retired(&core()), Ok(8 + 5), "the count goes on");
    b.clear_breakpoint(&core(), BreakKind::Execute, top)
        .unwrap();
    let limit = Ok(StopReason::InstructionLimit);
    assert_eq!(b.run_instructions(&core(), 100, ms(1)), limit);
    assert_eq!(b.retired(&core()), Ok(113));
    assert_eq!(b.state(), SimState::Paused);

    // A watchpoint reports the access.
    b.set_breakpoint(&core(), BreakKind::Write, 0xFFFC_132B, 1)
        .unwrap();
    let stop = b.run_until(ms(1)).unwrap();
    let watch = StopReason::Watchpoint {
        core: core(),
        address: 0xFFFC_132B,
        write: true,
    };
    assert_eq!(stop, watch);
    assert!(b.qualifying(), "looking changes nothing");
    b.write_register(&core(), Register::Gpr(9), 1).unwrap();
    assert!(!b.qualifying());
}

/// Verifies CPU-027.
#[test]
fn a_waiting_core_lets_time_pass() {
    let mut b = start(devkit(), &image(0, vec![code(0, &WAIT)]));
    run(&mut b, us(50));
    let r3 = |b: &Bench| b.read_register(&core(), Register::Gpr(3)).unwrap();
    assert_eq!(r3(&b), 3);
    let stop = b.run_instructions(&core(), 1, us(60)).unwrap();
    assert_eq!((stop, b.now()), (StopReason::TimeReached, us(60)));
    assert_eq!(b.state(), SimState::Paused);
    let before = b.now();
    assert_eq!(b.step(&core()), Ok(StopReason::TimeReached));
    assert_eq!(b.now().0 - before.0, 1_000_000_000_000);
    assert_eq!(r3(&b), 3);
}

/// Reference: Req: MODE-012, MODE-013, plans/20261230_215228_e200-sim-parallel-build.md
/// Verifies ARCH-007, CFG-005, SAFE-001, SIL-024, TIME-022.
#[test]
fn strict_mode_and_limits() {
    let mut c = devkit();
    c.strict = true;
    let mut b = start(c.clone(), &echo());
    let strict = |r: Control<()>| matches!(r, Err(ControlError::Strict { .. }));
    assert!(strict(b.write_register(&core(), Register::Gpr(3), 1)));
    assert!(strict(b.write_memory(&core(), 0x4000_0000, &[0])));
    c.allow_unmodeled = vec![(0, 0)];
    assert!(strict(Bench::new(c).map(|_| ())));

    let mut b = start(devkit(), &echo());
    run(&mut b, us(30));
    assert_eq!(
        b.run_until(us(10)).unwrap_err().to_string(),
        "the requested time is in the past"
    );

    // The buffer keeps the last edges and counts the others.
    let mut c = devkit();
    c.limits.captured_edges = 4;
    let mut b = start(c, &echo());
    b.capture(&["dut.SW1".into()]).unwrap();
    for k in 0..10 {
        b.drive(
            "finger",
            "dut.SW1",
            Drive::strong(k % 2 == 0),
            Some(us(k + 1)),
        )
        .unwrap();
    }
    run(&mut b, us(20));
    let batch = b.edges(1, 100);
    assert_eq!((batch.edges.len(), batch.lost, batch.next), (4, 5, 10));
}

/// Purpose: A used-up limit completes the simulation and names itself. One run and its parts end
/// alike, and a run that asks for no more than the limit is an ordinary one.
/// Reference: Req: MODE-001, MODE-003, RES-002, plans/20261230_215228_e200-sim-parallel-build.md
/// Verifies MODE-001, MODE-003, MODE-005, RES-001, RES-002.
#[test]
fn a_used_up_limit_completes_the_simulation() {
    let mut time = devkit();
    time.limits.time = Some(us(30));
    let mut count = devkit();
    count.limits.instructions = Some(1000);
    for (config, message) in [
        (
            time,
            "the configured limit `time` of 30000000 ps is reached",
        ),
        (
            count,
            "the configured limit `instructions` of 1000 is reached",
        ),
    ] {
        let limit = Ok(StopReason::ResourceLimit {
            message: message.into(),
        });
        let by_time = config.limits.time.is_some();
        let mut b = start(config.clone(), &echo());
        if by_time {
            run(&mut b, us(30));
        } else {
            let asked = b.run_instructions(&core(), 1000, ms(1));
            assert_eq!(asked, Ok(StopReason::InstructionLimit));
            assert_eq!(b.state(), SimState::Paused);
        }
        // The limit falls on the same instruction when idle rounds are skipped.
        let mut whole = start(config, &echo());
        whole.skip_idle(true);
        assert_eq!(whole.run_until(ms(1)), limit);
        assert_eq!(b.run_until(ms(1)), limit);
        assert!(b.snapshot() == whole.snapshot());
        assert_eq!(b.state(), SimState::Completed);
        assert_eq!(b.stop_reason(), limit.as_ref().ok());
        if by_time {
            assert_eq!(b.now(), us(30));
        } else {
            assert_eq!(b.retired(&core()), Ok(1000));
        }

        let refused = |r: Control<StopReason>| {
            let state = SimState::Completed;
            assert!(matches!(r, Err(ControlError::State { state: s, .. }) if s == state));
        };
        refused(b.run_until(ms(2)));
        refused(b.step(&core()));
        refused(b.run_instructions(&core(), 1, ms(2)));
        // Neither time nor the count starts again.
        b.reset(None).unwrap();
        assert_eq!((b.state(), b.stop_reason()), (SimState::Ready, None));
        assert_eq!(b.step(&core()), limit);
        assert_eq!(b.state(), SimState::Completed);
        b.load("dut", &echo(), BootMode::Entry).unwrap();
        assert_eq!(b.state(), SimState::Ready);
    }
}

/// Purpose: An event that finds no place ends the run in Error, because it is lost.
/// Reference: Req: RES-002, SAFE-009, plans/20261230_215228_e200-sim-parallel-build.md
/// Verifies MODE-001, RES-001, RES-002.
#[test]
fn a_full_event_queue_names_the_limit() {
    // The first device event: the watchdog starts at reset.
    let mut c = devkit();
    c.limits.queued_events = 0;
    let mut b = start(c, &echo());
    let Ok(StopReason::ResourceLimit { message }) = b.run_until(us(10)) else {
        panic!("{:?}", b.stop_reason());
    };
    for part in ["`queued_events` of 0", "dut: event of ", "time 0 ps"] {
        assert!(message.contains(part), "{message}");
    }
    assert_eq!(b.state(), SimState::Error);
    assert!(b.run_until(us(20)).is_err());

    // A stimulus that finds no place is refused, and the run goes on without it.
    let mut c = devkit();
    c.limits.queued_events = 40;
    let mut b = start(c, &echo());
    let drive = |b: &mut Bench, at: u64| {
        let level = Drive::strong(at % 2 == 1);
        b.drive("finger", "dut.SW1", level, Some(us(at)))
    };
    for at in 0..40 {
        drive(&mut b, 101 + at).unwrap();
    }
    let e = drive(&mut b, 99).unwrap_err().to_string();
    assert_eq!(e, "event queue limit of 40 reached");
    run(&mut b, us(90));
}

/// Purpose: A device without firmware does not run, also when another device has some.
/// Reference: Req: MODE-002, plans/20261230_215228_e200-sim-parallel-build.md
/// Verifies MODE-001, MODE-002.
#[test]
fn a_device_without_firmware_refuses_to_run() {
    let board = "DEVKIT-MPC5744P-rev-E1";
    let mut b = Bench::new(config(vec![device("dut", board), device("b", board)])).unwrap();
    let refused = |b: &mut Bench| {
        let runs = [
            b.run_until(us(1)).map(|_| ()),
            b.step(&core()).map(|_| ()),
            b.run_instructions(&core(), 1, us(1)).map(|_| ()),
            b.reset(None),
        ];
        for r in runs {
            let e = r.unwrap_err().to_string();
            assert!(e.ends_with("is not possible in state Unconfigured"), "{e}");
        }
        assert_eq!((b.now(), b.retired(&core())), (us(0), Ok(0)));
        assert_eq!(b.state(), SimState::Unconfigured);
    };
    refused(&mut b);
    b.load("dut", &echo(), BootMode::Entry).unwrap();
    refused(&mut b);
    // Empty flash has no boot header, so the start fails and the state stays.
    let empty = Image::default();
    assert!(b.load("b", &empty, BootMode::BootHeader).is_err());
    refused(&mut b);
    b.load("b", &echo(), BootMode::Entry).unwrap();
    run(&mut b, us(1));
}

/// Purpose: An LED shows the net through its polarity. LED_RED of the DEVKIT-MPC5744P is lit by a
/// low level at PC11 (schematic Rev E1).
/// Reference: Req: BOARD-005, plans/20261230_215228_e200-sim-parallel-build.md
/// Verifies BOARD-005.
#[test]
fn an_led_follows_its_net_and_polarity() {
    let led = |b: &Bench, name: &str| b.observe(name).unwrap().led;
    let mut b = start(devkit(), &echo());
    assert_eq!(logic(&b, "dut.LED_RED"), Logic::HighZ);
    assert_eq!(led(&b, "dut.LED_RED"), Some(LedState::Off), "no driver");
    press(&mut b, 100);
    run(&mut b, us(50));
    assert_eq!(logic(&b, "dut.LED_RED"), Logic::Low);
    assert_eq!(led(&b, "dut.LED_RED"), Some(LedState::On));
    run(&mut b, us(110));
    assert_eq!(logic(&b, "dut.LED_RED"), Logic::High);
    assert_eq!(led(&b, "dut.LED_RED"), Some(LedState::Off));
    b.drive("bench", "dut.LED_RED", Drive::strong(false), None)
        .unwrap();
    assert_eq!(
        led(&b, "dut.LED_RED"),
        Some(LedState::Unknown),
        "contention"
    );
    // The pad and the switch are no LEDs, whatever hangs on the net.
    assert_eq!(led(&b, "dut.PC11"), None);
    assert_eq!(led(&b, "dut.SW1"), None);
}

/// SENT has no model.
///
/// Reference: Req: MCU-010, SAFE-003, plans/20261230_215228_e200-sim-parallel-build.md
/// Verifies ARCH-009, MEM-014, MODE-001, MODE-005, QUAL-008, SAFE-003.
#[test]
fn unmodeled_register_stops_with_a_diagnostic() {
    let device = sim_mcu::definition::mpc5744p().unwrap();
    let sent = device.peripheral("SENT_0").unwrap().base.unwrap();
    let high = sent.wrapping_add(0x8000) >> 16;
    let lis = 0x7060_E000 | (high & 0xF800) << 5 | high & 0x7FF; // e_lis r3,high
    let program = [
        lis,
        0x5083_0000 | sent & 0xFFFF, // e_lwz r4,low(r3), a signed offset
        0xE800_4400,                 // se_b .
    ];
    let program = image(0, vec![code(0, &program)]);
    let mut b = start(devkit(), &program);
    let Ok(StopReason::Unsupported { message }) = b.run_until(ms(1)) else {
        panic!("{:?}", b.stop_reason());
    };
    for part in ["dut", "SENT_0", "read", "32", "0x01000004", "ps"] {
        assert!(message.contains(part), "{part} in: {message}");
    }
    assert_eq!(b.state(), SimState::Error);
    assert!(matches!(
        b.run_until(ms(2)),
        Err(ControlError::State { .. })
    ));
    let d = b.describe();
    let listed = d.capabilities.iter().filter(|c| c.0.contains("SENT_0"));
    assert!(listed.clone().count() > 0 && listed.clone().all(|c| c.1 == "unsupported"));

    let mut c = devkit();
    c.allow_unmodeled = vec![(sent, sent)];
    let mut b = start(c, &program);
    run(&mut b, ms(1));
    assert!(!b.qualifying());
}

/// Two boards on one bench: the LED of the first presses the switch of the second.
///
/// Reference: Req: BOARD-007, BOARD-008, TIME-018, plans/20261230_215228_e200-sim-parallel-build.md
/// Verifies ARCH-011, INT-010, MODE-001, TIME-001.
#[test]
fn two_boards_share_a_net() {
    let board = "DEVKIT-MPC5744P-rev-E1";
    let mut b = Bench::new(config(vec![device("dut", board), device("b", board)])).unwrap();
    b.load("dut", &echo(), BootMode::Entry).unwrap();
    assert_eq!(b.state(), SimState::Unconfigured);
    b.load("b", &echo(), BootMode::Entry).unwrap();
    b.connect("link", &["dut.LED_RED".into(), "b.SW1".into()])
        .unwrap();
    press(&mut b, 100);
    run(&mut b, us(110));
    assert_eq!(logic(&b, "b.LED_RED"), Logic::High);
    b.reset(Some("dut")).unwrap();
    let seen = b.observe("dut.LED_RED").unwrap();
    assert_eq!(seen.pad_drive, Some(Drive::Released));
    assert_eq!(
        seen.logic,
        Logic::Low,
        "the pull-down of the switch remains"
    );
    run(&mut b, us(120));
    assert_eq!(logic(&b, "b.LED_RED"), Logic::High);
}

/// Reference: Req: SCN-019, SCN-021, SCN-022, plans/20261230_215228_e200-sim-parallel-build.md
/// Verifies INT-008, QUAL-018.
#[test]
fn coverage_and_trace() {
    let mut plain = start(devkit(), &echo());
    let mut traced = start(devkit(), &echo());
    traced.set_trace(TraceSelect {
        instructions: true,
        registers: true,
        interrupts: true,
    });
    run(&mut plain, us(5));
    run(&mut traced, us(5));
    let c = plain.coverage();
    assert_eq!(c, traced.coverage());
    let total: u64 = c.instructions.iter().map(|i| i.1).sum();
    assert_eq!(Ok(total), plain.retired(&core()));
    assert!(c.registers.contains(&("dut.SIUL2".into(), 0x2EC, 0, 1)));
    let t = traced.trace(0, 3);
    assert_eq!(t.events[0].text.split_whitespace().nth(1), Some("e_lis"));
    let all = traced.trace(0, usize::MAX).events;
    assert!(all.iter().any(|e| e.source == "dut.SIUL2"));
    // The loop ends with a 16-bit instruction.
    assert!(all.iter().any(|e| e.text.contains(" se_b")));
    assert!(all.iter().all(|e| !e.text.ends_with('?')));
    assert_eq!((t.next, t.lost), (3, 0));
}

/// Puts the internal RC oscillator, divided by 10, on PB6, and counts in r30.
const CLOCK: [u32; 10] = [
    0x707F_E7FC, // e_lis r3,0xFFFC          SIUL2
    0x70FF_E7FB, // e_lis r7,0xFFFB          MC_CGM
    0x7080_E000, // e_lis r4,0
    0x5487_08C0, // e_stw r4,0x8C0(r7)       AC6_SC: IRCOSC
    0x7090_E009, // e_lis r4,0x8009
    0x5487_08C8, // e_stw r4,0x8C8(r7)       AC6_DC0: enabled, DIV = 9
    0x7080_E200, // e_lis r4,0x0200          OBE
    0x7080_C001, // e_or2i r4,1              SSS = 1
    0x5483_0298, // e_stw r4,0x298(r3)       MSCR22 = PB6
    0x200E_E8FF, // loop: se_addi r30,1; se_b loop
];

/// 16 MHz / 10 at the pin, only while something looks at it, and without any effect on the rest.
///
/// Reference: Req: MCU-013, TIME-019, plans/20261230_215228_e200-sim-parallel-build.md
/// Verifies INT-008, PAD-023, QUAL-018.
#[test]
fn a_clock_output_reaches_its_pin() {
    let mut config = devkit();
    config.strict = true;
    let program = image(0, vec![code(0, &CLOCK)]);
    let pin = "dut.PB6".to_owned();
    let end = SimTime(us(20).0 + 777);

    let mut seen = start(config.clone(), &program);
    seen.capture(std::slice::from_ref(&pin)).unwrap();
    run(&mut seen, end);
    let edges = seen.edges(0, usize::MAX).edges;
    let tail: Vec<_> = edges.iter().rev().take(40).collect();
    assert_eq!(tail.len(), 40);
    for e in tail.windows(2) {
        assert_eq!(e[0].time.0 - e[1].time.0, 312_500);
        assert_ne!(e[0].logic, e[1].logic);
    }

    let mut quiet = start(config.clone(), &program);
    run(&mut quiet, end);
    assert_eq!(quiet.observe(&pin), seen.observe(&pin));
    assert_eq!(quiet.retired(&core()), seen.retired(&core()));
    assert_eq!(
        quiet.read_register(&core(), Register::Gpr(30)),
        seen.read_register(&core(), Register::Gpr(30))
    );
    assert!(quiet.qualifying());

    let mut sliced = start(config, &program);
    for t in (0..end.0).step_by(1_234_567) {
        run(&mut sliced, SimTime(t));
    }
    run(&mut sliced, end);
    assert!(sliced.snapshot().unwrap() == quiet.snapshot().unwrap());
}

/// Reference: Req: SAFE-003, PAD-006, plans/20261230_215228_e200-sim-parallel-build.md
/// Verifies IMPL-018, MCU-033, SAFE-003.
#[test]
fn an_output_function_without_a_model_is_noticed() {
    let words = [
        0x707F_E7FC, // e_lis r3,0xFFFC
        0x7080_E200, // e_lis r4,0x0200          OBE
        0x7080_C003, // e_or2i r4,3              SSS = 3
        0x5483_02D0, // e_stw r4,0x2D0(r3)       MSCR36 = PC4
        0x200E_E8FF, // loop: se_addi r30,1; se_b loop
    ];
    let program = image(0, vec![code(0, &words)]);
    let mut b = start(devkit(), &program);
    run(&mut b, us(10));
    assert!(!b.qualifying());
    let noted = b.trace(0, usize::MAX).events;
    assert!(noted.iter().any(|e| e.text.contains("SSCM.DEBUG4 (SSS 3)")));

    let mut config = devkit();
    config.strict = true;
    let mut b = start(config, &program);
    let Ok(StopReason::Unsupported { message }) = b.run_until(us(10)) else {
        panic!("a strict run goes on");
    };
    for part in [
        "dut.PC4",
        "SSCM.DEBUG4",
        "SSS 3",
        "PC 0x010000",
        "--no-strict",
    ] {
        assert!(message.contains(part), "{message}");
    }
    let listed = b.describe().capabilities;
    assert!(
        listed
            .iter()
            .any(|c| c.0.contains("output SSCM.DEBUG4 at PC4 SSS 3"))
    );
}

/// The crystal starts without a clock monitor event. Once the monitor heard that the crystal
/// runs before it knew the rate, and took it for a failure.
/// Reference: Req: MCU-007, plans/20261230_215228_e200-sim-parallel-build.md
#[test]
fn a_starting_crystal_is_no_failure() {
    let program = image(
        0,
        vec![code(
            0x0,
            &[
                0x707F_E7FB, // e_lis r3,65531
                0x7070_C000, // e_or2i r3,32768
                0x5083_002C, // e_lwz r4,44(r3)
                0x7080_C020, // e_or2i r4,32
                0x5483_002C, // e_stw r4,44(r3)
                0x70E6_E000, // e_lis r7,12288
                0x70EB_C2F0, // e_or2i r7,23280
                0x54E3_0004, // e_stw r7,4(r3)
                0x70E6_E000, // e_lis r7,12288
                0x70F4_C50F, // e_or2i r7,42255
                0x54E3_0004, // e_stw r7,4(r3)
                0x50E3_0000, // wait: e_lwz r7,0(r3)
                0x70E1_E800, // e_and2is. r7,2048
                0x7A02_FFF8, // e_bne 2c
                0x53E3_0000, // e_lwz r31,0(r3)
                0x70DF_E3FB, // e_lis r6,64507
                0x70C0_C200, // e_or2i r6,512
                0x53C6_0010, // e_lwz r30,16(r6)
                0x200D_E800, // se_addi r29,1; se_b 4a
            ],
        )],
    );
    let mut b = start(devkit(), &program);
    run(&mut b, SimTime(20_000_000_000));
    let gpr = |n| b.read_register(&core(), Register::Gpr(n)).unwrap();
    // MC_ME GS: DRUN, and S_XOSC set. CMU_0 ISR: no flag. The program ran once.
    assert_eq!((gpr(31) >> 28, gpr(31) >> 5 & 1), (3, 1));
    assert_eq!((gpr(30), gpr(29)), (0, 1));
}

/// Reference: Req: SAFE-003, MCU-032, plans/20261230_215228_e200-sim-parallel-build.md
#[test]
fn capabilities_name_silent_faults_and_ethernet_pins() {
    let words = [
        0x707F_E7FC, // e_lis r3,0xFFFC
        0x7080_E200, // e_lis r4,0x0200          OBE
        0x7080_C003, // e_or2i r4,3              SSS = 3
        0x5483_03D4, // e_stw r4,0x3D4(r3)       MSCR101 = PG5
        0xE800_0000, // se_b .
    ];
    let mut config = devkit();
    config.strict = true;
    let mut b = start(config, &image(0, vec![code(0, &words)]));
    let Ok(StopReason::Unsupported { message }) = b.run_until(us(10)) else {
        panic!("a strict run goes on");
    };
    for part in ["dut.PG5", "ENET_0.TX_EN", "whole frames", "--no-strict"] {
        assert!(message.contains(part), "{message}");
    }

    let listed = b.describe().capabilities;
    let silent = |n: u32| {
        let start = format!("dut.FCCU fault NCF{n}: ");
        listed
            .iter()
            .any(|c| c.0.starts_with(&start) && c.1 == "unsupported")
    };
    // Table 7-33 reserves 1 and 55. The rest that is missing here has a source that reports.
    let reported: Vec<u32> = (0..=74).filter(|n| !silent(*n)).collect();
    assert_eq!(
        reported,
        [
            1, 14, 15, 16, 17, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 38, 44, 46, 55, 59,
            72
        ]
    );
}

/// A time-out of the watchdog is only a fault for the FCCU of the MPC5744P. The program must
/// configure a reset as its reaction (MPC5744PRM Rev. 6, 7.9.2), so an idle program that ignores
/// the watchdog is not reset. The MPC5748G is: see `hello` in mpc5748g.rs.
/// Reference: Req: MCU-007, SAFE-001, plans/20261230_215228_e200-sim-parallel-build.md
#[test]
fn an_ignored_watchdog_of_the_mpc5744p_sets_a_fault_and_does_not_reset() {
    for watchdog in [true, false] {
        let mut config = devkit();
        config.devices[0].watchdog = watchdog;
        // se_b .; se_nop
        let mut b = start(config, &image(0, vec![code(0, &[0xE800_4400])]));
        run(&mut b, SimTime(500_000 * US));
        assert_eq!(b.resets(), []);
        // FCCU_NCF_S0
        let status = b.read_memory(&core(), 0xFBF5_8080, 4).unwrap();
        let fault = u32::from_be_bytes(status.try_into().unwrap()) >> 14 & 1;
        assert_eq!(fault == 1, watchdog);
    }
}

/// Enters DRUN again with the peripheral clocks on, then converts PE12, channel 6 of ADC_1, once
/// and keeps the result register in r31.
const CONVERT: [u32; 29] = [
    0x707F_E7FB, // e_lis r3,0xFFFB
    0x7070_C000, // e_or2i r3,0x8000         MC_ME
    0x7080_00FE, // e_li r4,0xFE
    0x5483_0080, // e_stw r4,0x80(r3)        RUN_PC0: on in every run mode
    0x70E6_E000, // e_lis r7,0x3000
    0x70EB_C2F0, // e_or2i r7,0x5AF0
    0x54E3_0004, // e_stw r7,4(r3)           MCTL: DRUN and key
    0x70E6_E000, // e_lis r7,0x3000
    0x70F4_C50F, // e_or2i r7,0xA50F
    0x54E3_0004, // e_stw r7,4(r3)
    0x50E3_0000, // wait: e_lwz r7,0(r3)     GS
    0x70E1_E800, // e_and2is. r7,0x0800      S_MTRANS
    0x7A02_FFF8, // e_bne wait
    0x70BF_E7FB, // e_lis r5,0xFFFB          MC_CGM
    0x7090_E000, // e_lis r4,0x8000
    0x5485_0810, // e_stw r4,0x810(r5)       AC0_DC2: ADC_CLK = IRCOSC
    0x711F_E7FC, // e_lis r8,0xFFFC          SIUL2
    0x7080_E040, // e_lis r4,0x0040          APC
    0x5488_0370, // e_stw r4,0x370(r8)       MSCR76 = PE12
    0x70DF_E7E0, // e_lis r6,0xFFE0
    0x70C8_C000, // e_or2i r6,0x4000         ADC_1
    0x7080_0040, // e_li r4,0x40
    0x5486_00A4, // e_stw r4,0xA4(r6)        NCMR0: channel 6
    0x7080_0000, // e_li r4,0
    0x5486_0000, // e_stw r4,0(r6)           MCR: PWDN off
    0x7080_E100, // e_lis r4,0x0100
    0x5486_0000, // e_stw r4,0(r6)           MCR: NSTART
    0x53E6_0118, // poll: e_lwz r31,0x118(r6)   CDR6
    0x79FF_FFFC, // e_b poll
];

/// Purpose: The ADC reference comes from the board unless the configuration gives another one.
/// Rationale: MPC5744PRM Rev. 6: a code is the input as a part of 4096 steps up to the
/// reference. 1.65 V is 2048 of 3.3 V, and 1689.6 of 4 V.
/// Reference: Req: CFG-002, plans/20261230_215228_e200-sim-parallel-build.md
/// Verifies CFG-002.
#[test]
fn a_configured_reference_changes_the_conversion() {
    let result = |reference: Option<i64>| {
        let mut c = devkit();
        let set = reference.map(|uv| ("adc_reference".to_owned(), uv));
        c.devices[0].environment.extend(set);
        let mut b = start(c, &image(0, vec![code(0, &CONVERT)]));
        let level = Drive::analog(1_650_000);
        b.drive("bench", "dut.PE12", level, None).unwrap();
        run(&mut b, ms(1));
        let r31 = b.read_register(&core(), Register::Gpr(31)).unwrap();
        r31 & 0xFFF
    };
    assert_eq!(result(None), 2048);
    assert_eq!(result(Some(4_000_000)), 1689);
    // The knob of the DEVKIT-MPC5744P hangs on the same rail and starts in the middle.
    let mut c = devkit();
    c.devices[0].environment = vec![("adc_reference".into(), 4_000_000)];
    let b = Bench::new(c).unwrap();
    assert_eq!(b.observe("dut.RV1").unwrap().microvolts, Some(2_000_000));
}

/// Purpose: The crystal of the configuration replaces the one of the board.
/// Reference: Req: CFG-002, plans/20261230_215228_e200-sim-parallel-build.md
/// Verifies CFG-002.
#[test]
fn a_configured_crystal_sets_the_clock() {
    // Turns the crystal on as above, and puts it on PB6, divided by 10.
    let on = [
        0x707F_E7FB, // e_lis r3,0xFFFB
        0x7070_C000, // e_or2i r3,0x8000
        0x5083_002C, // e_lwz r4,0x2C(r3)
        0x7080_C020, // e_or2i r4,0x20
        0x5483_002C, // e_stw r4,0x2C(r3)
        0x70E6_E000, // e_lis r7,0x3000
        0x70EB_C2F0, // e_or2i r7,0x5AF0
        0x54E3_0004, // e_stw r7,4(r3)
        0x70E6_E000, // e_lis r7,0x3000
        0x70F4_C50F, // e_or2i r7,0xA50F
        0x54E3_0004, // e_stw r7,4(r3)
        0x50E3_0000, // wait: e_lwz r7,0(r3)
        0x70E1_E800, // e_and2is. r7,0x0800
        0x7A02_FFF8, // e_bne wait
    ];
    let mut words = [&on[..], &CLOCK[..]].concat();
    words[on.len() + 2] = 0x7080_E100; // e_lis r4,0x0100, so AC6_SC selects XOSC
    let program = image(0, vec![code(0, &words)]);
    let half_period = |hz: Option<u32>| {
        let mut c = devkit();
        c.devices[0]
            .crystals
            .extend(hz.map(|hz| ("XOSC".to_owned(), hz)));
        let mut b = start(c, &program);
        run(&mut b, ms(30));
        b.capture(&["dut.PB6".into()]).unwrap();
        run(&mut b, SimTime(ms(30).0 + us(10).0));
        let edges = b.edges(0, 9).edges;
        let gaps = edges.windows(2).map(|e| e[1].time.0 - e[0].time.0);
        let gaps: std::collections::BTreeSet<u64> = gaps.collect();
        assert_eq!(gaps.len(), 1, "{gaps:?}");
        gaps.into_iter().next()
    };
    assert_eq!(half_period(None), Some(125_000), "4 MHz");
    assert_eq!(half_period(Some(16_000_000)), Some(312_500), "1.6 MHz");
}

/// Limits: MPC5744PRM Rev. 6, Table 2-1; MPC5748GRM Rev. 7.1, 9.9.2; MPC5748G Data Sheet Rev. 6,
/// Tables 6, 22 and 23.
/// Verifies CFG-002, CFG-007.
#[test]
fn surroundings_outside_the_documented_range_are_refused() {
    const P: &str = "DEVKIT-MPC5744P-rev-E1";
    const G: &str = "DEVKIT-MPC5748G-rev-D";
    let crystal = |board: &str, set: &[(&str, u32)]| {
        let mut d = device("dut", board);
        d.crystals = set.iter().map(|(n, v)| (n.to_string(), *v)).collect();
        Bench::new(config(vec![d])).map(|_| ())
    };
    let volts = |board: &str, set: &[(&str, i64)]| {
        let mut d = device("dut", board);
        d.environment = set.iter().map(|(n, v)| (n.to_string(), *v)).collect();
        Bench::new(config(vec![d])).map(|_| ())
    };
    for (board, clock, low, high) in [
        (P, "XOSC", 8_000_000, 40_000_000),
        (G, "FXOSC", 8_000_000, 40_000_000),
        (G, "SXOSC", 32_000, 40_000),
    ] {
        for hz in [low, high] {
            assert_eq!(crystal(board, &[(clock, hz)]), Ok(()));
        }
        for hz in [0, low - 1, high + 1] {
            let e = crystal(board, &[(clock, hz)]).unwrap_err().to_string();
            assert!(e.contains(&format!("dut: {hz} Hz is outside")), "{e}");
        }
    }
    for (board, name, low, high) in [
        (P, "adc_reference", 3_150_000, 5_500_000),
        (G, "adc_reference", 3_000_000, 5_500_000),
        (G, "adc_supply", 3_250_000, 3_600_000),
    ] {
        for uv in [low, high] {
            assert_eq!(volts(board, &[(name, uv)]), Ok(()));
        }
        for uv in [-1, low - 1, high + 1] {
            let e = volts(board, &[(name, uv)]).unwrap_err().to_string();
            assert!(e.contains(&format!("dut: {uv} uV is outside")), "{e}");
        }
    }
    for (r, part) in [
        (crystal(P, &[("FXOSC", 8_000_000)]), "only XOSC"),
        (crystal(P, &[("IRCOSC", 16_000_000)]), "only XOSC"),
        (crystal(P, &[("XOSC", 8_000_000); 2]), "set twice"),
        (volts(P, &[("temperature", 25)]), "only adc_reference"),
        (volts(P, &[("adc_supply", 3_300_000)]), "only adc_reference"),
    ] {
        let e = r.unwrap_err();
        assert!(matches!(e, ControlError::Invalid { .. }));
        assert!(e.to_string().contains(part), "{e}");
    }
}
