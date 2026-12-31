//! Connects the names in a device definition to the numbers that the peripheral models use.
//!
//! Every function answers `None` for a name that no model implements. The device lists those
//! connections as unsupported in its capability manifest.
//!
//! Purpose: Keep the names of the manuals in the definitions and the numbering in the models.
//! Reference: Req: MCU-002, MCU-010, plans/20261230_215228_e200-sim-parallel-build.md
use sim_peripherals::comms::{dmamux, dspi, edma, enet, flexcan, i2c, linflexd};
use sim_peripherals::motor::{adc, bctu, ctu, emios, etimer, flexpwm, sgen};
use sim_peripherals::system::{self, cmu, fccu, mc_rgm, plldig, siul2, wkpu, xbic};
use sim_peripherals::{ClockInput, DmaLine, IrqLine, Port};

/// The number after `prefix`, when nothing follows it.
fn num(name: &str, prefix: &str) -> Option<u16> {
    name.strip_prefix(prefix)?.parse().ok()
}
/// Drops the instance suffix of the MPC5748G names: `CS0_3` is `CS0` of instance 3.
fn stem(name: &str) -> &str {
    name.split_once('_').map_or(name, |(s, _)| s)
}

/// Pad output signal of a model.
pub fn output(model: &str, signal: &str) -> Option<Port> {
    use flexpwm::ports;
    Some(match model {
        "flexpwm" => num(signal, "A")
            .map(ports::pwm_a)
            .or_else(|| num(signal, "B").map(ports::pwm_b))
            .or_else(|| num(signal, "X").map(ports::pwm_x))?,
        "etimer" => etimer::tio(num(signal, "ETC")?),
        "dspi" => {
            let s = stem(signal.trim_start_matches('d'));
            match s {
                "SCK" | "SCLK" => dspi::PORT_SCK,
                "SOUT" => dspi::PORT_SOUT,
                _ => Port(dspi::PORT_PCS.0 + num(s, "CS")?),
            }
        }
        "flexcan" if signal.ends_with("TXD") || signal.ends_with("TX") => flexcan::PORT_TX,
        "linflexd" if signal.ends_with("TXD") || signal.ends_with("TX") => linflexd::PORT_TX,
        "emios" => emios_pin(signal)?,
        "i2c" => i2c_port(signal, i2c::PORT_SCL, i2c::PORT_SDA)?,
        "ctu" if signal == "EXT_TGR" => ctu::EXT_TRG,
        "fccu" => Port(num(signal, "EOUT")?),
        _ => return None,
    })
}

/// Clock node behind a clock output pin.
pub fn pad_clock(module: &str, signal: &str) -> Option<&'static str> {
    match (module, signal) {
        ("MC_CGM", "CLK_OUT" | "CLKOUT0") => Some("CLKOUT0"),
        ("MC_CGM", "CLKOUT1") => Some("CLKOUT1"),
        _ => None,
    }
}

/// `E0UC_10_H` is channel 10 of eMIOS_0.
fn emios_pin(signal: &str) -> Option<Port> {
    let channel = signal.split('_').nth(1)?;
    channel.parse().ok().map(emios::pin)
}

fn i2c_port(signal: &str, scl: Port, sda: Port) -> Option<Port> {
    let is = |n| signal.split('_').any(|s| s.starts_with(n));
    is("SCL")
        .then_some(scl)
        .or_else(|| is("SDA").then_some(sda))
}

/// Input signal of a model, behind the input multiplexer or directly at a pad.
pub fn input(model: &str, signal: &str) -> Option<Port> {
    use flexpwm::ports;
    Some(match model {
        "flexpwm" => match signal {
            "EXT_SYNC" => ports::EXT_SYNC,
            _ => num(signal, "FAULT")
                .map(ports::fault)
                .or_else(|| output(model, signal))?,
        },
        "etimer" | "emios" => output(model, signal)?,
        "dspi" => match stem(signal.trim_start_matches('d')) {
            "SCK" | "SCLK" => dspi::PORT_SCK_IN,
            "SIN" => dspi::PORT_SIN,
            "CS0" | "SS" => dspi::PORT_SS,
            _ => return None,
        },
        "flexcan" if signal.ends_with("RXD") || signal.ends_with("RX") => flexcan::PORT_RX,
        "linflexd" if signal.ends_with("RXD") || signal.ends_with("RX") => linflexd::PORT_RX,
        "i2c" => i2c_port(signal, i2c::PORT_SCL_IN, i2c::PORT_SDA_IN)?,
        "ctu" if signal == "EXT_IN" => ctu::EXT_IN,
        "fccu" if signal == "EIN_ERR" => fccu::ERROR_INPUT,
        "siul2" => Port(siul2::EIRQ + num(signal, "EIRQ").or_else(|| num(signal, "REQ"))?),
        "wkpu" => match signal {
            "NMI" | "NMI0" => wkpu::NMI,
            _ => Port(wkpu::SOURCE + num(signal, "WKPU")?),
        },
        _ => return None,
    })
}

/// Interrupt lines that share one named vector.
pub fn irq(model: &str, signal: &str) -> Option<Vec<IrqLine>> {
    let one = |l: IrqLine| Some(vec![l]);
    let numbered = |prefix: &str| num(signal, prefix).map(|n| vec![IrqLine(n)]);
    match (model, signal) {
        ("adc", "eoc") => one(adc::IRQ_CONVERSION),
        ("adc", "watchdog") => one(adc::IRQ_WATCHDOG),
        ("adc", "error") => one(adc::IRQ_ERROR),
        ("bctu", "list_last") => one(bctu::IRQ_LIST),
        ("bctu", "data") => one(bctu::IRQ_DATA),
        ("ctu", "mrs") => one(ctu::irqs::MRS),
        ("ctu", "adc") => one(ctu::irqs::ADC),
        ("ctu", "error") => one(ctu::irqs::ERROR),
        ("ctu", _) => num(signal, "t")
            .map(ctu::irqs::trigger)
            .or_else(|| num(signal, "fifo").map(ctu::irqs::fifo))
            .map(|l| vec![l]),
        ("dspi", "fifo_error") => one(dspi::IRQ_ERROR),
        ("dspi", "eoqf") => one(dspi::IRQ_EOQF),
        ("dspi", "tfff") => one(dspi::IRQ_TFFF),
        ("dspi", "tcf") => one(dspi::IRQ_TCF),
        ("dspi", "rfdf") => one(dspi::IRQ_RFDF),
        ("edma", "error") => one(edma::IRQ_ERROR),
        ("enet", "error") => one(enet::IRQ_ERROR),
        ("enet", "rx") => one(enet::IRQ_RX),
        ("enet", "tx") => one(enet::IRQ_TX),
        ("i2c", _) => one(i2c::IRQ_I2C),
        ("etimer", "watchdog") => one(etimer::IRQ_WATCHDOG),
        ("etimer", "rcf") => one(etimer::IRQ_REDUNDANT),
        ("fccu", "alarm") => one(IrqLine(fccu::IRQ_ALARM as u16)),
        ("fccu", "config_timeout") => one(IrqLine(fccu::IRQ_CONFIG_TIMEOUT as u16)),
        ("flexcan", "error") => one(flexcan::IRQ_ERROR),
        ("flexcan", "bus_off") => Some(vec![
            flexcan::IRQ_BUS_OFF,
            flexcan::IRQ_TX_WARNING,
            flexcan::IRQ_RX_WARNING,
            flexcan::IRQ_BUS_OFF_DONE,
        ]),
        ("flexcan", _) => {
            let (first, last) = signal.strip_prefix("mb")?.split_once('_')?;
            let (first, last): (u16, u16) = (first.parse().ok()?, last.parse().ok()?);
            let line = |k| IrqLine(flexcan::IRQ_BUFFERS.0 + k);
            Some((first / 4..=last / 4).map(line).collect())
        }
        ("flexpwm", "fault") => one(flexpwm::irqs::FAULT),
        ("flexpwm", "reload_error") => one(flexpwm::irqs::RELOAD_ERROR),
        ("flexpwm", _) => num(signal, "reload")
            .map(flexpwm::irqs::reload)
            .or_else(|| num(signal, "compare").map(flexpwm::irqs::compare))
            .or_else(|| num(signal, "capture").map(flexpwm::irqs::capture))
            .map(|l| vec![l]),
        // Channels in pairs: `ch0_1`.
        ("emios", _) => {
            let (a, b) = signal.strip_prefix("ch")?.split_once('_')?;
            let n = |s: &str| s.parse().ok().map(emios::irq);
            Some(vec![n(a)?, n(b)?])
        }
        ("linflexd", "rxi") => one(linflexd::IRQ_RX),
        ("linflexd", "txi") => one(linflexd::IRQ_TX),
        ("linflexd", "err") => one(linflexd::IRQ_ERROR),
        // The INTC raises its software interrupts itself.
        ("intc", _) => num(signal, "sw").map(|_| vec![]),
        ("mc_me", "safe") => one(IrqLine(0)),
        ("mc_me", "mode_transition") => one(IrqLine(1)),
        ("mc_me", "invalid_mode") => one(IrqLine(2)),
        ("mc_me", "invalid_config") => one(IrqLine(3)),
        ("mc_rgm", "event") | ("swt", "timeout") | ("c55fmc", "done") => one(IrqLine(0)),
        ("plldig", "loss_of_lock") | ("xosc", "counter") => one(IrqLine(0)),
        ("sgen", "error") => one(sgen::IRQ_ERROR),
        ("pit", "rti") => one(IrqLine(16)),
        ("edma" | "etimer" | "pit" | "stm", _) => numbered("ch"),
        ("siul2", _) => numbered("eirq"),
        ("wkpu", _) => numbered("irq"),
        _ => None,
    }
}

/// DMA request line of a model.
pub fn dma(model: &str, signal: &str) -> Option<DmaLine> {
    match (model, signal) {
        ("adc", "dma") => Some(adc::DMA),
        ("ctu", "ctu") => Some(ctu::DMA_MRS),
        ("ctu", _) => num(signal, "fifo").map(ctu::dma_fifo),
        ("dspi", "tfff") => Some(dspi::DMA_TX),
        ("dspi", "rfdf") => Some(dspi::DMA_RX),
        ("etimer", _) => num(signal, "dreq").map(etimer::dma),
        ("flexpwm", "comp_val") => Some(flexpwm::DMA_VALUES),
        ("flexpwm", "capt") => Some(flexpwm::DMA_CAPTURE),
        ("flexcan", "dma") => Some(flexcan::DMA_FIFO),
        ("i2c", "tx") => Some(i2c::DMA_TX),
        ("i2c", "rx") => Some(i2c::DMA_RX),
        ("linflexd", "tx") => Some(linflexd::DMA_TX),
        ("linflexd", "rx") => Some(linflexd::DMA_RX),
        ("siul2" | "bctu", _) => num(signal, "req").map(DmaLine),
        ("emios", _) => num(signal, "ch").map(emios::dma),
        _ => None,
    }
}

/// The clock inputs without which a model stands still, in the names of [`clock`].
pub fn clock_inputs(model: &str, split: bool) -> &'static [&'static str] {
    match model {
        "adc" => &["adc"],
        "bctu" | "edma" | "emios" | "i2c" | "intc" => &["bus"],
        "cmu" => &["reference", "crystal", "monitored"],
        "ctu" | "etimer" | "flexpwm" => &["motor"],
        "dspi" if split => &["baud"],
        "dspi" => &["bus"],
        "enet" => &["protocol", "bus"],
        "fccu" => &["safe"],
        "flexcan" => &["crystal", "pll"],
        "linflexd" => &["baud"],
        "pit" => &["bus", "rti"],
        "sgen" => &["protocol"],
        "siul2" => &["filter"],
        "stm" => &["bus", "crystal"],
        "swt" => &["counter"],
        _ => &[],
    }
}

/// Clock input of a model. `split` marks a device whose DSPI and LINFlexD have a baud clock
/// beside the bus clock.
pub fn clock(model: &str, role: &str, split: bool) -> Option<ClockInput> {
    match (model, role) {
        ("adc", "adc") => Some(adc::CLOCK),
        ("bctu", "bus") => Some(bctu::CLOCK),
        ("cmu", "reference") => Some(cmu::CLOCK_REFERENCE),
        ("cmu", "crystal") => Some(cmu::CLOCK_CRYSTAL),
        ("cmu", "monitored") => Some(cmu::CLOCK_MONITORED),
        ("ctu", "motor") => Some(ctu::CLOCK),
        ("dspi", "baud") => Some(dspi::CLOCK_PROTOCOL),
        ("dspi", "bus") if !split => Some(dspi::CLOCK_PROTOCOL),
        ("edma", "bus") => Some(edma::CLOCK_BUS),
        ("enet", "protocol") => Some(enet::CLOCK_LINE),
        ("enet", "bus") => Some(enet::CLOCK_MODULE),
        ("i2c", "bus") => Some(i2c::CLOCK_MODULE),
        ("emios", "bus") => Some(emios::CLOCK),
        ("etimer", "motor") => Some(etimer::CLOCK),
        ("fccu", "safe") => Some(fccu::CLOCK_SAFE),
        ("flexcan", "crystal") => Some(flexcan::CLOCK_OSCILLATOR),
        ("flexcan", "pll") => Some(flexcan::CLOCK_PERIPHERAL),
        ("flexpwm", "motor") => Some(flexpwm::CLOCK),
        ("intc", "bus") => Some(ClockInput(0)),
        ("linflexd", "baud") => Some(linflexd::CLOCK_LIN),
        ("pit", "bus") => Some(system::CLOCK_PIT),
        ("pit", "rti") => Some(system::CLOCK_RTI),
        ("sgen", "protocol") => Some(sgen::CLOCK),
        ("siul2", "filter") => Some(siul2::CLOCK_FILTER),
        ("stm", "bus") => Some(system::CLOCK_SYSTEM),
        ("stm", "crystal") => Some(system::CLOCK_FXOSC),
        ("swt", "counter") => Some(ClockInput(0)),
        _ => None,
    }
}

/// Where an internal signal comes from: a trigger output, or a port that also reaches a pad.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Trigger(u16),
    Port(Port),
}

pub fn source(model: &str, signal: &str) -> Vec<Source> {
    let t = |n: Option<u16>| n.map(Source::Trigger).into_iter().collect::<Vec<_>>();
    match (model, signal) {
        ("ctu", _) => t(signal
            .strip_suffix("_TRG")
            .and_then(|s| num(s, "ETIMER"))
            .map(ctu::etimer_trigger)),
        ("etimer", _) => t(num(signal, "T").map(etimer::output)),
        ("flexpwm", "MASTER_RELOAD") => t(Some(flexpwm::MASTER_RELOAD)),
        ("flexpwm", _) => {
            if let Some(n) = num(signal, "PWMX") {
                return vec![Source::Port(flexpwm::ports::pwm_x(n))];
            }
            let pair = signal
                .strip_prefix("OUT_TRIG")
                .and_then(|s| s.split_once('_'));
            t(
                pair.and_then(|(k, sub)| {
                    Some(flexpwm::out_trig(sub.parse().ok()?, k.parse().ok()?))
                }),
            )
        }
        ("pit", _) => t(num(signal, "CH")),
        ("emios", _) => t(num(signal, "CH")
            .or_else(|| num(signal, "FLAG"))
            .map(emios::flag)),
        ("cmu", "CRYSTAL_OUT_OF_RANGE") => t(Some(cmu::OLR)),
        ("cmu", "OUT_OF_RANGE") => [cmu::FLL, cmu::FHH].map(Source::Trigger).to_vec(),
        ("swt", "RESET_REQUEST") => t(Some(system::TRIGGER_RESET)),
        ("swt", "FIRST_TIMEOUT" | "TIMEOUT") => t(Some(system::TRIGGER_TIMEOUT)),
        ("plldig", "PLL0_LOSS_OF_LOCK" | "LOSS_OF_LOCK") => t(Some(plldig::LOSS_OF_LOCK)),
        ("plldig", "PLL1_LOSS_OF_LOCK") => t(Some(plldig::LOSS_OF_LOCK + 1)),
        ("siul2", "EIRQ0") => t(Some(siul2::ERROR_INPUT)),
        ("mc_rgm", "SAFE_MODE") => t(Some(mc_rgm::SAFE_REQUEST)),
        ("xbic", "ERROR") => t(Some(xbic::ERROR)),
        ("memu", _) => {
            let kinds = ["RAM", "PERIPHERAL", "FLASH"];
            let flags = ["CORRECTABLE", "UNCORRECTABLE", "OVERFLOW"];
            let at = |list: [&str; 3], s: &str| list.iter().position(|x| *x == s);
            t(signal
                .split_once('_')
                .and_then(|(k, f)| Some((3 * at(kinds, k)? + at(flags, f)?) as u16)))
        }
        ("dspi", "SCK") => vec![Source::Port(dspi::PORT_SCK)],
        _ => vec![],
    }
}

/// Trigger input of a model.
pub fn sink(model: &str, signal: &str) -> Option<u16> {
    match (model, signal) {
        ("fccu", _) => num(signal, "NCF"),
        ("ctu", "PWM_REL") => Some(ctu::inputs::PWM_REL),
        ("ctu", "ETIMER1_IN") => Some(ctu::inputs::ETIMER1),
        ("ctu", "ETIMER2_IN") => Some(ctu::inputs::ETIMER2),
        ("ctu", _) => num(signal, "PWM_ODD_")
            .map(ctu::inputs::pwm_trigger)
            .or_else(|| num(signal, "PWM_EVEN_").map(|n| ctu::inputs::pwm_trigger(4 + n)))
            .or_else(|| num(signal, "RPWM_").map(ctu::inputs::pwm_x)),
        ("flexpwm", "EXT_SYNC") => Some(flexpwm::ports::EXT_SYNC.0),
        ("flexpwm", "EXT_FORCE") => Some(flexpwm::ports::EXT_FORCE.0),
        ("flexpwm", "CLOCK") => Some(flexpwm::ports::EXT_CLK.0),
        ("etimer", _) => num(signal, "AUX_").map(|n| etimer::aux(n).0),
        ("bctu", _) => num(signal, "TRIGGER"),
        ("dmamux", _) => num(signal, "TRIGGER_").map(|n| dmamux::SINK_PERIODIC + n),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::definition::{Device, mpc5744p, mpc5748g};
    use std::collections::BTreeSet;

    fn check(d: &Device) -> BTreeSet<String> {
        let model = |m: &str| d.peripheral(m).map_or("", |p| p.model.as_str()).to_owned();
        let mut missing = BTreeSet::new();
        let mut note = |kind: &str, model: &str, name: &str, found: bool| {
            if !found {
                missing.insert(format!("{kind} {model} {name}"));
            }
        };
        for p in &d.silicon.peripheral {
            for name in p.irq.keys() {
                note("irq", &p.model, name, irq(&p.model, name).is_some());
            }
            for r in &p.dma {
                note(
                    "dma",
                    &p.model,
                    &r.signal,
                    dma(&p.model, &r.signal).is_some(),
                );
            }
        }
        for p in &d.pads.pad {
            for o in &p.out {
                let m = model(&o.module);
                let found = output(&m, &o.signal).is_some();
                let found = found || pad_clock(&o.module, &o.signal).is_some();
                note("out", &m, stem(&o.signal), found);
            }
            for o in &p.direct {
                let m = model(&o.module);
                note("direct", &m, &o.signal, input(&m, &o.signal).is_some());
            }
        }
        for i in &d.pads.input {
            let m = model(&i.module);
            note("in", &m, stem(&i.signal), input(&m, &i.signal).is_some());
        }
        for r in &d.silicon.route {
            let (from, to) = (model(&r.from.module), model(&r.to.module));
            let s = source(&from, &r.from.signal);
            note("from", &from, &r.from.signal, !s.is_empty());
            note("to", &to, &r.to.signal, sink(&to, &r.to.signal).is_some());
        }
        missing
    }

    /// The list of needed inputs and the table of all inputs name the same ones.
    #[test]
    fn every_clock_input_is_needed() {
        for d in [mpc5744p().unwrap(), mpc5748g().unwrap()] {
            let split = d.name() == "MPC5748G";
            for p in d.silicon.peripheral.iter() {
                let needed = clock_inputs(&p.model, split);
                assert!(needed.iter().all(|r| clock(&p.model, r, split).is_some()));
                for role in p.clock.keys() {
                    let used = clock(&p.model, role, split).is_some();
                    assert_eq!(used, needed.contains(&role.as_str()), "{} {role}", p.name);
                }
            }
        }
    }

    /// A name that no model knows must be on this list, so that a new definition entry or a
    /// renamed signal cannot get lost.
    #[test]
    fn unconnected_names_are_known() {
        for (device, expected) in [
            (
                mpc5744p().unwrap(),
                vec![
                    "direct unmodeled TDI",
                    "dma unmodeled ch0",
                    "dma unmodeled ch1",
                    "dma unmodeled ch2",
                    "dma unmodeled ch3",
                    "dma unmodeled fast",
                    "dma unmodeled slow",
                    "from adc CRITICAL",
                    "from adc NEXT_CMD",
                    "from adc NON_CRITICAL",
                    "from c55fmc LOW_POWER_ENTRY",
                    "from c55fmc RESET_ERROR",
                    "from c55fmc VOLTAGE_CURRENT",
                    "from ctu TRIGGER_0",
                    "from ctu TRIGGER_1",
                    "from enet TIMER3",
                    "from fccu DCF",
                    "from intc MONITOR0",
                    "from intc MONITOR1",
                    "from intc MONITOR2",
                    "from pflash ADDRESS_ECC",
                    "from pflash ADDRESS_ENCODE",
                    "from pflash CALIBRATION",
                    "from pflash ECC_EDC",
                    "from pflash TRANSACTION",
                    "from pmc BANDGAP",
                    "from pmc DCF",
                    "from pmc HVD",
                    "from pmc LVD",
                    "from pmc SELF_TEST",
                    "from pram ALARM",
                    "from smpu TRANSACTION",
                    "from sscm CONFIGURATION",
                    "from sscm DCF_PARITY",
                    "from unmodeled CONTROL_FAULT",
                    "from unmodeled CRITICAL",
                    "from unmodeled FR_CA_TX",
                    "from unmodeled NON_CRITICAL",
                    "from unmodeled OUT",
                    "from unmodeled OUT_OF_RANGE",
                    "in enet COL",
                    "in enet CRS",
                    "in enet RX",
                    "in enet TX",
                    "in mc_rgm ABS0",
                    "in mc_rgm ABS2",
                    "in mc_rgm FAB",
                    "in unmodeled FR",
                    "in unmodeled SENT",
                    "irq enet timer",
                    "irq pmc monitor",
                    "irq pmc temperature",
                    "irq unmodeled ch0_error",
                    "irq unmodeled ch0_fast",
                    "irq unmodeled ch0_slow",
                    "irq unmodeled ch1_error",
                    "irq unmodeled ch1_fast",
                    "irq unmodeled ch1_slow",
                    "irq unmodeled chi_error",
                    "irq unmodeled error1",
                    "irq unmodeled error2",
                    "irq unmodeled fifo_a",
                    "irq unmodeled fifo_b",
                    "irq unmodeled lrce_drce",
                    "irq unmodeled lrne_drne",
                    "irq unmodeled module",
                    "irq unmodeled protocol",
                    "irq unmodeled read0",
                    "irq unmodeled read1",
                    "irq unmodeled read2",
                    "irq unmodeled read3",
                    "irq unmodeled rx",
                    "irq unmodeled rx_buffer",
                    "irq unmodeled rx_exception",
                    "irq unmodeled rx_iclc",
                    "irq unmodeled trigger",
                    "irq unmodeled tx",
                    "irq unmodeled tx_buffer",
                    "irq unmodeled tx_exception",
                    "irq unmodeled wakeup",
                    "out enet MDC",
                    "out enet MDIO",
                    "out enet RMII",
                    "out enet TIMER0",
                    "out enet TIMER1",
                    "out enet TIMER2",
                    "out enet TX",
                    "out mc_cgm LFAST",
                    "out sscm DEBUG0",
                    "out sscm DEBUG1",
                    "out sscm DEBUG2",
                    "out sscm DEBUG3",
                    "out sscm DEBUG4",
                    "out sscm DEBUG5",
                    "out sscm DEBUG6",
                    "out sscm DEBUG7",
                    "out unmodeled EVTI",
                    "out unmodeled EVTO",
                    "out unmodeled FR",
                    "out unmodeled LFAST",
                    "out unmodeled MCKO",
                    "out unmodeled MDO1",
                    "out unmodeled MDO2",
                    "out unmodeled MDO3",
                    "out unmodeled MSEO",
                    "out unmodeled NEX",
                    "out unmodeled TDO",
                    "to adc CH10",
                    "to adc CH15",
                    "to adc INJECTION_TRIGGER",
                    "to ctu NEXT_CMD_0",
                    "to ctu NEXT_CMD_1",
                ],
            ),
            (
                mpc5748g().unwrap(),
                vec![
                    "direct pmcdig EXTREGC",
                    "dma adc dma_mux1",
                    "dma dspi cmd",
                    "dma dspi dsi",
                    "dma enet timer0",
                    "dma enet timer1",
                    "dma enet timer2",
                    "dma fccu dma",
                    "dma unmodeled dma",
                    "dma unmodeled rx",
                    "dma unmodeled tx",
                    "dma unmodeled xlearn",
                    "from adc CRITICAL",
                    "from adc NON_CRITICAL",
                    "from adc WATCHDOG",
                    "from bctu ADC0_TRIGGER",
                    "from bctu ADC1_TRIGGER",
                    "from c55fmc LOW_POWER_ENTRY",
                    "from c55fmc READ_CURRENT",
                    "from c55fmc READ_VOLTAGE",
                    "from c55fmc RESET_ERROR",
                    "from mc_cgm SYSTEM_CLOCK_MUX",
                    "from pflash ADDRESS_ECC",
                    "from pflash CALIBRATION",
                    "from pflash FL_ENC",
                    "from pflash PFL_EDC",
                    "from pflash PFL_ENC",
                    "from pmcdig BANDGAP",
                    "from pram BUS_ALARM",
                    "from pram RAM_ALARM",
                    "from smpu ALARM",
                    "from sscm CONFIGURATION",
                    "from sscm DCF_SAFETY",
                    "from unmodeled CONTROL_FAULT",
                    "from unmodeled CRITICAL",
                    "from unmodeled NON_CRITICAL",
                    "from unmodeled SMPU_ALARM",
                    "in enet ENET0",
                    "in enet ENET1",
                    "in enet MII",
                    "in unmodeled FR",
                    "in unmodeled MLBCLK",
                    "in unmodeled MLBDAT",
                    "in unmodeled MLBSIG",
                    "in unmodeled OS",
                    "in unmodeled SAI0",
                    "in unmodeled SAI1",
                    "in unmodeled SAI2",
                    "in unmodeled SD",
                    "in unmodeled ULPI0",
                    "in unmodeled ULPI1",
                    "irq dspi cmd_tcf",
                    "irq dspi cmdfff",
                    "irq dspi ddif",
                    "irq dspi spef",
                    "irq enet group0",
                    "irq enet group1",
                    "irq enet group2",
                    "irq enet group3",
                    "irq enet group4",
                    "irq enet group5",
                    "irq enet group6",
                    "irq enet group7",
                    "irq enet group8",
                    "irq fccu eout",
                    "irq flexcan pretended_network",
                    "irq memu correctable",
                    "irq unmodeled api",
                    "irq unmodeled block",
                    "irq unmodeled channels",
                    "irq unmodeled chi_error",
                    "irq unmodeled fifo_a",
                    "irq unmodeled fifo_b",
                    "irq unmodeled flag0",
                    "irq unmodeled flag1",
                    "irq unmodeled flag10",
                    "irq unmodeled flag11",
                    "irq unmodeled flag12",
                    "irq unmodeled flag13",
                    "irq unmodeled flag14",
                    "irq unmodeled flag15",
                    "irq unmodeled flag16",
                    "irq unmodeled flag17",
                    "irq unmodeled flag18",
                    "irq unmodeled flag19",
                    "irq unmodeled flag2",
                    "irq unmodeled flag20",
                    "irq unmodeled flag21",
                    "irq unmodeled flag22",
                    "irq unmodeled flag23",
                    "irq unmodeled flag24",
                    "irq unmodeled flag25",
                    "irq unmodeled flag26",
                    "irq unmodeled flag27",
                    "irq unmodeled flag28",
                    "irq unmodeled flag29",
                    "irq unmodeled flag3",
                    "irq unmodeled flag30",
                    "irq unmodeled flag31",
                    "irq unmodeled flag4",
                    "irq unmodeled flag5",
                    "irq unmodeled flag6",
                    "irq unmodeled flag7",
                    "irq unmodeled flag8",
                    "irq unmodeled flag9",
                    "irq unmodeled group0",
                    "irq unmodeled group1",
                    "irq unmodeled group2",
                    "irq unmodeled group3",
                    "irq unmodeled irq",
                    "irq unmodeled lrce_drce",
                    "irq unmodeled lrne_drne",
                    "irq unmodeled module",
                    "irq unmodeled protocol",
                    "irq unmodeled rtc",
                    "irq unmodeled rx",
                    "irq unmodeled rx_buffer",
                    "irq unmodeled tx",
                    "irq unmodeled tx_buffer",
                    "irq unmodeled wakeup",
                    "out adc ADC0",
                    "out adc ADC1",
                    "out enet ENET0",
                    "out enet ENET1",
                    "out enet MII",
                    "out sscm SSCM",
                    "out unmodeled CMP0",
                    "out unmodeled CMP1",
                    "out unmodeled CMP2",
                    "out unmodeled DO0",
                    "out unmodeled DO1",
                    "out unmodeled EVTI",
                    "out unmodeled EVTO",
                    "out unmodeled FR",
                    "out unmodeled MCKO",
                    "out unmodeled MDO0",
                    "out unmodeled MDO1",
                    "out unmodeled MDO10",
                    "out unmodeled MDO11",
                    "out unmodeled MDO12",
                    "out unmodeled MDO13",
                    "out unmodeled MDO14",
                    "out unmodeled MDO15",
                    "out unmodeled MDO2",
                    "out unmodeled MDO3",
                    "out unmodeled MDO4",
                    "out unmodeled MDO5",
                    "out unmodeled MDO6",
                    "out unmodeled MDO7",
                    "out unmodeled MDO8",
                    "out unmodeled MDO9",
                    "out unmodeled MLBDAT",
                    "out unmodeled MLBSIG",
                    "out unmodeled MSEO0",
                    "out unmodeled MSEO1",
                    "out unmodeled SAI0",
                    "out unmodeled SAI1",
                    "out unmodeled SAI2",
                    "out unmodeled SD",
                    "out unmodeled TCK",
                    "out unmodeled TDI",
                    "out unmodeled TDO",
                    "out unmodeled TMS",
                    "out unmodeled ULPI0",
                    "out unmodeled ULPI1",
                    "to adc CH17",
                    "to adc CH49",
                    "to adc TRIGGER",
                    "to emios OUTPUT_DISABLE0",
                    "to emios OUTPUT_DISABLE1",
                    "to emios OUTPUT_DISABLE2",
                    "to emios OUTPUT_DISABLE3",
                ],
            ),
        ] {
            let found: Vec<String> = check(&device).into_iter().collect();
            assert_eq!(found, expected, "{}", device.name());
        }
    }
}
