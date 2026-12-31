//! Real firmware that feels the potentiometer through its circuit and dims an LED.
#[path = "../../sim-board/tests/support/mod.rs"]
mod support;
use sim_kernel::SimTime;
use sim_mcu::control::*;
use sim_nets::Drive;
use sim_spice::Plant;
use support::*;

const PROGRAM: &str = "Buttons_Pot_CAN_MPC5744P.elf";

/// The ADC readings in the messages after `from` ms.
fn readings(sim: &dyn SimControl, from: u64) -> Vec<(u64, u16)> {
    let batch = sim.can_frames("dut.CAN0", 0, usize::MAX).unwrap();
    let frames = batch.frames.iter().filter(|f| f.id == 0x120);
    let frames = frames.map(|f| (f.time.0, u16::from_be_bytes([f.data[1], f.data[2]])));
    frames.filter(|(t, _)| *t >= ms(from).0).collect()
}

/// Verifies BOARD-010, BOARD-016.
#[test]
fn the_firmware_reads_the_wiper_and_dims_green() {
    let Some(image) = firmware(PROGRAM) else {
        return;
    };
    let mut sim = loaded(devkit(), &image);
    let mut plant = Plant::new(&mut sim, "dut", true).unwrap();
    plant.run_until(&mut sim, ms(100)).unwrap();
    plant.turn(&sim, 0.25).unwrap();
    plant.run_until(&mut sim, ms(200)).unwrap();
    let read = readings(&sim, 120);
    assert!(!read.is_empty());
    assert!(read.iter().all(|(_, r)| r.abs_diff(1024) <= 1), "{read:?}");

    // From here on, green is on for 64 of 255 steps. A new plant has new averages.
    let mut plant = Plant::new(&mut sim, "dut", false).unwrap();
    plant.turn(&sim, 0.25).unwrap();
    plant.run_until(&mut sim, ms(300)).unwrap();
    plant.run_until(&mut sim, ms(500)).unwrap();
    let leds = plant.leds();
    let green = leds.iter().find(|l| l.led == "LED_GREEN").unwrap();
    let average = green.average.unwrap();
    println!("{leds:?}");
    assert!((0.4e-3..0.8e-3).contains(&average), "{average}");
}

/// Runs in parts give the same circuit and the same messages as one run.
/// Verifies BOARD-016.
#[test]
fn parts_of_a_run_do_not_matter() {
    let Some(image) = firmware(PROGRAM) else {
        return;
    };
    let run = |step: u64| {
        let mut sim = loaded(devkit(), &image);
        let mut plant = Plant::new(&mut sim, "dut", false).unwrap();
        plant.turn(&sim, 0.8).unwrap();
        for t in (step..=60).step_by(step as usize) {
            plant.run_until(&mut sim, ms(t)).unwrap();
        }
        (plant.leds(), plant.volts(), readings(&sim, 0))
    };
    let (a, b) = (run(60), run(5));
    assert_eq!((&a.1, &a.2), (&b.1, &b.2));
    for (a, b) in a.0.iter().zip(&b.0) {
        assert_eq!(a.now, b.now);
        assert!((a.average.unwrap() - b.average.unwrap()).abs() < 1e-9);
    }
}

/// Verifies BOARD-016.
#[test]
fn an_undefined_pad_has_no_current() {
    let mut sim = sim_board::Bench::new(devkit()).unwrap();
    let mut plant = Plant::new(&mut sim, "dut", false).unwrap();
    // A pad that the MCU has released, and a level from outside.
    sim.drive("tester", "dut.PC11", Drive::strong(false), None)
        .unwrap();
    let Some(image) = firmware(PROGRAM) else {
        return;
    };
    sim.load("dut", &image, BootMode::BootHeader).unwrap();
    plant.run_until(&mut sim, SimTime(1_000_000)).unwrap();
    assert_eq!(plant.leds()[0].now, None);
}

/// Verifies BOARD-016.
#[test]
fn another_board_is_refused() {
    let mut sim = sim_board::Bench::new(config(vec![device("dut", "DEVKIT-MPC5748G-rev-B")]));
    let sim = sim.as_mut().unwrap();
    let error = Plant::new(sim, "dut", false).err().unwrap();
    assert!(error.contains("no circuit"), "{error}");
}
