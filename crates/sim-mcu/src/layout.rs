//! The fixed connections of a device: addresses, clocks, interrupts, DMA, triggers and pads.
use crate::definition::{Device, Level};
use crate::unit::Unit;
use crate::wiring::{self, Source};
use sim_peripherals::system::{cmu, fccu, mc_cgm, mc_me, mc_rgm, oscillators, plldig, wkpu};
use sim_peripherals::{ClockInput, Port};
use std::collections::{BTreeMap, BTreeSet};

/// Purpose: Give the number that MC_ME uses for a core in CCTLn, CADDRn and CS.
/// Rationale: MPC5744P counts from 0. MPC5748G has CCTL1 and CADDR1 for core 0, the Z4A.
/// Reference: MPC5744PRM Rev. 6, 59.3; MPC5748GRM Rev. 7.1, 38.3.90 to 38.3.95
/// Reference: Req: MCU-013, plans/20261230_215228_e200-sim-parallel-build.md
pub fn me_core(device: &Device, core: u8) -> u32 {
    u32::from(core) + u32::from(device.name() != "MPC5744P")
}

/// Index of a peripheral in the definition.
pub type Slot = usize;
/// Index of a clock node.
pub type Node = usize;

/// Receiver of a trigger output.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Dest {
    Sink(Slot, u16),
    CoreClock(u8),
    CoreReset(u8),
    Nmi(u8),
    Critical(u8),
    MachineCheck(u8),
}

/// Part of a device outside the pads that an internal signal can reach.
pub type SignalKey = u32;
/// Signal of an output port of a block.
pub fn port_signal(slot: Slot, port: Port) -> SignalKey {
    (slot as u32) << 16 | u32::from(port.0)
}
/// Signal of a trigger output that the input multiplexer can select.
fn trigger_signal(slot: Slot, source: u16) -> SignalKey {
    (slot as u32) << 16 | 0x8000 | u32::from(source)
}
/// Signal of a clock that a pad can put out.
fn clock_signal(node: Node) -> SignalKey {
    0xFFFE_0000 | node as u32
}
/// Signal of a function that no model drives.
pub const DEAD: SignalKey = 0xFFFF_0000;

pub struct Window {
    pub first: u32,
    pub last: u32,
    pub slot: Slot,
}

/// Purpose: Turn the names of the definition into index tables once, at construction.
/// Constraints: Nothing here changes during a run, so a snapshot does not contain it.
/// Reference: Req: MCU-002, MCU-010, MCU-013, MCU-029, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Default)]
pub struct Layout {
    /// Decoded peripheral addresses in ascending order.
    pub windows: Vec<Window>,
    pub nodes: Vec<String>,
    /// Clock node driven by each clock output.
    pub clock_out: BTreeMap<(Slot, u16), Vec<Node>>,
    /// Fixed dividers: input, divisor and output.
    pub derived: Vec<(Node, u32, Node)>,
    pub clock_in: BTreeMap<Node, Vec<(Slot, ClockInput)>>,
    /// Trigger sinks that report whether a clock is present.
    pub clock_present: BTreeMap<Node, Vec<(Slot, u16)>>,
    pub core_clock: BTreeMap<Node, Vec<u8>>,
    pub gates: BTreeMap<u16, Vec<Slot>>,
    pub irqs: BTreeMap<(Slot, u16), Vec<u16>>,
    /// Lines behind each INTC vector.
    pub vectors: BTreeMap<u16, Vec<(Slot, u16)>>,
    /// Peripheral request to DMAMUX sink.
    pub dma: BTreeMap<(Slot, u16), Vec<(Slot, u16)>>,
    /// DMAMUX completion output to peripheral request line.
    pub dma_done: BTreeMap<(Slot, u16), (Slot, u16)>,
    pub triggers: BTreeMap<(Slot, u16), Vec<Dest>>,
    /// All sources of a sink, which are ORed.
    pub sources: BTreeMap<Dest, Vec<(Slot, u16)>>,
    pub frames: BTreeMap<(Slot, u16), (Slot, u16)>,
    /// Receiver of the machine check output of each core.
    pub checks: BTreeMap<u8, Dest>,
    /// Ports and trigger outputs that the pads or the input multiplexer can select.
    pub signals: BTreeSet<SignalKey>,
    /// Port outputs with receivers inside the chip.
    pub port_sinks: BTreeMap<(Slot, u16), Vec<Dest>>,
    /// Receiver of each input multiplexer output.
    pub inputs: BTreeMap<u16, (Slot, Port)>,
    pub direct: BTreeMap<u16, Vec<(Slot, Port)>>,
    pub analog: BTreeMap<u16, Vec<(Slot, Port)>>,
    /// Clock nodes that a pad can put out, with their signals.
    pub pad_clocks: BTreeMap<Node, SignalKey>,
    pub unconnected: Vec<String>,
}

pub fn is_p(device: &Device) -> bool {
    device.name() == "MPC5744P"
}

impl Layout {
    pub fn new(device: &Device, units: &[Unit]) -> Self {
        let mut l = Layout::default();
        l.addresses(device);
        l.clocks(device);
        l.requests(device);
        l.routes(device, units);
        l.control(device);
        l.pads(device);
        for (from, dests) in l.triggers.iter().chain(&l.port_sinks) {
            for d in dests {
                l.sources.entry(*d).or_default().push(*from);
            }
        }
        l
    }
    pub fn node(&self, name: &str) -> Option<Node> {
        self.nodes.iter().position(|n| n == name)
    }
    /// The block that decodes an address.
    pub fn at(&self, addr: u32) -> Option<Slot> {
        let i = self.windows.partition_point(|w| w.first <= addr);
        let w = self.windows[..i].last()?;
        (addr <= w.last).then_some(w.slot)
    }

    fn addresses(&mut self, device: &Device) {
        for (slot, p) in device.silicon.peripheral.iter().enumerate() {
            if let Some(first) = p.start() {
                let last = first + (p.size - 1);
                self.windows.push(Window { first, last, slot });
            }
            if let Some(n) = p.pctl {
                self.gates.entry(n.into()).or_default().push(slot);
            }
        }
        self.windows.sort_by_key(|w| w.first);
        // Blocks that the manual gates together with another block.
        if !is_p(device) {
            for (name, pctl) in [("ENET_1", 15), ("DMAMUX_1", 90)] {
                if let Some(slot) = slot(device, name) {
                    let gate = self.gates.entry(pctl).or_default();
                    if !gate.contains(&slot) {
                        gate.push(slot);
                    }
                }
            }
        }
    }

    fn clocks(&mut self, device: &Device) {
        let tree = &device.silicon.clock;
        self.nodes = (tree.source.iter().map(|x| &x.name))
            .chain(tree.pll.iter().map(|x| &x.name))
            .chain(tree.selector.iter().map(|x| &x.name))
            .chain(tree.divider.iter().map(|x| &x.name))
            .cloned()
            .collect();
        for (module, output, name) in clock_outputs(device) {
            if let (Some(s), Some(n)) = (slot(device, module), self.node(name)) {
                self.clock_out.entry((s, output)).or_default().push(n);
            }
        }
        for name in ["CLKOUT0", "CLKOUT1"] {
            if let Some(n) = self.node(name) {
                self.pad_clocks.insert(n, clock_signal(n));
            }
        }
        for d in &tree.divider {
            if let (Some(by), Some(a), Some(b)) = (d.fixed, self.node(&d.input), self.node(&d.name))
            {
                self.derived.push((a, by, b));
            }
        }
        let split = !is_p(device);
        for (s, p) in device.silicon.peripheral.iter().enumerate() {
            for (role, name) in &p.clock {
                let what = format!("{} clock input {role} from {name}", p.name);
                let Some(node) = self.node(name) else {
                    self.unconnected.push(what);
                    continue;
                };
                match wiring::clock(&p.model, role, split) {
                    Some(input) => self.clock_in.entry(node).or_default().push((s, input)),
                    None if present(&p.model, role).is_some() => {}
                    None => self.unconnected.push(what),
                }
                if let Some(sink) = present(&p.model, role) {
                    let users = self.clock_present.entry(node).or_default();
                    users.push((s, sink));
                }
            }
        }
        for c in &device.silicon.core {
            match self.node(&c.clock) {
                Some(n) if c.programmable => self.core_clock.entry(n).or_default().push(c.id),
                Some(_) => {}
                None => {
                    let what = format!("core {} clock from {}", c.name, c.clock);
                    self.unconnected.push(what);
                }
            }
        }
        for (name, module, input) in clock_inputs(device) {
            if let (Some(s), Some(n)) = (slot(device, module), self.node(name)) {
                self.clock_in.entry(n).or_default().push((s, input));
            }
        }
    }

    fn requests(&mut self, device: &Device) {
        for (s, p) in device.silicon.peripheral.iter().enumerate() {
            for (name, vector) in &p.irq {
                let Some(lines) = wiring::irq(&p.model, name) else {
                    self.unconnected
                        .push(format!("{} interrupt {name}", p.name));
                    continue;
                };
                for line in lines {
                    self.irqs.entry((s, line.0)).or_default().push(*vector);
                    self.vectors.entry(*vector).or_default().push((s, line.0));
                }
            }
            for r in &p.dma {
                let line = wiring::dma(&p.model, &r.signal);
                let (Some(line), Some(mux)) = (line, slot(device, &r.mux)) else {
                    let what = format!("{} DMA request {}", p.name, r.signal);
                    self.unconnected.push(what);
                    continue;
                };
                let sink = (mux, u16::from(r.slot));
                self.dma.entry((s, line.0)).or_default().push(sink);
                let done = sim_peripherals::comms::dmamux::SOURCE_DONE + u16::from(r.slot);
                self.dma_done.insert((mux, done), (s, line.0));
            }
        }
    }

    fn connect(&mut self, from: (Slot, Source), to: Dest) {
        let (map, n) = match from.1 {
            Source::Trigger(n) => (&mut self.triggers, n),
            Source::Port(p) => (&mut self.port_sinks, p.0),
        };
        map.entry((from.0, n)).or_default().push(to);
    }

    fn routes(&mut self, device: &Device, units: &[Unit]) {
        use sim_peripherals::motor::{adc::ctu_link, bctu, ctu};
        for r in &device.silicon.route {
            let (a, b) = (slot(device, &r.from.module), slot(device, &r.to.module));
            let (Some(a), Some(b)) = (a, b) else {
                self.unconnected.push(format!(
                    "{}.{} to {}.{}",
                    r.from.module, r.from.signal, r.to.module, r.to.signal
                ));
                continue;
            };
            let p = &device.silicon.peripheral;
            let (from, to) = (p[a].model.as_str(), p[b].model.as_str());
            let signal = r.from.signal.as_str();
            // Conversion commands travel with their channel number.
            let link = match (from, signal) {
                ("ctu", "TRIGGER_0") => Some(ctu::adc_port(0)),
                ("ctu", "TRIGGER_1") => Some(ctu::adc_port(1)),
                ("bctu", "ADC0_TRIGGER") => Some(bctu::adc(0)),
                ("bctu", "ADC1_TRIGGER") => Some(bctu::adc(1)),
                _ => None,
            };
            if let (Some(port), "adc") = (link, to) {
                self.frames.insert((a, port), (b, ctu_link::COMMAND));
                self.frames.insert((b, ctu_link::RESULT), (a, port));
                continue;
            }
            let sources = wiring::source(from, signal);
            match wiring::sink(to, &r.to.signal) {
                Some(sink) if !sources.is_empty() => {
                    for s in sources {
                        self.connect((a, s), Dest::Sink(b, sink));
                    }
                }
                _ if to == "ctu" && r.to.signal.starts_with("NEXT_CMD") => {}
                _ => self.unconnected.push(format!(
                    "{}.{signal} to {}.{}",
                    r.from.module, r.to.module, r.to.signal
                )),
            }
        }
        let find = |model: &str| {
            let all = device.silicon.peripheral.iter().enumerate();
            all.filter(|(s, p)| p.model == model && units[*s].model().is_some())
                .map(|(s, _)| s)
                .collect::<Vec<_>>()
        };
        for dma in find("edma") {
            use sim_peripherals::comms::dmamux::SINK_DONE;
            for mux in find("dmamux") {
                let first = device.silicon.peripheral[mux].int("first_channel");
                for ch in 0..16 {
                    let channel = first.unwrap_or(0) as u16 + ch;
                    self.connect((mux, Source::Trigger(ch)), Dest::Sink(dma, channel));
                    let done = Dest::Sink(mux, SINK_DONE + ch);
                    self.connect((dma, Source::Trigger(channel)), done);
                }
            }
        }
        // The BCTU clears the flag of the eMIOS channel that triggered it. Its trigger numbers
        // are those of the routes.
        if let [bctu] = find("bctu")[..] {
            let mut clear = vec![];
            for ((s, source), dests) in &self.triggers {
                for d in dests {
                    if let Dest::Sink(b, n) = d
                        && *b == bctu
                        && device.silicon.peripheral[*s].model == "emios"
                    {
                        clear.push((bctu::clear(*n), *s, *source));
                    }
                }
            }
            for (from, s, channel) in clear {
                self.connect((bctu, Source::Trigger(from)), Dest::Sink(s, channel));
            }
        }
    }

    /// Mode, reset, wakeup and power connections that the manuals describe in text.
    ///
    /// Reference: MPC5744PRM Rev. 6, chapters 13, 53, 54 and 57; MPC5748GRM Rev. 7.1,
    /// chapters 9, 31, 32, 55 and 74
    fn control(&mut self, device: &Device) {
        let p = is_p(device);
        if let Some(fccu) = slot(device, "FCCU") {
            // MPC5744PRM Addendum Rev. 2, Table 2-22; MPC5748GRM Rev. 7.1, Table 76-2
            let first = if p { 44 } else { 51 };
            for c in device.silicon.core.iter().filter(|c| c.programmable) {
                let to = Dest::Sink(fccu, first + u16::from(c.id));
                self.checks.insert(c.id, to);
            }
        }
        let mut link = |from: &str, source: u16, to: &str, sink: u16| {
            if let (Some(a), Some(b)) = (slot(device, from), slot(device, to)) {
                self.connect((a, Source::Trigger(source)), Dest::Sink(b, sink));
            }
        };
        let (irc, xosc) = if p {
            ("IRCOSC", "XOSC")
        } else {
            ("FIRC", "FXOSC")
        };
        let ready = |n| mc_me::SOURCE_READY + n;
        for (name, n) in [(irc, mc_me::IRC), (xosc, mc_me::XOSC)] {
            link("MC_ME", n, name, oscillators::ENABLE);
            link(name, oscillators::READY, "MC_ME", ready(n));
        }
        link("MC_ME", mc_me::PLL0, "PLLDIG", 0);
        link("PLLDIG", plldig::LOCKED, "MC_ME", ready(mc_me::PLL0));
        if p {
            link("MC_ME", mc_me::PLL1, "PLLDIG", 1);
            link("PLLDIG", plldig::LOCKED + 1, "MC_ME", ready(mc_me::PLL1));
        } else {
            for (name, n) in [("SIRC", mc_me::SIRC), ("SXOSC", mc_me::SXOSC)] {
                link("MC_ME", n, name, oscillators::ENABLE);
                link(name, oscillators::READY, "MC_ME", ready(n));
            }
        }
        for v in 0..16 {
            let from = mc_me::SYSCLK_SELECT + v;
            link("MC_ME", from, "MC_CGM", mc_cgm::SYSTEM_CLOCK + v);
        }
        link(
            "MC_CGM",
            mc_cgm::SELECT_PLL0_XOSC,
            "MC_ME",
            mc_me::PLL0_REF_XOSC,
        );
        link(
            "MC_CGM",
            mc_cgm::SELECT_PLL1_PLL0,
            "MC_ME",
            mc_me::PLL1_REF_PLL0,
        );
        link(
            "MC_ME",
            mc_me::PAD_POWER_DOWN,
            "SIUL2",
            sim_peripherals::system::siul2::OUTPUT_POWER_DOWN,
        );
        link("MC_RGM", mc_rgm::SAFE_REQUEST, "MC_ME", mc_me::SAFE_REQUEST);
        link("WKPU", wkpu::WAKEUP, "MC_ME", mc_me::WAKEUP);
        let (soft_dest, soft_func) = (mc_rgm::mpc5744p::SOFT_DEST, mc_rgm::mpc5744p::SOFT_FUNC);
        link("MC_ME", mc_me::SOFT_RESET_DESTRUCTIVE, "MC_RGM", soft_dest);
        link("MC_ME", mc_me::SOFT_RESET_FUNCTIONAL, "MC_RGM", soft_func);
        if p {
            use mc_rgm::mpc5744p as r;
            link("FCCU", fccu::SHORT_RESET, "MC_RGM", r::FCCU_SOFT);
            link("FCCU", fccu::LONG_RESET, "MC_RGM", r::FCCU_HARD);
            link("FCCU", fccu::FOSU_RESET, "MC_RGM", r::FCCU_FAILURE);
        } else {
            use mc_rgm::mpc5748g as r;
            link("FCCU", fccu::SHORT_RESET, "MC_RGM", r::FCCU_SHORT);
            link("FCCU", fccu::LONG_RESET, "MC_RGM", r::FCCU_LONG);
            link("WKPU", wkpu::RESET_REQUEST, "MC_RGM", r::NMI_WKPU);
            link("CMU_0", cmu::OLR, "MC_RGM", r::CMU_OLR);
            for (name, sink) in [
                ("SWT_0", r::SWT0),
                ("SWT_1", r::SWT0 + 1),
                ("SWT_2", r::SWT0 + 2),
            ] {
                link(name, sim_peripherals::system::TRIGGER_RESET, "MC_RGM", sink);
            }
        }
        let (Some(me), Some(wkpu_slot), Some(fccu_slot)) = (
            slot(device, "MC_ME"),
            slot(device, "WKPU"),
            slot(device, "FCCU"),
        ) else {
            return;
        };
        for c in device.silicon.core.iter().filter(|c| c.programmable) {
            let n = u16::from(c.id);
            let me_core = me_core(device, c.id) as u16;
            for (s, source, to) in [
                (me, mc_me::CORE_CLOCK + me_core, Dest::CoreClock(c.id)),
                (me, mc_me::CORE_RESET + me_core, Dest::CoreReset(c.id)),
                (wkpu_slot, wkpu::TO_NMI + n, Dest::Nmi(c.id)),
                (wkpu_slot, wkpu::TO_CRITICAL + n, Dest::Critical(c.id)),
                (
                    wkpu_slot,
                    wkpu::TO_MACHINE_CHECK + n,
                    Dest::MachineCheck(c.id),
                ),
                (fccu_slot, fccu::NMI, Dest::Nmi(c.id)),
            ] {
                self.connect((s, Source::Trigger(source)), to);
            }
        }
    }

    fn pads(&mut self, device: &Device) {
        // Functions without a driver, with the places that select them.
        let mut dead: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut note = |from: &str, signal: &str, place: String| {
            dead.entry(format!("{from}.{signal}"))
                .or_default()
                .push(place);
        };
        for p in &device.pads.pad {
            for d in &p.direct {
                let target = slot(device, &d.module).and_then(|s| {
                    let model = &device.silicon.peripheral[s].model;
                    Some((s, wiring::input(model, &d.signal)?))
                });
                match target {
                    Some(t) => self.direct.entry(p.mscr).or_default().push(t),
                    None => self
                        .unconnected
                        .push(format!("{} to {}.{}", p.name, d.module, d.signal)),
                }
            }
            for a in &p.analog {
                let (Some(s), Some(first)) = (slot(device, &a.module), a.channel) else {
                    let what = format!("{} to an analog input of {}", p.name, a.module);
                    self.unconnected.push(what);
                    continue;
                };
                for ch in first..=a.last_channel.unwrap_or(first) {
                    self.analog.entry(p.mscr).or_default().push((s, Port(ch)));
                }
            }
            for o in &p.out {
                let key = self.output(device, &o.module, &o.signal);
                if key == DEAD {
                    note(&o.module, &o.signal, format!("{} SSS {}", p.name, o.sss));
                }
                self.signals.insert(key);
            }
        }
        for i in &device.pads.input {
            let target = slot(device, &i.module).and_then(|s| {
                let model = &device.silicon.peripheral[s].model;
                Some((s, wiring::input(model, &i.signal)?))
            });
            match target {
                Some(t) => {
                    self.inputs.insert(i.imcr, t);
                }
                None => self
                    .unconnected
                    .push(format!("IMCR{} to {}.{}", i.imcr, i.module, i.signal)),
            }
            for (sss, s) in i
                .select
                .iter()
                .filter_map(|s| Some((s.sss, s.from.as_ref()?)))
            {
                let key = self.internal(device, &s.module, &s.signal);
                if key == DEAD {
                    note(&s.module, &s.signal, format!("IMCR{} SSS {sss}", i.imcr));
                }
                self.signals.insert(key);
            }
        }
        let places = dead.into_iter();
        self.unconnected
            .extend(places.map(|(signal, at)| format!("output {signal} at {}", at.join(", "))));
    }

    /// The signal behind an output function of a pad.
    pub fn output(&self, device: &Device, module: &str, signal: &str) -> SignalKey {
        let found = slot(device, module).and_then(|s| {
            if let Some(name) = wiring::pad_clock(module, signal) {
                return self.pad_clocks.get(&self.node(name)?).copied();
            }
            let port = wiring::output(&device.silicon.peripheral[s].model, signal)?;
            Some(port_signal(s, port))
        });
        found.unwrap_or(DEAD)
    }
    /// The signal of a block that an input multiplexer selects.
    pub fn internal(&self, device: &Device, module: &str, signal: &str) -> SignalKey {
        let found = slot(device, module).and_then(|s| {
            let model = &device.silicon.peripheral[s].model;
            Some(match wiring::source(model, signal).first()? {
                Source::Port(p) => port_signal(s, *p),
                Source::Trigger(n) => trigger_signal(s, *n),
            })
        });
        found.unwrap_or(DEAD)
    }
    pub fn trigger_key(&self, slot: Slot, source: u16) -> Option<SignalKey> {
        let key = trigger_signal(slot, source);
        self.signals.contains(&key).then_some(key)
    }
}

/// Fixed input level of a multiplexer setting. The manual gives none for a disabled input.
pub fn constant(level: Level) -> Option<bool> {
    match level {
        Level::Low => Some(false),
        Level::High => Some(true),
        Level::Disabled => None,
    }
}

pub fn slot(device: &Device, name: &str) -> Option<Slot> {
    let mut all = device.silicon.peripheral.iter();
    all.position(|p| p.name == name)
}

/// Input that tells a model whether a clock is present.
fn present(model: &str, role: &str) -> Option<u16> {
    match (model, role) {
        ("cmu", "crystal") => Some(cmu::CRYSTAL_ON),
        ("cmu", "monitored") => Some(cmu::MONITORED_ON),
        _ => None,
    }
}

type Output = (&'static str, u16, &'static str);

/// Clock output, by block and number, that drives each node.
fn clock_outputs(device: &Device) -> Vec<Output> {
    use mc_cgm::{mpc5744p as p, mpc5748g as g};
    let cgm = |list: &[(u16, &'static str)]| {
        let one = |(n, name): &(u16, &'static str)| ("MC_CGM", *n, *name);
        list.iter().map(one).collect::<Vec<_>>()
    };
    let (mut fixed, generated) = if is_p(device) {
        let fixed = vec![
            ("IRCOSC", 0, "IRCOSC"),
            ("XOSC", 0, "XOSC"),
            ("PLLDIG", 0, "PLL0_PHI"),
            ("PLLDIG", 1, "PLL0_PHI1"),
            ("PLLDIG", 2, "PLL1_PHI"),
        ];
        let generated = cgm(&[
            (p::SYS_CLK, "SYS_CLK"),
            (p::PBRIDGE_CLK, "PBRIDGE_CLK"),
            (p::MOTC_CLK, "MOTC_CLK"),
            (p::SGEN_CLK, "SGEN_CLK"),
            (p::ADC_CLK, "ADC_CLK"),
            (p::FRAY_PLL_CLK, "FRAY_PLL_CLK"),
            (p::SENT_CLK, "SENT_CLK"),
            (p::CAN_PLL_CLK, "CAN_PLL_CLK"),
            (p::PLL0_REF, "PLL0_REF"),
            (p::PLL1_REF, "PLL1_REF"),
            (p::CLKOUT, "CLKOUT0"),
            (p::ENET_CLK, "ENET_CLK"),
            (p::ENET_TIME_CLK, "ENET_TIME_CLK"),
        ]);
        (fixed, generated)
    } else {
        let fixed = vec![
            ("FIRC", 0, "FIRC"),
            ("FXOSC", 0, "FXOSC"),
            ("SIRC", 0, "SIRC"),
            ("SXOSC", 0, "SXOSC"),
            ("PLLDIG", 0, "PLL_PHI0"),
            ("PLLDIG", 1, "PLL_PHI1"),
        ];
        let generated = cgm(&[
            (g::SYS_CLK, "SYS_CLK"),
            (g::S160, "S160"),
            (g::S80, "S80"),
            (g::S40, "S40"),
            (g::F40, "F40"),
            (g::F80, "F80"),
            (g::FS80, "FS80"),
            (g::F20, "F20"),
            (g::ENET_TIMER, "ENET_TIME_CLK"),
            (g::USDHC, "USDHC_CLK"),
            (g::PLL_REF, "PLL_REF"),
            (g::SPI0, "SPI0_CLK"),
            (g::FLEXCAN0, "CAN0_CLK"),
            (g::CLKOUT0, "CLKOUT0"),
            (g::CLKOUT1, "CLKOUT1"),
        ]);
        (fixed, generated)
    };
    fixed.extend(generated);
    fixed
}

/// Clock inputs of the clock generator and the PLLs.
fn clock_inputs(device: &Device) -> Vec<(&'static str, &'static str, ClockInput)> {
    use mc_cgm::*;
    if is_p(device) {
        vec![
            ("IRCOSC", "MC_CGM", CLOCK_IRC),
            ("XOSC", "MC_CGM", CLOCK_XOSC),
            ("PLL0_PHI", "MC_CGM", CLOCK_PLL0_PHI),
            ("PLL0_PHI1", "MC_CGM", CLOCK_PLL0_PHI1),
            ("PLL1_PHI", "MC_CGM", CLOCK_PLL1_PHI),
            ("PLL0_REF", "PLLDIG", ClockInput(0)),
            ("PLL1_REF", "PLLDIG", ClockInput(1)),
        ]
    } else {
        vec![
            ("FIRC", "MC_CGM", CLOCK_IRC),
            ("FXOSC", "MC_CGM", CLOCK_XOSC),
            ("PLL_PHI0", "MC_CGM", CLOCK_PLL0_PHI),
            ("PLL_PHI1", "MC_CGM", CLOCK_PLL0_PHI1),
            ("SXOSC", "MC_CGM", CLOCK_SXOSC),
            ("SIRC", "MC_CGM", CLOCK_SIRC),
            ("PLL_REF", "PLLDIG", ClockInput(0)),
        ]
    }
}
