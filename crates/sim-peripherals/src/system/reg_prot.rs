//! Register protection (REG_PROT): a wrapper that adds soft and hard locks to any model.
//!
//! Sources: MPC5744P Reference Manual Rev. 6, chapter 71 and appendix A; MPC5748G Reference
//! Manual, chapter 79. The wrapper decodes the whole 16 KB slot:
//!
//! | Offset | Use |
//! | --- | --- |
//! | 0x0000 | module registers |
//! | 0x2000 | the same registers; a write also locks them |
//! | 0x3800 | soft lock bits |
//! | 0x3FFC | global configuration |
use super::regs::{State, cap, load, save};
use crate::{
    Capability, CapabilityStatus::*, ClockInput, Ctx, DmaLine, Peripheral, Port, ResetKind,
    StateError, Token,
};
use e200_memory::{Access, BusError, BusErrorKind, Width};
use serde::{Deserialize, Serialize};
use sim_kernel::Rate;
use sim_nets::Logic;

const AREA: u32 = 0x1800;
const MIRROR: u32 = 0x2000;
const LOCKS: u32 = 0x3800;
const LOCKS_END: u32 = 0x3E00;
const GCR: u32 = 0x3FFC;
const HLB: u32 = 1 << 31;
const UAA: u32 = 1 << 23;

/// `n` consecutive protected units of `size` bytes from `off`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range {
    pub off: u32,
    pub n: u32,
    pub size: u32,
}

const fn r(off: u32, n: u32, size: u32) -> Range {
    Range { off, n, size }
}

#[derive(Serialize, Deserialize)]
struct St {
    /// One bit per byte of the module, in the layout of SLBR[SLB].
    locks: Vec<u8>,
    gcr: u32,
    user: bool,
    inner: Vec<u8>,
}

impl State for St {
    fn fits(&self, n: &Self) -> bool {
        self.locks.len() == n.locks.len()
    }
}

/// Reference: Req: MEM-006, MCU-009, plans/20261230_215228_e200-sim-parallel-build.md
pub struct Protected<P> {
    inner: P,
    /// Unit size of each protected byte, or 0.
    units: Vec<u8>,
    st: St,
}

impl<P: Peripheral> Protected<P> {
    pub fn new(inner: P, ranges: &[Range]) -> Self {
        let mut units = vec![0; AREA as usize];
        for x in ranges {
            for off in x.off..x.off + x.n * x.size {
                if let Some(u) = units.get_mut(off as usize) {
                    *u = x.size as u8;
                }
            }
        }
        Protected {
            inner,
            units,
            st: St {
                locks: vec![0; AREA as usize / 4],
                gcr: 0,
                user: false,
                inner: Vec::new(),
            },
        }
    }
    pub fn inner(&self) -> &P {
        &self.inner
    }
    pub fn inner_mut(&mut self) -> &mut P {
        &mut self.inner
    }
    /// Privilege of the following accesses. The device sets it from the bus attributes.
    pub fn set_user_mode(&mut self, user: bool) {
        self.st.user = user;
    }

    fn locked(&self, off: u32) -> bool {
        self.st.locks[off as usize / 4] & 8 >> (off % 4) != 0
    }
    fn set_lock(&mut self, off: u32, on: bool) {
        let (slot, bit) = (&mut self.st.locks[off as usize / 4], 8 >> (off % 4));
        *slot = *slot & !bit | if on { bit } else { 0 };
    }
    fn lock_unit(&mut self, off: u32) {
        let size = u32::from(self.units[off as usize]);
        if size != 0 {
            let first = off - off % size;
            (first..first + size).for_each(|b| self.set_lock(b, true));
        }
    }

    fn write_module(
        &mut self,
        offset: u32,
        width: Width,
        data: u32,
        ctx: &mut Ctx,
    ) -> Result<(), BusError> {
        let (off, mirror) = (offset % MIRROR, offset >= MIRROR);
        if mirror && self.st.gcr & HLB != 0 {
            return Err(denied(offset, Access::Write, width));
        }
        let bytes = off..off + width.bytes();
        if bytes.clone().any(|b| self.locked(b)) {
            return Err(denied(offset, Access::Write, width));
        }
        self.inner.write(off, width, data, ctx)?;
        if mirror {
            bytes.for_each(|b| self.lock_unit(b));
        }
        Ok(())
    }
    /// Lock register `n` takes the data byte `v`. The enable bit of a unit's first byte applies
    /// to the whole unit.
    fn write_locks(&mut self, n: u32, v: u32) {
        for off in 4 * n..4 * n + 4 {
            let size = u32::from(self.units[off as usize]);
            if size != 0 {
                let first = off % 4 - off % size;
                if v >> (7 - first) & 1 != 0 {
                    self.set_lock(off, v >> (3 - first) & 1 != 0);
                }
            }
        }
    }
    fn read_own(&self, offset: u32, width: Width) -> Option<u32> {
        let size = width.bytes();
        match offset {
            LOCKS..LOCKS_END if self.implemented(offset) => {
                let first = (offset - LOCKS) as usize;
                let part = self.st.locks.get(first..first + size as usize)?;
                Some(part.iter().fold(0, |v, b| v << 8 | u32::from(*b)))
            }
            GCR.. => {
                let shift = 8 * (4 - size - offset % 4);
                Some(self.st.gcr >> shift & (u32::MAX >> (32 - 8 * size)))
            }
            _ => None,
        }
    }
    /// The 32-bit lock register around `offset` covers at least one protected byte.
    fn implemented(&self, offset: u32) -> bool {
        let first = ((offset - LOCKS) & !3) as usize * 4;
        self.units[first..first + 16].iter().any(|u| *u != 0)
    }
}

fn denied(addr: u32, access: Access, width: Width) -> BusError {
    BusError {
        addr,
        access,
        width,
        kind: BusErrorKind::Denied,
    }
}

fn valid(offset: u32, width: Width) -> bool {
    offset < 0x4000 && width.bytes() <= 4 && offset.is_multiple_of(width.bytes())
}
fn module_area(offset: u32) -> bool {
    offset < 2 * MIRROR && offset % MIRROR < AREA
}

impl<P: Peripheral> Peripheral for Protected<P> {
    fn reset(&mut self, kind: ResetKind, ctx: &mut Ctx) {
        self.st.locks.fill(0);
        self.st.gcr = 0;
        self.inner.reset(kind, ctx);
    }
    fn read(&mut self, offset: u32, width: Width, ctx: &mut Ctx) -> Result<u32, BusError> {
        let error = denied(offset, Access::Read, width);
        if !valid(offset, width) {
            Err(error)
        } else if module_area(offset) {
            self.inner.read(offset % MIRROR, width, ctx)
        } else {
            self.read_own(offset, width).ok_or(error)
        }
    }
    fn write(
        &mut self,
        offset: u32,
        width: Width,
        data: u32,
        ctx: &mut Ctx,
    ) -> Result<(), BusError> {
        // The lock and configuration registers are always read-only in user mode.
        let user_blocked = self.st.user && (self.st.gcr & UAA == 0 || !module_area(offset));
        if valid(offset, width) && !user_blocked {
            let size = width.bytes();
            let byte = |k: u32| data >> (8 * (size - 1 - k)) & 0xFF;
            match offset {
                _ if module_area(offset) => {
                    return self.write_module(offset, width, data, ctx);
                }
                LOCKS..LOCKS_END if self.implemented(offset) && self.st.gcr & HLB == 0 => {
                    (0..size).for_each(|k| self.write_locks(offset - LOCKS + k, byte(k)));
                    return Ok(());
                }
                GCR.. => {
                    for k in 0..size {
                        let lane = 24 - 8 * (offset % 4 + k);
                        let bits = (HLB | UAA) & 0xFF << lane;
                        let old = self.st.gcr;
                        self.st.gcr = old & !bits | byte(k) << lane & bits | old & HLB;
                    }
                    return Ok(());
                }
                _ => {}
            }
        }
        Err(denied(offset, Access::Write, width))
    }
    fn steady(&self, offset: u32, width: Width) -> bool {
        module_area(offset) && self.inner.steady(offset % MIRROR, width)
    }
    fn peek(&self, offset: u32, width: Width) -> Option<u32> {
        if !valid(offset, width) {
            None
        } else if module_area(offset) {
            self.inner.peek(offset % MIRROR, width)
        } else {
            self.read_own(offset, width)
        }
    }

    fn event(&mut self, token: Token, ctx: &mut Ctx) {
        self.inner.event(token, ctx);
    }
    fn clock_changed(&mut self, input: ClockInput, rate: Option<Rate>, ctx: &mut Ctx) {
        self.inner.clock_changed(input, rate, ctx);
    }
    fn input(&mut self, port: Port, level: Logic, ctx: &mut Ctx) {
        self.inner.input(port, level, ctx);
    }
    fn analog_input(&mut self, port: Port, microvolts: Option<i64>, ctx: &mut Ctx) {
        self.inner.analog_input(port, microvolts, ctx);
    }
    fn trigger(&mut self, sink: u16, level: bool, ctx: &mut Ctx) {
        self.inner.trigger(sink, level, ctx);
    }
    fn bus_complete(&mut self, id: u32, result: Result<u64, BusError>, ctx: &mut Ctx) {
        self.inner.bus_complete(id, result, ctx);
    }
    fn dma_done(&mut self, line: DmaLine, ctx: &mut Ctx) {
        self.inner.dma_done(line, ctx);
    }
    fn frame(&mut self, channel: u16, bytes: &[u8], ctx: &mut Ctx) {
        self.inner.frame(channel, bytes, ctx);
    }
    fn freeze(&mut self, frozen: bool, ctx: &mut Ctx) {
        self.inner.freeze(frozen, ctx);
    }

    fn capabilities(&self) -> Vec<Capability> {
        let mut c = self.inner.capabilities();
        c.push(cap(
            "register protection",
            Partial,
            "RM 71; user mode is known only through set_user_mode",
        ));
        c
    }
    fn save(&self) -> Vec<u8> {
        save(&St {
            locks: self.st.locks.clone(),
            gcr: self.st.gcr,
            user: self.st.user,
            inner: self.inner.save(),
        })
    }
    fn load(&mut self, state: &[u8]) -> Result<(), StateError> {
        let mut new = load(&self.st, state)?;
        self.inner.load(&new.inner)?;
        new.inner = Vec::new();
        self.st = new;
        Ok(())
    }
}

/// Protected registers of the MPC5744P by module (Reference Manual, Table A-1).
pub const MPC5744P: &[(&str, &[Range])] = &[
    (
        "FlexRay",
        &[
            r(0x9A2, 2, 2),
            r(0x9AA, 2, 2),
            r(0x9B2, 2, 2),
            r(0x9BA, 2, 2),
            r(0x9C2, 2, 2),
            r(0x9CA, 2, 2),
            r(0x9D2, 2, 2),
            r(0x9DA, 2, 2),
            r(0x9E2, 2, 2),
            r(0x9EA, 2, 2),
            r(0x9F2, 2, 2),
            r(0x9FA, 2, 2),
        ],
    ),
    (
        "PLLDIG",
        &[r(0x0, 1, 4), r(0x8, 1, 4), r(0x20, 1, 4), r(0x28, 3, 4)],
    ),
    (
        "LINFlex0",
        &[
            r(0x0, 2, 4),
            r(0x10, 1, 4),
            r(0x18, 5, 4),
            r(0x30, 2, 4),
            r(0x40, 1, 4),
            r(0x48, 19, 4),
            r(0x98, 2, 4),
        ],
    ),
    (
        "LINFlex1",
        &[
            r(0x0, 2, 4),
            r(0x10, 1, 4),
            r(0x18, 5, 4),
            r(0x30, 2, 4),
            r(0x40, 1, 4),
            r(0x48, 19, 4),
            r(0x98, 2, 4),
        ],
    ),
    (
        "MC_CGM",
        &[
            r(0x700, 1, 1),
            r(0x704, 6, 4),
            r(0x728, 3, 4),
            r(0x7E8, 1, 4),
            r(0x800, 1, 4),
            r(0x808, 3, 4),
            r(0x828, 2, 4),
            r(0x848, 1, 4),
            r(0x860, 1, 4),
            r(0x880, 1, 4),
            r(0x8A0, 1, 4),
            r(0x8A8, 1, 4),
            r(0x8C0, 1, 4),
            r(0x8C8, 1, 4),
        ],
    ),
    (
        "MC_ME",
        &[
            r(0x8, 1, 4),
            r(0x10, 1, 4),
            r(0x24, 8, 4),
            r(0x48, 1, 4),
            r(0x80, 16, 4),
            r(0xC9, 1, 1),
            r(0xCB, 1, 1),
            r(0xDE, 1, 1),
            r(0xE4, 1, 1),
            r(0xE6, 1, 1),
            r(0x10D, 3, 1),
            r(0x11B, 1, 1),
            r(0x122, 2, 1),
            r(0x128, 1, 1),
            r(0x12B, 1, 1),
            r(0x13C, 1, 1),
            r(0x13E, 1, 1),
            r(0x149, 1, 1),
            r(0x14D, 1, 1),
            r(0x150, 1, 1),
            r(0x152, 1, 1),
            r(0x18C, 1, 1),
            r(0x190, 2, 1),
            r(0x196, 1, 1),
            r(0x1AB, 1, 1),
            r(0x1AD, 1, 1),
            r(0x1AF, 1, 1),
            r(0x1B5, 1, 1),
            r(0x1B7, 1, 1),
            r(0x1BB, 1, 1),
            r(0x1BF, 1, 1),
        ],
    ),
    (
        "MC_RGM",
        &[
            r(0x10, 1, 4),
            r(0x20, 1, 4),
            r(0x30, 1, 4),
            r(0x310, 1, 4),
            r(0x320, 1, 4),
            r(0x330, 1, 4),
            r(0x340, 1, 4),
            r(0x604, 1, 1),
        ],
    ),
    ("MEMU", &[r(0x0, 1, 4), r(0xC, 1, 4)]),
    (
        "PIT",
        &[
            r(0x0, 1, 4),
            r(0x100, 1, 4),
            r(0x108, 1, 4),
            r(0x110, 1, 4),
            r(0x118, 1, 4),
            r(0x120, 1, 4),
            r(0x128, 1, 4),
            r(0x130, 1, 4),
            r(0x138, 1, 4),
        ],
    ),
    (
        "PMC",
        &[
            r(0x8, 1, 4),
            r(0x10, 1, 4),
            r(0x30, 1, 4),
            r(0x40, 1, 4),
            r(0x100, 4, 4),
            r(0x140, 1, 4),
        ],
    ),
    ("IRCOSC", &[r(0x0, 1, 4)]),
    (
        "SRX_0",
        &[
            r(0x0, 2, 4),
            r(0x18, 1, 4),
            r(0x28, 2, 4),
            r(0x34, 2, 4),
            r(0x60, 1, 4),
            r(0x68, 1, 4),
            r(0x70, 1, 4),
            r(0x78, 1, 4),
        ],
    ),
    (
        "SRX_1",
        &[
            r(0x0, 2, 4),
            r(0x18, 1, 4),
            r(0x28, 2, 4),
            r(0x34, 2, 4),
            r(0x60, 1, 4),
            r(0x68, 1, 4),
            r(0x70, 1, 4),
            r(0x78, 1, 4),
        ],
    ),
    (
        "SIPI",
        &[
            r(0x0, 1, 4),
            r(0xC, 2, 4),
            r(0x20, 1, 4),
            r(0x2C, 2, 4),
            r(0x40, 1, 4),
            r(0x4C, 2, 4),
            r(0x7C, 1, 4),
            r(0x88, 2, 4),
            r(0x9C, 1, 4),
        ],
    ),
    ("SGEN", &[r(0x0, 1, 4)]),
    (
        "SIUL2",
        &[
            r(0x18, 1, 4),
            r(0x20, 1, 4),
            r(0x28, 1, 4),
            r(0x30, 1, 4),
            r(0x38, 1, 4),
            r(0x40, 33, 4),
            r(0x240, 35, 4),
            r(0x2D0, 4, 4),
            r(0x2E8, 19, 4),
            r(0x338, 1, 4),
            r(0x340, 1, 4),
            r(0x348, 1, 4),
            r(0x350, 4, 4),
            r(0x364, 8, 4),
            r(0x38C, 13, 4),
            r(0x3C8, 10, 4),
            r(0x410, 39, 4),
            r(0xAC0, 3, 4),
            r(0xAD8, 2, 4),
            r(0xAE4, 1, 4),
            r(0xAF0, 1, 4),
            r(0xAFC, 1, 4),
            r(0xB08, 1, 4),
            r(0xB2C, 6, 4),
            r(0xB8C, 5, 4),
            r(0xBD0, 4, 4),
            r(0xBE4, 2, 4),
            r(0xBF4, 2, 4),
            r(0xC00, 2, 4),
            r(0xC60, 2, 4),
            r(0xCD4, 2, 4),
            r(0xCE4, 1, 4),
            r(0xCEC, 36, 4),
            r(0xD94, 2, 4),
        ],
    ),
    ("SSCM", &[r(0x6, 2, 2)]),
    (
        "STCU",
        &[
            r(0x4, 1, 4),
            r(0xC, 1, 4),
            r(0x14, 1, 4),
            r(0x3C, 1, 4),
            r(0x100, 2, 4),
            r(0x140, 2, 4),
            r(0x180, 2, 4),
            r(0x1C0, 2, 4),
            r(0x600, 27, 4),
        ],
    ),
    ("WKPU", &[r(0x8, 1, 4)]),
    ("XOSC", &[r(0x0, 1, 4)]),
];

/// Protected registers of the MPC5748G by module (Reference Manual, 79.1).
pub const MPC5748G: &[(&str, &[Range])] = &[
    (
        "CMU",
        &[r(0x3, 1, 1), r(0xA, 1, 2), r(0xE, 1, 2), r(0x18, 1, 4)],
    ),
    ("FXOSC", &[r(0x0, 1, 4)]),
    ("SXOSC", &[r(0x0, 1, 4)]),
    (
        "MC_CGM",
        &[
            r(0x180, 1, 4),
            r(0x1C0, 1, 4),
            r(0x280, 1, 4),
            r(0x2C0, 1, 4),
            r(0x7E8, 3, 4),
            r(0x7FC, 1, 4),
            r(0x840, 1, 1),
            r(0x860, 1, 1),
            r(0x880, 1, 1),
            r(0x8C0, 1, 1),
        ],
    ),
    (
        "MC_ME",
        &[
            r(0x4, 2, 4),
            r(0x10, 1, 4),
            r(0x28, 6, 4),
            r(0x80, 8, 4),
            r(0xC0, 106, 1),
            r(0x1C6, 3, 2),
        ],
    ),
    (
        "MC_RGM",
        &[
            r(0x30, 1, 4),
            r(0x310, 1, 4),
            r(0x320, 1, 4),
            r(0x330, 1, 4),
            r(0x340, 1, 4),
        ],
    ),
    ("MEMU", &[r(0x2, 1, 1), r(0xC, 1, 4)]),
    ("PLLDIG", &[r(0x22, 1, 2), r(0x28, 1, 4)]),
    ("PMCDIG", &[r(0x0, 1, 4), r(0x10, 1, 4)]),
    (
        "SIUL2",
        &[
            r(0x18, 1, 4),
            r(0x20, 1, 4),
            r(0x28, 1, 4),
            r(0x30, 1, 4),
            r(0x38, 1, 4),
            r(0x40, 33, 4),
            r(0x240, 264, 4),
            r(0xA40, 512, 4),
            r(0x1300, 264, 1),
            r(0x1700, 32, 2),
            r(0x1780, 32, 4),
        ],
    ),
    ("LPU_CTL", &[r(0x0, 4, 4), r(0x14, 2, 4)]),
];

/// Ranges of a module in `MPC5744P` or `MPC5748G`. Empty for a module without protection.
pub fn ranges(device: &[(&str, &'static [Range])], module: &str) -> &'static [Range] {
    device
        .iter()
        .find(|(name, _)| *name == module)
        .map_or(&[], |(_, ranges)| ranges)
}
