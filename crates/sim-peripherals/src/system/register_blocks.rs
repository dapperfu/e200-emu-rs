//! Configuration and status blocks without a function in the simulation. Their registers have
//! the documented reset values, access rules and locks, so that startup code runs unchanged.
//! Behavior that a register would select, and that is missing, is in the capability list.
//!
//! Each constructor names its chapter of the MPC5744P Reference Manual (P) or the MPC5748G
//! Reference Manual (G). A value that depends on the UTEST flash or the part is an argument.
use super::regs::*;
use crate::{Capability, CapabilityStatus::*, Ctx, Peripheral, ResetKind};
use serde::{Deserialize, Serialize};

/// Access rules that a register table cannot express.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Rule {
    None,
    /// `masters` has one bit for each master port with a priority field.
    Crossbar {
        masters: u32,
    },
    /// PFCR3[BFEN_LK] locks the buffer enables.
    Flash,
    Password,
    Tamper,
}

#[derive(Serialize, Deserialize)]
struct St {
    regs: Vec<u32>,
    /// Write-once registers already written.
    written: u32,
}

impl State for St {
    fn fits(&self, n: &Self) -> bool {
        self.regs.len() == n.regs.len()
    }
}

/// Reference: Req: MCU-008, plans/20261230_215228_e200-sim-parallel-build.md
pub struct RegisterBlock {
    rule: Rule,
    note: &'static str,
    map: Map,
    st: St,
}

const ALL: u32 = u32::MAX;

/// Values of the STCU2 status registers after the startup self-test.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SelfTestResult {
    pub error: u32,
    /// LBS and LBE.
    pub lbist: [u32; 2],
    /// MBSL and MBEL, then on the MPC5748G MBSM, MBEM, MBSH and MBEH.
    pub mbist: [u32; 6],
}

/// Reset values of the SSCM that the boot process sets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SscmStatus {
    pub status: u16,
    pub memconfig: u16,
    pub user_options: u32,
    pub start_address: u32,
    /// MPC5748G only.
    pub hsm_start_address: u32,
    pub life_cycle: u32,
}

impl RegisterBlock {
    fn build(map: Map, rule: Rule, note: &'static str) -> Self {
        RegisterBlock {
            rule,
            note,
            st: St {
                regs: map.reset_values(),
                written: 0,
            },
            map,
        }
    }
    fn plain(regs: Vec<Reg>, note: &'static str) -> Self {
        Self::build(Map::new(regs, Reserved::Denied), Rule::None, note)
    }
    fn words(regs: Vec<Reg>, rule: Rule, note: &'static str) -> Self {
        Self::build(Map::new(regs, Reserved::Denied).word_only(), rule, note)
    }

    /// Flash controller, P 31.4.
    pub fn pflash_mpc5744p() -> Self {
        let regs = vec![
            Reg::new("PFLASH_PFCR1", 0, 0x601, 0xFFFF_EF57),
            Reg::new("PFLASH_PFCR3", 8, 0, 0xC011_0000),
            Reg::new("PFLASH_PFAPR", 0xC, ALL, ALL),
            Reg::new("PFLASH_PFCRCR", 0x10, 0, 0x110).traps(1),
            Reg::new("PFLASH_PFCRDE", 0x14, 0, 0xFF00_0000),
        ];
        Self::pflash(regs, 8)
    }
    /// Flash controller, G 73.3.
    pub fn pflash_mpc5748g() -> Self {
        let regs = vec![
            Reg::new("PFLASH_PFCR1", 0, 0x601, 0xFFFF_FF57),
            Reg::new("PFLASH_PFCR2", 4, 1, 0xFFFF_0057),
            Reg::new("PFLASH_PFCR3", 8, 0, 0xFC11_F000),
            Reg::new("PFLASH_PFAPR", 0xC, ALL, ALL),
            Reg::new("PFLASH_PFCRCR", 0x10, 0, 0x110).traps(1),
            Reg::new("PFLASH_PFCRDE", 0x14, 0, 0xFFFF_0000),
            Reg::new("PFLASH_PFCR4", 0x18, 1, 0xFFFF_0057),
        ];
        Self::pflash(regs, 16)
    }
    fn pflash(mut regs: Vec<Reg>, regions: u32) -> Self {
        for (name, off, w) in [
            ("PFLASH_PFCRD_Word0", 0x100, ALL & !0xF),
            ("PFLASH_PFCRD_Word1", 0x104, ALL & !0xF),
            ("PFLASH_PFCRD_Word2", 0x108, 0xFFFF_001F),
        ] {
            regs.push(Reg::new(name, off, 0, w).array(regions, 16));
        }
        Self::words(
            regs,
            Rule::Flash,
            "RWSC, the line buffers and prefetch set the time of instruction-timed runs. A prefetched line is assumed to be there at the next read. APC, ARBM and conflicts between ports take no time, and a buffer never returns outdated data (docs/timing.html). PFAPR protection has no effect; PFCRCR[GRMEN] is unsupported",
        )
    }
    /// RAM controller, P 30.2 and G 72.2.
    pub fn pramc() -> Self {
        Self::words(
            vec![Reg::new("PRAMC_PRCR1", 0, 0x200, 0x3C1)],
            Rule::None,
            "FT_DIS adds a wait state to SRAM reads of the Z4 cores in instruction-timed runs. The wait state of small writes, bursts and arbitration have no effect",
        )
    }
    /// Peripheral bridge 0 or 1, P 7.4.5.5 and chapter 19. Table 7-15 leaves out PACRE, so
    /// this uses the value of the register description.
    pub fn aips_mpc5744p(bridge: u32) -> Self {
        let pacr = match bridge {
            0 => [
                0x5400_4040,
                0x4044_4400,
                0x4000_4000,
                0x0040_0004,
                0x4444_4444,
                0x4000_4000,
                0,
                0,
            ],
            _ => [0x5000_0000, 0, 0, 0, 0x4444_4444, 0, 0, 0],
        };
        let mpra = Reg::new("AIPS_MPRA", 0, 0x7000_0000, 0x7F77_77FF);
        Self::aips(vec![mpra], pacr, [0x4444_4444; 32])
    }
    /// PBRIDGE_A, G 17.1.1.
    pub fn aips_a_mpc5748g() -> Self {
        let pacr = [
            0x5440_4400,
            0x4444_4004,
            0x4000_4440,
            0x0044_4000,
            0,
            0x4000_0000,
            0,
            0,
        ];
        let mut opacr = [0; 32];
        opacr[..16].copy_from_slice(&[
            0x4444_4045,
            0x0044_4004,
            0x0404_0404,
            0x4440_0040,
            0x0040_4040,
            0x0004_0040,
            0x4044_4000,
            0,
            0,
            0x0000_4444,
            0x0000_4444,
            0x4444_4000,
            0x0044_4400,
            0x0004_0000,
            0,
            0x0000_0004,
        ]);
        opacr[24..].copy_from_slice(&[
            0x0000_0044,
            0x4004_4440,
            0x0440_0040,
            0x4044_0000,
            0,
            0,
            0x4400_0000,
            0x0004_0000,
        ]);
        Self::aips_mpc5748g(0x7770_0000, pacr, opacr)
    }
    /// PBRIDGE_B, G 17.1.1.
    pub fn aips_b_mpc5748g() -> Self {
        let mut opacr = [0; 32];
        for (i, v) in [
            (2, 0x0000_0044),
            (3, 0x4000_0000),
            (5, 0x0400_0000),
            (9, 0x0000_4444),
            (10, 0x0000_4444),
            (11, 0x4444_4000),
            (12, 0x0044_4400),
            (15, 0x0000_0004),
            (26, 0x0040_0000),
            (30, 0x0400_0000),
        ] {
            opacr[i] = v;
        }
        Self::aips_mpc5748g(0x7770_0050, [0x5000_0000, 0, 0, 0, 0, 0, 0, 0], opacr)
    }
    fn aips_mpc5748g(mprb: u32, pacr: [u32; 8], opacr: [u32; 32]) -> Self {
        let regs = vec![
            Reg::new("AIPS_MPRA", 0, 0x7775_0000, 0x7777_7777),
            Reg::new("AIPS_MPRB", 4, mprb, 0x7777_7777),
        ];
        Self::aips(regs, pacr, opacr)
    }
    fn aips(mut regs: Vec<Reg>, pacr: [u32; 8], opacr: [u32; 32]) -> Self {
        let mut add = |name, base: u32, values: &[u32]| {
            for (off, v) in (base..).step_by(4).zip(values) {
                regs.push(Reg::new(name, off, *v, 0x7777_7777));
            }
        };
        add("AIPS_PACR", 0x100, &pacr);
        add("AIPS_OPACR", 0x140, &opacr);
        Self::words(
            regs,
            Rule::None,
            "Access rights are not enforced. Register accesses take no extra time: the manuals give no usable number (docs/timing.html)",
        )
    }
    /// Crossbar switch, P chapter 17. The manual refers to a chip-specific CRS reset value but
    /// does not give it.
    pub fn xbar_mpc5744p(crs_reset: u32) -> Self {
        Self::crossbar(
            vec![
                Reg::new("XBAR_PRS", 0, 0x0320_0010, 0x0770_0077).array(8, 0x100),
                Reg::new("XBAR_CRS", 0x10, crs_reset, 0xC063_0337).array(8, 0x100),
            ],
            0b110_0011,
        )
    }
    /// Crossbar switches of G chapter 16: AXBS_0 has 7 slave ports and AXBS_1 has 3.
    pub fn axbs_mpc5748g(slaves: u32) -> Self {
        Self::crossbar(
            vec![
                Reg::new("AXBS_PRS", 0, 0x7654_3210, 0x7777_7777).array(slaves, 0x100),
                Reg::new("AXBS_CRS", 0x10, 0x00FF_0010, 0xC0FF_0337).array(slaves, 0x100),
                Reg::new("AXBS_MGPCR", 0x800, 0, 7).array(8, 0x100),
            ],
            0xFF,
        )
    }
    fn crossbar(regs: Vec<Reg>, masters: u32) -> Self {
        let note = "Arbitration, parking and waiting for another master take no time (docs/timing.html); locks and priority checks are modeled";
        Self::words(regs, Rule::Crossbar { masters }, note)
    }
    /// Power control unit, P chapter 58.
    pub fn mc_pcu() -> Self {
        Self::plain(
            vec![
                Reg::ro("MC_PCU_PCONF0", 0, 0x5FF).write_widths(0),
                Reg::ro("MC_PCU_PSTAT", 0x40, 1).write_widths(0),
            ],
            "Status of the single power domain",
        )
    }
    /// Power management controller, P chapter 57.
    pub fn pmc_mpc5744p() -> Self {
        Self::plain(
            vec![
                Reg::ro("PMC_PMCSR", 0, 2),
                Reg::ro("PMC_RSSR", 4, 0),
                Reg::new("PMC_PMCCR", 8, 2, 0x8000_7C9B),
                Reg::new("PMC_IER", 0x10, 0, 0xBF00_7C98),
                Reg::w1c("PMC_ESR_0", 0x20, 0, 0x002A_7D9B),
                Reg::new("PMC_REE_0", 0x30, 0x7C98, 0x7C98),
                Reg::new("PMC_RES_0", 0x40, 0, 0x7C98),
                Reg::new("PMC_FIR", 0x70, 0, 0).traps(0xF),
                Reg::w1c("PMC_ESR_TD", 0x100, 0, 0x0D0D),
                Reg::new("PMC_REE_TD", 0x104, 0, 0x0D0D),
                Reg::new("PMC_RES_TD", 0x108, 0, 0x0D0D),
                Reg::new("PMC_CTL_TD", 0x10C, 0x0303, 0x7F7F),
                Reg::new("PMC_STTW", 0x13C, 0x7F, 0xFFF),
                Reg::new("PMC_VD_UTST", 0x140, 0, 0xFF).clears(0x2_0000),
            ],
            "Supplies and temperature stay nominal; fault injection is unsupported",
        )
    }
    /// Power management digital interface, G chapter 37. SGSR reads as after a cleared
    /// power-on reset.
    pub fn pmcdig_mpc5748g() -> Self {
        Self::plain(
            vec![
                Reg::new("PMCDIG_RDCR", 0, 0, 0x0011_0111),
                Reg::w1c("PMCDIG_SGSR", 4, 0, 0x18FF),
                Reg::new("PMCDIG_MCR", 0x10, 0, 0x8F07),
            ],
            "Supplies stay nominal; RAM retention has no effect",
        )
    }
    /// Platform configuration module, G chapter 22.
    pub fn pcm_mpc5748g() -> Self {
        Self::plain(
            vec![
                Reg::new("PCM_IAHB_BE0", 0, 0x0303_0300, 0x0707_0707),
                Reg::new("PCM_IAHB_BE1", 4, 0x0303_0303, 0x0707_0707),
                Reg::new("PCM_IAHB_BE2", 8, 0x0707_0707, 0x0707_0707),
                Reg::new("PCM_IAHB_BE3", 0xC, 0x0707, 0x0707),
                Reg::new("PCM_IPS_CGM_EN0", 0x10, 0x1111_1011, 0x1111_1111),
                Reg::new("PCM_IPS_CGM_EN1", 0x14, 1, 1),
            ],
            "Bus gasket options have no effect",
        )
    }
    /// Error injection module, P chapter 24.
    pub fn eim_mpc5744p() -> Self {
        Self::plain(
            vec![
                Reg::new("EIM_EIMCR", 0, 0, 0).traps(1),
                Reg::new("EIM_EICHEN", 4, 0, 1 << 31),
                Reg::new("EIM_EICHD_WORD0", 0x100, 0, 0xFF00_0000),
                Reg::new("EIM_EICHD_WORD1", 0x104, 0, ALL),
                Reg::new("EIM_EICHD_WORD2", 0x108, 0, ALL),
            ],
            "Error injection is unsupported",
        )
    }
    /// System status and configuration module, P chapter 56.
    pub fn sscm_mpc5744p(s: SscmStatus) -> Self {
        let mut regs = Self::sscm(s);
        regs.push(Reg::new("SSCM_ERROR", 6, 0, 3).size(2));
        Self::build(Map::new(regs, Reserved::Zero), Rule::None, SSCM_NOTE)
    }
    /// System status and configuration module, G chapter 56.
    pub fn sscm_mpc5748g(s: SscmStatus) -> Self {
        let mut regs = Self::sscm(s);
        regs.push(Reg::ro("SSCM_HSA", 0x30, s.hsm_start_address));
        regs.push(Reg::ro("SSCM_LCSTAT", 0x34, s.life_cycle));
        Self::build(Map::new(regs, Reserved::Zero), Rule::None, SSCM_NOTE)
    }
    fn sscm(s: SscmStatus) -> Vec<Reg> {
        vec![
            Reg::w1c("SSCM_STATUS", 0, s.status.into(), 0x6000).size(2),
            Reg::ro("SSCM_MEMCONFIG", 2, s.memconfig.into()).size(2),
            Reg::new("SSCM_DEBUGPORT", 8, 0, 7).size(2),
            Reg::ro("SSCM_UOPS", 0x20, s.user_options),
            Reg::ro("SSCM_PSA", 0x28, s.start_address),
        ]
    }
    /// Status of the lockstep comparators, P 11.3.
    ///
    /// Reference: Req: MCU-035, plans/20261231_155226_lockstep-and-fault-injection.md
    pub fn rccu_mpc5744p(comparing: bool) -> Self {
        let status = u32::from(comparing) << 31;
        let note = "Constant: a debugger does not turn the comparison off";
        Self::plain(vec![Reg::ro("RCCU_STAT", 0, status)], note)
    }
    /// Self-test control unit, P chapter 70.
    pub fn stcu2_mpc5744p(r: SelfTestResult) -> Self {
        let mut regs = vec![
            Reg::unmodeled("STCU_RUNSW", 4),
            Reg::unmodeled("STCU_SKC", 8),
            Reg::unmodeled("STCU_CFG", 0xC),
            Reg::unmodeled("STCU_WDG", 0x14),
            Reg::new("STCU_ERR_STAT", 0x24, r.error, 0x300),
            Reg::ro("STCU_LBS", 0x2C, r.lbist[0]),
            Reg::ro("STCU_LBE", 0x30, r.lbist[1]),
            // No shutdown self-test has run.
            Reg::ro("STCU_LBSSW", 0x34, 0),
            Reg::ro("STCU_LBESW", 0x38, 0),
            Reg::unmodeled("STCU_LBUFM", 0x3C),
            Reg::ro("STCU_MBSL", 0x44, r.mbist[0]),
            Reg::ro("STCU_MBEL", 0x50, r.mbist[1]),
            Reg::ro("STCU_MBSLSW", 0x5C, 0),
            Reg::ro("STCU_MBELSW", 0x68, 0),
            Reg::unmodeled("STCU_MB_CTRL", 0x600).array(27, 4),
        ];
        for off in [0x100, 0x104, 0x120, 0x124] {
            regs.push(Reg::unmodeled("STCU_LB", off).array(4, 0x40));
        }
        Self::plain(regs, STCU_NOTE)
    }
    /// Self-test control unit, G chapter 77.
    pub fn stcu2_mpc5748g(r: SelfTestResult) -> Self {
        let mut regs = vec![
            Reg::unmodeled("STCU2_RUN", 0),
            Reg::unmodeled("STCU2_SKC", 8),
            Reg::unmodeled("STCU2_CFG", 0xC),
            Reg::unmodeled("STCU2_WDG", 0x14),
            Reg::new("STCU2_ERR_STAT", 0x24, r.error, 0x300),
            Reg::unmodeled("STCU2_ERR_FM", 0x28),
            Reg::ro("STCU2_LBS", 0x2C, r.lbist[0]),
            Reg::ro("STCU2_LBE", 0x30, r.lbist[1]),
            Reg::unmodeled("STCU2_LBUFM", 0x40),
            Reg::ro("STCU2_MBSL", 0x44, r.mbist[0]),
            Reg::ro("STCU2_MBSM", 0x48, r.mbist[2]),
            Reg::ro("STCU2_MBSH", 0x4C, r.mbist[4]),
            Reg::ro("STCU2_MBEL", 0x50, r.mbist[1]),
            Reg::ro("STCU2_MBEM", 0x54, r.mbist[3]),
            Reg::ro("STCU2_MBEH", 0x58, r.mbist[5]),
            Reg::unmodeled("STCU2_MBUFM", 0x74).array(3, 4),
            Reg::unmodeled("STCU2_MB_CTRL", 0x600).array(19, 4),
        ];
        for off in [0x100, 0x104, 0x110, 0x114, 0x118, 0x11C] {
            regs.push(Reg::unmodeled("STCU2_LB", off).array(3, 0x40));
        }
        Self::plain(regs, STCU_NOTE)
    }
    /// Password and device security module, G chapter 80. `locks` holds the LOCK0-LOCK3 values
    /// that the DCF records give to the four password groups. Without a record, a lock bit is
    /// one. `production` is true from the OEM Production life cycle on.
    pub fn pass_mpc5748g(life_cycle: u32, locks: [[u32; 4]; 4], production: bool) -> Self {
        let mut regs = vec![
            Reg::ro("PASS_LCSTAT", 0, life_cycle),
            Reg::new("PASS_CHSEL", 8, 0, 3),
            Reg::ro("PASS_CSTAT", 0x10, 0),
            Reg::new("PASS_CIN", 0x20, 0, 0).array(8, 4).widths(4),
        ];
        let lock3 = 0x601F_FFFF | if production { 1 << 31 } else { 0 };
        let masks = [
            ("PASS_LOCK0", ALL),
            ("PASS_LOCK1", 0xFFFF),
            ("PASS_LOCK2", ALL),
            ("PASS_LOCK3", lock3),
        ];
        for (group, values) in (0..).zip(locks) {
            for (i, ((name, w), v)) in (0..).zip(masks.into_iter().zip(values)) {
                let off = 0x100 + 0x10 * group + 4 * i;
                regs.push(Reg::new(name, off, v, w).widths(4));
            }
        }
        let note =
            "Locks are stored but not applied to the flash; password challenges are unsupported";
        Self::build(Map::new(regs, Reserved::Denied), Rule::Password, note)
    }
    /// Tamper detection module, G chapter 81. The diary base address comes from a DCF record.
    pub fn tdm_mpc5748g(diary_base: u32) -> Self {
        let regs = vec![
            Reg::ro("TDM_TDRSR", 0, 0x3F).write_widths(0),
            Reg::ro("TDM_LFPAR", 4, 0).write_widths(0),
            Reg::ro("TDM_DBA", 8, diary_base).write_widths(0),
            Reg::new("TDM_STO_KEY", 0x10, 0, ALL).array(6, 4),
        ];
        let note = "Key override is modeled; diary programming is not observed, and locks are not applied to the flash";
        Self::build(Map::new(regs, Reserved::Denied), Rule::Tamper, note)
    }

    fn crossbar_accepts(&self, h: Hit, data: u32, masters: u32) -> bool {
        let slaves = h.reg.n as usize;
        let control = self.val(slaves + h.i as usize);
        if h.reg.off < 0x100 && control >> 31 != 0 {
            return false;
        }
        if h.reg.off != 0 {
            return true;
        }
        let ports = (0..8).filter(|m| masters >> m & 1 != 0);
        let levels = ports.fold(0u32, |set, m| set | 1 << (data >> (4 * m) & 7));
        // Every port needs its own level below the number of ports.
        levels == (1 << masters.count_ones()) - 1
    }
}

const SSCM_NOTE: &str =
    "Boot status is an input of the model; DEBUGPORT and bus abort enables have no effect";
const STCU_NOTE: &str =
    "Result registers only; shutdown self-tests and their registers are unsupported";
const OVERRIDE_KEY: u32 = 0x55AA_5A5A;

impl Block for RegisterBlock {
    block_store!("register block");

    fn set(&mut self, h: Hit, data: u32, lanes: u32, _ctx: &mut Ctx) -> Result<(), Fault> {
        let mut lanes = lanes;
        match self.rule {
            Rule::None => {}
            Rule::Crossbar { masters } => {
                if !self.crossbar_accepts(h, data, masters) {
                    return Err(Fault::Denied);
                }
            }
            Rule::Flash => {
                let locked = self.val(self.map.slot("PFLASH_PFCR3")) & 1 << 16 != 0;
                if locked && matches!(h.reg.off, 0 | 4 | 0x18) {
                    lanes &= !1;
                }
            }
            Rule::Password => {
                if h.reg.name == "PASS_CIN" {
                    return unsupported("password challenge");
                }
                let lock3 = h.slot + 3 - (h.reg.off as usize >> 2 & 3);
                if h.reg.off >= 0x100 && self.val(lock3) >> 31 != 0 {
                    return Ok(());
                }
            }
            Rule::Tamper => {
                let bit = 1 << h.i;
                if self.st.written & bit != 0 {
                    return Ok(());
                }
                self.st.written |= bit;
                if data == OVERRIDE_KEY {
                    self.put(0, self.val(0) & !bit);
                }
            }
        }
        self.store(h, data, lanes);
        Ok(())
    }
}

impl Peripheral for RegisterBlock {
    block_io!();

    fn reset(&mut self, _kind: ResetKind, _ctx: &mut Ctx) {
        self.st.regs = self.map.reset_values();
        self.st.written = 0;
    }
    fn capabilities(&self) -> Vec<Capability> {
        vec![cap("registers only", Partial, self.note)]
    }
}
