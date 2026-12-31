//! Runs and edges of hand-made waves.
use sim_kernel::SimTime;
use sim_nets::Logic::{self, *};
use sim_trace::*;

/// A wave from 0 to 100 ps. `None` is a gap.
fn wave(initial: Option<Logic>, points: &[(u64, Option<Logic>)]) -> Wave {
    let point = |(i, &(ps, l)): (usize, &(u64, Option<Logic>))| Point {
        time: SimTime(ps),
        seq: i as u64,
        state: l.map(State::digital),
    };
    Wave {
        start: SimTime::ZERO,
        end: SimTime(100),
        initial: initial.map(State::digital),
        points: points.iter().enumerate().map(point).collect(),
    }
}
fn span(from: u64, to: u64) -> Span {
    Span::new(SimTime(from), SimTime(to))
}
/// from, to, level, starts, ends
type Row = (u64, u64, Level, bool, bool);
fn rows(w: &Wave, s: Span) -> Vec<Row> {
    let row = |r: Run| (r.span.from.0, r.span.to.0, r.level, r.starts, r.ends);
    w.runs(s).into_iter().map(row).collect()
}
const LO: Level = Level::Known(false);
const HI: Level = Level::Known(true);

/// Reference: Req: SCN-013, plans/20261230_215228_e200-sim-parallel-build.md
#[test]
fn an_edge_counts_at_the_start_of_an_interval_and_not_at_its_end() {
    let w = wave(Some(Low), &[(10, Some(High)), (20, Some(Low))]);
    let inside = [(10, 20, HI, true, false)];
    assert_eq!(rows(&w, span(10, 20)), inside);
    let whole = [
        (9, 10, LO, false, true),
        (10, 20, HI, true, true),
        (20, 21, LO, true, false),
    ];
    assert_eq!(rows(&w, span(9, 21)), whole);
    assert_eq!(Run::edges(&w.runs(span(10, 20)), EdgeKind::Any).len(), 1);
    assert_eq!(Run::edges(&w.runs(span(9, 21)), EdgeKind::Any).len(), 2);
    assert_eq!(
        Run::edges(&w.runs(span(9, 21)), EdgeKind::Falling)[0].point,
        Some(1)
    );
}

#[test]
fn unknown_high_z_and_gaps_are_not_edges() {
    let w = wave(
        None,
        &[
            (10, Some(Low)),
            (20, Some(HighZ)),
            (30, Some(High)),
            (40, None),
            (50, Some(Low)),
            (60, Some(Unknown)),
        ],
    );
    let runs = w.runs(span(0, 70));
    assert!(Run::edges(&runs, EdgeKind::Any).is_empty());
    let levels: Vec<_> = runs.iter().map(|r| r.level).collect();
    assert_eq!(
        levels,
        [
            Level::Missing,
            LO,
            Level::HighZ,
            HI,
            Level::Missing,
            LO,
            Level::Unknown
        ]
    );
    let doubt = Run::doubt(&runs).unwrap();
    assert_eq!((doubt.at.0, doubt.level), (0, Level::Missing));
    assert_eq!(
        Run::doubt(&w.runs(span(12, 25))).unwrap().level,
        Level::HighZ
    );
    assert_eq!(Run::doubt(&w.runs(span(12, 20))), None);
}

#[test]
fn time_outside_the_record_is_missing() {
    let mut w = wave(Some(High), &[]);
    w.start = SimTime(10);
    let want = [
        (5, 10, Level::Missing, false, false),
        (10, 100, HI, false, false),
        (100, 120, Level::Missing, false, false),
    ];
    assert_eq!(rows(&w, span(5, 120)), want);
    assert_eq!(w.level_at(SimTime(9)), Level::Missing);
    assert_eq!(w.level_at(SimTime(10)), HI);
    assert_eq!(w.level_at(SimTime(99)), HI);
    assert_eq!(w.level_at(SimTime(100)), Level::Missing);
    let at: Vec<_> = w.states(span(5, 120)).iter().map(|s| s.0.0).collect();
    assert_eq!(at, [5, 10, 100]);
}

#[test]
fn a_pulse_of_zero_width_is_kept() {
    let w = wave(Some(Low), &[(10, Some(High)), (10, Some(Low))]);
    let runs = w.runs(span(10, 20));
    let whole: Vec<_> = runs.iter().filter(|r| r.whole()).collect();
    assert_eq!(whole.len(), 1);
    assert_eq!((whole[0].span.ps(), whole[0].level), (0, HI));
    assert_eq!(w.level_at(SimTime(10)), LO);
}

#[test]
fn contention_and_repeated_levels() {
    let mut w = wave(Some(Low), &[(10, Some(High)), (20, Some(High))]);
    assert_eq!(rows(&w, span(15, 30)), [(15, 30, HI, false, false)]);
    w.points[1].state = Some(State {
        contention: true,
        ..State::digital(High)
    });
    let want = [
        (15, 20, HI, false, false),
        (20, 30, Level::Contention, false, false),
    ];
    assert_eq!(rows(&w, span(15, 30)), want);
}
