use crate::debug::{Compare, dbcr0};
use crate::model::{Model, hid0};
use crate::spr::{self, Rule, SprDef};
use crate::timer::Timers;
use crate::{CoreConfig, ResetRequest};
use e200_isa::{CoreProfile, CpuState, Exception, Feature, msr};
use e200_memory::{Mas, Mpu, MpuAccess, Permission, Tlb, TlbFault, mpu0csr0};
use serde::{Deserialize, Serialize};

/// A profile is stored as its name.
mod profile_name {
    use super::*;
    use serde::{Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(p: &&'static CoreProfile, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(p.name)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<&'static CoreProfile, D::Error> {
        let name = String::deserialize(d)?;
        CoreProfile::by_name(&name).ok_or_else(|| D::Error::custom("unknown core profile"))
    }
}

/// Machine check syndrome bits.
pub mod mcsr {
    pub const MCP: u32 = 1 << 31;
    pub const EXCP_ERR: u32 = 1 << 27;
    pub const NMI: u32 = 1 << 20;
    pub const MAV: u32 = 1 << 19;
    pub const MEA: u32 = 1 << 18;
    pub const IF: u32 = 1 << 16;
    pub const LD: u32 = 1 << 15;
    pub const ST: u32 = 1 << 14;
    pub const G: u32 = 1 << 13;
    /// The address in MCAR came from user mode. Only the MPC57xx cores have it, and nothing sets it yet.
    pub const U: u32 = 1 << 17;
    pub const BUS_IRERR: u32 = 1 << 4;
    pub const BUS_DRERR: u32 = 1 << 3;
    pub const BUS_WRERR: u32 = 1 << 2;
    /// Bits that describe an error. Every other bit that is set takes a machine check once
    /// MSR[ME] is set.
    /// Reference: e200z4RM Rev. 0, 5.4; MPC5744PRM Rev. 6, 15.8.3
    pub const STATUS: u32 = MAV | MEA | U;
    /// The "Async Mchk" and "Error Report" bits, which drive the machine check output.
    /// Reference: e200z4RM Rev. 0, 2.4.7
    pub const OUTPUT: u32 = MCP | EXCP_ERR | BUS_IRERR | BUS_DRERR | BUS_WRERR | IF | LD | ST | G;
}

pub mod num {
    pub const DEAR: u16 = 61;
    pub const ESR: u16 = 62;
    pub const IVPR: u16 = 63;
    pub const DBSR: u16 = 304;
    pub const DBCR0: u16 = 308;
    pub const MCSR: u16 = 572;
    pub const MCAR: u16 = 573;
    pub const HID0: u16 = 1008;
    pub const L1CSR0: u16 = 1010;
    pub const L1CSR1: u16 = 1011;
}

/// Address translation result and page attributes.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Page {
    pub real: u32,
    pub write_through: bool,
    pub cache_inhibited: bool,
    pub guarded: bool,
    pub little_endian: bool,
    pub vle: bool,
}

impl Page {
    /// Address and attributes without translation or protection.
    #[inline]
    fn flat(ea: u32) -> Self {
        Page {
            real: ea,
            write_through: false,
            cache_inhibited: false,
            guarded: false,
            little_endian: false,
            vle: true,
        }
    }
}

/// Everything in a core except the registers that instructions reach directly.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct System {
    #[serde(with = "profile_name")]
    pub profile: &'static CoreProfile,
    pub model: Model,
    pub config: CoreConfig,
    /// Stored registers by number.
    regs: Vec<u32>,
    pub mas: Mas,
    pub tlb: Option<Tlb>,
    pub mpu: Option<Mpu>,
    pub timers: Timers,
    /// The local reservation flag, HID1[ATS].
    pub reserved: bool,
    pub critical: bool,
    pub external: bool,
    pub nmi: bool,
    /// Machine check causes of the cores that do not hold them in MCSR.
    pub checks: u32,
    pub reset_request: Option<ResetRequest>,
    /// Word that the last fetch read, so that its wait states count once.
    pub fetched: Option<u32>,
}

impl System {
    pub fn new(profile: &'static CoreProfile, model: Model, config: CoreConfig) -> Self {
        let mut s = System {
            profile,
            model,
            config,
            regs: vec![0; 1024],
            mas: Mas::default(),
            tlb: profile
                .has(Feature::Mmu)
                .then(|| Tlb::new(profile.tlb_entries, model.page_sizes(profile.tlb_entries))),
            mpu: profile.has(Feature::Mpu).then(Mpu::default),
            timers: Timers::default(),
            reserved: false,
            critical: false,
            external: false,
            nmi: false,
            checks: 0,
            reset_request: None,
            fetched: None,
        };
        s.reset();
        s
    }

    /// Resets registers, protection and pending events. Input levels belong to the sources.
    pub fn reset(&mut self) {
        for d in spr::list(self.profile, self.model) {
            // The manuals list the others as unaffected: DEAR, IVPR, IVORs, SPRGs, MCAR.
            let kept = matches!(d.num, 61 | 63 | 256 | 272..=279 | 400..=415 | 528..=531 | 573 | 604 | 605);
            if !kept {
                self.set(d.num, d.reset_value());
            }
        }
        if self.model.has_mcsrr() {
            self.set(286, u32::from(self.config.cpu_id));
        }
        if let Some(t) = &mut self.tlb {
            t.reset(self.config.reset_vector, self.config.vle);
        }
        if let Some(m) = &mut self.mpu {
            m.reset();
        }
        self.timers.tcr = 0;
        self.timers.tsr = 0;
        self.reserved = false;
        self.nmi = false;
        self.checks = 0;
        self.reset_request = None;
        self.fetched = None;
    }

    pub fn get(&self, n: u16) -> u32 {
        self.regs.get(usize::from(n)).copied().unwrap_or(0)
    }
    pub fn set(&mut self, n: u16, v: u32) {
        if let Some(r) = self.regs.get_mut(usize::from(n)) {
            *r = v;
        }
    }
    pub fn set_bits(&mut self, n: u16, v: u32) {
        self.set(n, self.get(n) | v);
    }

    fn mas(&mut self, n: u16) -> &mut u32 {
        let m = &mut self.mas;
        match n {
            624 => &mut m.mas0,
            625 => &mut m.mas1,
            626 => &mut m.mas2,
            627 => &mut m.mas3,
            628 => &mut m.mas4,
            _ => &mut m.mas6,
        }
    }

    /// Exception for a register that does not exist, or that the access direction excludes.
    ///
    /// Reference: e200z4RM Rev. 0, 2.5.1 and 3.16; e200z0CORERM Rev. 0, table 3-3
    fn invalid(&self, n: u16, user: bool) -> Exception {
        if user && spr::privileged(n) {
            Exception::Privileged
        } else if self.model == Model::Z0 && spr::z0_unimplemented(n) {
            Exception::UnimplementedOperation
        } else {
            Exception::Illegal
        }
    }

    fn lookup(&self, cpu: &CpuState, n: u16) -> Result<&'static SprDef, Exception> {
        let user = cpu.msr & msr::PR != 0;
        match spr::find(self.profile, self.model, n) {
            Some(_) if user && spr::privileged(n) => Err(Exception::Privileged),
            Some(d) => Ok(d),
            // Caches of the cores without a core manual are not described register by register.
            None if self.model == Model::Mpc57xx
                && matches!(n, 1010 | 1011)
                && self.profile.name != "e200z210n3" =>
            {
                Err(unsupported(format!(
                    "SPR {n} on {}, which no manual describes",
                    self.profile.name
                )))
            }
            None => Err(self.invalid(n, user)),
        }
    }

    /// Reading has no side effects, so a debugger uses this too.
    ///
    /// Reference: Req: CPU-001, CPU-019, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn read_spr(&self, cpu: &CpuState, n: u16) -> Result<u32, Exception> {
        if self.model == Model::Z0 && (400..416).contains(&n) {
            // The z0 vector offsets can be read but not written.
            return if cpu.msr & msr::PR != 0 {
                Err(Exception::Privileged)
            } else {
                Ok(u32::from(n - 400) * 16)
            };
        }
        let d = self.lookup(cpu, n)?;
        match d.rule {
            Rule::WriteOnly => return Err(self.invalid(n, cpu.msr & msr::PR != 0)),
            Rule::Unmodeled => return Err(unsupported(format!("read of SPR {}", d.name))),
            _ => {}
        }
        Ok(match n {
            1 => cpu.xer,
            8 => cpu.lr,
            9 => cpu.ctr,
            26 | 27 => cpu.srr[usize::from(n - 26)],
            58 | 59 => cpu.csrr[usize::from(n - 58)],
            570 | 571 => cpu.mcsrr[usize::from(n - 570)],
            574 | 575 => cpu.dsrr[usize::from(n - 574)],
            512 => cpu.spefscr,
            22 => self.timers.dec,
            // User-readable aliases of the supervisor registers.
            260..=263 => self.get(n + 16),
            268 => self.timers.tb as u32,
            269 => (self.timers.tb >> 32) as u32,
            336 => self.timers.tsr,
            340 => self.timers.tcr,
            624 => self.mas.mas0,
            625 => self.mas.mas1,
            626 => self.mas.mas2,
            627 => self.mas.mas3,
            628 => self.mas.mas4,
            630 => self.mas.mas6,
            1009 => self.get(n) | u32::from(self.reserved) << 7,
            1014 => self.mpu.as_ref().map_or(0, |m| m.csr0),
            286 if d.rule == Rule::ReadOnly => u32::from(self.config.cpu_id),
            _ if d.rule == Rule::ReadOnly => {
                let value = match n {
                    1023 => self.config.svr,
                    _ => spr::fixed_value(self.profile, self.model, n, self.get(num::L1CSR1)),
                };
                value
                    .ok_or_else(|| unsupported(format!("no documented value for SPR {}", d.name)))?
            }
            _ => self.get(n),
        })
    }

    /// Reference: Req: CPU-019, CPU-023, plans/20261230_215228_e200-sim-parallel-build.md
    pub fn write_spr(&mut self, cpu: &mut CpuState, n: u16, v: u32) -> Result<(), Exception> {
        let d = self.lookup(cpu, n)?;
        let mask = match d.rule {
            Rule::Store(mask) => mask,
            Rule::WriteOnly => u32::MAX,
            Rule::ReadOnly => return Err(self.invalid(n, cpu.msr & msr::PR != 0)),
            Rule::ZeroOnly if v == 0 => return Ok(()),
            Rule::ZeroOnly | Rule::Unmodeled => {
                return Err(unsupported(format!("write of 0x{v:08X} to SPR {}", d.name)));
            }
        };
        let missing = v & spr::unmodeled_bits(self.model, n);
        if missing != 0 {
            return Err(unsupported(format!(
                "function of bits 0x{missing:08X} of SPR {}",
                d.name
            )));
        }
        let v = v & mask;
        match n {
            1 => cpu.xer = v,
            8 => cpu.lr = v,
            9 => cpu.ctr = v,
            26 | 27 => cpu.srr[usize::from(n - 26)] = v,
            58 | 59 => cpu.csrr[usize::from(n - 58)] = v,
            570 | 571 => cpu.mcsrr[usize::from(n - 570)] = v,
            574 | 575 => cpu.dsrr[usize::from(n - 574)] = v,
            512 => cpu.spefscr = v,
            22 => self.timers.dec = v,
            54 => self.timers.decar = v,
            284 => self.timers.tb = self.timers.tb & !0xFFFF_FFFF | u64::from(v),
            285 => self.timers.tb = self.timers.tb & 0xFFFF_FFFF | u64::from(v) << 32,
            336 => self.timers.tsr &= !v,
            340 => self.timers.write_tcr(v),
            num::DBSR => self.set(n, self.get(n) & !v),
            num::DBCR0 => {
                self.set(n, v & !dbcr0::RST);
                if v & dbcr0::RST != 0 && v & dbcr0::IDM != 0 {
                    self.reset_request = Some(ResetRequest::Debug((v >> 28 & 3) as u8));
                }
            }
            num::MCSR if self.model.has_mcsrr() => self.set(n, self.get(n) & !v),
            624..=630 => {
                let i = (n - 624) as u8;
                let (mask, ones) = match &self.tlb {
                    Some(t) => (t.mas_mask(i), 0),
                    None => (Mpu::mas_mask(i), Mpu::mas_ones(i)),
                };
                *self.mas(n) = v & mask | ones;
            }
            1012 => {
                if v != 0
                    && let Some(t) = &mut self.tlb
                {
                    t.flash_invalidate();
                }
            }
            1014 => {
                if let Some(m) = &mut self.mpu {
                    if v & mpu0csr0::MPUFI != 0 {
                        m.flash_invalidate();
                    }
                    m.csr0 = v & mpu0csr0::WRITABLE;
                }
            }
            _ => self.set(n, v & !spr::self_clearing(self.model, n)),
        }
        Ok(())
    }

    /// Rationale: Every access comes here, and without a TLB or an enabled MPU there is nothing
    /// to look up.
    /// Reference: Req: MEM-004, MEM-005, plans/20261230_215228_e200-sim-parallel-build.md
    #[inline]
    pub fn translate(
        &mut self,
        cpu: &CpuState,
        ea: u32,
        len: u32,
        want: Permission,
    ) -> Result<Page, Exception> {
        if self.tlb.is_none() && !self.mpu.as_ref().is_some_and(Mpu::enabled) {
            return Ok(Page::flat(ea));
        }
        self.look_up(cpu, ea, len, want)
    }

    fn look_up(
        &mut self,
        cpu: &CpuState,
        ea: u32,
        len: u32,
        want: Permission,
    ) -> Result<Page, Exception> {
        let user = cpu.msr & msr::PR != 0;
        let pid = self.get(48) as u8;
        let store = want == Permission::Write;
        let (page, allowed) = if let Some(tlb) = &self.tlb {
            let space = match want {
                Permission::Execute => msr::IS,
                _ => msr::DS,
            };
            let ts = cpu.msr & space != 0;
            match tlb.translate(ea, ts, pid, user, want) {
                Ok(t) => (
                    Page {
                        real: t.real,
                        write_through: t.write_through,
                        cache_inhibited: t.cache_inhibited,
                        guarded: t.guarded,
                        little_endian: t.little_endian,
                        // A core without the encoding has no VLE attribute.
                        vle: t.vle && self.profile.has(Feature::Vle),
                    },
                    t.allowed,
                ),
                Err(TlbFault::Miss) => {
                    tlb.record_miss(&mut self.mas, ea, ts, pid);
                    return Err(match want {
                        Permission::Execute => Exception::InsnTlb,
                        _ => Exception::DataTlb { ea, store },
                    });
                }
                Err(TlbFault::Undefined(what)) => {
                    return Err(unsupported(format!("{what} at 0x{ea:08X}")));
                }
            }
        } else {
            let mut page = Page::flat(ea);
            let mut allowed = true;
            if let Some(mpu) = &self.mpu {
                let access = MpuAccess {
                    ea,
                    len,
                    pid,
                    user,
                    want,
                };
                let r = mpu.check(access).map_err(|what| unsupported(what.into()))?;
                (page.cache_inhibited, page.guarded) = (r.cache_inhibited, r.guarded);
                allowed = r.allowed;
            }
            (page, allowed)
        };
        match (allowed, want) {
            (true, _) => Ok(page),
            (false, Permission::Execute) => Err(Exception::InsnStorage {
                byte_ordering: false,
                mismatched_vle: false,
            }),
            (false, _) => Err(Exception::DataStorage {
                ea,
                store,
                byte_ordering: false,
                cache_lock: false,
            }),
        }
    }

    /// Whether internal debug mode is on. Without it no compare hits.
    pub fn debugs(&self) -> bool {
        self.get(num::DBCR0) & dbcr0::IDM != 0
    }
    pub fn compare(&self, msr: u32) -> Compare<'_> {
        let r = |a: usize, b: usize| self.regs.get(a..b).unwrap_or(&[]);
        Compare {
            model: self.model,
            msr,
            dbcr0: self.get(num::DBCR0),
            iac_control: [self.get(309), self.get(564)],
            iac: [r(312, 316), r(565, 569)],
            dbcr2: self.get(310),
            dbcr4: self.get(563),
            dac: [self.get(316), self.get(317)],
        }
    }

    /// Records debug events. IDE marks events that came while debug interrupts were off.
    pub fn record_debug(&mut self, msr: u32, status: u32) {
        if status != 0 && self.get(num::DBCR0) & dbcr0::IDM != 0 {
            let late = if msr & msr::DE == 0 {
                crate::debug::dbsr::IDE
            } else {
                0
            };
            self.set_bits(num::DBSR, status | late);
        }
    }

    pub fn timebase_runs(&self) -> bool {
        if !self.model.has_timers() || self.get(num::HID0) & hid0::TBEN == 0 {
            return false;
        }
        let frozen = self.get(num::DBCR0) & dbcr0::FT != 0
            && self.get(num::DBSR) & !crate::debug::dbsr::STATUS != 0;
        !frozen
    }
    pub fn tick_timers(&mut self, ticks: u64) {
        if let Some(level) = self.timers.advance(ticks) {
            self.reset_request = Some(ResetRequest::Watchdog(level));
        }
    }
}

pub(crate) fn unsupported(what: String) -> Exception {
    Exception::Unsupported { what }
}
