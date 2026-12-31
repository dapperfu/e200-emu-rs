//! Verifies the test double that the front ends rely on, and the call rules of SimControl.
use sim_kernel::SimTime;
use sim_mcu::control::*;
use sim_mcu::fake::FakeSim;
use sim_nets::{Drive, Logic};

fn ready(strict: bool) -> FakeSim {
    let mut s = FakeSim::new(FakeSim::config(strict), &["dut.A", "dut.B"]);
    s.load(
        "dut",
        &Image {
            entry: 0x100,
            ..Image::default()
        },
        BootMode::Entry,
    )
    .unwrap();
    s
}

#[test]
fn running_before_load_is_refused() {
    let mut s = FakeSim::new(FakeSim::config(true), &[]);
    assert!(matches!(
        s.run_until(SimTime(1)),
        Err(ControlError::State { .. })
    ));
}

#[test]
fn scheduled_drives_become_edges_and_observations_do_not_advance_time() {
    let mut s = ready(true);
    let a = s.capture(&["dut.A".into()]).unwrap()[0];
    s.script_output(SimTime(50), "dut.A", Drive::strong(true))
        .unwrap();
    s.script_output(SimTime(90), "dut.A", Drive::strong(false))
        .unwrap();
    assert_eq!(s.run_until(SimTime(50)).unwrap(), StopReason::TimeReached);
    assert_eq!(s.observe("dut.A").unwrap().logic, Logic::High);
    assert_eq!(s.now(), SimTime(50));
    s.run_until(SimTime(100)).unwrap();
    let b = s.edges(0, 10);
    let got: Vec<_> = b
        .edges
        .iter()
        .map(|e| (e.time.0, e.channel, e.logic))
        .collect();
    assert_eq!(got, [(50, a, Logic::High), (90, a, Logic::Low)]);
    assert_eq!(s.edges(b.next, 10).edges.len(), 0);
}

#[test]
fn opposing_drivers_report_contention() {
    let mut s = ready(true);
    s.drive("firmware", "dut.B", Drive::strong(true), None)
        .unwrap();
    s.drive("bench", "dut.B", Drive::strong(false), None)
        .unwrap();
    let o = s.observe("dut.B").unwrap();
    assert_eq!((o.logic, o.contention), (Logic::Unknown, true));
}

#[test]
fn strict_mode_refuses_debugger_writes_and_normal_mode_marks_the_run() {
    let core = CoreRef {
        device: "dut".into(),
        core: 0,
    };
    let mut s = ready(true);
    assert!(matches!(
        s.write_register(&core, Register::Gpr(3), 1),
        Err(ControlError::Strict { .. })
    ));
    assert!(s.qualifying());
    let mut s = ready(false);
    s.write_register(&core, Register::Gpr(3), 1).unwrap();
    assert!(!s.qualifying());
}

#[test]
fn a_restored_snapshot_continues_identically() {
    let mut s = ready(true);
    s.capture(&["dut.A".into()]).unwrap();
    s.script_output(SimTime(70), "dut.A", Drive::strong(true))
        .unwrap();
    s.run_until(SimTime(10)).unwrap();
    let snap = s.snapshot().unwrap();
    s.run_until(SimTime(100)).unwrap();
    let want = s.edges(0, 9);
    let mut r = ready(true);
    r.restore(&snap).unwrap();
    r.run_until(SimTime(100)).unwrap();
    assert_eq!(r.edges(0, 9), want);
    assert_eq!(want.edges.len(), 1);
    assert!(r.restore(&snap[..5]).is_err());
}

/// Verifies MODE-001, MODE-003, RES-002.
#[test]
fn a_used_up_time_limit_completes_the_simulation() {
    let mut config = FakeSim::config(true);
    config.limits.time = Some(SimTime(50));
    let mut s = FakeSim::new(config, &[]);
    s.load("dut", &Image::default(), BootMode::Entry).unwrap();
    assert_eq!(s.run_until(SimTime(50)), Ok(StopReason::TimeReached));
    assert_eq!(s.state(), SimState::Paused);
    let limit = StopReason::limit("time", "50 ps");
    assert_eq!(s.run_until(SimTime(51)), Ok(limit));
    assert_eq!((s.state(), s.now()), (SimState::Completed, SimTime(50)));
    assert!(matches!(
        s.run_until(SimTime(52)),
        Err(ControlError::State { .. })
    ));
    s.reset(None).unwrap();
    assert_eq!((s.state(), s.stop_reason()), (SimState::Ready, None));
}

/// The truth table of an LED between a pad and a supply, for both polarities.
/// Verifies BOARD-005.
#[test]
fn an_led_shines_at_its_active_level_only() {
    use LedState::{Off, On, Unknown};
    let of = |logic, high| LedState::of(logic, false, false, high);
    for (logic, active_low, active_high) in [
        (Logic::Low, On, Off),
        (Logic::High, Off, On),
        (Logic::HighZ, Off, Off),
        (Logic::Unknown, Unknown, Unknown),
    ] {
        assert_eq!(
            (of(logic, false), of(logic, true)),
            (active_low, active_high)
        );
        for high in [false, true] {
            assert_eq!(LedState::of(logic, true, false, high), Unknown, "analog");
            assert_eq!(
                LedState::of(logic, false, true, high),
                Unknown,
                "contention"
            );
        }
    }
}
