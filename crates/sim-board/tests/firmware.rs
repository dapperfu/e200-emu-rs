//! Unmodified firmware on the bench. `E200_FIRMWARE` names the folder with the programs.
mod support;
use sim_board::Bench;
use sim_kernel::SimTime;
use sim_mcu::control::*;
use sim_nets::Drive;
use support::*;

/// Purpose: Unmodified Blink5 toggles the pins of the board.
/// Reference: Req: FW-001, plans/20261230_215228_e200-sim-parallel-build.md
/// Verifies ARCH-012, SW-005.
#[test]
fn blink5_toggles_board_pins() {
    let Some(image) = firmware("Blink5") else {
        return;
    };
    let mut b = loaded(devkit(), &image);
    // Connector J1 carries the counter of the example, the slowest bit on PA8.
    let half_us = [
        ("PA8", 250_000),
        ("PA7", 125_000),
        ("PA6", 62_500),
        ("PA5", 31_250),
        ("PA4", 15_625),
    ];
    let names: Vec<String> = half_us.iter().map(|(p, _)| format!("dut.{p}")).collect();
    b.capture(&names).unwrap();
    assert_eq!(b.run_until(ms(1000)).unwrap(), StopReason::TimeReached);
    assert_eq!(b.state(), SimState::Paused);
    assert!(b.qualifying());
    let forms = b.coverage().instructions;
    assert!(forms.iter().all(|(id, _)| id != "unknown"), "{forms:?}");
    let edges = b.edges(0, usize::MAX).edges;
    for (i, (pin, half)) in half_us.into_iter().enumerate() {
        let mine = edges.iter().filter(|e| e.channel == i as u32);
        // The first edge is the pad setup.
        let times: Vec<i64> = mine
            .skip(1)
            .map(|e| (e.time.0 / 1_000_000) as i64)
            .collect();
        assert!(times.len() >= 3, "{pin} toggles");
        for t in times.windows(2) {
            assert!((t[1] - t[0] - half).abs() < 50, "{pin}: {} us", t[1] - t[0]);
        }
    }
}

/// Every tracked program runs for 300 ms with the potentiometer in the middle, without an
/// access that has no model and without an output function that has none.
///
/// Reference: Req: FW-001, SW-005, plans/20261230_215228_e200-sim-parallel-build.md
#[test]
fn every_program_runs() {
    for path in elf_files() {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let mut config = devkit();
        config.strict = true;
        let mut b = loaded(config, &program(&path));
        let start = std::time::Instant::now();
        let stop = b.run_until(ms(300));
        let core = CoreRef {
            device: "dut".into(),
            core: 0,
        };
        let retired = b.retired(&core).unwrap();
        let speed = retired as f64 / start.elapsed().as_secs_f64() / 1e6;
        println!(
            "{name}: {stop:?} at {}, {retired} instructions, {speed:.1} M/s",
            b.now()
        );
        assert_eq!(stop, Ok(StopReason::TimeReached), "{name}");
        assert!(b.qualifying());
    }
}

/// Purpose: The state of real firmware survives a snapshot, and slices change nothing.
/// Reference: Req: SNAP-001, SNAP-007, TIME-011, plans/20261230_215228_e200-sim-parallel-build.md
/// Verifies SNAP-002, SNAP-003.
#[test]
fn firmware_continues_from_a_snapshot() {
    let Some(image) = firmware("Buttons_Pot_CAN") else {
        return;
    };
    let new = || {
        let mut b = loaded(devkit(), &image);
        let pins = ["LED_RED", "LED_BLUE", "SW1"].map(|p| format!("dut.{p}"));
        b.capture(&pins).unwrap();
        for (at, high) in [(60, true), (75, false)] {
            b.drive("finger", "dut.SW1", Drive::strong(high), Some(ms(at)))
                .unwrap();
        }
        b
    };
    let mut whole = new();
    whole.run_until(ms(90)).unwrap();
    let end = whole.snapshot().unwrap();
    let frames = whole.can_frames("dut.CAN0", 0, usize::MAX).unwrap().frames;
    assert!(!frames.is_empty() && frames.iter().all(|f| f.source == "dut.CAN_0"));

    let mut parts = new();
    let mut t = 0;
    while t < ms(90).0 {
        t = (t + 777_777_777).min(ms(90).0);
        parts.run_until(SimTime(t)).unwrap();
    }
    assert!(parts.snapshot().unwrap() == end, "slices");

    let mut a = new();
    a.run_until(ms(61)).unwrap();
    let middle = a.snapshot().unwrap();
    let mut b = Bench::new(devkit()).unwrap();
    b.restore(&middle).unwrap();
    b.run_until(ms(90)).unwrap();
    assert!(b.snapshot().unwrap() == end, "restored");
}

/// Purpose: Frames from outside reach the network and keep their source, and two boards share
/// one bus.
/// Reference: Req: BOARD-011, BOARD-015, plans/20261230_215228_e200-sim-parallel-build.md
#[test]
fn can_between_boards_and_outside() {
    let Some(image) = firmware("Buttons_Pot_CAN") else {
        return;
    };
    let board = "DEVKIT-MPC5744P-rev-E1";
    let mut b = Bench::new(config(vec![device("dut", board), device("two", board)])).unwrap();
    for d in ["dut", "two"] {
        b.load(d, &image, BootMode::BootHeader).unwrap();
    }
    b.connect("body", &["dut.CAN0".into(), "two.CAN0".into()])
        .unwrap();
    let networks = b.describe().can_networks;
    assert!(networks.contains(&"body".into()) && !networks.contains(&"dut.CAN0".into()));
    let frame = CanFrame {
        time: ms(70),
        id: 0x55,
        extended: false,
        remote: false,
        fd: false,
        brs: false,
        esi: false,
        data: vec![1, 2, 3],
        source: "external:test".into(),
    };
    b.can_send("body", frame.clone()).unwrap();
    // Different knobs give different frames.
    b.drive("hand", "two.RV1", Drive::analog(3_000_000), None)
        .unwrap();
    assert_eq!(b.run_until(ms(100)), Ok(StopReason::TimeReached));
    let batch = b.can_frames("body", 0, usize::MAX).unwrap();
    let mut seen: Vec<&str> = batch.frames.iter().map(|f| f.source.as_str()).collect();
    seen.sort_unstable();
    seen.dedup();
    println!("{seen:?} {} frames", batch.frames.len());
    let outside = batch.frames.iter().find(|f| f.source == "external:test");
    let outside = outside.unwrap();
    assert!(outside.time > ms(70) && outside.data == frame.data && outside.id == 0x55);
    assert_eq!(batch.lost, 0);
}
