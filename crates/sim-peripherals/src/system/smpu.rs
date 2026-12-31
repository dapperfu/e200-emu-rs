//! System memory protection unit. Sources: MPC5744P Reference Manual, chapter 20; MPC5748G
//! Reference Manual, chapter 21, whose descriptors have six words with permission sets,
//! process identifiers and an owner.
//!
//! The device calls `check` for each access of a bus master to a slave port that the unit
//! monitors, and ends a refused access with a bus error.
use super::regs::*;
use crate::{Capability, CapabilityStatus::*, Ctx, Peripheral, ResetKind};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SmpuConfig {
    /// Number of region descriptors, a multiple of 4.
    pub regions: u32,
    pub cesr0: u32,
    /// Six-word descriptors.
    pub extended: bool,
}

impl SmpuConfig {
    pub const MPC5744P: Self = SmpuConfig {
        regions: 16,
        cesr0: 0x8002,
        extended: false,
    };
    /// One of the two instances.
    pub const MPC5748G: Self = SmpuConfig {
        regions: 16,
        cesr0: 0x8008,
        extended: true,
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SmpuAccessKind {
    Fetch,
    Read,
    Write,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SmpuAccess {
    pub addr: u32,
    /// Logical bus master number, 0 to 15.
    pub master: u8,
    pub supervisor: bool,
    pub kind: SmpuAccessKind,
    /// `None` for a master without a process identifier.
    pub pid: Option<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SmpuDecision {
    pub allowed: bool,
    pub cache_inhibited: bool,
}

const MASTERS: usize = 16;
const VLD: u32 = 1;
const RO: u32 = 8;
const CI: u32 = 2;
const FMT: u32 = 0x10;

#[derive(Serialize, Deserialize)]
struct St {
    regs: Vec<u32>,
    master: u8,
}

impl State for St {
    fn fits(&self, n: &Self) -> bool {
        self.regs.len() == n.regs.len() && n.master < 16
    }
}

/// Reference: Req: MEM-006, plans/20261230_215228_e200-sim-parallel-build.md
pub struct Smpu {
    cfg: SmpuConfig,
    map: Map,
    st: St,
}

const EAR: usize = 2;

impl Smpu {
    pub fn new(cfg: SmpuConfig) -> Self {
        let mut regs = vec![
            Reg::new("CESR0", 0, cfg.cesr0, 1).clears(0xFFFF_0000),
            Reg::ro("CESR1", 4, 0x8000 | (cfg.regions / 4)),
        ];
        let all = u32::MAX;
        // Resets and writable bits of the descriptor words.
        let words: &[(u32, u32)] = if cfg.extended {
            regs.extend([
                Reg::ro("EAR", 0x100, 0).array(16, 16),
                Reg::ro("ADTL", 0x104, 0).array(16, 16),
                Reg::ro("ACDL", 0x108, 0x80).array(16, 16),
            ]);
            &[
                (0, all & !0xF),
                (0xF, all & !0xF),
                (0, all),
                (0, 0xFFFF_C012),
                (0, 0xFFFF_0001),
                (0, 0xD),
            ]
        } else {
            regs.extend([
                Reg::ro("EAR", 0x100, 0).array(16, 8),
                Reg::ro("EDR", 0x104, 0x80).array(16, 8),
            ]);
            &[(0, all), (0, all), (0, all), (0, 0xB)]
        };
        let stride = if cfg.extended { 64 } else { 16 };
        for (i, (reset, w)) in (0..).zip(words) {
            let r = Reg::new("RGD", 0x400 + 4 * i, *reset, *w);
            regs.push(r.array(cfg.regions, stride));
        }
        let map = Map::new(regs, Reserved::Denied).word_only();
        Smpu {
            cfg,
            st: St {
                regs: map.reset_values(),
                master: 0,
            },
            map,
        }
    }
    /// Logical bus master of the following register accesses, for descriptor ownership.
    pub fn set_master(&mut self, master: u8) {
        self.st.master = master & 0xF;
    }
    fn slot_of(&self, word: usize, region: u32) -> usize {
        let details = if self.cfg.extended { 3 } else { 2 };
        EAR + details * MASTERS + word * self.cfg.regions as usize + region as usize
    }
    fn word(&self, word: usize, region: u32) -> u32 {
        self.val(self.slot_of(word, region))
    }
    fn valid(&self, region: u32) -> bool {
        let last = if self.cfg.extended { 5 } else { 3 };
        self.word(last, region) & VLD != 0
    }
    fn hits(&self, region: u32, a: &SmpuAccess) -> bool {
        let range = self.word(0, region)..=self.word(1, region);
        let pid_hit = match a.pid {
            Some(pid) if self.cfg.extended && self.word(4, region) & 1 != 0 => {
                let [want, mask, ..] = self.word(4, region).to_be_bytes();
                pid | mask == want | mask
            }
            _ => true,
        };
        self.valid(region) && range.contains(&a.addr) && pid_hit
    }
    fn permits(&self, region: u32, a: &SmpuAccess) -> bool {
        let field = self.word(2, region) >> (30 - 2 * u32::from(a.master & 15)) & 3;
        let word3 = self.word(3, region);
        if self.cfg.extended && word3 & FMT != 0 {
            // Permission set `field`, in the order SR SW SX UR UW UX.
            let set = if field == 0 {
                0
            } else {
                word3 >> (32 - 6 * field) & 0x3F
            };
            let bit = match a.kind {
                SmpuAccessKind::Read => 2,
                SmpuAccessKind::Write => 1,
                SmpuAccessKind::Fetch => 0,
            };
            return set >> (bit + if a.supervisor { 3 } else { 0 }) & 1 != 0;
        }
        let need = if a.kind == SmpuAccessKind::Write {
            1
        } else {
            2
        };
        field & need != 0
    }
    /// Without protection every access is allowed.
    pub fn enabled(&self) -> bool {
        self.val(0) & 1 != 0
    }
    /// Evaluates an access and captures a violation in the error registers.
    pub fn check(&mut self, a: SmpuAccess) -> SmpuDecision {
        if !self.enabled() {
            return SmpuDecision {
                allowed: true,
                cache_inhibited: false,
            };
        }
        let hit: Vec<u32> = (0..self.cfg.regions)
            .filter(|r| self.hits(*r, &a))
            .collect();
        let allowed = hit.iter().any(|r| self.permits(*r, &a));
        let cache_inhibited = !hit.is_empty() && hit.iter().all(|r| self.word(3, *r) & CI != 0);
        if !allowed {
            self.capture(&a, &hit);
        }
        SmpuDecision {
            allowed,
            cache_inhibited,
        }
    }
    fn capture(&mut self, a: &SmpuAccess, hit: &[u32]) {
        let n = usize::from(a.master & 15);
        let flag = 1 << (31 - n);
        if self.val(0) & flag != 0 {
            self.put(1, self.val(1) | flag);
            return;
        }
        self.put(0, self.val(0) | flag);
        let regions = hit.iter().fold(0, |m, r| m | 1u32 << (31 - r));
        let data = u32::from(a.kind != SmpuAccessKind::Fetch);
        let attributes = u32::from(a.supervisor) << 1 | data;
        let write = u32::from(a.kind == SmpuAccessKind::Write);
        self.put(EAR + n, a.addr);
        if self.cfg.extended {
            let pid = u32::from(a.pid.unwrap_or(0));
            let detail = pid << 24 | attributes << 8 | write << 7 | n as u32;
            self.put(EAR + MASTERS + n, detail);
            self.put(EAR + 2 * MASTERS + n, regions | 0x80);
        } else {
            let detail = regions | 0x80 | attributes << 5 | write << 4 | n as u32;
            self.put(EAR + MASTERS + n, detail);
        }
    }
}

impl Block for Smpu {
    block_store!("SMPU");

    fn set(&mut self, h: Hit, data: u32, lanes: u32, _ctx: &mut Ctx) -> Result<(), Fault> {
        match h.reg.name {
            "CESR0" => {
                self.store(h, data, lanes);
                self.put(1, self.val(1) & !(data & 0xFFFF_0000));
            }
            "RGD" => {
                let word = (h.reg.off - 0x400) / 4;
                let last = if self.cfg.extended { 5 } else { 3 };
                let control = self.slot_of(last, h.i);
                let state = self.val(control);
                let master = u32::from(self.st.master);
                let locked = if self.cfg.extended {
                    match state >> 2 & 3 {
                        0 => false,
                        1 => state >> 24 != master,
                        _ => true,
                    }
                } else {
                    state & RO != 0
                };
                if locked {
                    return Ok(());
                }
                if word == last as u32 {
                    if self.cfg.extended && data & 0xC == 8 {
                        return unsupported("RGD word 5 LCK = 10 is reserved");
                    }
                    let owner = if self.cfg.extended && data & 0xC != 0 {
                        master << 24
                    } else {
                        0
                    };
                    self.put(control, data & h.reg.w | owner);
                    return Ok(());
                }
                // The permission sets are writable only together with or after FMT = 1.
                let sets = self.cfg.extended && word == 3 && data & FMT == 0;
                let lanes = if sets { lanes & 0x3FFF } else { lanes };
                self.store(h, data, lanes);
                self.put(control, state & !VLD);
            }
            _ => {
                self.store(h, data, lanes);
            }
        }
        Ok(())
    }
}

impl Peripheral for Smpu {
    block_io!();

    fn reset(&mut self, _kind: ResetKind, _ctx: &mut Ctx) {
        self.st.regs = self.map.reset_values();
    }
    fn capabilities(&self) -> Vec<Capability> {
        vec![
            cap("region evaluation and error capture", Modeled, "RM 20.3"),
            cap(
                "register access by bus master and mode",
                Partial,
                "The device must call set_master; supervisor-only access is not checked",
            ),
        ]
    }
}
