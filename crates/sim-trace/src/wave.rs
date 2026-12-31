use serde::{Deserialize, Serialize};
use sim_kernel::SimTime;
use sim_nets::Logic;
use std::fmt;

/// The observed state of a channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    pub logic: Logic,
    pub microvolts: Option<i64>,
    pub contention: bool,
}

impl State {
    pub const fn digital(logic: Logic) -> Self {
        State {
            logic,
            microvolts: None,
            contention: false,
        }
    }
}

/// A change of a channel. `state` is `None` where the recording has a gap: the channel is not
/// observed from here to its next point.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Point {
    pub time: SimTime,
    /// Position in the order of all captured edges.
    pub seq: u64,
    pub state: Option<State>,
}

/// The record of one channel from `start` up to, but not including, `end`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wave {
    pub start: SimTime,
    pub end: SimTime,
    /// The state at `start`, or `None` when it is not known.
    pub initial: Option<State>,
    /// Changes in time order.
    pub points: Vec<Point>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Channel {
    /// Endpoint name, such as `dut.PA4` or `net:pwm`.
    pub name: String,
    pub wave: Wave,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trace {
    pub channels: Vec<Channel>,
}

impl Trace {
    pub fn channel(&self, name: &str) -> Option<&Channel> {
        self.channels.iter().find(|c| c.name == name)
    }
    /// All points with their channel index, in capture order.
    pub(crate) fn merged(&self) -> Vec<(usize, &Point)> {
        let mut all: Vec<_> = self
            .channels
            .iter()
            .enumerate()
            .flat_map(|(i, c)| c.wave.points.iter().map(move |p| (i, p)))
            .collect();
        all.sort_by_key(|(i, p)| (p.time, p.seq, *i));
        all
    }
    pub(crate) fn bounds(&self) -> (SimTime, SimTime) {
        let start = self.channels.iter().map(|c| c.wave.start).min();
        let end = self.channels.iter().map(|c| c.wave.end).max();
        (start.unwrap_or_default(), end.unwrap_or_default())
    }
}

/// A half-open interval `[from, to)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Span {
    pub from: SimTime,
    pub to: SimTime,
}

impl Span {
    pub const fn new(from: SimTime, to: SimTime) -> Self {
        Span { from, to }
    }
    pub const fn ps(self) -> u64 {
        self.to.0.saturating_sub(self.from.0)
    }
}

/// What a channel shows for a while.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Level {
    /// Low or High.
    Known(bool),
    HighZ,
    Unknown,
    /// Drivers fight, so the level is not known.
    Contention,
    /// No observation: before the capture, after the end of the run, or in a gap.
    Missing,
}

impl Level {
    pub fn of(state: Option<State>) -> Self {
        match state {
            None => Level::Missing,
            Some(s) if s.contention => Level::Contention,
            Some(s) => match s.logic {
                Logic::Low => Level::Known(false),
                Logic::High => Level::Known(true),
                Logic::HighZ => Level::HighZ,
                Logic::Unknown => Level::Unknown,
            },
        }
    }
    pub fn known(self) -> Option<bool> {
        match self {
            Level::Known(high) => Some(high),
            _ => None,
        }
    }
}

impl fmt::Display for Level {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Level::Known(false) => "low",
            Level::Known(true) => "high",
            Level::HighZ => "high-z",
            Level::Unknown => "unknown",
            Level::Contention => "contention",
            Level::Missing => "not observed",
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EdgeKind {
    Rising,
    Falling,
    Any,
}

impl EdgeKind {
    fn matches(self, high: bool) -> bool {
        match self {
            EdgeKind::Rising => high,
            EdgeKind::Falling => !high,
            EdgeKind::Any => true,
        }
    }
}

impl fmt::Display for EdgeKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            EdgeKind::Rising => "rising",
            EdgeKind::Falling => "falling",
            EdgeKind::Any => "any",
        })
    }
}

/// A stretch of constant level inside a measured interval.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run {
    pub span: Span,
    pub level: Level,
    /// The run begins with an edge between Low and High inside the interval.
    pub starts: bool,
    /// The run ends with an edge between Low and High inside the interval.
    pub ends: bool,
    /// Index of the point that began the run.
    pub point: Option<usize>,
}

/// The first stretch that keeps a measurement from being certain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Doubt {
    pub at: SimTime,
    pub level: Level,
}

impl Wave {
    /// Purpose: Split an interval into runs of constant level, the basis of every measurement.
    ///
    /// An edge is certain only between Low and High. A change from or to any other level leaves
    /// the number of real edges open, so it begins a run without `starts`.
    ///
    /// Reference: Req: SCN-008, SCN-009, SCN-013, SCN-014, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn runs(&self, span: Span) -> Vec<Run> {
        let head = (self.start, None, Level::of(self.initial));
        let body = self
            .points
            .iter()
            .enumerate()
            .filter(|(_, p)| p.time >= self.start && p.time < self.end)
            .map(|(i, p)| (p.time, Some(i), Level::of(p.state)));
        let tail = (self.end, None, Level::Missing);

        let mut open = Run {
            span,
            level: Level::Missing,
            starts: false,
            ends: false,
            point: None,
        };
        let mut out = vec![];
        for (time, point, level) in std::iter::once(head).chain(body).chain([tail]) {
            if time >= span.to {
                break;
            }
            if level == open.level {
                continue;
            }
            if time < span.from {
                (open.level, open.point) = (level, point);
                continue;
            }
            let edge = level.known().is_some() && open.level.known().is_some();
            open.span.to = time;
            open.ends = edge;
            // The level before an interval that opens with a change is not part of it.
            if time > span.from || open.starts || !out.is_empty() {
                out.push(open);
            }
            open = Run {
                span: Span::new(time, span.to),
                level,
                starts: edge,
                ends: false,
                point,
            };
        }
        out.push(open);
        out
    }

    /// The state after every event at `time`, and the point that set it.
    pub fn state_at(&self, time: SimTime) -> (Option<State>, Option<usize>) {
        if time < self.start || time >= self.end {
            return (None, None);
        }
        match self.points.partition_point(|p| p.time <= time) {
            0 => (self.initial, None),
            n => (self.points[n - 1].state, Some(n - 1)),
        }
    }

    pub fn level_at(&self, time: SimTime) -> Level {
        Level::of(self.state_at(time).0)
    }

    /// States that hold in `span`, each with the time it begins there and its point.
    pub fn states(&self, span: Span) -> Vec<(SimTime, Option<State>, Option<usize>)> {
        let (state, point) = self.state_at(span.from);
        let mut out = vec![(span.from, state, point)];
        out.extend(self.points.iter().enumerate().filter_map(|(i, p)| {
            (p.time > span.from && p.time < span.to && p.time >= self.start && p.time < self.end)
                .then_some((p.time, p.state, Some(i)))
        }));
        if span.from < self.start && self.start < span.to {
            let at = out.partition_point(|(t, ..)| *t < self.start);
            out.insert(at, (self.start, self.initial, None));
        }
        if self.end > span.from && self.end < span.to {
            out.push((self.end, None, None));
        }
        out
    }
}

impl Run {
    /// The runs that begin with a certain edge of the wanted kind.
    pub fn edges(runs: &[Run], kind: EdgeKind) -> Vec<Run> {
        let wanted = |r: &&Run| r.starts && r.level.known().is_some_and(|h| kind.matches(h));
        runs.iter().filter(wanted).copied().collect()
    }
    /// The first run whose level is neither Low nor High.
    pub fn doubt(runs: &[Run]) -> Option<Doubt> {
        runs.iter()
            .find(|r| r.level.known().is_none())
            .map(|r| Doubt {
                at: r.span.from,
                level: r.level,
            })
    }
    /// The run is a whole pulse: both its edges are inside the interval.
    pub fn whole(&self) -> bool {
        self.starts && self.ends
    }
}
