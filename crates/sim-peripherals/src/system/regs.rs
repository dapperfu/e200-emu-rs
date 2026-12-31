//! Register files described by tables: decoding, byte lanes, write masks and
//! write-one-to-clear bits. A model adds behavior by overriding `Block::get` and `Block::set`.
use crate::{Capability, CapabilityStatus, Ctx, Effect, IrqLine, StateError};
use e200_memory::{Access, BusError, BusErrorKind, Width};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sim_kernel::{Rate, SimTime, TickClock};
use std::collections::BTreeSet;

/// One register, or an array of `n` equal registers `stride` bytes apart.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Reg {
    pub name: &'static str,
    pub off: u32,
    pub n: u32,
    pub stride: u32,
    pub size: u32,
    pub reset: u32,
    /// Writable bits.
    pub w: u32,
    /// Write-one-to-clear bits.
    pub w1c: u32,
    /// Bits that select behavior that is not modeled. Setting one is reported.
    pub trap: u32,
    /// Legal access sizes, as a sum of 1, 2 and 4.
    pub widths: u32,
    /// Legal sizes of writes, among `widths`.
    pub write_widths: u32,
    /// The register exists on hardware but has no model.
    pub absent: bool,
}

impl Reg {
    /// A 32-bit register with writable bits `w`.
    pub const fn new(name: &'static str, off: u32, reset: u32, w: u32) -> Self {
        Reg {
            name,
            off,
            n: 1,
            stride: 4,
            size: 4,
            reset,
            w,
            w1c: 0,
            trap: 0,
            widths: 7,
            write_widths: 7,
            absent: false,
        }
    }
    pub const fn ro(name: &'static str, off: u32, reset: u32) -> Self {
        Self::new(name, off, reset, 0)
    }
    pub const fn w1c(name: &'static str, off: u32, reset: u32, bits: u32) -> Self {
        let mut r = Self::new(name, off, reset, 0);
        r.w1c = bits;
        r
    }
    pub const fn unmodeled(name: &'static str, off: u32) -> Self {
        let mut r = Self::new(name, off, 0, 0);
        r.absent = true;
        r
    }
    pub const fn array(mut self, n: u32, stride: u32) -> Self {
        self.n = n;
        self.stride = stride;
        self
    }
    pub const fn size(mut self, size: u32) -> Self {
        self.size = size;
        self
    }
    pub const fn clears(mut self, bits: u32) -> Self {
        self.w1c = bits;
        self
    }
    pub const fn traps(mut self, bits: u32) -> Self {
        self.trap = bits;
        self
    }
    pub const fn widths(mut self, widths: u32) -> Self {
        self.widths = widths;
        self
    }
    pub const fn write_widths(mut self, widths: u32) -> Self {
        self.write_widths = widths;
        self
    }
}

/// What an offset without a register does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reserved {
    /// Reads as zero and ignores writes.
    Zero,
    Denied,
}

impl Reserved {
    pub(crate) const fn silent(yes: bool) -> Self {
        if yes {
            Reserved::Zero
        } else {
            Reserved::Denied
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Map {
    regs: Vec<Reg>,
    first: Vec<usize>,
    slots: usize,
    reserved: Reserved,
}

/// A decoded register: `i` is the array index and `slot` the index in the value store.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Hit {
    pub reg: Reg,
    pub i: u32,
    pub slot: usize,
}

impl Map {
    pub fn new(regs: Vec<Reg>, reserved: Reserved) -> Self {
        let mut first = Vec::with_capacity(regs.len());
        let mut slots = 0;
        for r in &regs {
            first.push(slots);
            slots += r.n as usize;
        }
        Map {
            regs,
            first,
            slots,
            reserved,
        }
    }
    /// Restricts every register to 32-bit accesses.
    pub fn word_only(mut self) -> Self {
        self.regs.iter_mut().for_each(|r| r.widths = 4);
        self
    }
    pub fn reset_values(&self) -> Vec<u32> {
        let mut v = Vec::with_capacity(self.slots);
        for r in &self.regs {
            v.extend((0..r.n).map(|_| r.reset));
        }
        v
    }
    /// The register that covers a byte, and the byte's position in it.
    pub fn find(&self, off: u32) -> Option<(Hit, u32)> {
        self.regs.iter().zip(&self.first).find_map(|(r, first)| {
            let d = off.checked_sub(r.off)?;
            let (i, byte) = (d / r.stride, d % r.stride);
            (i < r.n && byte < r.size).then_some((
                Hit {
                    reg: *r,
                    i,
                    slot: first + i as usize,
                },
                byte,
            ))
        })
    }
    /// Name of the register at a value store index.
    pub fn name(&self, slot: usize) -> &'static str {
        let i = self.first.partition_point(|f| *f <= slot);
        self.regs[i.saturating_sub(1)].name
    }
    /// Value store index of a register that the model itself names.
    pub fn slot(&self, name: &str) -> usize {
        self.regs
            .iter()
            .position(|r| r.name == name)
            .map_or(usize::MAX, |p| self.first[p])
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Fault {
    Denied,
    Unsupported(String),
}

pub(crate) fn unsupported<T>(what: impl Into<String>) -> Result<T, Fault> {
    Err(Fault::Unsupported(what.into()))
}

/// Mutable state of a model. `fits` rejects a snapshot whose shape does not match the
/// configuration, so that a restored model never indexes out of range (SNAP-006).
pub(crate) trait State: Serialize + DeserializeOwned {
    fn fits(&self, new: &Self) -> bool;
}

pub(crate) trait Block {
    /// Module name for diagnostics.
    const NAME: &'static str;
    fn map(&self) -> &Map;
    fn vals(&self) -> &[u32];
    fn vals_mut(&mut self) -> &mut [u32];

    /// Reads a whole register, with side effects.
    fn get(&mut self, h: Hit, _ctx: &mut Ctx) -> Result<u32, Fault> {
        Ok(self.val(h.slot))
    }
    /// Reads a register without side effects. `None` when the value depends on the time.
    fn view(&self, h: Hit) -> Option<u32> {
        Some(self.val(h.slot))
    }
    /// See [`crate::Peripheral::steady`].
    fn steady(&self, _h: Hit) -> bool {
        false
    }
    /// Writes the bytes selected by `lanes`.
    fn set(&mut self, h: Hit, data: u32, lanes: u32, _ctx: &mut Ctx) -> Result<(), Fault> {
        self.store(h, data, lanes);
        Ok(())
    }

    /// Called when an access is denied. Returning true ends the access without a bus error,
    /// for modules that react in another way.
    fn absorb_denied(&mut self, _ctx: &mut Ctx) -> bool {
        false
    }

    fn val(&self, slot: usize) -> u32 {
        self.vals().get(slot).copied().unwrap_or(0)
    }
    fn put(&mut self, slot: usize, v: u32) {
        if let Some(x) = self.vals_mut().get_mut(slot) {
            *x = v;
        }
    }
    /// Applies the write mask and write-one-to-clear bits. Returns the old and new values.
    fn store(&mut self, h: Hit, data: u32, lanes: u32) -> (u32, u32) {
        let old = self.val(h.slot);
        let new = merge(&h.reg, old, data, lanes);
        self.put(h.slot, new);
        (old, new)
    }
}

pub(crate) fn merge(r: &Reg, old: u32, data: u32, lanes: u32) -> u32 {
    let w = r.w & lanes;
    ((old & !w) | (data & w)) & !(data & lanes & r.w1c)
}

fn bus_error(off: u32, access: Access, width: Width, block: &str, fault: Fault) -> BusError {
    BusError {
        addr: off,
        access,
        width,
        kind: match fault {
            Fault::Denied => BusErrorKind::Denied,
            Fault::Unsupported(what) => BusErrorKind::Unsupported {
                what: format!("{block}: {what}"),
            },
        },
    }
}

/// One register's share of an access: `shift` places the part in the access data, `low` is the
/// part's position in the register.
struct Part {
    hit: Option<Hit>,
    bits: u32,
    low: u32,
    shift: u32,
}

fn ones(bits: u32) -> u32 {
    u32::MAX.checked_shr(32 - bits).unwrap_or(0)
}

fn split(map: &Map, off: u32, width: Width) -> Result<Vec<Part>, Fault> {
    let size = width.bytes();
    if size > 4 || !off.is_multiple_of(size) {
        return Err(Fault::Denied);
    }
    let mut parts = Vec::with_capacity(1);
    let mut done = 0;
    while done < size {
        let at = off.checked_add(done).ok_or(Fault::Denied)?;
        let (hit, len, low) = match map.find(at) {
            Some((h, byte)) => {
                if h.reg.absent {
                    return unsupported(format!("register {} is not modeled", h.reg.name));
                }
                if h.reg.widths & size == 0 {
                    return Err(Fault::Denied);
                }
                let len = (h.reg.size - byte).min(size - done);
                (Some(h), len, 8 * (h.reg.size - byte - len))
            }
            None if map.reserved == Reserved::Zero => (None, 1, 0),
            None => return Err(Fault::Denied),
        };
        done += len;
        parts.push(Part {
            hit,
            bits: 8 * len,
            low,
            shift: 8 * (size - done),
        });
    }
    Ok(parts)
}

pub(crate) fn read<B: Block>(
    b: &mut B,
    off: u32,
    width: Width,
    ctx: &mut Ctx,
) -> Result<u32, BusError> {
    match try_read(b, off, width, ctx) {
        Err(Fault::Denied) if b.absorb_denied(ctx) => Ok(0),
        r => r.map_err(|f| bus_error(off, Access::Read, width, B::NAME, f)),
    }
}

fn try_read<B: Block>(b: &mut B, off: u32, width: Width, ctx: &mut Ctx) -> Result<u32, Fault> {
    let mut out = 0;
    for p in split(b.map(), off, width)? {
        if let Some(h) = p.hit {
            out |= ((b.get(h, ctx)? >> p.low) & ones(p.bits)) << p.shift;
        }
    }
    Ok(out)
}

pub(crate) fn peek<B: Block>(b: &B, off: u32, width: Width) -> Option<u32> {
    let mut out = 0;
    for p in split(b.map(), off, width).ok()? {
        if let Some(h) = p.hit {
            out |= ((b.view(h)? >> p.low) & ones(p.bits)) << p.shift;
        }
    }
    Some(out)
}

pub(crate) fn steady<B: Block>(b: &B, off: u32, width: Width) -> bool {
    let hit = b.map().find(off);
    hit.is_some_and(|(h, byte)| byte + width.bytes() <= h.reg.size && b.steady(h))
}

pub(crate) fn write<B: Block>(
    b: &mut B,
    off: u32,
    width: Width,
    data: u32,
    ctx: &mut Ctx,
) -> Result<(), BusError> {
    match try_write(b, off, width, data, ctx) {
        Err(Fault::Denied) if b.absorb_denied(ctx) => Ok(()),
        r => r.map_err(|f| bus_error(off, Access::Write, width, B::NAME, f)),
    }
}

fn try_write<B: Block>(
    b: &mut B,
    off: u32,
    width: Width,
    data: u32,
    ctx: &mut Ctx,
) -> Result<(), Fault> {
    for p in split(b.map(), off, width)? {
        let Some(h) = p.hit else { continue };
        if h.reg.write_widths & width.bytes() == 0 {
            return Err(Fault::Denied);
        }
        let lanes = ones(p.bits) << p.low;
        let v = ((data >> p.shift) & ones(p.bits)) << p.low;
        let trapped = v & h.reg.trap & !b.val(h.slot);
        if trapped != 0 {
            return unsupported(format!(
                "{} bits 0x{trapped:08X} select behavior that is not modeled",
                h.reg.name
            ));
        }
        b.set(h, v, lanes, ctx)?;
    }
    Ok(())
}

pub(crate) fn save<S: State>(state: &S) -> Vec<u8> {
    // Plain data into a growable buffer has no failure path in postcard.
    postcard::to_stdvec(state).expect("in-memory encoding")
}

pub(crate) fn load<S: State>(current: &S, bytes: &[u8]) -> Result<S, StateError> {
    let (new, rest) =
        postcard::take_from_bytes::<S>(bytes).map_err(|e| StateError(e.to_string()))?;
    if !rest.is_empty() || !current.fits(&new) {
        return Err(StateError("shape differs from the configuration".into()));
    }
    Ok(new)
}

/// The register and state methods of `Peripheral` for a `Block` that keeps its state in `st`.
macro_rules! block_io {
    () => {
        fn read(
            &mut self,
            offset: u32,
            width: e200_memory::Width,
            ctx: &mut crate::Ctx,
        ) -> Result<u32, e200_memory::BusError> {
            $crate::system::regs::read(self, offset, width, ctx)
        }
        fn write(
            &mut self,
            offset: u32,
            width: e200_memory::Width,
            data: u32,
            ctx: &mut crate::Ctx,
        ) -> Result<(), e200_memory::BusError> {
            $crate::system::regs::write(self, offset, width, data, ctx)
        }
        fn peek(&self, offset: u32, width: e200_memory::Width) -> Option<u32> {
            $crate::system::regs::peek(self, offset, width)
        }
        fn steady(&self, offset: u32, width: e200_memory::Width) -> bool {
            $crate::system::regs::steady(self, offset, width)
        }
        fn save(&self) -> Vec<u8> {
            $crate::system::regs::save(&self.st)
        }
        fn load(&mut self, state: &[u8]) -> Result<(), crate::StateError> {
            self.st = $crate::system::regs::load(&self.st, state)?;
            Ok(())
        }
    };
}
pub(crate) use block_io;

/// The `Block` accessors for a model with `map` and `st.regs`.
macro_rules! block_store {
    ($name:literal) => {
        const NAME: &'static str = $name;
        fn map(&self) -> &$crate::system::regs::Map {
            &self.map
        }
        fn vals(&self) -> &[u32] {
            &self.st.regs
        }
        fn vals_mut(&mut self) -> &mut [u32] {
            &mut self.st.regs
        }
    };
}
pub(crate) use block_store;

pub(crate) fn cap(feature: &str, status: CapabilityStatus, note: &str) -> Capability {
    Capability {
        feature: feature.into(),
        status,
        note: note.into(),
    }
}

/// Named levels to other models that report only changes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Signals(BTreeSet<u16>);

impl Signals {
    pub fn set(&mut self, source: u16, level: bool, ctx: &mut Ctx) {
        let changed = if level {
            self.0.insert(source)
        } else {
            self.0.remove(&source)
        };
        if changed {
            ctx.push(Effect::Trigger { source, level });
        }
    }
}

pub(crate) fn pulse(source: u16, ctx: &mut Ctx) {
    for level in [true, false] {
        ctx.push(Effect::Trigger { source, level });
    }
}

/// Interrupt outputs that report only changes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Lines(Vec<bool>);

impl Lines {
    pub fn new(n: usize) -> Self {
        Lines(vec![false; n])
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn set(&mut self, line: usize, level: bool, ctx: &mut Ctx) {
        if let Some(s) = self.0.get_mut(line)
            && *s != level
        {
            *s = level;
            ctx.irq(IrqLine(line as u16), level);
        }
    }
}

/// A clock input as an edge grid. Counters refer to edges, so they stay in phase with the clock.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Edges(Option<TickClock>);

impl Edges {
    pub fn set(&mut self, now: SimTime, rate: Option<Rate>) {
        self.0 = rate.map(|r| TickClock::new(now, r));
    }
    pub fn running(&self) -> bool {
        self.0.is_some()
    }
    /// Edges so far. Zero while the clock is stopped.
    pub fn count(&self, now: SimTime) -> u64 {
        self.0.map_or(0, |c| c.ticks_at(now))
    }
    /// Time of an edge. `None` when the clock is stopped or the time is out of range.
    pub fn time(&self, edge: u64) -> Option<SimTime> {
        self.0?.edge(edge).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Demo {
        map: Map,
        st: Demo2,
    }
    #[derive(Serialize, Deserialize)]
    struct Demo2 {
        regs: Vec<u32>,
    }
    impl Block for Demo {
        block_store!("DEMO");
    }
    fn demo(reserved: Reserved) -> Demo {
        let map = Map::new(
            vec![
                Reg::new("A", 0, 0x1122_3344, 0x0000_FFFF).clears(0xFF00_0000),
                Reg::new("B", 4, 0x80, 0xFF).size(1).array(2, 1),
                Reg::new("C", 6, 0xAABB, 0xFFFF).size(2),
                Reg::new("D", 8, 0, 0xFFFF_FFFF).widths(4).traps(1),
                Reg::unmodeled("E", 12),
            ],
            reserved,
        );
        let regs = map.reset_values();
        Demo {
            map,
            st: Demo2 { regs },
        }
    }

    #[test]
    fn lanes_masks_and_clear_bits() {
        let mut d = demo(Reserved::Denied);
        let mut c = Ctx::new(SimTime::ZERO);
        assert_eq!(read(&mut d, 0, Width::Byte, &mut c), Ok(0x11));
        assert_eq!(read(&mut d, 2, Width::Half, &mut c), Ok(0x3344));
        assert_eq!(read(&mut d, 4, Width::Word, &mut c), Ok(0x8080_AABB));
        write(&mut d, 0, Width::Word, 0x01FF_5566, &mut c).unwrap();
        assert_eq!(peek(&d, 0, Width::Word), Some(0x1022_5566));
        write(&mut d, 3, Width::Byte, 0x99, &mut c).unwrap();
        assert_eq!(peek(&d, 0, Width::Word), Some(0x1022_5599));
        write(&mut d, 4, Width::Word, 0x0102_0304, &mut c).unwrap();
        assert_eq!(d.st.regs[1..4], [1, 2, 0x0304]);
    }

    #[test]
    fn rejected_accesses() {
        let mut d = demo(Reserved::Denied);
        let mut c = Ctx::new(SimTime::ZERO);
        let kind = |r: Result<u32, BusError>| r.unwrap_err().kind;
        assert_eq!(
            kind(read(&mut d, 8, Width::Half, &mut c)),
            BusErrorKind::Denied
        );
        assert_eq!(
            kind(read(&mut d, 2, Width::Word, &mut c)),
            BusErrorKind::Denied
        );
        assert_eq!(
            kind(read(&mut d, 16, Width::Word, &mut c)),
            BusErrorKind::Denied
        );
        assert!(matches!(
            kind(read(&mut d, 12, Width::Word, &mut c)),
            BusErrorKind::Unsupported { .. }
        ));
        assert!(matches!(
            write(&mut d, 8, Width::Word, 1, &mut c).unwrap_err().kind,
            BusErrorKind::Unsupported { .. }
        ));
        write(&mut d, 8, Width::Word, 2, &mut c).unwrap();
        let mut z = demo(Reserved::Zero);
        assert_eq!(read(&mut z, 16, Width::Word, &mut c), Ok(0));
        assert_eq!(
            kind(read(&mut z, u32::MAX, Width::Double, &mut c)),
            BusErrorKind::Denied
        );
    }
}
