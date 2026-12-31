//! Interrupt controller (INTC).
//!
//! Sources: MPC5744P Reference Manual Rev. 6, 7.4.6 and chapter 21; MPC5748G Reference Manual,
//! chapter 23. The devices differ in processors, priorities, software flags, the monitor
//! (MPC5744P) and master protection (MPC5748G).
//!
//! The device connects peripherals with `set_source`. A core samples `irq`, or follows
//! `Effect::Irq` where the line number is the processor number. In hardware vector mode it calls
//! `acknowledge`; in software vector mode the handler reads IACKR.
use super::regs::*;
use crate::{Capability, CapabilityStatus::*, Ctx, Peripheral, ResetKind};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IntcConfig {
    pub cores: u32,
    /// Width of the priority fields. The LIFO holds two entries fewer than there are priorities.
    pub priority_bits: u32,
    pub software_flags: u32,
    pub sources: u32,
    /// Interrupt Controller Monitor registers.
    pub monitor: bool,
    /// INTC_MPROT.
    pub master_protection: bool,
}

impl IntcConfig {
    pub const MPC5744P: Self = IntcConfig {
        cores: 1,
        priority_bits: 5,
        software_flags: 16,
        sources: 1024,
        monitor: true,
        master_protection: false,
    };
    pub const MPC5748G: Self = IntcConfig {
        cores: 3,
        priority_bits: 4,
        software_flags: 24,
        sources: 1024,
        monitor: false,
        master_protection: true,
    };
}

/// INTC clocks from a peripheral request to the processor request (21.6.1.1). The model asserts
/// the request at once; a timed core can add this delay.
pub const REQUEST_LATENCY_CLOCKS: u32 = 3;

const SWT: u32 = 0x100;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Request {
    vector: u16,
    priority: u8,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Core {
    /// The request that drives the interrupt output. It stays until it is acknowledged or CPR is
    /// written, even when its source negates (21.6.1, 21.7.5.2.1.1).
    taken: Option<Request>,
    intvec: u16,
    lifo: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
struct St {
    regs: Vec<u32>,
    levels: Vec<u32>,
    /// Requests from peripherals and software flags, one bit per vector.
    pending: Vec<u32>,
    cores: Vec<Core>,
    out: Lines,
}

impl State for St {
    fn fits(&self, n: &Self) -> bool {
        self.regs.len() == n.regs.len()
            && self.levels.len() == n.levels.len()
            && self.pending.len() == n.pending.len()
            && self.cores.len() == n.cores.len()
            && self.out.len() == n.out.len()
    }
}

/// Reference: Req: MCU-012, MCU-010, plans/20261230_215228_e200-sim-parallel-build.md
pub struct Intc {
    cfg: IntcConfig,
    map: Map,
    cpr: usize,
    iackr: usize,
    psr: usize,
    sscir: usize,
    st: St,
}

impl Intc {
    pub fn new(cfg: IntcConfig) -> Self {
        let n = cfg.cores;
        let pri = (1 << cfg.priority_bits) - 1;
        let sel: u32 = (0..n).map(|c| 0x8000 >> c).sum();
        let soft = cfg.software_flags;
        let mut regs = vec![
            Reg::new("BCR", 0, 0, (0..n).map(|c| 1 << (4 * c)).sum()),
            Reg::new("CPR", 0x10, pri, pri).array(n, 4),
            Reg::new("IACKR", 0x20, 0, 0xFFFF_F000).array(n, 4),
            Reg::ro("EOIR", 0x30, 0).array(n, 4),
            Reg::ro("SSCIR", 0x40, 0).size(1).array(soft, 1),
            // PSR and PSR_P are one array. Software flags have no SWT bit.
            Reg::new("PSR", 0x60, 0x8000, sel | pri)
                .size(2)
                .array(soft, 2),
            Reg::new("PSR_P", 0x60 + 2 * soft, 0x8000, sel | pri)
                .size(2)
                .array(cfg.sources - soft, 2),
        ];
        if cfg.master_protection {
            // Protection needs the bus master number, which register accesses do not carry.
            regs.push(Reg::new("MPROT", 4, 0, 0x31).traps(1));
        }
        if cfg.monitor {
            regs.push(Reg::new("MMRC0", 0x1000, 0, 3).traps(3));
            regs.push(Reg::new("HIPRIC0", 0x1004, 0, 0x3FF).array(3, 4));
            regs.push(Reg::new("LATC0", 0x1014, 0, 0xFF_FFFF).array(3, 4));
            regs.push(Reg::new("TIMERC0", 0x1024, 0, 0xFF_FFFF).array(3, 4));
        }
        let map = Map::new(regs, Reserved::Denied);
        let words = cfg.sources.div_ceil(32) as usize;
        let mut intc = Intc {
            cfg,
            cpr: map.slot("CPR"),
            iackr: map.slot("IACKR"),
            psr: map.slot("PSR"),
            sscir: map.slot("SSCIR"),
            st: St {
                regs: map.reset_values(),
                levels: vec![0; words],
                pending: vec![0; words],
                cores: vec![Core::default(); n as usize],
                out: Lines::new(n as usize),
            },
            map,
        };
        intc.refresh_all();
        intc
    }

    /// Sets the level of interrupt source `vector`. Unknown vectors and software flags are
    /// ignored and return false.
    pub fn set_source(&mut self, vector: u16, asserted: bool, ctx: &mut Ctx) -> bool {
        let v = u32::from(vector);
        if v < self.cfg.software_flags || v >= self.cfg.sources {
            return false;
        }
        set_bit(&mut self.st.levels, v, asserted);
        self.refresh(v);
        self.evaluate(ctx);
        true
    }

    /// Level of the interrupt request to a processor.
    pub fn irq(&self, core: usize) -> bool {
        self.st.cores.get(core).is_some_and(|c| c.taken.is_some())
    }

    /// Whether a processor uses hardware vector mode.
    pub fn hardware_vector(&self, core: usize) -> bool {
        core < self.st.cores.len() && self.val(0) >> (4 * core) & 1 != 0
    }

    /// The interrupt acknowledge signal of hardware vector mode. Returns the vector.
    pub fn acknowledge(&mut self, core: usize, ctx: &mut Ctx) -> Option<u16> {
        if !self.irq(core) || !self.hardware_vector(core) {
            return None;
        }
        let vector = self.st.cores.get(core)?.intvec;
        self.accept(core, ctx);
        Some(vector)
    }

    fn iackr_value(&self, core: usize) -> u32 {
        let vec = self.st.cores.get(core).map_or(0, |c| c.intvec);
        self.val(self.iackr + core) | u32::from(vec) << 2
    }

    fn accept(&mut self, core: usize, ctx: &mut Ctx) {
        let depth = (1usize << self.cfg.priority_bits) - 2;
        let current = self.val(self.cpr + core);
        let Some(c) = self.st.cores.get_mut(core) else {
            return;
        };
        if c.lifo.len() >= depth {
            c.lifo.remove(0);
        }
        c.lifo.push(current as u8);
        if let Some(r) = c.taken.take() {
            self.put(self.cpr + core, r.priority.into());
            let psr = self.psr + usize::from(r.vector);
            self.put(psr, self.val(psr) & !SWT);
            self.refresh(r.vector.into());
        }
        // The request negates for at least one clock before a new one.
        self.st.out.set(core, false, ctx);
        self.evaluate(ctx);
    }

    fn refresh(&mut self, v: u32) {
        let on = if v < self.cfg.software_flags {
            self.val(self.sscir + v as usize) & 1 != 0
        } else {
            get_bit(&self.st.levels, v) || self.val(self.psr + v as usize) & SWT != 0
        };
        set_bit(&mut self.st.pending, v, on);
    }

    fn refresh_all(&mut self) {
        (0..self.cfg.sources).for_each(|v| self.refresh(v));
    }

    /// The highest priority request above CPR for a processor, lowest vector first.
    fn best(&self, core: usize) -> Option<Request> {
        let mask = (1 << self.cfg.priority_bits) - 1;
        let mut level = self.val(self.cpr + core);
        let mut best = None;
        for (w, word) in self.st.pending.iter().enumerate() {
            let mut bits = *word;
            while bits != 0 {
                let v = w * 32 + bits.trailing_zeros() as usize;
                bits &= bits - 1;
                let psr = self.val(self.psr + v);
                if psr & (0x8000 >> core) != 0 && psr & mask > level {
                    level = psr & mask;
                    best = Some(Request {
                        vector: v as u16,
                        priority: level as u8,
                    });
                }
            }
        }
        best
    }

    fn evaluate(&mut self, ctx: &mut Ctx) {
        for core in 0..self.st.cores.len() {
            let hardware = self.hardware_vector(core);
            let best = self.best(core);
            let Some(c) = self.st.cores.get_mut(core) else {
                continue;
            };
            let replace = match (c.taken, best) {
                (None, Some(_)) => true,
                // Hardware vector mode holds the first request it captured (21.6.2.1.4).
                (Some(t), Some(b)) => !hardware && b.priority > t.priority,
                (_, None) => false,
            };
            if replace {
                c.taken = best;
                c.intvec = best.map_or(c.intvec, |b| b.vector);
            }
            let on = c.taken.is_some();
            self.st.out.set(core, on, ctx);
        }
    }
}

fn get_bit(words: &[u32], v: u32) -> bool {
    words
        .get(v as usize / 32)
        .is_some_and(|w| w >> (v % 32) & 1 != 0)
}
fn set_bit(words: &mut [u32], v: u32, on: bool) {
    if let Some(w) = words.get_mut(v as usize / 32) {
        *w = *w & !(1 << (v % 32)) | u32::from(on) << (v % 32);
    }
}

impl Block for Intc {
    block_store!("INTC");

    fn steady(&self, h: Hit) -> bool {
        h.reg.name != "IACKR"
    }
    fn get(&mut self, h: Hit, ctx: &mut Ctx) -> Result<u32, Fault> {
        if h.reg.name == "IACKR" {
            let core = h.i as usize;
            // INTVEC is sampled before the acknowledge lets a waiting request replace it.
            let value = self.iackr_value(core);
            if !self.hardware_vector(core) {
                self.accept(core, ctx);
            }
            return Ok(value);
        }
        Ok(self.val(h.slot))
    }

    fn view(&self, h: Hit) -> Option<u32> {
        Some(match h.reg.name {
            "IACKR" => self.iackr_value(h.i as usize),
            _ => self.val(h.slot),
        })
    }

    fn set(&mut self, h: Hit, data: u32, lanes: u32, ctx: &mut Ctx) -> Result<(), Fault> {
        match h.reg.name {
            "EOIR" => {
                let core = h.i as usize;
                let popped = self.st.cores.get_mut(core).and_then(|c| c.lifo.pop());
                self.put(self.cpr + core, popped.unwrap_or(0).into());
            }
            "SSCIR" => {
                // SET wins over CLR when both are written (21.5.5).
                let flag = self.val(h.slot);
                let new = if data & 2 != 0 { 1 } else { flag & !data & 1 };
                self.put(h.slot, new);
                self.refresh(h.i);
            }
            "PSR_P" => {
                self.store(h, data, lanes);
                self.put(h.slot, self.val(h.slot) | data & SWT);
                self.refresh(h.i + self.cfg.software_flags);
            }
            "CPR" => {
                self.store(h, data, lanes);
                if let Some(c) = self.st.cores.get_mut(h.i as usize) {
                    c.taken = None;
                }
            }
            _ => {
                self.store(h, data, lanes);
            }
        }
        self.evaluate(ctx);
        Ok(())
    }
}

impl Peripheral for Intc {
    block_io!();

    fn reset(&mut self, _kind: ResetKind, ctx: &mut Ctx) {
        self.st.regs = self.map.reset_values();
        self.st.cores.fill(Core::default());
        self.refresh_all();
        self.evaluate(ctx);
    }

    fn capabilities(&self) -> Vec<Capability> {
        let mut c = vec![
            cap(
                "vector modes, priorities, LIFO, software flags",
                Modeled,
                "RM 21.6",
            ),
            cap(
                "request latency",
                Partial,
                "Requests reach the core without the 3 INTC clocks of RM 21.6.1.1",
            ),
        ];
        if self.cfg.monitor {
            c.push(cap("latency monitor", Unsupported, "RM 21.6.4"));
        }
        if self.cfg.master_protection {
            c.push(cap(
                "MPROT",
                Unsupported,
                "Register accesses carry no bus master number",
            ));
        }
        c
    }
}
