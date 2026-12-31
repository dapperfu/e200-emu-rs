//! Verifies TIME-003, TIME-005, TIME-007 to TIME-010, TIME-012, SNAP-007.
use proptest::prelude::*;
use sim_kernel::{Phase, Rate, SchedError, Scheduler, SimTime, TickClock};

#[test]
fn simultaneous_events_follow_phase_then_insertion() {
    let mut s = Scheduler::new(16, 100);
    let t = SimTime(5);
    s.schedule(t, Phase::Core, "core").unwrap();
    s.schedule(t, Phase::Net, "net1").unwrap();
    s.schedule(t, Phase::Net, "net2").unwrap();
    s.schedule(SimTime(4), Phase::Core, "early").unwrap();
    let mut out = vec![];
    while let Some((_, e)) = s.pop_due(t).unwrap() {
        out.push(e);
    }
    assert_eq!(out, ["early", "net1", "net2", "core"]);
}

#[test]
fn boundary_is_inclusive_and_later_events_stay() {
    let mut s = Scheduler::new(16, 100);
    s.schedule(SimTime(10), Phase::Device, 1).unwrap();
    s.schedule(SimTime(11), Phase::Device, 2).unwrap();
    assert_eq!(s.pop_due(SimTime(10)).unwrap().unwrap().1, 1);
    assert!(s.pop_due(SimTime(10)).unwrap().is_none());
    assert_eq!(s.len(), 1);
}

/// Verifies INT-007, TIME-001, TIME-022.
#[test]
fn past_events_queue_limit_and_zero_time_loops_are_errors() {
    let mut s = Scheduler::new(1, 3);
    s.advance_to(SimTime(10)).unwrap();
    assert!(matches!(
        s.schedule(SimTime(9), Phase::Clock, 0),
        Err(SchedError::InPast { .. })
    ));
    let k = s.schedule(SimTime(10), Phase::Clock, 0).unwrap();
    assert_eq!(
        s.schedule(SimTime(10), Phase::Clock, 0),
        Err(SchedError::QueueFull { limit: 1 })
    );
    assert_eq!(s.cancel(k), Some(0));
    for _ in 0..3 {
        s.schedule(SimTime(10), Phase::Clock, 0).unwrap();
        s.pop_due(SimTime(10)).unwrap();
    }
    s.schedule(SimTime(10), Phase::Clock, 0).unwrap();
    assert!(matches!(
        s.pop_due(SimTime(10)),
        Err(SchedError::ZeroTimeLoop { .. })
    ));
}

/// Verifies TIME-001.
#[test]
fn time_cannot_skip_a_queued_event() {
    let mut s = Scheduler::new(4, 4);
    s.schedule(SimTime(5), Phase::Clock, ()).unwrap();
    assert!(s.advance_to(SimTime(6)).is_err());
    assert!(s.advance_to(SimTime(5)).is_ok());
}

#[test]
fn a_third_of_a_hertz_does_not_drift() {
    // 3 Hz: edge 3n falls exactly on n seconds.
    let c = TickClock::new(SimTime::ZERO, Rate::hz(3).unwrap());
    assert_eq!(
        c.edge(3_000_000).unwrap(),
        SimTime(1_000_000_000_000_000_000)
    );
    assert_eq!(c.edge(1).unwrap(), SimTime(333_333_333_334));
}

#[test]
fn restored_scheduler_continues_identically() {
    let mut s = Scheduler::new(8, 8);
    s.schedule(SimTime(3), Phase::Net, 7u8).unwrap();
    s.schedule(SimTime(3), Phase::Clock, 8u8).unwrap();
    let bytes = postcard::to_stdvec(&s).unwrap();
    let mut r: Scheduler<u8> = postcard::from_bytes(&bytes).unwrap();
    for _ in 0..3 {
        assert_eq!(
            s.pop_due(SimTime::MAX).unwrap(),
            r.pop_due(SimTime::MAX).unwrap()
        );
    }
}

proptest! {
    #[test]
    fn edge_and_tick_count_agree(num in 1u64..400_000_000, den in 1u64..1000, n in 0u64..1_000_000) {
        let c = TickClock::new(SimTime(17), Rate::new(num, den).unwrap());
        if let Ok(t) = c.edge(n) {
            prop_assert!(c.ticks_at(t) >= n);
            if n > 0 { prop_assert!(c.ticks_at(SimTime(t.0 - 1)) < n); }
        }
    }
}
