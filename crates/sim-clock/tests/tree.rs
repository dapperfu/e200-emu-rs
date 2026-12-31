use proptest::prelude::*;
use sim_clock::{ClockError, ClockTree, NodeId, NodeKind, Setting};
use sim_kernel::{Rate, SimTime};

const T0: SimTime = SimTime::ZERO;
fn mhz(n: u64) -> Rate {
    Rate::hz(n * 1_000_000).unwrap()
}
fn ns(n: u64) -> SimTime {
    SimTime::from_ns(n).unwrap()
}

struct Tree {
    c: ClockTree,
    rc: NodeId,
    xtal: NodeId,
    pll: NodeId,
    sys: NodeId,
    div: NodeId,
    gate: NodeId,
    aux: NodeId,
}
/// 16 MHz RC and 40 MHz crystal, a PLL at 40 * 5 = 200 MHz, a system mux, a divided and gated
/// peripheral clock, and an auxiliary divider on the crystal.
fn tree() -> Tree {
    let mut c = ClockTree::new();
    let rc = c
        .add(
            "rc",
            NodeKind::Source {
                rate: Some(mhz(16)),
            },
        )
        .unwrap();
    let xtal = c
        .add(
            "xtal",
            NodeKind::Source {
                rate: Some(mhz(40)),
            },
        )
        .unwrap();
    let pll = c
        .add(
            "pll",
            NodeKind::Pll {
                input: xtal,
                ratio: Some((5, 1)),
            },
        )
        .unwrap();
    let sys = c
        .add(
            "sys",
            NodeKind::Mux {
                inputs: vec![Some(rc), Some(xtal), None, Some(pll)],
                select: 0,
            },
        )
        .unwrap();
    let div = c
        .add(
            "div",
            NodeKind::Divider {
                input: sys,
                by: Some(4),
            },
        )
        .unwrap();
    let gate = c
        .add(
            "gate",
            NodeKind::Gate {
                input: div,
                open: true,
            },
        )
        .unwrap();
    let aux = c
        .add(
            "aux",
            NodeKind::Divider {
                input: xtal,
                by: Some(8),
            },
        )
        .unwrap();
    Tree {
        c,
        rc,
        xtal,
        pll,
        sys,
        div,
        gate,
        aux,
    }
}

/// Req: TIME-013
#[test]
fn a_change_reports_exactly_the_downstream_nodes() {
    let Tree {
        mut c,
        rc,
        xtal,
        pll,
        sys,
        div,
        gate,
        aux,
    } = tree();
    assert_eq!(c.rate(gate), Some(mhz(4)));
    assert_eq!(c.rate(aux), Some(mhz(5)));
    let nodes = |v: &sim_clock::ClockChange| v.rates.iter().map(|r| r.node).collect::<Vec<_>>();
    let u = c.set(ns(1), sys, Setting::Select(3)).unwrap();
    assert_eq!(nodes(&u), [sys, div, gate]);
    assert_eq!(u.rates[2].before, Some(mhz(4)));
    assert_eq!(u.rates[2].after, Some(mhz(50)));
    // The RC oscillator feeds nothing now.
    let u = c.set(ns(2), rc, Setting::Rate(None)).unwrap();
    assert_eq!(nodes(&u), [rc]);
    let u = c.set(ns(3), xtal, Setting::Rate(None)).unwrap();
    assert_eq!(nodes(&u), [xtal, pll, sys, div, gate, aux]);
    assert!(u.rates.iter().all(|r| r.after.is_none()));
    let u = c.set(ns(4), gate, Setting::Open(false)).unwrap();
    assert!(u.rates.is_empty() && u.rephased.is_empty());
}

/// Req: TIME-003, TIME-013
#[test]
fn restart_and_phase_rules() {
    let Tree {
        mut c,
        xtal,
        aux,
        gate,
        div,
        ..
    } = tree();
    // 40 MHz: edges at 25, 50, ... ns. Divided by 8: 200, 400, ... ns.
    assert_eq!(c.ticks(aux, ns(199)), Some(0));
    assert_eq!(c.ticks(aux, ns(200)), Some(1));
    // Stopping at 390 ns drops the unfinished period. Restarting at 1000 ns gives 1200 ns.
    c.set(ns(390), xtal, Setting::Rate(None)).unwrap();
    assert_eq!(c.ticks(aux, ns(900)), Some(1));
    assert_eq!(c.time_of_tick(aux, 2), None);
    c.set(ns(1000), xtal, Setting::Rate(Some(mhz(40)))).unwrap();
    assert_eq!(c.ticks(aux, ns(1199)), Some(1));
    assert_eq!(c.time_of_tick(aux, 2), Some(ns(1200)));
    // A new ratio at 1210 ns counts from the last crystal edge at 1200: edge at 1250.
    c.set(ns(1210), aux, Setting::Divide(Some(2))).unwrap();
    assert_eq!(c.time_of_tick(aux, 3), Some(ns(1250)));

    // The gate keeps the phase of the 4 MHz divider, whose edges fall on multiples of 250 ns.
    c.set(ns(1300), gate, Setting::Open(false)).unwrap();
    assert_eq!(c.ticks(gate, ns(2000)), Some(5));
    c.set(ns(2100), gate, Setting::Open(true)).unwrap();
    assert_eq!(c.time_of_tick(gate, 6), Some(ns(2250)));
    assert_eq!(c.ticks(div, ns(2250)), Some(9));
    assert_eq!(c.ticks(gate, ns(2250)), Some(6));
}

/// Req: TIME-013
#[test]
fn equal_rate_switch_reports_a_new_phase() {
    let mut c = ClockTree::new();
    let a = c
        .add(
            "a",
            NodeKind::Source {
                rate: Some(mhz(10)),
            },
        )
        .unwrap();
    c.set(ns(30), a, Setting::Rate(Some(mhz(10)))).unwrap();
    let b = c
        .add(
            "b",
            NodeKind::Source {
                rate: Some(mhz(10)),
            },
        )
        .unwrap();
    let m = c
        .add(
            "m",
            NodeKind::Mux {
                inputs: vec![Some(a), Some(b)],
                select: 0,
            },
        )
        .unwrap();
    assert_eq!(c.time_of_tick(m, 1), Some(ns(100)));
    let u = c.set(ns(50), m, Setting::Select(1)).unwrap();
    assert!(u.rates.is_empty());
    assert_eq!(u.rephased, [m]);
    assert_eq!(c.time_of_tick(m, 1), Some(ns(130)));
}

/// Req: TIME-014
#[test]
fn invalid_settings_change_nothing() {
    let Tree {
        mut c,
        sys,
        div,
        pll,
        xtal,
        ..
    } = tree();
    let before = postcard::to_stdvec(&c).unwrap();
    let bad = [
        (sys, Setting::Select(2)),
        (sys, Setting::Select(9)),
        (div, Setting::Divide(Some(0))),
        (pll, Setting::Ratio(Some((1, 0)))),
        (pll, Setting::Ratio(Some((u64::MAX, 1)))),
        (sys, Setting::Open(true)),
    ];
    for b in bad {
        let step = [(xtal, Setting::Rate(Some(mhz(20)))), b];
        assert!(c.configure(ns(5), &step).is_err(), "{b:?}");
        assert_eq!(postcard::to_stdvec(&c).unwrap(), before);
    }
    assert!(matches!(
        c.add("sys", NodeKind::Source { rate: None }),
        Err(ClockError::DuplicateName(_))
    ));
    c.set(ns(5), xtal, Setting::Rate(None)).unwrap();
    assert!(matches!(
        c.set(ns(4), xtal, Setting::Rate(None)),
        Err(ClockError::InPast { .. })
    ));
}

/// 3 MHz has a period of 333333.33 ps, so a rounded period would drift.
/// Req: TIME-003, TIME-015
#[test]
fn no_drift_through_dividers_and_switches() {
    let mut c = ClockTree::new();
    let src = c
        .add(
            "src",
            NodeKind::Source {
                rate: Rate::hz(3_000_000),
            },
        )
        .unwrap();
    let d1 = c
        .add(
            "d1",
            NodeKind::Divider {
                input: src,
                by: Some(3),
            },
        )
        .unwrap();
    let d2 = c
        .add(
            "d2",
            NodeKind::Divider {
                input: d1,
                by: Some(1000),
            },
        )
        .unwrap();
    let gate = c
        .add(
            "g",
            NodeKind::Gate {
                input: d2,
                open: true,
            },
        )
        .unwrap();
    let hour = SimTime::from_ms(3_600_000).unwrap();
    assert_eq!(c.ticks(src, hour), Some(10_800_000_000));
    assert_eq!(c.ticks(d2, hour), Some(3_600_000));
    assert_eq!(c.time_of_tick(d2, 3_600_000), Some(hour));
    // Divider d1 toggles between 3 and 6 at every full millisecond, where all edges align.
    for ms in 1..=10_000u64 {
        let by = if ms % 2 == 1 { 6 } else { 3 };
        c.set(SimTime::from_ms(ms).unwrap(), d1, Setting::Divide(Some(by)))
            .unwrap();
    }
    // 1000 ticks in each even millisecond, 500 in each odd one.
    let end = SimTime::from_ms(10_000).unwrap();
    assert_eq!(c.ticks(d1, end), Some(5_000 * 1_000 + 5_000 * 500));
    assert_eq!(c.ticks(src, end), Some(30_000_000));
    // The divider by 1000 restarts each millisecond and completes only in the even ones.
    assert_eq!(c.ticks(gate, end), Some(5_000));
}

proptest! {
    /// Counts never go back, `time_of_tick` is the first instant with that count, and a
    /// restored snapshot continues identically. Req: TIME-003, SNAP-001
    #[test]
    fn counts_are_monotonic_and_exact(
        steps in proptest::collection::vec((0..6u8, 1..9u64, 1..400_000u64), 1..40)
    ) {
        let Tree { mut c, rc, xtal, pll, sys, div, gate, aux } = tree();
        let all = [rc, xtal, pll, sys, div, gate, aux];
        let mut now = T0;
        for (kind, v, dt) in steps {
            let before: Vec<_> = all.iter().map(|n| c.ticks(*n, now).unwrap()).collect();
            now = now.after(dt).unwrap();
            for (n, b) in all.iter().zip(before) {
                let count = c.ticks(*n, now).unwrap();
                prop_assert!(count >= b);
                if let Some(at) = c.time_of_tick(*n, count + 1) {
                    prop_assert!(at > now);
                    prop_assert_eq!(c.ticks(*n, at), Some(count + 1));
                    prop_assert_eq!(c.ticks(*n, SimTime(at.0 - 1)), Some(count));
                }
            }
            let setting = match kind {
                0 => (xtal, Setting::Rate((v > 2).then(|| Rate::new(v * 10_000_000, 7).unwrap()))),
                1 => (sys, Setting::Select([0, 1, 3][v as usize % 3])),
                2 => (div, Setting::Divide((v > 1).then_some(v))),
                3 => (gate, Setting::Open(v % 2 == 0)),
                4 => (pll, Setting::Ratio((v > 2).then_some((v, 3)))),
                _ => (rc, Setting::Rate((v > 2).then(|| mhz(v)))),
            };
            let counts: Vec<_> = all.iter().map(|n| c.ticks(*n, now)).collect();
            let mut back: ClockTree =
                postcard::from_bytes(&postcard::to_stdvec(&c).unwrap()).unwrap();
            let change = c.set(now, setting.0, setting.1).unwrap();
            prop_assert_eq!(&back.set(now, setting.0, setting.1).unwrap(), &change);
            prop_assert_eq!(postcard::to_stdvec(&back).unwrap(), postcard::to_stdvec(&c).unwrap());
            // The switch itself neither adds nor removes an edge.
            for (n, count) in all.iter().zip(counts) {
                prop_assert_eq!(c.ticks(*n, now), count);
            }
        }
    }
}
