//! A loop that only counts: its state never repeats, but many rounds have a known result.
use crate::system::System;
use e200_core::Core;
use e200_isa::{CacheOp, CpuState, Exception, ExecEnv, Flow, Op, SyncOp, TlbOp};
use e200_memory::Width;
use std::cmp::Ordering;

/// More instructions than any loop that does nothing but count.
pub const LONGEST: usize = 32;

/// Where a round takes a value from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    Register(u32),
    /// The condition register.
    Flags,
    /// A word of RAM.
    Cell(u32),
}

/// What is known about a value in every round.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Value {
    /// It is the same each time.
    Constant(u32),
    /// What a place held when the round began, plus a constant.
    From(Place, u32),
}

/// The registers and flags that an instruction without a memory access uses.
struct Uses {
    to: Option<u32>,
    from: [Option<u32>; 2],
    flags: bool,
}

fn uses(op: &Op) -> Option<Uses> {
    let [a, b, c, d, ..] = op.args;
    let of = |to, from, flags| Some(Uses { to, from, flags });
    match op.def.id {
        "vle16.se_li" | "vle16.se_bmaski" | "vle32.e_li" | "vle32.e_lis" => {
            of(Some(a), [None, None], false)
        }
        "vle16.se_extzb" | "vle16.se_extzh" | "vle16.se_andi" | "vle16.se_srwi"
        | "vle16.se_slwi" | "vle32.e_rlwinm" => of(Some(a), [Some(b), None], false),
        "vle32.e_slwi" | "vle32.e_srwi" | "vle32.e_andi" | "vle32.e_and2i." => {
            of(Some(a), [Some(b), None], d != 0)
        }
        "vle16.se_bclri" | "vle16.se_bseti" => of(Some(a), [Some(a), None], false),
        "vle16.se_and" => of(Some(a), [Some(b), Some(c)], d != 0),
        "vle16.se_btsti" => of(None, [Some(a), None], true),
        "vle16.se_cmpi" | "vle16.se_cmpli" | "vle32.e_cmpi" | "vle32.e_cmpli"
        | "vle32.e_cmp16i" | "vle32.e_cmpl16i" => of(None, [Some(b), None], true),
        "vle16.se_cmp" | "vle16.se_cmpl" => of(None, [Some(b), Some(c)], true),
        _ => None,
    }
}

/// What one round does, as seen from one of its instructions.
struct Effect {
    /// Runs through the round ahead of the core.
    cpu: CpuState,
    /// Every place that the round uses, with its value at the end.
    ends: Vec<(Place, Value)>,
    /// The present contents of the words that the round uses.
    words: Vec<(u32, u32)>,
    /// Places that must not change, because an address or a decision depends on them.
    fixed: Vec<Place>,
    /// Slot and offset of each register of a peripheral that the round reads.
    polls: Vec<(usize, u32)>,
    tests: Vec<Test>,
}

/// A comparison of a value that grows with one that does not.
struct Test {
    /// The value is what this place held when the round began, plus `more`.
    grows: Place,
    more: u32,
    /// Both sides in the first round.
    now: u32,
    with: u32,
    signed: bool,
}

impl Test {
    fn wide(&self, v: u32) -> i64 {
        match self.signed {
            true => i64::from(v as i32),
            false => i64::from(v),
        }
    }
    /// How many rounds have the result of the first. The value is `second` in the second round, and
    /// grows by `step` in each after that.
    fn rounds(&self, second: u32, step: i32) -> u64 {
        let (second, with) = (self.wide(second), self.wide(self.with));
        let order = self.wide(self.now).cmp(&with);
        if second.cmp(&with) != order {
            return 1;
        }
        let (least, most) = match self.signed {
            true => (i64::from(i32::MIN), i64::from(i32::MAX)),
            false => (0, i64::from(u32::MAX)),
        };
        // The last value before the result changes or the value wraps.
        let last = match (step.signum(), order) {
            (0, _) => return u64::MAX,
            (1, Ordering::Less) => with - 1,
            (1, Ordering::Greater) => most,
            (-1, Ordering::Greater) => with + 1,
            (-1, Ordering::Less) => least,
            _ => second,
        };
        2 + ((last - second) / i64::from(step)) as u64
    }
}

impl Effect {
    fn get(&mut self, p: Place) -> Value {
        if let Some(e) = self.ends.iter().find(|e| e.0 == p) {
            return e.1;
        }
        self.ends.push((p, Value::From(p, 0)));
        Value::From(p, 0)
    }
    fn set(&mut self, p: Place, v: Value) {
        self.get(p);
        for e in self.ends.iter_mut().filter(|e| e.0 == p) {
            e.1 = v;
        }
    }
    /// Demands that a place holds the same value at this point of each round.
    fn fix(&mut self, p: Place) {
        if let Value::From(from, _) = self.get(p) {
            self.fixed.push(from);
        }
    }

    /// Adds one instruction, and moves the PC.
    fn add(&mut self, op: &Op, sys: &System) -> Option<()> {
        use Place::{Flags, Register};
        let [a, b, c, d, ..] = op.args;
        let mut next = op.next_pc();
        match op.def.id {
            "vle16.se_lwz" | "vle32.e_lwz" | "vle16.se_stw" | "vle32.e_stw" => {
                // Register 0 means zero in the long forms, and `d` asks for an update.
                if d != 0 || op.def.width == 32 && b == 0 {
                    return None;
                }
                self.fix(Register(b));
                let address = self.cpu.gpr(b).wrapping_add(c);
                self.access(op.def.timing == "store", a, address, sys)?;
            }
            "vle16.se_addi" | "vle32.e_add16i" | "vle16.se_subi" | "vle16.se_mr" => {
                let old = self.cpu.gpr(b);
                let v = self.get(Register(b));
                if d != 0 {
                    return None;
                }
                self.run(op)?;
                let grown = self.cpu.gpr(a).wrapping_sub(old);
                let v = match v {
                    Value::Constant(_) => Value::Constant(self.cpu.gpr(a)),
                    Value::From(p, n) => Value::From(p, n.wrapping_add(grown)),
                };
                self.set(Register(a), v);
            }
            "vle16.se_b" | "vle32.e_b" if c == 0 => next = self.run(op)?,
            // Not the forms that count in CTR.
            "vle16.se_bc" | "vle32.e_bc" if a < 2 && d == 0 => {
                self.fix(Flags);
                next = self.run(op)?;
            }
            _ => {
                let uses = uses(op)?;
                if self.compare(op) {
                    self.run(op)?;
                    self.set(Flags, Value::Constant(self.cpu.cr));
                    self.cpu.pc = next;
                    return Some(());
                }
                uses.from
                    .iter()
                    .flatten()
                    .for_each(|r| self.fix(Register(*r)));
                if uses.flags {
                    self.fix(Flags);
                }
                self.run(op)?;
                if let Some(r) = uses.to {
                    self.set(Register(r), Value::Constant(self.cpu.gpr(r)));
                }
                if uses.flags {
                    self.set(Flags, Value::Constant(self.cpu.cr));
                }
            }
        }
        self.cpu.pc = next;
        Some(())
    }

    /// Notes a comparison with a value that may grow. False for any other instruction, and for a
    /// comparison of two such values.
    fn compare(&mut self, op: &Op) -> bool {
        let [_, a, b, ..] = op.args;
        let (signed, long) = match op.def.id {
            "vle16.se_cmp" => (true, true),
            "vle16.se_cmpl" => (false, true),
            "vle16.se_cmpi" | "vle32.e_cmpi" | "vle32.e_cmp16i" => (true, false),
            "vle16.se_cmpli" | "vle32.e_cmpli" | "vle32.e_cmpl16i" => (false, false),
            _ => return false,
        };
        let left = (self.get(Place::Register(a)), self.cpu.gpr(a));
        let right = match long {
            true => (self.get(Place::Register(b)), self.cpu.gpr(b)),
            false => (Value::Constant(b), b),
        };
        let (grows, more, now, with) = match (left, right) {
            ((Value::From(p, n), now), (Value::Constant(_), with))
            | ((Value::Constant(_), with), (Value::From(p, n), now)) => (p, n, now, with),
            _ => return false,
        };
        self.fix(Place::Flags);
        self.tests.push(Test {
            grows,
            more,
            now,
            with,
            signed,
        });
        true
    }

    /// Lets the instruction itself work on the registers. The answer is the next address.
    fn run(&mut self, op: &Op) -> Option<u32> {
        match op.execute(&mut self.cpu, &mut Nowhere).ok()? {
            Flow::Next => Some(op.next_pc()),
            Flow::Branch(to) => Some(to),
            _ => None,
        }
    }

    fn access(&mut self, store: bool, r: u32, address: u32, sys: &System) -> Option<()> {
        let register = Place::Register(r);
        if !address.is_multiple_of(4) {
            return None;
        }
        if !sys.is_plain(address) {
            let at = sys.steady_register(address).filter(|_| !store)?;
            let value = sys.look(address, Width::Word)? as u32;
            self.polls.push(at);
            self.cpu.set_gpr(r, value);
            self.set(register, Value::Constant(value));
            return Some(());
        }
        let cell = Place::Cell(address);
        let at = match self.words.iter().position(|w| w.0 == address) {
            Some(at) => at,
            None => {
                let value = sys.look(address, Width::Word)? as u32;
                self.words.push((address, value));
                self.words.len() - 1
            }
        };
        if store {
            self.words[at].1 = self.cpu.gpr(r);
            let v = self.get(register);
            self.set(cell, v);
        } else {
            self.cpu.set_gpr(r, self.words[at].1);
            let v = self.get(cell);
            self.set(register, v);
        }
        Some(())
    }

    /// By how much the place grows in each round.
    fn step(&self, p: Place) -> Option<u32> {
        match self.end(p)? {
            Value::From(from, n) if from == p => Some(n),
            _ => None,
        }
    }
    /// Whether [`Self::after`] is right for each place.
    fn is_linear(&self, core: &Core) -> bool {
        self.fixed
            .iter()
            .all(|p| self.step(*p) == Some(0) || self.stays(*p, core))
            && self.ends.iter().all(|(_, v)| match v {
                Value::Constant(_) => true,
                Value::From(from, _) => self.step(*from).is_some(),
            })
    }
    /// How many rounds take the same decisions.
    fn rounds(&self) -> u64 {
        let of = |t: &Test| {
            // A copy of a counter follows it from the second round on.
            let step = match self.end(t.grows)? {
                Value::Constant(_) => 0,
                Value::From(from, _) => self.step(from)?,
            };
            Some(t.rounds(self.held(t.grows)?.wrapping_add(t.more), step as i32))
        };
        self.tests
            .iter()
            .map(|t| of(t).unwrap_or(1))
            .min()
            .unwrap_or(u64::MAX)
    }
    fn end(&self, p: Place) -> Option<Value> {
        self.ends.iter().find(|e| e.0 == p).map(|e| e.1)
    }
    /// What the place holds after one round.
    fn held(&self, p: Place) -> Option<u32> {
        match p {
            Place::Register(r) => Some(self.cpu.gpr(r)),
            Place::Flags => Some(self.cpu.cr),
            Place::Cell(a) => self.words.iter().find(|w| w.0 == a).map(|w| w.1),
        }
    }
    /// Whether the round sets the place to what it held before.
    fn stays(&self, p: Place, core: &Core) -> bool {
        let old = match p {
            Place::Register(r) => core.cpu.gpr(r),
            Place::Flags => core.cpu.cr,
            Place::Cell(_) => return false,
        };
        self.ends.contains(&(p, Value::Constant(old)))
    }
    /// A value after `times` rounds, at least one. `old` is what its source holds now.
    fn after(&self, v: Value, times: u32, old: impl Fn(Place) -> Option<u32>) -> Option<u32> {
        match v {
            Value::Constant(n) => Some(n),
            // In the last round the source has grown once less.
            Value::From(from, n) => {
                let grown = self.step(from)?.wrapping_mul(times.wrapping_sub(1));
                Some(old(from)?.wrapping_add(grown).wrapping_add(n))
            }
        }
    }
}

/// Services for instructions that use none.
struct Nowhere;

fn refuse<T>() -> Result<T, Exception> {
    let what = "a memory access outside of a run".into();
    Err(Exception::Unsupported { what })
}

impl ExecEnv for Nowhere {
    fn load(&mut self, _: &CpuState, _: u32, _: Width) -> Result<u64, Exception> {
        refuse()
    }
    fn store(&mut self, _: &CpuState, _: u32, _: Width, _: u64) -> Result<(), Exception> {
        refuse()
    }
    fn load_reserve(&mut self, _: &CpuState, _: u32, _: Width) -> Result<u64, Exception> {
        refuse()
    }
    fn store_conditional(
        &mut self,
        _: &CpuState,
        _: u32,
        _: Width,
        _: u64,
    ) -> Result<bool, Exception> {
        refuse()
    }
    fn read_spr(&mut self, _: &mut CpuState, _: u16) -> Result<u32, Exception> {
        refuse()
    }
    fn write_spr(&mut self, _: &mut CpuState, _: u16, _: u32) -> Result<(), Exception> {
        refuse()
    }
    fn read_dcr(&mut self, _: &mut CpuState, _: u16) -> Result<u32, Exception> {
        refuse()
    }
    fn write_dcr(&mut self, _: &mut CpuState, _: u16, _: u32) -> Result<(), Exception> {
        refuse()
    }
    fn read_pmr(&mut self, _: &mut CpuState, _: u16) -> Result<u32, Exception> {
        refuse()
    }
    fn write_pmr(&mut self, _: &mut CpuState, _: u16, _: u32) -> Result<(), Exception> {
        refuse()
    }
    fn cache(&mut self, _: &CpuState, _: CacheOp, _: u32) -> Result<(), Exception> {
        refuse()
    }
    fn tlb(&mut self, _: &mut CpuState, _: TlbOp) -> Result<(), Exception> {
        refuse()
    }
    fn sync(&mut self, _: &CpuState, _: SyncOp) -> Result<(), Exception> {
        refuse()
    }
}

/// Purpose: Compute many rounds of a loop such as `while (1) { counter++; }` at once.
/// Rationale: The main loop of most example programs counts in memory. Its state never comes back,
/// so the search for repeated states does not find it.
/// Assumptions: A register or word that a round changes grows by a constant, or is set from one that
/// does. An address or a decision depends only on what stays the same: a constant, or a register of
/// a peripheral that can be polled, or for some rounds a comparison with a counter. A loop with any other instruction is refused.
/// Constraints: The words belong to this core alone while the loop is skipped. The system reports
/// each access by another master as a change.
/// Reference: Req: TIME-004, IMPL-011, plans/20261231_111250_simulation-speed.md
#[derive(Clone, Debug)]
pub struct Count {
    ops: Vec<Op>,
    /// The words that the round uses, and those of its code that are in RAM.
    pub cells: Vec<u32>,
    /// Slot and offset of each register that a round polls.
    pub polls: Vec<(usize, u32)>,
}

impl Count {
    /// `path` is a round that the core just ran, and it is at the start of the next.
    pub fn new(path: &[u32], core: &mut Core, sys: &System) -> Option<Self> {
        let mut ops: Vec<Op> = Vec::with_capacity(path.len());
        for pc in path {
            let half = |a: u32| Some(sys.look(a, Width::Half)? as u32);
            let mut word = half(*pc)?;
            if e200_isa::Decoder::vle_length(word as u16) == 4 {
                word = word << 16 | half(pc.wrapping_add(2))?;
            }
            if ops.iter().any(|o| o.pc == *pc) {
                return None;
            }
            ops.push(core.decode(word, *pc)?);
        }
        let mut count = Count {
            ops,
            cells: vec![],
            polls: vec![],
        };
        let effect = count.effect(core, sys)?;
        let cells = effect.ends.iter().filter_map(|e| match e.0 {
            Place::Cell(a) => Some(a),
            _ => None,
        });
        count.cells = cells.collect();
        count.polls = effect.polls;
        let code = |a: &u32| count.ops.iter().any(|o| o.pc < a + 4 && *a < o.pc + 4);
        if count.cells.iter().any(code) {
            return None;
        }
        // Nobody may write to the code either. Code in flash has its own notice.
        let words = count
            .ops
            .iter()
            .flat_map(|o| [o.pc & !3, (o.next_pc() - 1) & !3]);
        let mut words: Vec<u32> = words.filter(|a| !sys.is_flash(*a)).collect();
        if !words.iter().all(|a| sys.is_plain(*a)) {
            return None;
        }
        words.dedup();
        count.cells.append(&mut words);
        Some(count)
    }

    /// The effect of one round that starts at the PC.
    fn effect(&self, core: &Core, sys: &System) -> Option<Effect> {
        let start = self.ops.iter().position(|o| o.pc == core.cpu.pc)?;
        let mut effect = Effect {
            cpu: core.cpu.clone(),
            ends: vec![],
            words: vec![],
            fixed: vec![],
            polls: vec![],
            tests: vec![],
        };
        for op in self.ops[start..].iter().chain(&self.ops[..start]) {
            if op.pc != effect.cpu.pc {
                return None;
            }
            effect.add(op, sys)?;
        }
        (effect.cpu.pc == core.cpu.pc && effect.is_linear(core)).then_some(effect)
    }

    /// How many rounds the core stays in the loop for certain.
    pub fn rounds(&self, core: &Core, sys: &System) -> u64 {
        self.effect(core, sys).map_or(0, |e| e.rounds())
    }

    /// Brings the core and its words to their state after `times` rounds, which must be at most
    /// [`Self::rounds`]. False if that is not possible, and then nothing has changed.
    pub fn advance(&self, core: &mut Core, sys: &mut System, times: u64) -> bool {
        let Some(effect) = self.effect(core, sys) else {
            return false;
        };
        let old = |p| match p {
            Place::Register(r) => Some(core.cpu.gpr(r)),
            Place::Flags => Some(core.cpu.cr),
            Place::Cell(a) => sys.look(a, Width::Word).map(|v| v as u32),
        };
        // Counters have 32 bits and wrap.
        let after = |e: &(Place, Value)| Some((e.0, effect.after(e.1, times as u32, old)?));
        let Some(new) = effect.ends.iter().map(after).collect::<Option<Vec<_>>>() else {
            return false;
        };
        for (place, value) in new {
            match place {
                Place::Register(r) => core.cpu.set_gpr(r, value),
                Place::Flags => core.cpu.cr = value,
                Place::Cell(a) => sys.count_to(a, value),
            }
        }
        true
    }
}
