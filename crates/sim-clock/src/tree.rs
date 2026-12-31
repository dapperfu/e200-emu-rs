use serde::{Deserialize, Serialize};
use sim_kernel::{Rate, SimTime, TickClock};
use std::collections::BTreeMap;
use std::fmt;

/// A clock node. Valid only for the tree that created it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct NodeId(u32);

impl NodeId {
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// `None` in a setting means stopped, disabled or unlocked.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum NodeKind {
    /// An oscillator, an external clock, or a generator whose model computes the rate.
    Source {
        rate: Option<Rate>,
    },
    /// `inputs` is indexed by the select value. `None` marks a reserved select value.
    Mux {
        inputs: Vec<Option<NodeId>>,
        select: usize,
    },
    Divider {
        input: NodeId,
        by: Option<u64>,
    },
    Gate {
        input: NodeId,
        open: bool,
    },
    /// Output is the input rate times `ratio.0 / ratio.1`, not phase-aligned with the input.
    Pll {
        input: NodeId,
        ratio: Option<(u64, u64)>,
    },
}

/// A new value for the adjustable part of a node.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Setting {
    Rate(Option<Rate>),
    Select(usize),
    Divide(Option<u64>),
    Open(bool),
    Ratio(Option<(u64, u64)>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RateChange {
    pub node: NodeId,
    pub before: Option<Rate>,
    pub after: Option<Rate>,
}

/// The effect of one configuration step, in node order.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClockChange {
    /// Exactly the nodes whose rate changed.
    pub rates: Vec<RateChange>,
    /// Nodes that keep their rate but whose edges moved, such as after a switch between two
    /// sources of equal frequency. Pending tick events on them must be rescheduled.
    pub rephased: Vec<NodeId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClockError {
    DuplicateName(String),
    UnknownNode(NodeId),
    /// The setting does not fit the kind of node.
    WrongKind(NodeId),
    /// The select value is reserved or out of range.
    ReservedSelect {
        node: NodeId,
        select: usize,
    },
    /// A zero ratio, or a frequency outside the exact range.
    InvalidRate(NodeId),
    InPast {
        last: SimTime,
        requested: SimTime,
    },
    Full,
}

impl fmt::Display for ClockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateName(n) => write!(f, "clock name {n:?} is already used"),
            Self::UnknownNode(n) => write!(f, "no clock node with handle {}", n.0),
            Self::WrongKind(n) => write!(f, "setting does not apply to clock node {}", n.0),
            Self::ReservedSelect { node, select } => {
                write!(f, "clock node {} has no input for select {select}", node.0)
            }
            Self::InvalidRate(n) => write!(f, "clock node {} has no representable rate", n.0),
            Self::InPast { last, requested } => {
                write!(
                    f,
                    "clock change at {requested} is before the last one at {last}"
                )
            }
            Self::Full => f.write_str("too many clock nodes for 32-bit handles"),
        }
    }
}
impl std::error::Error for ClockError {}

/// Every `stride`-th edge of a root clock, counted from its edge `first`.
///
/// Purpose: Give a divided clock the exact edges of its root.
/// Rationale: An epoch rounded to picoseconds at each divider would add an error per stage.
/// Reference: Req: TIME-003, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Edges {
    root: TickClock,
    first: u64,
    stride: u64,
}

impl Edges {
    fn start(now: SimTime, rate: Rate) -> Self {
        Edges {
            root: TickClock::new(now, rate),
            first: 0,
            stride: 1,
        }
    }
    fn rate(self) -> Option<Rate> {
        self.root.rate().divided_by(self.stride)
    }
    fn ticks_at(self, t: SimTime) -> u64 {
        self.root
            .ticks_at(t)
            .saturating_sub(self.first)
            .checked_div(self.stride)
            .unwrap_or(0)
    }
    fn root_index(self, n: u64) -> Option<u64> {
        n.checked_mul(self.stride)?.checked_add(self.first)
    }
    fn divided(self, now: SimTime, by: u64) -> Option<Self> {
        let out = Edges {
            root: self.root,
            first: self.root_index(self.ticks_at(now))?,
            stride: self.stride.checked_mul(by).filter(|s| *s != 0)?,
        };
        out.rate().map(|_| out)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Node {
    name: String,
    kind: NodeKind,
    edges: Option<Edges>,
    /// Edges counted before `since`, the start of the current running segment.
    base: u64,
    since: SimTime,
}

impl Node {
    fn ticks(&self, t: SimTime) -> u64 {
        self.edges.map_or(self.base, |e| {
            let passed = e.ticks_at(t).saturating_sub(e.ticks_at(self.since));
            self.base.saturating_add(passed)
        })
    }
    fn rate(&self) -> Option<Rate> {
        self.edges.and_then(Edges::rate)
    }
}

/// The clock tree of one device. A node's inputs must exist before it, so there are no loops
/// and node order is evaluation order.
///
/// Reference: Req: TIME-013, TIME-014, TIME-015, TIME-016, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ClockTree {
    nodes: Vec<Node>,
    names: BTreeMap<String, NodeId>,
    last: SimTime,
}

impl ClockTree {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a node that runs from the time of the latest change.
    pub fn add(&mut self, name: &str, kind: NodeKind) -> Result<NodeId, ClockError> {
        let id = NodeId(u32::try_from(self.nodes.len()).map_err(|_| ClockError::Full)?);
        if self.names.contains_key(name) {
            return Err(ClockError::DuplicateName(name.to_owned()));
        }
        let inputs = match &kind {
            NodeKind::Source { .. } => &[][..],
            NodeKind::Mux { inputs, .. } => inputs,
            NodeKind::Divider { input, .. }
            | NodeKind::Gate { input, .. }
            | NodeKind::Pll { input, .. } => &[Some(*input)],
        };
        for i in inputs.iter().flatten() {
            self.node(*i)?;
        }
        let edges = self.evaluate(id, &kind, self.last)?;
        self.nodes.push(Node {
            name: name.to_owned(),
            kind,
            edges,
            base: 0,
            since: self.last,
        });
        self.names.insert(name.to_owned(), id);
        Ok(id)
    }

    pub fn id(&self, name: &str) -> Option<NodeId> {
        self.names.get(name).copied()
    }
    pub fn name(&self, id: NodeId) -> Option<&str> {
        self.nodes.get(id.index()).map(|n| n.name.as_str())
    }
    pub fn kind(&self, id: NodeId) -> Option<&NodeKind> {
        self.nodes.get(id.index()).map(|n| &n.kind)
    }
    /// The current rate, or `None` while the clock is stopped.
    pub fn rate(&self, id: NodeId) -> Option<Rate> {
        self.nodes.get(id.index())?.rate()
    }
    /// Edges the node has produced up to and including `t`. Times before the latest change of
    /// the node return the count at that change.
    pub fn ticks(&self, id: NodeId, t: SimTime) -> Option<u64> {
        self.nodes.get(id.index()).map(|n| n.ticks(t))
    }
    /// When the node's count reaches `count` if nothing changes. `None` when the clock is
    /// stopped, the count was reached before the latest change, or the time is out of range.
    pub fn time_of_tick(&self, id: NodeId, count: u64) -> Option<SimTime> {
        let node = self.nodes.get(id.index())?;
        let edges = node.edges?;
        let ahead = count.checked_sub(node.base).filter(|n| *n != 0)?;
        let n = edges.ticks_at(node.since).checked_add(ahead)?;
        edges.root.edge(edges.root_index(n)?).ok()
    }

    pub fn set(
        &mut self,
        now: SimTime,
        node: NodeId,
        setting: Setting,
    ) -> Result<ClockChange, ClockError> {
        self.configure(now, &[(node, setting)])
    }

    /// Purpose: Apply several settings as one step, such as a mode transition.
    /// Rationale: Works on a copy, so an invalid setting leaves the tree unchanged.
    /// Reference: Req: TIME-014, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn configure(
        &mut self,
        now: SimTime,
        settings: &[(NodeId, Setting)],
    ) -> Result<ClockChange, ClockError> {
        if now < self.last {
            return Err(ClockError::InPast {
                last: self.last,
                requested: now,
            });
        }
        let mut next = self.clone();
        next.last = now;
        for (id, setting) in settings {
            next.node(*id)?;
            next.nodes[id.index()].kind.apply(*id, *setting)?;
        }
        let mut change = ClockChange::default();
        for (i, old) in self.nodes.iter().enumerate() {
            let id = NodeId(i as u32);
            let kind = &next.nodes[i].kind;
            let input_moved = kind
                .input()
                .is_some_and(|n| next.nodes[n.index()].edges != self.nodes[n.index()].edges);
            if *kind == old.kind && !input_moved {
                continue;
            }
            let edges = next.evaluate(id, kind, now)?;
            if edges == old.edges {
                continue;
            }
            let node = &mut next.nodes[i];
            node.base = old.ticks(now);
            node.since = now;
            node.edges = edges;
            let (before, after) = (old.rate(), node.rate());
            if before == after {
                change.rephased.push(id);
            } else {
                change.rates.push(RateChange {
                    node: id,
                    before,
                    after,
                });
            }
        }
        *self = next;
        Ok(change)
    }

    fn node(&self, id: NodeId) -> Result<&Node, ClockError> {
        self.nodes
            .get(id.index())
            .ok_or(ClockError::UnknownNode(id))
    }

    /// The edges `kind` produces when it (re)starts at `now`.
    fn evaluate(
        &self,
        id: NodeId,
        kind: &NodeKind,
        now: SimTime,
    ) -> Result<Option<Edges>, ClockError> {
        if let NodeKind::Mux { inputs, select } = kind
            && inputs.get(*select).copied().flatten().is_none()
        {
            return Err(ClockError::ReservedSelect {
                node: id,
                select: *select,
            });
        }
        let input = match kind.input() {
            Some(n) => self.node(n)?.edges,
            None => None,
        };
        let bad = ClockError::InvalidRate(id);
        Ok(match kind {
            NodeKind::Source { rate } => rate.map(|r| Edges::start(now, r)),
            NodeKind::Mux { .. } => input,
            NodeKind::Gate { open, .. } => input.filter(|_| *open),
            NodeKind::Divider { by, .. } => {
                if *by == Some(0) {
                    return Err(bad);
                }
                match (input, by) {
                    (Some(e), Some(by)) => Some(e.divided(now, *by).ok_or(bad)?),
                    _ => None,
                }
            }
            NodeKind::Pll { ratio, .. } => {
                if ratio.is_some_and(|(m, d)| m == 0 || d == 0) {
                    return Err(bad);
                }
                match (input.and_then(Edges::rate), ratio) {
                    (Some(r), Some((m, d))) => Some(Edges::start(now, r.scale(*m, *d).ok_or(bad)?)),
                    _ => None,
                }
            }
        })
    }
}

impl NodeKind {
    /// The input that currently feeds the node.
    fn input(&self) -> Option<NodeId> {
        match self {
            Self::Source { .. } => None,
            Self::Mux { inputs, select } => inputs.get(*select).copied().flatten(),
            Self::Divider { input, .. } | Self::Gate { input, .. } | Self::Pll { input, .. } => {
                Some(*input)
            }
        }
    }

    fn apply(&mut self, id: NodeId, setting: Setting) -> Result<(), ClockError> {
        match (self, setting) {
            (Self::Source { rate }, Setting::Rate(v)) => *rate = v,
            (Self::Mux { select, .. }, Setting::Select(v)) => *select = v,
            (Self::Divider { by, .. }, Setting::Divide(v)) => *by = v,
            (Self::Gate { open, .. }, Setting::Open(v)) => *open = v,
            (Self::Pll { ratio, .. }, Setting::Ratio(v)) => *ratio = v,
            _ => return Err(ClockError::WrongKind(id)),
        }
        Ok(())
    }
}
