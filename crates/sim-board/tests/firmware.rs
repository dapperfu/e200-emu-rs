//! Unmodified firmware on the bench. `E200_FIRMWARE` names the folder with the programs.
mod support;
use sim_mcu::control::*;
use support::*;

/// Purpose: Unmodified Blink5 toggles the pins of the board.
/// Reference: Req: FW-001, plans/20261230_215228_e200-sim-parallel-build.md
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
