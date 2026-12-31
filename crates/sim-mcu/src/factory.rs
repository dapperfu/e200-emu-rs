//! Builds the model of a peripheral from its entry in the device definition.
use crate::control::{Lockstep, LockstepMode};
use crate::definition::{Device, Peripheral, Retention};
use crate::unit::{Block, FlashStore, Unit};
use e200_memory::{Memory, MemoryKind};
use sim_peripherals::comms::{
    dmamux::{DmaMux, DmaMuxConfig},
    dspi::{Dspi, DspiConfig},
    edma::Edma,
    enet::{Enet, EnetConfig},
    flexcan::{CanFidelity, FlexCan, FlexCanConfig},
    i2c::I2c,
    linflexd::{LinflexConfig, Linflexd},
};
use sim_peripherals::motor::*;
use sim_peripherals::system::register_blocks::SscmStatus;
use sim_peripherals::system::*;

/// What a device needs from its package and board.
#[derive(Clone, Debug)]
pub struct Surroundings {
    /// The MPC5744P package is the 257 MAPBGA. It shows in the identification registers.
    pub bga: bool,
    pub adc_reference_uv: i64,
    pub adc_supply_uv: i64,
    /// Frequency at the crystal pins by clock source name.
    pub crystals: Vec<(String, u32)>,
    /// SWT_0 runs after a reset, as without a DCF record.
    pub watchdog: bool,
    pub lockstep: Lockstep,
}

impl Default for Surroundings {
    /// 3.3 V supplies and no crystal.
    fn default() -> Self {
        Surroundings {
            bga: false,
            watchdog: true,
            adc_reference_uv: 3_300_000,
            adc_supply_uv: 3_300_000,
            crystals: vec![],
            lockstep: Lockstep::default(),
        }
    }
}

/// Purpose: Refuse a device whose blocks have no parameters here.
/// Reference: Req: MCU-001, SAFE-001, plans/20261230_215228_e200-sim-parallel-build.md
pub fn known(device: &Device) -> Result<(), String> {
    match device.name() {
        "MPC5744P" | "MPC5748G" => Ok(()),
        other => Err(format!(
            "there are no models for the device {other}, only for the MPC5744P and the MPC5748G"
        )),
    }
}

/// The MPC5744P, with dual PLL and lockstep core. Otherwise the MPC5748G. See `known`.
fn is_p(device: &Device) -> bool {
    device.name() == "MPC5744P"
}

/// Purpose: Create every modeled block with the parameters of its instance.
/// Constraints: A block without a model, or without a documented reset value that it needs,
/// answers with the reason. An access to it then stops the simulation.
/// Reference: Req: MCU-001, MCU-032, plans/20261230_215228_e200-sim-parallel-build.md
pub fn build(device: &Device, p: &Peripheral, env: &Surroundings) -> Unit {
    let block = match block(device, p, env) {
        Ok(b) => b,
        Err(reason) => return Unit::Missing(reason.to_owned()),
    };
    let table = if is_p(device) {
        reg_prot::MPC5744P
    } else {
        reg_prot::MPC5748G
    };
    // The lock area of a block that shares its 16 KB slot belongs to the slot's main block.
    let whole = p.window + p.size == 0x4000;
    let ranges = protection_name(p).map_or(&[][..], |n| reg_prot::ranges(table, n));
    if p.reg_prot && whole && !ranges.is_empty() {
        Unit::Protected(Box::new(Protected::new(block, ranges)))
    } else {
        Unit::Plain(block)
    }
}

/// The name of a block in the register protection tables of the manuals.
fn protection_name(p: &Peripheral) -> Option<&'static str> {
    Some(match p.model.as_str() {
        "linflexd" if p.name == "LINFLEXD_0" => "LINFlex0",
        "linflexd" if p.name == "LINFLEXD_1" => "LINFlex1",
        "mc_cgm" => "MC_CGM",
        "mc_me" => "MC_ME",
        "mc_rgm" => "MC_RGM",
        "pit" => "PIT",
        "siul2" => "SIUL2",
        _ => return None,
    })
}

fn block(device: &Device, p: &Peripheral, env: &Surroundings) -> Result<Block, &'static str> {
    let is_p = is_p(device);
    let number = p.name.rsplit('_').next().and_then(|n| n.parse().ok());
    let n: u8 = number.unwrap_or(0);
    let (vref, supply) = (env.adc_reference_uv, env.adc_supply_uv);
    Ok(match (p.model.as_str(), is_p) {
        ("intc", true) => Block::Intc(Intc::new(IntcConfig::MPC5744P)),
        ("intc", false) => Block::Intc(Intc::new(IntcConfig::MPC5748G)),
        ("siul2", _) => Block::Siul2(Siul2::new(siul2(device, env))),
        ("mc_me", true) => Block::McMe(McMe::new(McMeConfig::mpc5744p(0))),
        ("mc_me", false) => {
            let boot = device.silicon.boot.entry.unwrap_or(0);
            Block::McMe(McMe::new(McMeConfig::mpc5748g(boot)))
        }
        ("mc_cgm", true) => Block::other(McCgm::new(McCgmConfig::mpc5744p())),
        ("mc_cgm", false) => Block::other(McCgm::new(McCgmConfig::mpc5748g())),
        ("mc_rgm", true) => Block::other(McRgm::new(McRgmConfig::MPC5744P)),
        ("mc_rgm", false) => Block::other(McRgm::new(McRgmConfig::MPC5748G)),
        ("plldig", true) => Block::other(PllDig::new(PllConfig::MPC5744P)),
        ("plldig", false) => Block::other(PllDig::new(PllConfig::MPC5748G)),
        ("xosc", _) => Block::other(Oscillator::new(match (is_p, p.name.as_str()) {
            (true, _) => OscillatorConfig::MPC5744P_XOSC,
            (_, "SXOSC") => OscillatorConfig::MPC5748G_SXOSC,
            _ => OscillatorConfig::MPC5748G_FXOSC,
        })),
        ("ircosc", _) => Block::other(RcOscillator::new(match (is_p, p.name.as_str()) {
            (true, _) => RcConfig::MPC5744P_IRCOSC,
            (_, "SIRC") => RcConfig::MPC5748G_SIRC,
            _ => RcConfig::MPC5748G_FIRC,
        })),
        ("cmu", _) => Block::other(Cmu::new(match (is_p, n) {
            (true, 0) => CmuConfig::MPC5744P_CMU0,
            (true, _) => CmuConfig::MPC5744P_CMU,
            _ => CmuConfig::MPC5748G,
        })),
        ("pit", true) => Block::other(Pit::new(PitConfig::MPC5744P)),
        ("pit", false) => Block::other(Pit::new(PitConfig::MPC5748G)),
        ("stm", true) => Block::other(Stm::new(StmConfig::MPC5744P)),
        ("stm", false) => Block::other(Stm::new(StmConfig::MPC5748G)),
        ("swt", _) => Block::other(Swt::new(match (is_p, n) {
            (true, _) => SwtConfig::MPC5744P.with_enable(env.watchdog),
            (_, 0) => SwtConfig::MPC5748G_0.with_enable(env.watchdog),
            _ => SwtConfig::MPC5748G_1,
        })),
        ("sema4", _) => Block::Sema42(Sema42::new()),
        ("smpu", true) => Block::Smpu(Smpu::new(SmpuConfig::MPC5744P)),
        ("smpu", false) => Block::Smpu(Smpu::new(SmpuConfig::MPC5748G)),
        ("xbic", _) => Block::Xbic(Xbic::new()),
        ("memu", _) => Block::Memu(Memu::new(match (is_p, n) {
            (false, 1) => MemuConfig::MPC5748G_1,
            _ => MemuConfig::MPC5744P,
        })),
        ("crc", true) => Block::other(Crc::new(CrcConfig::MPC5744P)),
        ("crc", false) => Block::other(Crc::new(CrcConfig::MPC5748G)),
        ("wkpu", true) => Block::other(Wkpu::new(WkpuConfig::MPC5744P)),
        ("wkpu", false) => Block::other(Wkpu::new(WkpuConfig::MPC5748G)),
        // CFG without a record in the UTEST flash: MPC5744PRM Addendum Rev. 2, 2.4.14.
        ("fccu", true) => Block::other(Fccu::new(FccuConfig::mpc5744p(0x3F))),
        ("fccu", false) => Block::other(Fccu::new(FccuConfig::MPC5748G)),
        ("c55fmc", _) => {
            let config = if is_p {
                C55fmcConfig::mpc5744p([0; 4])
            } else {
                C55fmcConfig::mpc5748g()
            };
            Block::Flash(Box::new(C55fmc::new(config, flash(device))))
        }
        ("pflash", true) => Block::other(RegisterBlock::pflash_mpc5744p()),
        ("pflash", false) => Block::other(RegisterBlock::pflash_mpc5748g()),
        ("pram", _) => Block::other(RegisterBlock::pramc()),
        ("aips", _) => Block::other(match (is_p, p.name.as_str()) {
            (true, "PBRIDGE_0") => RegisterBlock::aips_mpc5744p(0),
            (true, _) => RegisterBlock::aips_mpc5744p(1),
            (_, "PBRIDGE_A") => RegisterBlock::aips_a_mpc5748g(),
            _ => RegisterBlock::aips_b_mpc5748g(),
        }),
        // CRS has an undocumented reset value. `traps` stops a read of it.
        ("xbar", true) => Block::other(RegisterBlock::xbar_mpc5744p(0)),
        ("xbar", false) => Block::other(RegisterBlock::axbs_mpc5748g(if n == 0 { 7 } else { 3 })),
        ("mc_pcu", _) => Block::other(RegisterBlock::mc_pcu()),
        ("sscm", _) => Block::other(sscm(device, env, 0, false)),
        ("rccu", _) => match env.lockstep.mode {
            LockstepMode::Off => return Err("the checker core is not simulated (lockstep is off)"),
            mode => Block::other(RegisterBlock::rccu_mpc5744p(mode == LockstepMode::On)),
        },
        ("flexpwm", _) => Block::other(FlexPwm::new()),
        ("etimer", _) => Block::other(ETimer::new(n == 0, p.dma.len())),
        ("adc", _) => Block::other(Adc::new(match (is_p, n) {
            (true, _) => AdcConfig::mpc5744p(n < 2, vref, supply),
            // Its reference is bonded to its supply. MPC5748G Data Sheet Rev. 6, Table 5, note 7.
            (_, 0) => AdcConfig::mpc5748g_adc0(supply, supply),
            _ => AdcConfig::mpc5748g_adc1(vref, supply),
        })),
        ("ctu", _) if n == 0 => Block::other(Ctu::ctu0()),
        ("ctu", _) => Block::other(Ctu::ctu1()),
        ("bctu", _) => Block::other(Bctu::new()),
        ("emios", _) => Block::other(match n {
            0 => Emios::emios0(),
            1 => Emios::emios1(),
            _ => Emios::emios2(),
        }),
        ("sgen", _) => Block::other(Sgen::new()),
        ("flexcan", true) => {
            Block::other(FlexCan::new(FlexCanConfig::mpc5744p(CanFidelity::Frame)))
        }
        ("flexcan", false) => {
            let config = FlexCanConfig::mpc5748g(n, CanFidelity::Frame);
            Block::other(FlexCan::new(config))
        }
        ("linflexd", true) => Block::other(Linflexd::new(LinflexConfig::mpc5744p())),
        ("linflexd", false) => Block::other(Linflexd::new(LinflexConfig::mpc5748g(n))),
        ("dspi", _) => Block::other(Dspi::new(match (is_p, p.name.starts_with("SPI")) {
            (true, _) => DspiConfig::mpc5744p(n),
            (_, true) => DspiConfig::mpc5748g_spi(n),
            _ => DspiConfig::mpc5748g_dspi(n),
        })),
        ("i2c", _) => Block::other(I2c::new()),
        // No board definition describes a PHY.
        ("enet", true) => Block::other(Enet::new(EnetConfig::mpc5744p(None))),
        ("enet", false) => Block::other(Enet::new(EnetConfig::mpc5748g(None))),
        ("edma", _) => Block::other(Edma::new()),
        ("dmamux", true) => Block::other(DmaMux::new(DmaMuxConfig::mpc5744p())),
        ("dmamux", false) => Block::other(DmaMux::new(DmaMuxConfig::mpc5748g())),
        ("pmc", _) => Block::other(RegisterBlock::pmc_mpc5744p()),
        ("eim", _) => Block::other(RegisterBlock::eim_mpc5744p()),
        ("pmcdig", _) => Block::other(RegisterBlock::pmcdig_mpc5748g()),
        ("pcm", _) => Block::other(RegisterBlock::pcm_mpc5748g()),
        _ if p.name.starts_with("STCU") => {
            return Err("self-test results depend on records in the UTEST flash");
        }
        _ if p.name.starts_with("TSENS") => return Err("the sensor has no registers"),
        _ => return Err("no model exists for this block"),
    })
}

fn siul2(device: &Device, env: &Surroundings) -> Siul2Config {
    let mut config = if is_p(device) {
        Siul2Config::mpc5744p(env.bga)
    } else {
        Siul2Config::mpc5748g(0)
    };
    let resets = device.pads.pad.iter().map(|p| (p.mscr, p.reset.mscr()));
    config.pad_resets = resets.filter(|(_, v)| *v != siul2::MSCR_RESET).collect();
    config
}

/// The SSCM after a boot from flash. BMODE is 011 on the MPC5744P and 101 (BAF) on the
/// MPC5748G. PSA is the address that the search found, or the entry of the BAF.
///
/// UOPS shows CCE at bit 2 and WDE, which is 0 with the watchdog, at bit 0. Bit 0 is the most
/// significant one.
/// Assumptions: The reserved bits of UOPS read as 0. The manual gives two values for them.
///
/// Reference: MPC5744PRM Rev. 6, 7.11.1.1, 7.11.1.2, 56.3.1; MPC5748GRM Rev. 7.1, 56.5.4
/// Reference: Req: MCU-035, plans/20261231_155226_lockstep-and-fault-injection.md
pub fn sscm(device: &Device, env: &Surroundings, start: u32, vle: bool) -> RegisterBlock {
    if is_p(device) {
        let checker = env.lockstep.mode != LockstepMode::Disabled;
        RegisterBlock::sscm_mpc5744p(SscmStatus {
            status: 3 << 5 | u16::from(vle) << 4,
            memconfig: 0x2C5 << 6 | 2 << 1,
            start_address: start,
            user_options: u32::from(checker) << 29 | u32::from(!env.watchdog) << 31,
            ..SscmStatus::default()
        })
    } else {
        RegisterBlock::sscm_mpc5748g(SscmStatus {
            status: 5 << 5,
            start_address: device.silicon.boot.entry.unwrap_or(0),
            ..SscmStatus::default()
        })
    }
}

/// Settings of DCF records in flash that no option gives. The device starts as without them.
///
/// Reference: MPC5744PRM Addendum Rev. 2, Table 2-25; MPC5748GRM Rev. 7.1, Tables 11-5 and 11-6
/// Reference: Req: MCU-032, SAFE-010, plans/20261230_215228_e200-sim-parallel-build.md
pub fn records(device: &Device) -> &'static [(&'static str, &'static str)] {
    if is_p(device) {
        &[
            ("fccu", "first value of FCCU_CFG"),
            ("soc_conf[CCE]", "disables the checker core"),
            ("PMC_REE", "reset reaction of the voltage detectors"),
            (
                "PMC_LVD_MISC",
                "reset reaction of the temperature sensors, trimming",
            ),
            (
                "serial_and_sec, pwd_low, pwd_hi",
                "serial boot and censorship",
            ),
            (
                "otp_mid_low, otp_high, otp_256_l",
                "one-time programmable blocks",
            ),
            ("STCU clients", "self-test at start"),
        ]
    } else {
        &[
            ("UTEST_MISC[XOSC_EN]", "starts the crystal during reset"),
            ("UTEST_MISC[BAF_DIS]", "boot code after STANDBY"),
            ("UTEST_MISC[HSM_SWT_DIS]", "watchdog of the HSM"),
            ("UTEST_MISC[SUF_DIS]", "reaction to a self-test fault"),
            (
                "UTEST_MISC[HVD_EN, REG_TYPE, 5V_3P3V]",
                "supply and its detectors",
            ),
            (
                "UTEST_MISC[REGISTER_WALL_BYP]",
                "latency between the crossbars",
            ),
            (
                "UTEST_MISC[EXT_REG_CTRL, EXT_REG_POL, PORST_MASK]",
                "external regulator",
            ),
            ("EXT_REG_EXIT_TRIM_WAIT", "delay of the external regulator"),
            ("STCU clients", "self-test at start"),
            (
                "PASS and TDM clients",
                "censorship, flash locks and tamper detection",
            ),
            ("HSM clients", "security module"),
        ]
    }
}

/// Registers whose reset value no manual gives. A read stops the simulation instead of
/// returning a guess.
///
/// Reference: Req: SAFE-003, MCU-032, plans/20261230_215228_e200-sim-parallel-build.md
pub fn traps(device: &Device, p: &Peripheral, env: &Surroundings) -> Vec<(u32, &'static str)> {
    let dcf = "the value comes from configuration records that are not modeled";
    match (p.model.as_str(), is_p(device)) {
        ("xbar", true) => (0..8)
            .map(|n| (0x10 + 0x100 * n, "the manual gives no reset value for CRS"))
            .collect(),
        ("sscm", true) if env.lockstep.mode == LockstepMode::Off => vec![(0x20, dcf)],
        ("sscm", false) => vec![(0, dcf), (0x20, dcf), (0x30, dcf), (0x34, dcf)],
        ("siul2", false) => vec![(4, "no manual lists the package and mask fields of MIDR1")],
        _ => vec![],
    }
}

/// Flash regions, erased. Mirrors are addresses of the same regions.
fn flash(device: &Device) -> FlashStore {
    let regions = device.silicon.memory.iter().filter(|m| {
        use crate::definition::MemoryKind::*;
        m.mirror_of.is_none() && matches!(m.kind, Flash | DataFlash | Utest)
    });
    let new = |m: &crate::definition::Memory| Memory::new(MemoryKind::Flash, m.base, m.size).ok();
    FlashStore(regions.filter_map(new).collect())
}

/// The definitions of `rams`, in the same order. The definition check refuses a region that
/// `rams` would leave out.
pub fn ram_definitions(device: &Device) -> impl Iterator<Item = &crate::definition::Memory> {
    use crate::definition::MemoryKind::*;
    let ram = device.silicon.memory.iter();
    ram.filter(|m| matches!(m.kind, Sram | LocalData))
}

/// RAM regions with unknown contents.
///
/// Assumptions: The manuals do not say which resets keep the RAM. Here it survives a functional
/// reset, and loses its contents and its ECC bits in a destructive or power-on reset.
/// Reference: Req: MCU-007, plans/20261230_215228_e200-sim-parallel-build.md
pub fn rams(device: &Device) -> Vec<Memory> {
    ram_definitions(device)
        .filter_map(|m| {
            let kind = MemoryKind::Sram {
                ecc: true,
                keep_destructive: m.retention == Some(Retention::Powered),
                keep_functional: true,
            };
            Memory::new(kind, m.base, m.size).ok()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::Fidelity;
    use crate::definition::{mpc5744p, mpc5748g};
    use crate::{Mcu, McuOptions};
    use std::sync::Arc;

    /// It must not get the parameters of another device.
    #[test]
    fn an_unknown_device_is_refused() {
        let new = |name: &str| {
            let mut device = mpc5744p().unwrap();
            device.silicon.name = name.into();
            let options = McuOptions {
                env: Surroundings::default(),
                fidelity: Fidelity::Functional,
                allow_unmodeled: vec![],
                queue_limit: 1000,
            };
            Mcu::new(Arc::new(device), options)
        };
        assert!(new("MPC5744P").is_ok());
        let e = new("MPC5746R").err().unwrap_or_default();
        assert!(e.contains("no models for the device MPC5746R"), "{e}");
    }

    /// Purpose: The definition says `unmodeled` for exactly the blocks that have no model, and a
    /// block that only stores register values says so.
    /// Reference: Req: MCU-032, SAFE-001, plans/20261230_215228_e200-sim-parallel-build.md
    #[test]
    fn definitions_and_models_agree() {
        for device in [mpc5744p().unwrap(), mpc5748g().unwrap()] {
            let mut stores = vec![];
            for p in &device.silicon.peripheral {
                let name = format!("{} {}", device.name(), p.name);
                let mut env = Surroundings::default();
                env.lockstep.mode = LockstepMode::On;
                let unit = build(&device, p, &env);
                let missing = matches!(unit, Unit::Missing(_));
                assert_eq!(p.model == "unmodeled", missing, "{name}: {}", p.model);
                let list = unit.model().map(|m| m.capabilities()).unwrap_or_default();
                if list.iter().any(|c| c.feature == "registers only") {
                    stores.push(p.model.as_str());
                }
            }
            stores.sort_unstable();
            stores.dedup();
            let own: &[&str] = if is_p(&device) {
                &["eim", "pmc", "rccu"]
            } else {
                &["pcm", "pmcdig"]
            };
            let common = ["aips", "mc_pcu", "pflash", "pram", "sscm", "xbar"];
            let mut expected = [&common[..], own].concat();
            expected.sort_unstable();
            assert_eq!(stores, expected, "{}", device.name());
        }
    }
}
