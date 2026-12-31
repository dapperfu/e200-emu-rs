//! Spot values copied by hand from the reference manuals, not from the definition files.
//!
//! Purpose: Catch extraction errors in the device definitions.
//! Reference: Req: MCU-001, MCU-002, MCU-004, MCU-005, MCU-006, PAD-002, plans/20261230_215228_e200-sim-parallel-build.md

use sim_mcu::definition::{Device, Level, MemoryKind, PadKind, Param, Pull, mpc5744p, mpc5748g};

fn p() -> Device {
    mpc5744p().expect("MPC5744P definition")
}

fn g() -> Device {
    mpc5748g().expect("MPC5748G definition")
}

/// Name, base, model and MC_ME peripheral control number.
type Slot = (&'static str, u32, &'static str, Option<u8>);

fn slots(d: &Device, expected: &[Slot]) {
    for (name, base, model, pctl) in expected {
        let p = d.peripheral(name).unwrap_or_else(|| panic!("no {name}"));
        assert_eq!(
            (p.base, p.model.as_str(), p.pctl),
            (Some(*base), *model, *pctl),
            "{name}"
        );
        let first = p.start().expect("base");
        assert_eq!(d.peripheral_at(first).map(|x| x.name.as_str()), Some(*name));
        assert_eq!(
            d.peripheral_at(first + p.size - 1).map(|x| x.name.as_str()),
            Some(*name)
        );
    }
}

fn vectors(d: &Device, expected: &[(&str, &str, u16)]) {
    for (name, line, vector) in expected {
        let p = d.peripheral(name).unwrap_or_else(|| panic!("no {name}"));
        assert_eq!(p.irq.get(*line), Some(vector), "{name}.{line}");
    }
}

fn dma(d: &Device, expected: &[(&str, &str, &str, u8)]) {
    for (name, signal, mux, slot) in expected {
        let p = d.peripheral(name).unwrap_or_else(|| panic!("no {name}"));
        assert!(
            p.dma
                .iter()
                .any(|q| q.signal == *signal && q.mux == *mux && q.slot == *slot),
            "{name}.{signal}"
        );
    }
}

fn outputs(d: &Device, expected: &[(&str, u16, u8, &str, &str)]) {
    for (pad, mscr, sss, module, signal) in expected {
        let p = d.pad(pad).unwrap_or_else(|| panic!("no {pad}"));
        assert_eq!(p.mscr, *mscr, "{pad}");
        let o = p
            .out
            .iter()
            .find(|o| o.sss == *sss)
            .unwrap_or_else(|| panic!("{pad} SSS {sss}"));
        assert_eq!(
            (o.module.as_str(), o.signal.as_str()),
            (*module, *signal),
            "{pad}"
        );
    }
}

fn inputs(d: &Device, expected: &[(u16, &str, u8, &str)]) {
    for (imcr, module, sss, pad) in expected {
        let i = d.input(*imcr).unwrap_or_else(|| panic!("no IMCR {imcr}"));
        assert_eq!(i.module, *module, "IMCR {imcr}");
        let s = i.select.iter().find(|s| s.sss == *sss);
        assert_eq!(
            s.and_then(|s| s.pad.as_deref()),
            Some(*pad),
            "IMCR {imcr} SSS {sss}"
        );
    }
}

fn route(d: &Device, from: (&str, &str), to: (&str, &str)) -> bool {
    d.silicon.route.iter().any(|r| {
        (r.from.module.as_str(), r.from.signal.as_str()) == from
            && (r.to.module.as_str(), r.to.signal.as_str()) == to
    })
}

/// Addendum Rev. 2 Table 2-6.
#[test]
fn mpc5744p_bases() {
    slots(
        &p(),
        &[
            ("FLEXPWM_0", 0xFBC0_0000, "flexpwm", Some(255)),
            ("CTU_0", 0xFBC1_0000, "ctu", Some(251)),
            ("ETIMER_0", 0xFBC2_0000, "etimer", Some(247)),
            ("ADC_2", 0xFBE0_8000, "adc", Some(235)),
            ("DSPI_3", 0xFBE7_4000, "dspi", Some(208)),
            ("LINFLEXD_0", 0xFBE8_4000, "linflexd", Some(204)),
            ("FCCU", 0xFBF5_8000, "fccu", None),
            ("INTC_0", 0xFC04_0000, "intc", None),
            ("SWT_0", 0xFC05_0000, "swt", None),
            ("STM_0", 0xFC06_8000, "stm", None),
            ("ENET_0", 0xFC0B_0000, "enet", Some(12)),
            ("ADC_1", 0xFFE0_4000, "adc", Some(126)),
            ("CAN_0", 0xFFEC_0000, "flexcan", Some(79)),
            ("PIT_0", 0xFFF8_4000, "pit", Some(30)),
            ("MC_ME", 0xFFFB_8000, "mc_me", None),
            ("SIUL2", 0xFFFC_0000, "siul2", None),
            ("SIPI_0", 0xFFFD_0000, "unmodeled", Some(11)),
            ("SSCM", 0xFFFF_8000, "sscm", None),
        ],
    );
    // Four blocks share the MC_CGM slot.
    let at = |a| p().peripheral_at(a).map(|x| x.name.clone());
    assert_eq!(at(0xFFFB_0080).as_deref(), Some("XOSC"));
    assert_eq!(at(0xFFFB_0100).as_deref(), Some("PLLDIG"));
    assert_eq!(at(0xFFFB_07E8).as_deref(), Some("MC_CGM"));
    assert_eq!(at(0xFFFB_0040), None);
}

/// RM Rev. 6 Tables 7-16, 7-18 and 7-19.
#[test]
fn mpc5744p_vectors_and_dma() {
    let d = p();
    vectors(
        &d,
        &[
            ("SWT_0", "timeout", 32),
            ("STM_0", "ch3", 39),
            ("DMA_0", "ch31", 84),
            ("PIT_0", "ch0", 226),
            ("SIUL2", "eirq0", 243),
            ("DSPI_0", "eoqf", 260),
            ("LINFLEXD_0", "rxi", 376),
            ("LINFLEXD_1", "err", 382),
            ("ADC_1", "eoc", 500),
            ("CAN_0", "mb0_3", 522),
            ("CAN_2", "mb56_63", 556),
            ("ETIMER_0", "rcf", 621),
            ("FLEXPWM_0", "reload0", 655),
            ("FLEXPWM_1", "fault", 682),
            ("CTU_0", "adc", 713),
            ("SGEN_0", "error", 732),
        ],
    );
    dma(
        &d,
        &[
            ("DSPI_2", "tfff", "DMAMUX_0", 1),
            ("LINFLEXD_0", "rx", "DMAMUX_0", 21),
            ("ADC_3", "dma", "DMAMUX_1", 13),
            ("SIUL2", "req3", "DMAMUX_1", 27),
        ],
    );
}

/// Addendum Rev. 2 Table 2-5.
#[test]
fn mpc5744p_pads() {
    let d = p();
    outputs(
        &d,
        &[
            ("A[0]", 0, 1, "ETIMER_0", "ETC0"),
            ("PA0", 0, 2, "DSPI_2", "SCK"),
            ("PA4", 4, 1, "ETIMER_1", "ETC0"),
            ("PB0", 16, 1, "CAN_0", "TXD"),
            ("PF12", 92, 4, "FLEXPWM_1", "A1"),
        ],
    );
    inputs(
        &d,
        &[
            (32, "CAN_0", 1, "PA15"),
            (32, "CAN_0", 2, "PB1"),
            (59, "ETIMER_0", 2, "PA0"),
            (165, "LINFLEXD_0", 1, "PB3"),
            (165, "LINFLEXD_0", 2, "PB7"),
            (173, "SIUL2", 1, "PA0"),
        ],
    );
    let e12 = d.pad("PE12").expect("PE12");
    assert_eq!((e12.mscr, e12.kind), (76, PadKind::Input));
    let analog: Vec<_> = e12
        .analog
        .iter()
        .map(|a| (a.module.as_str(), a.channel))
        .collect();
    assert_eq!(analog, [("ADC_1", Some(6)), ("ADC_3", Some(5))]);
    assert_eq!(d.pad_by_mscr(43).map(|p| p.name.as_str()), Some("PC11"));
    assert!(d.pad("PZ0").is_none());
    assert!(d.pad("J1").is_none(), "a connector name is not a pad");
    // RM Rev. 6 Table 4-16. C[11]: SMC and HYS set. A[2]: also IBE and PUE, with pull-down.
    assert_eq!(d.pad("PC11").map(|p| p.reset.mscr()), Some(0x0084_0000));
    assert_eq!(d.pad("PA2").map(|p| p.reset.mscr()), Some(0x008D_0000));
}

/// Addendum Rev. 2 Tables 2-6 and 2-9, RM Rev. 6 section 56.4.
/// Verifies MEM-002.
#[test]
fn mpc5744p_memory_boot_and_cores() {
    let d = p();
    let s = &d.silicon;
    assert_eq!(
        d.memory_at(0x4005_FFFF).map(|m| m.kind),
        Some(MemoryKind::Sram)
    );
    assert!(d.memory_at(0x4006_0000).is_none());
    assert_eq!(d.memory_at(0x5080_0000).and_then(|m| m.core), Some(0));
    assert_eq!(
        d.memory_at(0x011F_FFFF).map(|m| m.kind),
        Some(MemoryKind::Flash)
    );
    assert_eq!(s.boot.locations[2], 0x00FA_0000);
    // The header word of the example firmware: VLE flag and boot identifier.
    assert_eq!(0x015A_0000 & s.boot.mask, s.boot.value);
    assert_eq!(s.boot.vector[0].offset, 4);
    assert_eq!((s.core.len(), s.core[1].programmable), (2, false));
}

/// RM Rev. 6 section 27.3, Tables 7-25 and 7-26, Addendum Rev. 2 Table 2-22.
#[test]
fn mpc5744p_clocks_and_routes() {
    let d = p();
    let t = &d.silicon.clock;
    let bus = t
        .divider
        .iter()
        .find(|x| x.name == "PBRIDGE_CLK")
        .and_then(|x| x.control.as_ref());
    let bus = bus.expect("PBRIDGE_CLK divider");
    // MC_CGM_SC_DC0 resets to 8001_0000h: enabled, divide by two.
    assert_eq!((bus.offset, bus.get(0x8001_0000)), (0x7E8, 1));
    let motor = t
        .selector
        .iter()
        .find(|x| x.name == "AC0_CLK")
        .expect("AC0");
    assert_eq!(motor.control.as_ref().map(|c| c.get(0x0200_0000)), Some(2));
    assert!(
        motor
            .input
            .iter()
            .any(|i| i.value == 2 && i.clock == "PLL0_PHI")
    );
    assert!(route(
        &d,
        ("FLEXPWM_0", "MASTER_RELOAD"),
        ("CTU_0", "PWM_REL")
    ));
    assert!(route(&d, ("ETIMER_2", "T5"), ("CTU_1", "ETIMER2_IN")));
    assert!(route(
        &d,
        ("CTU_1", "TRIGGER_0"),
        ("ADC_2", "INJECTION_TRIGGER")
    ));
    assert!(route(&d, ("ETIMER_1", "T1"), ("FLEXPWM_0", "CLOCK")));
    assert!(route(&d, ("SWT_0", "FIRST_TIMEOUT"), ("FCCU", "NCF72")));
}

/// RM Rev. 7.1 Tables 3-5 to 3-9.
#[test]
fn mpc5748g_bases() {
    slots(
        &g(),
        &[
            ("INTC", 0xFC04_0000, "intc", None),
            ("SWT_2", 0xFC05_8000, "swt", None),
            ("STM_1", 0xFC06_C000, "stm", None),
            ("SEMA4", 0xFC03_C000, "sema4", None),
            ("BCTU", 0xFFC1_0000, "bctu", Some(0)),
            ("EMIOS_1", 0xFBC3_8000, "emios", Some(2)),
            ("EMIOS_2", 0xFFC3_C000, "emios", Some(3)),
            ("ENET_0", 0xFFCC_4000, "enet", Some(15)),
            ("ADC_1", 0xFBE0_0000, "adc", Some(25)),
            ("I2C_3", 0xFBE6_C000, "i2c", Some(33)),
            ("DSPI_2", 0xFFE7_4000, "dspi", Some(42)),
            ("LINFLEXD_2", 0xFFE9_0000, "linflexd", Some(52)),
            ("LINFLEXD_17", 0xFBEA_C000, "linflexd", Some(67)),
            ("CAN_0", 0xFFEC_0000, "flexcan", Some(70)),
            ("CAN_7", 0xFBEC_C000, "flexcan", Some(77)),
            ("SPI_4", 0xFFFD_4000, "dspi", Some(100)),
            ("SPI_5", 0xFBFA_4000, "dspi", Some(101)),
            ("DMAMUX_1", 0xFFF6_C200, "dmamux", None),
            ("PIT_0", 0xFFF8_4000, "pit", Some(91)),
            ("SIUL2", 0xFFFC_0000, "siul2", None),
            ("HSM", 0xFFF3_0000, "unmodeled", None),
        ],
    );
    let at = |a| g().peripheral_at(a).map(|x| x.name.clone());
    assert_eq!(at(0xFFFB_0040).as_deref(), Some("FXOSC"));
    assert_eq!(at(0xFFFB_07E4).as_deref(), Some("MC_CGM"));
}

/// RM Rev. 7.1 Tables 23-1 and 71-1.
#[test]
fn mpc5748g_vectors_and_dma() {
    let d = g();
    vectors(
        &d,
        &[
            ("SWT_1", "timeout", 33),
            ("STM_2", "ch0", 44),
            ("ENET_0", "group0", 210),
            ("RTC", "api", 225),
            ("PIT_0", "ch15", 241),
            ("PIT_0", "rti", 242),
            ("DSPI_3", "ddif", 294),
            ("SPI_2", "spef", 320),
            ("SPI_5", "spef", 347),
            ("LINFLEXD_2", "rxi", 382),
            ("LINFLEXD_17", "err", 429),
            ("I2C_3", "irq", 446),
            ("ADC_1", "eoc", 554),
            ("CAN_0", "pretended_network", 565),
            ("CAN_0", "mb0_3", 568),
            ("CAN_7", "mb64_95", 658),
            ("EMIOS_1", "ch0_1", 722),
            ("EMIOS_2", "ch30_31", 753),
        ],
    );
    dma(
        &d,
        &[
            ("LINFLEXD_1", "rx", "DMAMUX_1", 30),
            ("DSPI_2", "tfff", "DMAMUX_0", 25),
            ("SPI_5", "cmd", "DMAMUX_1", 20),
            ("I2C_1", "tx", "DMAMUX_1", 39),
            ("I2C_2", "rx", "DMAMUX_0", 43),
            ("CAN_6", "dma", "DMAMUX_0", 45),
            ("CAN_7", "dma", "DMAMUX_1", 43),
            ("EMIOS_2", "ch17", "DMAMUX_1", 45),
        ],
    );
}

/// The signal workbook attached to RM Rev. 7.1, and Table 32-4.
#[test]
fn mpc5748g_pads() {
    let d = g();
    outputs(
        &d,
        &[
            ("PA[0]", 0, 2, "MC_CGM", "CLKOUT0"),
            ("PB0", 16, 1, "CAN_0", "CAN0TX"),
            ("PC8", 40, 1, "LINFLEXD_2", "LIN2TX"),
            ("PG2", 98, 4, "LINFLEXD_11", "LIN11TX"),
            ("PH1", 113, 4, "ENET_0", "MII_RMII_0_TXD0"),
            ("PJ4", 148, 1, "SPI_1", "SCLK_1"),
        ],
    );
    inputs(
        &d,
        &[
            (188, "CAN_0", 2, "PB1"),
            (202, "LINFLEXD_2", 2, "PC9"),
            (208, "LINFLEXD_8", 3, "PK3"),
            (331, "ENET_0", 1, "PM3"),
        ],
    );
    let disabled = d
        .input(188)
        .and_then(|i| i.select.first())
        .and_then(|s| s.level);
    assert_eq!(disabled, Some(Level::Low));
    let b4 = d.pad("PB4").expect("PB4");
    assert_eq!((b4.mscr, b4.kind), (20, PadKind::Input));
    // ADC1_P[0] is channel 9.
    assert_eq!(
        (b4.analog[0].module.as_str(), b4.analog[0].channel),
        ("ADC_1", Some(9))
    );
    // TCK, TMS and TDI leave reset with an input buffer and a pull-up.
    let pulled = d
        .pads
        .pad
        .iter()
        .filter(|p| p.reset.pull == Pull::Up)
        .count();
    assert!(pulled >= 4, "{pulled}");
    assert_eq!(d.pads.pad.len(), 264);
}

/// RM Rev. 7.1 chapters 2, 3, 31 and 57, Tables 34-1 and 76-2.
/// Verifies MEM-002.
#[test]
fn mpc5748g_memory_boot_clocks_and_routes() {
    let d = g();
    let s = &d.silicon;
    assert_eq!(
        d.memory_at(0x400B_FFFF).map(|m| m.name.as_str()),
        Some("SRAM_2")
    );
    assert!(d.memory_at(0x400C_0000).is_none());
    assert!(d.memory_at(0x0158_0000).is_none());
    let flash: u32 = s
        .flash_block
        .iter()
        .filter(|b| b.memory == "LARGE_FLASH")
        .map(|b| b.size)
        .sum();
    assert_eq!(flash, 5632 * 1024);
    assert_eq!(
        (s.boot.locations[1], s.boot.skipped_with_hsm[0]),
        (0x00FC_0000, 0x00F8_C000)
    );
    let z2 = s
        .boot
        .vector
        .iter()
        .find(|v| v.core == 2)
        .expect("Z2 vector");
    assert_eq!((z2.offset, z2.enable_mask), (4, Some(1)));
    let boot: Vec<_> = s
        .core
        .iter()
        .filter(|c| c.boot)
        .map(|c| c.profile.as_str())
        .collect();
    assert_eq!(boot, ["e200z4204n3"]);
    // MC_CGM_SC_DC2 resets to 8003_0000h: S40 is the system clock divided by 4.
    let s40 = s
        .clock
        .divider
        .iter()
        .find(|x| x.name == "S40")
        .and_then(|x| x.control.as_ref());
    assert_eq!(
        s40.map(|c| (c.offset, c.get(0x8003_0000))),
        Some((0x7F0, 3))
    );
    assert!(route(&d, ("EMIOS_1", "CH11"), ("BCTU", "TRIGGER43")));
    assert!(route(&d, ("PIT_0", "CH8"), ("BCTU", "TRIGGER87")));
    assert!(route(&d, ("PLLDIG", "LOSS_OF_LOCK"), ("FCCU", "NCF33")));
    let types = d
        .peripheral("EMIOS_1")
        .and_then(|p| p.param.get("channel_types"));
    assert_eq!(
        types,
        Some(&Param::Text("XHHHHHHHXHHHHHHHXYYYYYXXXYYYYYYY".to_owned()))
    );
}

/// Every block without a model is reachable by name for a diagnostic.
#[test]
fn unmodeled_blocks_are_listed() {
    let names: Vec<_> = p().unmodeled().map(|x| x.name.clone()).collect();
    for n in ["PCM", "STCU2", "FLEXRAY_0", "SENT_0", "SIPI_0", "LFAST_0"] {
        assert!(names.iter().any(|x| x == n), "{n}");
    }
}
