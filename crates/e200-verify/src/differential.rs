//! Runs single instructions on `e200-core` and on QEMU from equal states and compares the results.
//!
//! Purpose: Find mistakes that tests written by the same author repeat.
//! Rationale: QEMU is a second implementation, not a reference. Each difference is judged against
//! the manuals and listed with its verdict in tests/differential/known.toml.
//! Reference: Req: QUAL-013, plans/20261230_215228_e200-sim-parallel-build.md

use crate::Result;
use crate::gdb::Qemu;
use crate::generate::{EXCLUDED, encoding, forms};
use crate::random::Random;
use e200_core::{Core, CoreConfig, FlatRam, Interrupt, StepResult};
use e200_isa::{CoreProfile, Feature, Op, disassemble, msr};
use e200_memory::{Access, Attrs, Bus, BusError, BusResponse, Width};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

/// A machine of the QEMU binary that can host one of our core profiles.
#[derive(Clone, Copy, Debug)]
pub struct Target {
    /// Form groups that this QEMU build answers with an illegal instruction interrupt.
    pub absent: &'static [&'static str],
    pub profile: &'static str,
    pub machine: &'static str,
    pub cpu: &'static str,
    pub vle: bool,
    /// Whether mtspr reaches SPEFSCR in QEMU. Without it only the reset value can be compared.
    pub spefscr: bool,
    /// Bytes of RAM at address 0 on both sides.
    pub ram: u32,
    /// Value of IVPR.
    pub vectors: u32,
    /// Registers that hold addresses point here. Two of them add up to an address in the RAM.
    pub data: u32,
    pub data_size: u32,
}

pub const TARGETS: &[Target] = &[
    Target {
        absent: &["lsp."],
        profile: "e200z4251n3",
        machine: "e200-test",
        cpu: "e200z4251n3",
        vle: true,
        spefscr: false,
        ram: 0x10_0000,
        vectors: 0x1_0000,
        data: 0x4_0000,
        data_size: 0x4000,
    },
    Target {
        absent: &[],
        profile: "e200z7260n3",
        machine: "e200-test",
        cpu: "e200z7260n3",
        vle: true,
        spefscr: true,
        ram: 0x10_0000,
        vectors: 0x1_0000,
        data: 0x4_0000,
        data_size: 0x4000,
    },
    Target {
        absent: &[],
        profile: "e200z760n3",
        machine: "e200-test",
        cpu: "e200z760n3",
        vle: false,
        spefscr: true,
        ram: 0x10_0000,
        vectors: 0x1_0000,
        data: 0x4_0000,
        data_size: 0x4000,
    },
    Target {
        absent: &[],
        profile: "e200z0",
        machine: "e200-cpu",
        cpu: "e200z0",
        vle: true,
        spefscr: false,
        ram: 0x1_0000,
        vectors: 0x2000,
        data: 0x4000,
        data_size: 0x2000,
    },
];

const CODE: u32 = 0x1000;

/// RAM that records which bytes the last step touched.
struct Traced {
    ram: FlatRam,
    size: u32,
    touched: Vec<(u32, u32)>,
    outside: bool,
}

impl Traced {
    fn note(&mut self, addr: u32, width: Width, access: Access) {
        if access == Access::Fetch {
            return;
        }
        match addr.checked_add(width.bytes()) {
            Some(end) if end <= self.size => self.touched.push((addr, width.bytes())),
            _ => self.outside = true,
        }
    }
}

impl Bus for Traced {
    fn read(&mut self, a: u32, w: Width, k: Access, t: Attrs) -> Result<BusResponse, BusError> {
        self.note(a, w, k);
        self.ram.read(a, w, k, t)
    }
    fn write(&mut self, a: u32, w: Width, d: u64, t: Attrs) -> Result<BusResponse, BusError> {
        self.note(a, w, Access::Write);
        self.ram.write(a, w, d, t)
    }
    fn write_conditional(&mut self, a: u32, w: Width, d: u64, t: Attrs) -> Result<bool, BusError> {
        self.note(a, w, Access::Write);
        self.ram.write_conditional(a, w, d, t)
    }
    fn peek(&self, a: u32, w: Width) -> Option<u64> {
        self.ram.peek(a, w)
    }
}

/// The registers one instruction starts from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Start {
    pub gpr: [u64; 32],
    pub cr: u32,
    pub lr: u32,
    pub ctr: u32,
    pub xer: u32,
    pub msr: u32,
    pub spefscr: u32,
    pub acc: u64,
}

/// One compared item that differs: its name, our value and the value of QEMU.
pub type Difference = (String, u64, u64);

/// SPR numbers of the save and syndrome registers, with the QEMU names.
const SAVED: &[(&str, u16)] = &[
    ("srr0", 26),
    ("srr1", 27),
    ("csrr0", 58),
    ("csrr1", 59),
    ("dsrr0", 574),
    ("dsrr1", 575),
    ("mcsrr0", 570),
    ("mcsrr1", 571),
    ("dear", 61),
    ("esr", 62),
];

pub struct Pair {
    pub target: Target,
    pub profile: &'static CoreProfile,
    pub core: Core,
    bus: Traced,
    qemu: Qemu,
    /// The state that QEMU holds in registers outside the `g` packet, to skip equal writes.
    high: [u32; 32],
    wide: bool,
    count: u32,
    /// What our core did in the last case.
    last: StepResult,
}

/// What a comparison of one instruction gave.
#[derive(Debug)]
pub enum Verdict {
    Equal,
    Different(Vec<Difference>),
    /// The access left the RAM, so the case says nothing.
    Outside,
    /// Our model stops with an explicit report.
    Unsupported,
    /// QEMU stopped answering, and was started again.
    Lost(String),
}

/// The registers an instruction names, and their pair partners.
fn operands(op: &Op) -> BTreeSet<usize> {
    let is_register = |n: &str| n.len() == 2 && n.starts_with('r');
    let fields = op.def.fields.iter().filter(|f| is_register(f.name));
    let numbers = fields.map(|f| (f.extract(op.word) & 31) as usize);
    numbers.flat_map(|r| [r, (r + 1) & 31]).collect()
}

fn text<E: std::fmt::Debug>(e: E) -> String {
    format!("{e:?}")
}

impl Pair {
    pub fn new(target: Target) -> Result<Pair> {
        let profile = CoreProfile::by_name(target.profile).ok_or("unknown profile")?;
        let config = CoreConfig {
            reset_vector: CODE,
            vle: target.vle,
            ..Default::default()
        };
        let mut core = Core::new(profile, config)?;
        let bus = Traced {
            ram: FlatRam::new(0, target.ram).map_err(text)?,
            size: target.ram,
            touched: vec![],
            outside: false,
        };
        let last = core.step(&mut FlatRam::new(0, 0x2000).map_err(text)?);
        core.debug_write_spr(63, target.vectors);
        for n in 0..16 {
            core.debug_write_spr(400 + n, u32::from(n) * 16);
        }
        for n in 0..3 {
            core.debug_write_spr(528 + n, 0x100 + u32::from(n) * 16);
        }
        if profile.has(Feature::Mmu) {
            // One 4 GB page with all rights, as the machine of QEMU has no translation faults.
            for (n, v) in [
                (624, 0x1000_0000),
                (625, 0xC000_0B00),
                (626, 0),
                (627, 0x3F),
            ] {
                core.debug_write_spr(n, v);
            }
            let mut program = FlatRam::new(0, 0x2000).map_err(text)?;
            program
                .load(CODE, &0x7C00_07A4_u32.to_be_bytes())
                .map_err(text)?;
            core.cpu.pc = CODE;
            if !core.step(&mut program).retired {
                return Err("our core refused the TLB entry".into());
            }
        }
        let mut pair = Pair {
            target,
            profile,
            core,
            bus,
            qemu: Qemu::start(target.machine, target.cpu)?,
            high: [0; 32],
            wide: profile.gpr_bits == 64,
            count: 0,
            last,
        };
        pair.set_up()?;
        Ok(pair)
    }

    /// Brings a new QEMU process to the state of our core and memory.
    fn set_up(&mut self) -> Result<()> {
        self.mtspr(63, self.target.vectors)?;
        let vectors = (0..16).map(|n| (400 + n, n * 16));
        for (n, offset) in vectors.chain((0..3).map(|n| (528 + n, 0x100 + n * 16))) {
            if self
                .qemu
                .has(&format!("ivor{}", if n < 528 { n - 400 } else { n - 496 }))
            {
                self.mtspr(n, offset)?;
            }
        }
        self.high = [0; 32];
        for at in (0..self.target.ram).step_by(0x4000) {
            let block = self.our_bytes(at, 0x4000);
            self.qemu.write_memory(at, &block)?;
        }
        self.copy_saved()
    }

    /// Purpose: Write an SPR of QEMU with an instruction.
    /// Rationale: A write through the stub stores the value, but QEMU does not act on it.
    fn mtspr(&mut self, n: u32, value: u32) -> Result<()> {
        let mut regs = [0; 38];
        (regs[3], regs[32]) = (value, CODE);
        let word = 0x7C60_03A6 | (n & 31) << 16 | n >> 5 << 11;
        self.qemu.write_core(&regs)?;
        self.qemu.write_memory(CODE, &word.to_be_bytes())?;
        self.qemu.step()
    }

    fn copy_saved(&mut self) -> Result<()> {
        for (name, n) in SAVED {
            if let Some(v) = self.core.debug_read_spr(*n)
                && self.qemu.has(name)
            {
                self.qemu.write(name, u64::from(v), 8)?;
            }
        }
        Ok(())
    }

    fn our_bytes(&self, at: u32, len: u32) -> Vec<u8> {
        let byte = |i| self.bus.ram.peek(at + i, Width::Byte).unwrap_or(0) as u8;
        (0..len).map(byte).collect()
    }

    /// Fills a range on both sides.
    pub fn load(&mut self, at: u32, bytes: &[u8]) -> Result<()> {
        self.bus.ram.load(at, bytes).map_err(text)?;
        self.qemu.write_memory(at, bytes)
    }

    fn set_ours(&mut self, op: &Op, s: &Start) {
        let cpu = &mut self.core.cpu;
        // Writing all high words of QEMU takes longer than the rest of a case, so only those of
        // the operands change.
        let used = operands(op);
        for (r, v) in (0..).zip(s.gpr) {
            let high = match self.wide && !used.contains(&(r as usize)) {
                true => u64::from(self.high[r as usize]) << 32,
                false => v & !0xFFFF_FFFF,
            };
            cpu.set_gpr64(r, high | v & 0xFFFF_FFFF);
        }
        (cpu.cr, cpu.lr, cpu.ctr, cpu.xer) = (s.cr, s.lr, s.ctr, s.xer);
        (cpu.msr, cpu.spefscr, cpu.acc) = (s.msr, s.spefscr, s.acc);
        cpu.pc = CODE;
    }

    fn set_qemu(&mut self, op: &Op, s: &Start) -> Result<()> {
        if self.qemu.has("spefscr") && self.qemu.read("spefscr")? != u64::from(s.spefscr) {
            self.mtspr(512, s.spefscr)?;
        }
        let mut regs = [0; 38];
        for (r, v) in regs.iter_mut().zip(s.gpr) {
            *r = v as u32;
        }
        regs[32..].copy_from_slice(&[CODE, s.msr, s.cr, s.lr, s.ctr, s.xer]);
        self.qemu.write_core(&regs)?;
        if self.wide {
            for r in operands(op) {
                let high = (s.gpr[r] >> 32) as u32;
                if self.high[r] != high {
                    self.qemu.write(&format!("ev{r}h"), u64::from(high), 8)?;
                    self.high[r] = high;
                }
            }
            self.qemu.write("acc", s.acc, 16)?;
        }
        Ok(())
    }

    /// Runs one encoding from `start` on both sides.
    pub fn run(&mut self, op: &Op, start: &Start) -> Result<Verdict> {
        match self.compare(op, start) {
            Ok(v) => Ok(v),
            Err(e) => {
                self.qemu = Qemu::start(self.target.machine, self.target.cpu)?;
                self.set_up()?;
                Ok(Verdict::Lost(e.to_string()))
            }
        }
    }

    fn compare(&mut self, op: &Op, start: &Start) -> Result<Verdict> {
        let code = match op.def.width {
            16 => (op.word as u16).to_be_bytes().to_vec(),
            _ => op.word.to_be_bytes().to_vec(),
        };
        let before = self.core.clone();
        self.bus.ram.load(CODE, &code).map_err(text)?;
        self.set_ours(op, start);
        self.bus.touched.clear();
        self.bus.outside = false;
        let step = self.core.step(&mut self.bus);
        self.last = step.clone();
        if self.bus.outside || step.stop.is_some() {
            // The memory of our side may have changed. Both sides get the older bytes back.
            for (at, len) in std::mem::take(&mut self.bus.touched) {
                let old = self.qemu.read_memory(at, len)?;
                self.bus.ram.load(at, &old).map_err(text)?;
            }
            let outside = self.bus.outside;
            self.core = before;
            return Ok(if outside {
                Verdict::Outside
            } else {
                Verdict::Unsupported
            });
        }
        self.set_qemu(op, start)?;
        self.qemu.write_memory(CODE, &code)?;
        self.qemu.step()?;
        let found = self.differences(op, step.interrupt.is_some())?;
        if found.is_empty() {
            return Ok(Verdict::Equal);
        }
        // One difference must not cause others in the next case.
        self.copy_saved()?;
        // QEMU may have stored where our core did not.
        let regular =
            step.retired && self.bus.touched.is_empty() && found.iter().all(|d| d.0 != "pc");
        if !regular {
            let near = self.target.data.saturating_sub(0x8000)..self.target.data + 0x8000;
            // A multiple reaches up to 128 bytes past the address of the exception.
            let failed = self.core.debug_read_spr(61).unwrap_or(0) & !0x3FFF;
            let touched: BTreeSet<u32> = self.bus.touched.iter().map(|t| t.0 & !0x3FFF).collect();
            for at in (0..self.target.ram).step_by(0x4000) {
                if at == 0
                    || touched.contains(&at)
                    || near.contains(&at)
                    || at == failed
                    || at == failed.wrapping_add(0x4000)
                {
                    let ours = self.our_bytes(at, 0x4000);
                    self.qemu.write_memory(at, &ours)?;
                }
            }
        }
        Ok(Verdict::Different(found))
    }

    fn differences(&mut self, op: &Op, interrupted: bool) -> Result<Vec<Difference>> {
        let mut found: Vec<Difference> = vec![];
        let mut check = |name: &str, ours: u64, theirs: u64| {
            if ours != theirs {
                found.push((name.to_string(), ours, theirs));
            }
        };
        let regs = self.qemu.read_core()?;
        let cpu = &self.core.cpu;
        self.count += 1;
        let used = match self.count % 16 {
            0 => (0..32).collect(),
            _ => operands(op),
        };
        for r in 0..32 {
            let mut theirs = u64::from(regs[r as usize]);
            let mut ours = u64::from(cpu.gpr(r));
            if self.wide && used.contains(&(r as usize)) {
                let high = self.qemu.read(&format!("ev{r}h"))? as u32;
                self.high[r as usize] = high;
                theirs |= u64::from(high) << 32;
                ours = cpu.gpr64(r);
            }
            // Each element is judged alone, because vector forms compute them apart.
            for mask in [0xFFFF_FFFF, 0xFFFF_FFFF << 32] {
                check(&format!("r{r}"), ours & mask, theirs & mask);
            }
        }
        let own = [cpu.pc, cpu.msr, cpu.cr, cpu.lr, cpu.ctr, cpu.xer];
        for ((name, ours), theirs) in ["pc", "msr", "cr", "lr", "ctr", "xer"]
            .iter()
            .zip(own)
            .zip(&regs[32..])
        {
            check(name, ours.into(), (*theirs).into());
        }
        if self.qemu.has("spefscr") {
            check("spefscr", cpu.spefscr.into(), self.qemu.read("spefscr")?);
        }
        if self.wide {
            check("acc", cpu.acc, self.qemu.read("acc")?);
        }
        let saves = ["srr", "rfi", "rfci", "rfdi", "rfmci"];
        if interrupted || saves.iter().any(|s| op.def.mnemonic.contains(s)) {
            for (name, n) in SAVED {
                if let Some(ours) = self.core.debug_read_spr(*n)
                    && self.qemu.has(name)
                {
                    check(name, ours.into(), self.qemu.read(name)?);
                }
            }
        }
        for (at, len) in &self.bus.touched {
            let theirs = self.qemu.read_memory(*at, *len)?;
            let join = |b: &[u8]| b.iter().fold(0, |v, b| v << 8 | u64::from(*b));
            check("memory", join(&self.our_bytes(*at, *len)), join(&theirs));
        }
        Ok(found)
    }

    /// Addresses of the first differing bytes in the whole RAM. The code address is skipped.
    pub fn memory_differences(&mut self) -> Result<Vec<u32>> {
        let mut found = vec![];
        for at in (0..self.target.ram).step_by(0x4000) {
            let (ours, theirs) = (
                self.our_bytes(at, 0x4000),
                self.qemu.read_memory(at, 0x4000)?,
            );
            let differs = (at..)
                .zip(ours.iter().zip(&theirs))
                .filter(|(_, (a, b))| a != b);
            found.extend(
                differs
                    .map(|(a, _)| a)
                    .filter(|a| !(CODE..CODE + 4).contains(a)),
            );
        }
        found.truncate(8);
        Ok(found)
    }
}

/// A random start state. `addresses` makes the registers usable as pointers and indexes.
pub fn start(
    profile: &CoreProfile,
    target: &Target,
    random: &mut Random,
    addresses: bool,
) -> Start {
    let mut s = Start::default();
    for g in &mut s.gpr {
        let low = match random.below(8) {
            _ if !addresses => random.value(),
            0 => random.below(64),
            1 => random.value(),
            2 => target.data + random.below(target.data_size),
            _ => target.data + (random.below(target.data_size) & !7),
        };
        *g = low.into();
        if profile.gpr_bits == 64 {
            *g |= u64::from(random.value()) << 32;
        }
    }
    (s.cr, s.lr, s.ctr) = (random.word(), random.value(), random.value());
    s.xer = random.word() & 0xE000_007F;
    if profile.gpr_bits == 64 {
        s.acc = random.bits();
    }
    s.msr = msr::ME;
    // QEMU ends the process when a z7260 vector form meets MSR[SPE] = 0.
    let optional = profile.has(Feature::Mmu) && random.one_in(8);
    if profile.gpr_bits == 64 && !optional {
        s.msr |= msr::SPE;
    }
    if random.one_in(8) {
        s.msr |= msr::PR;
    }
    if target.spefscr && random.one_in(2) {
        // Rounding mode, and sometimes the exception enables and sticky bits.
        s.spefscr = random.below(4);
        if random.one_in(2) {
            s.spefscr |= random.word() & 0xFF3E_FF7C;
        }
    }
    s
}

/// One judged difference. A case is explained when the matching entries cover all its items.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Known {
    /// Form ids. A `*` at the start or the end matches any text there.
    pub forms: Vec<String>,
    /// Items this entry explains, each with the bits that may differ. `gpr` stands for all
    /// general registers, `lost` for the end of the QEMU process, and `*` for all others.
    pub items: BTreeMap<String, u64>,
    /// Conditions of `conditions` that must all hold.
    #[serde(default)]
    pub when: Vec<String>,
    /// The profiles it was seen on. Empty means all.
    #[serde(default)]
    pub profiles: Vec<String>,
    pub verdict: Judgment,
    /// What differs.
    pub note: String,
    /// What the cited text says, in other words.
    pub passage: String,
    /// Manual, revision and section.
    pub reference: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Judgment {
    OursWrong,
    QemuWrong,
    /// QEMU does not implement the instruction or the feature. This says nothing about our result.
    QemuMissing,
    /// The architecture leaves the result undefined, or the form invalid.
    Undefined,
    /// The manuals do not decide the case.
    Unresolved,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct KnownFile {
    #[serde(default)]
    difference: Vec<Known>,
}

pub fn known(text: &str) -> Result<Vec<Known>> {
    let list = toml::from_str::<KnownFile>(text)?.difference;
    // Such a pattern would match nothing, and the entry would explain nothing.
    let inside = |f: &&String| f.len() > 1 && f[1..f.len() - 1].contains('*');
    match list.iter().flat_map(|k| &k.forms).find(inside) {
        Some(f) => Err(format!("{KNOWN}: {f}: `*` can stand only at the start or the end").into()),
        None => Ok(list),
    }
}

/// The class of an item: all general registers count as `gpr`.
fn class(name: &str) -> &str {
    if name.starts_with("lost") {
        return "lost";
    }
    match name.strip_prefix('r') {
        Some(n) if n.parse::<u32>().is_ok() => "gpr",
        _ => name,
    }
}

impl Known {
    fn applies(&self, profile: &str, form: &str, conditions: &BTreeSet<&str>) -> bool {
        let named = |p: &String| match (p.strip_prefix('*'), p.strip_suffix('*')) {
            (Some(end), _) => form.ends_with(end),
            (_, Some(start)) => form.starts_with(start),
            _ => form == p,
        };
        (self.profiles.is_empty() || self.profiles.iter().any(|p| p == profile))
            && self.forms.iter().any(named)
            && self.when.iter().all(|w| conditions.contains(w.as_str()))
    }
}

/// The entries that together explain every item of a case, or `None`. Each item comes with the
/// conditions that hold for it, and several entries can explain different bits of one item.
pub fn explain(
    known: &[Known],
    profile: &str,
    form: &str,
    found: &[(Difference, BTreeSet<&str>)],
) -> Option<BTreeSet<usize>> {
    let mut used = BTreeSet::new();
    for ((name, ours, theirs), conditions) in found {
        let kind = class(name);
        let mut open = ours ^ theirs;
        // A lost process has no bits.
        let mut lost = kind == "lost";
        for (i, k) in known.iter().enumerate() {
            let any = k.items.get("*").filter(|_| kind != "lost");
            let Some(mask) = k.items.get(kind).or(any) else {
                continue;
            };
            if (lost || open & mask != 0) && k.applies(profile, form, conditions) {
                open &= !mask;
                lost = false;
                used.insert(i);
            }
        }
        if open != 0 || lost {
            return None;
        }
    }
    Some(used)
}

/// Whether the embedded floating-point tables give this value instead of a computed result. The
/// last two are the largest half-precision numbers.
fn is_default(v: u32) -> bool {
    [0x7F7F_FFFF, 0x7FFF_FFFF, 0xFFFF_FFFF, 0x7BFF, 0xFBFF].contains(&v)
        || v << 1 == 0
        || v == 0xFF7F_FFFF
}

/// Whether we give the largest number where QEMU gives infinity, or zero where it gives a
/// denormal or the smallest normal number, with the same sign.
fn range_result(ours: u32, theirs: u32) -> bool {
    let single = match (ours & 0x7FFF_FFFF, theirs & 0x7FFF_FFFF) {
        (0x7F7F_FFFF, 0x7F80_0000) => true,
        (0, small) => small <= 0x80_0000,
        _ => false,
    };
    let half = match (ours & 0x7FFF, theirs & 0x7FFF) {
        (0x7BFF, 0x7C00) => true,
        (0, small) => small <= 0x400,
        _ => false,
    };
    single && ours >> 31 == theirs >> 31
        || half && ours >> 16 == 0 && theirs >> 16 == 0 && (ours ^ theirs) & 0x8000 == 0
}

/// Whether a conversion of a fraction differs by a factor of 2, up to the rounding of both sides,
/// or QEMU saturates for that reason.
fn factor_two(ours: u32, theirs: u32) -> bool {
    let (o, q) = (i64::from(ours as i32), i64::from(theirs as i32));
    let saturated = (q == 0x7FFF_FFFF && 2 * o >= q) || (q == -0x8000_0000 && 2 * o <= q);
    ours.wrapping_sub(theirs).abs_diff(0x80_0000) <= 1 || (2 * o - q).abs() <= 2 || saturated
}

/// Whether QEMU puts the OR and the AND of the two element results into the first two bits of a
/// field, and nothing else.
fn or_and_first(ours: u32, theirs: u32) -> bool {
    (0..32).step_by(4).all(|shift| {
        let (o, q) = (ours >> shift & 15, theirs >> shift & 15);
        o == q || q == (o & 3) << 2
    })
}

/// Facts about one difference of a case that decide which entry explains it.
fn conditions(
    op: &Op,
    s: &Start,
    core: &Core,
    ours: &StepResult,
    found: &[Difference],
    item: &Difference,
) -> BTreeSet<&'static str> {
    let field = |name: &str| {
        let f = op.def.fields.iter().find(|f| f.name == name)?;
        Some(f.extract(op.word))
    };
    let low = |r: Option<u32>| r.map(|r| s.gpr[(r & 31) as usize] as u32);
    let (ra, rd) = (field("ra"), field("rd"));
    let (a, b) = (low(ra), low(field("rb")));
    // Element 0 is the lower half of a register, element 1 the upper one.
    let element = |v: u64, i: usize| (v >> (32 * i)) as u32;
    let sources: Vec<u64> = [ra, field("rb"), rd]
        .into_iter()
        .flatten()
        .map(|r| s.gpr[(r & 31) as usize])
        .collect();
    let divisor = field("rb").map(|r| s.gpr[(r & 31) as usize]);
    // The element that differs: number, our value, value of QEMU.
    let pair = (class(&item.0) == "gpr").then(|| {
        let i = usize::from((item.1 | item.2) >> 32 != 0);
        (i, element(item.1, i), element(item.2, i))
    });
    let holds = |f: &dyn Fn(usize, u32, u32) -> bool| pair.is_some_and(|(i, o, q)| f(i, o, q));
    // SPEFSCR[FUNF] and SPEFSCR[FUNFH].
    let underflow = |i: usize| core.cpu.spefscr & (0x200 << (16 * i)) != 0;
    let denormal = |v: u32| (1..0x80_0000).contains(&(v & 0x7FFF_FFFF));
    let special = |v: u32| v & 0x7F80_0000 == 0x7F80_0000 || denormal(v);
    let any_source = |i: usize, f: &dyn Fn(u32) -> bool| sources.iter().any(|v| f(element(*v, i)));
    let taken = |kinds: &[Interrupt]| ours.interrupt.is_some_and(|t| kinds.contains(&t.kind));
    [
        ("ra=0", ra == Some(0)),
        ("ra=rd", ra.is_some() && ra == rd),
        ("divisor=0", b == Some(0)),
        (
            "quotient-overflow",
            a == Some(0x8000_0000) && b == Some(u32::MAX),
        ),
        ("ctr-decrement", field("bo").is_some_and(|bo| bo & 4 == 0)),
        ("reserved-bits", op.word & op.def.reserved != 0),
        (
            "special-operand",
            match pair {
                Some((i, ..)) => any_source(i, &special),
                None => (0..2).any(|i| any_source(i, &special)),
            },
        ),
        (
            "denormal-operand",
            holds(&|i, _, _| any_source(i, &denormal)),
        ),
        (
            "zero-divisor",
            holds(&|i, _, _| divisor.is_some_and(|v| element(v, i) << 1 == 0)),
        ),
        (
            "default-result",
            holds(&|i, o, _| is_default(o) || any_source(i, &|v| v << 1 == o << 1)),
        ),
        ("range-result", holds(&|_, o, q| range_result(o, q))),
        (
            "zero-result",
            holds(&|i, o, q| o << 1 == 0 && q & 0x7FFF_FFFF <= 0x80_0000 && underflow(i)),
        ),
        (
            "exact-zero",
            holds(&|i, o, q| o == 0x8000_0000 && q == 0 && !underflow(i)),
        ),
        (
            "or-and-first",
            item.0 == "cr" && or_and_first(item.1 as u32, item.2 as u32),
        ),
        (
            "one-ulp",
            holds(&|_, o, q| (o.wrapping_sub(q) as i32).unsigned_abs() == 1),
        ),
        ("factor-two", holds(&|_, o, q| factor_two(o, q))),
        ("rounding-mode", s.spefscr & 3 != 0),
        ("ours-high-pc", ours.retired && core.cpu.pc & 2 != 0),
        ("ours-interrupts", ours.interrupt.is_some()),
        (
            "qemu-program",
            found
                .iter()
                .any(|(n, _, theirs)| n == "pc" && theirs & 0xFFF == 0x60),
        ),
        ("ours-aligns", taken(&[Interrupt::Alignment])),
        ("ours-program", taken(&[Interrupt::Program])),
        (
            "ours-floating",
            taken(&[Interrupt::EfpData, Interrupt::EfpRound]),
        ),
        ("ours-unavailable", taken(&[Interrupt::SpeUnavailable])),
        ("ours-completes", ours.retired && ours.interrupt.is_none()),
        (
            "qemu-lost",
            found.iter().any(|(n, ..)| n.starts_with("lost")),
        ),
    ]
    .into_iter()
    .filter_map(|(name, holds)| holds.then_some(name))
    .collect()
}

/// Differences of one form in the same set of items.
#[derive(Clone, Debug)]
pub struct Group {
    pub form: &'static str,
    pub items: BTreeSet<String>,
    /// Facts about the first case.
    pub conditions: BTreeSet<&'static str>,
    pub cases: usize,
    pub example: String,
}

#[derive(Debug, Default)]
pub struct Summary {
    pub profile: &'static str,
    pub seed: u64,
    pub compared: usize,
    pub equal: usize,
    pub outside: usize,
    pub unsupported: BTreeSet<&'static str>,
    pub forms: usize,
    /// Forms for which no case could be compared.
    pub untested: Vec<&'static str>,
    /// Cases per form that agree in every item, so no entry was needed.
    pub agreed: BTreeMap<&'static str, usize>,
    /// Cases that entries of the list of judged differences explain.
    pub explained: usize,
    /// Per entry: the cases and the forms it was used for.
    pub entries: BTreeMap<usize, (usize, BTreeSet<&'static str>)>,
    /// Cases without an explanation.
    pub groups: Vec<Group>,
    pub stray_memory: Vec<u32>,
}

fn describe(op: &Op, start: &Start, found: &[Difference]) -> String {
    let mut t = format!(
        "{:0w$x} `{}`",
        op.word,
        disassemble(op),
        w = usize::from(op.def.width) / 4
    );
    for f in op.def.fields {
        let is_register = f.name.len() == 2 && f.name.starts_with('r');
        if is_register {
            let r = f.extract(op.word) & 31;
            t += &format!(" r{r}={:x}", start.gpr[r as usize]);
        }
    }
    t += &format!(
        " cr={:08x} xer={:08x} ctr={:x} lr={:x} msr={:x} spefscr={:x}",
        start.cr, start.xer, start.ctr, start.lr, start.msr, start.spefscr
    );
    for (name, ours, theirs) in found {
        t += &format!("; {name} ours {ours:x} QEMU {theirs:x}");
    }
    t
}

/// Compares `cases` random instructions of each form of the target.
pub fn campaign(
    target: Target,
    seed: u64,
    cases: usize,
    known: &[Known],
    only: Option<&str>,
) -> Result<Summary> {
    let mut pair = Pair::new(target)?;
    let mut random = Random(seed);
    let first = target.data.saturating_sub(0x4000).max(0x3000);
    for at in (first..target.data + 0x8000).step_by(0x1000) {
        let block: Vec<u8> = (0..0x1000).map(|_| random.word() as u8).collect();
        pair.load(at, &block)?;
    }
    let decoder = e200_isa::Decoder::new(pair.profile, target.vle);
    let mut forms = forms(pair.profile, target.vle, EXCLUDED);
    forms.retain(|d| match only {
        Some(start) => d.id.starts_with(start),
        None => !target.absent.iter().any(|a| d.id.starts_with(a)),
    });
    let mut s = Summary {
        profile: target.profile,
        seed,
        forms: forms.len(),
        ..Default::default()
    };
    let mut groups: BTreeMap<(&str, BTreeSet<String>), Group> = BTreeMap::new();
    for def in forms {
        let mut addresses = false;
        let (mut done, mut tries, mut lost) = (0, 0, 0);
        // Every restart of QEMU takes time, so a form that ends it is not repeated for long.
        while done < cases && tries < 8 * cases && lost < 3 {
            tries += 1;
            // A higher-priority form can own the encoding.
            let Ok(op) = decoder.decode(encoding(def, &mut random), CODE) else {
                continue;
            };
            if op.def.id != def.id {
                continue;
            }
            let start = start(pair.profile, &target, &mut random, addresses);
            let found = match pair.run(&op, &start)? {
                Verdict::Outside => {
                    addresses = true;
                    s.outside += 1;
                    continue;
                }
                Verdict::Unsupported => {
                    s.unsupported.insert(def.id);
                    continue;
                }
                Verdict::Equal => {
                    s.equal += 1;
                    *s.agreed.entry(def.id).or_default() += 1;
                    vec![]
                }
                Verdict::Different(found) => found,
                Verdict::Lost(why) => {
                    lost += 1;
                    vec![(format!("lost ({why})"), 0, 0)]
                }
            };
            // An access inside the RAM is a memory form too.
            addresses |= !pair.bus.touched.is_empty();
            done += 1;
            if !found.is_empty() {
                let facts = |item: &Difference| {
                    conditions(&op, &start, &pair.core, &pair.last, &found, item)
                };
                let judged: Vec<_> = found.iter().map(|d| (d.clone(), facts(d))).collect();
                let explained = explain(known, target.profile, def.id, &judged);
                if let Some(entries) = explained {
                    s.explained += 1;
                    for i in entries {
                        let e = s.entries.entry(i).or_default();
                        e.0 += 1;
                        e.1.insert(def.id);
                    }
                    continue;
                }
                let items: BTreeSet<String> =
                    found.iter().map(|(n, ..)| class(n).to_string()).collect();
                let g = groups.entry((def.id, items.clone())).or_insert(Group {
                    form: def.id,
                    items,
                    conditions: facts(&found[0]),
                    cases: 0,
                    example: describe(&op, &start, &found),
                });
                g.cases += 1;
            }
        }
        s.compared += done;
        if done == 0 {
            s.untested.push(def.id);
        }
    }
    s.stray_memory = pair.memory_differences()?;
    s.groups = groups.into_values().collect();
    Ok(s)
}

pub const KNOWN: &str = "tests/differential/known.toml";

/// A Markdown report of one campaign, and the differences that nobody has judged yet.
pub fn report(s: &Summary, known: &[Known]) -> (String, Vec<String>) {
    let list = |ids: Vec<&str>| {
        if ids.is_empty() {
            "none".to_string()
        } else {
            ids.join(", ")
        }
    };
    let mut out = format!(
        "{}: {} forms, {} cases compared, {} equal, {} explained, {} outside RAM, seed {}.\n\n",
        s.profile, s.forms, s.compared, s.equal, s.explained, s.outside, s.seed
    );
    out += &format!(
        "Stopped by our model as unsupported: {}\n\nForms without a comparison: {}\n\n",
        list(s.unsupported.iter().copied().collect()),
        list(s.untested.clone())
    );
    let absent = TARGETS.iter().find(|t| t.profile == s.profile);
    out += &format!(
        "Groups that this QEMU does not run, so they are not compared: {}\n\n",
        list(absent.map(|t| t.absent.to_vec()).unwrap_or_default())
    );
    let mut verdicts: BTreeMap<Judgment, usize> = BTreeMap::new();
    for (i, (cases, forms)) in &s.entries {
        let Some(k) = known.get(*i) else { continue };
        let agreed = |f: &&str| format!("{f} {}", s.agreed.get(*f).unwrap_or(&0));
        let forms: Vec<String> = forms.iter().map(agreed).collect();
        *verdicts.entry(k.verdict).or_insert(0) += cases;
        out += &format!(
            "- {:?}, {cases} cases: {} {} [{}] Cases of each form that agree without an entry: {}\n",
            k.verdict,
            k.note,
            k.passage,
            k.reference,
            forms.join(", ")
        );
    }
    out += "\nCases per verdict (a case with several entries counts in each):";
    for (v, n) in &verdicts {
        out += &format!(" {v:?} {n}");
    }
    out += "\n\n";
    let mut open = vec![];
    for g in &s.groups {
        let items = list(g.items.iter().map(String::as_str).collect());
        let facts = list(g.conditions.iter().copied().collect());
        open.push(format!(
            "{} {} ({} cases) {items} [{facts}]: {}",
            s.profile, g.form, g.cases, g.example
        ));
    }
    if !s.stray_memory.is_empty() {
        open.push(format!(
            "{}: memory differs at {:x?}",
            s.profile, s.stray_memory
        ));
    }
    for line in &open {
        out += &format!("- UNCLASSIFIED {line}\n");
    }
    out.push('\n');
    (out, open)
}
