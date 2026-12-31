//! The checks that a definition must pass before anything is built from it.

use super::*;
use std::collections::{BTreeMap, BTreeSet};

/// Sections of a device file that must carry a citation.
const CITED: [&str; 8] = [
    "core",
    "boot",
    "memory",
    "reset_domain",
    "clock",
    "peripheral",
    "interrupt",
    "dma",
];

struct Report<'a> {
    file: &'a str,
    errors: Vec<DefinitionError>,
}

impl Report<'_> {
    fn add(&mut self, entry: impl Into<String>, message: impl Into<String>) {
        self.errors.push(DefinitionError {
            file: self.file.to_owned(),
            entry: entry.into(),
            message: message.into(),
        });
    }

    fn check(&mut self, ok: bool, entry: &str, message: impl FnOnce() -> String) {
        if !ok {
            self.add(entry, message());
        }
    }

    /// Report every name that occurs twice and return the set of names.
    fn unique<'n>(
        &mut self,
        table: &str,
        names: impl Iterator<Item = &'n str>,
    ) -> BTreeSet<&'n str> {
        let mut seen = BTreeSet::new();
        for n in names {
            if !seen.insert(n) {
                self.add(format!("{table} {n}"), "duplicate name");
            }
        }
        seen
    }
}

/// Check a device and return every problem.
///
/// Reference: Req: MCU-003, plans/20261230_215228_e200-sim-parallel-build.md
pub(super) fn device(d: &Device, file: &str, pad_file: &str) -> Vec<DefinitionError> {
    let s = &d.silicon;
    let mut r = Report {
        file,
        errors: Vec::new(),
    };
    let r = &mut r;
    r.check(s.schema == SCHEMA, "schema", || {
        format!("version {} is not supported, expected {SCHEMA}", s.schema)
    });
    for section in CITED {
        r.check(s.source.contains_key(section), "source", || {
            format!("no citation for section `{section}`")
        });
    }
    let modules = r.unique("peripheral", s.peripheral.iter().map(|p| p.name.as_str()));
    r.unique("memory", s.memory.iter().map(|m| m.name.as_str()));
    r.unique("dedicated", s.dedicated.iter().map(|p| p.name.as_str()));
    r.unique("environment", s.environment.iter().map(|x| x.name.as_str()));
    for x in &s.environment {
        let [low, high] = x.range_uv;
        let entry = format!("environment {}", x.name);
        r.check(0 < low && low <= high, &entry, || "bad range".to_owned());
    }
    let clocks = clock_tree(r, &s.clock, &modules);
    cores(r, s, &clocks);
    memories(r, s, &modules);
    overlaps(r, s);
    peripherals(r, s, &clocks);
    clock_inputs(r, s, !crate::layout::is_p(d));
    for x in &s.route {
        let entry = format!(
            "route {}.{} to {}.{}",
            x.from.module, x.from.signal, x.to.module, x.to.signal
        );
        for m in [&x.from.module, &x.to.module] {
            r.check(modules.contains(m.as_str()), &entry, || {
                format!("unknown peripheral `{m}`")
            });
        }
        let known = x.to.module != "FCCU"
            || !x.to.signal.starts_with("NCF")
            || s.fault.contains_key(&x.to.signal);
        r.check(known, &entry, || {
            format!("`[fault]` does not describe `{}`", x.to.signal)
        });
    }
    let mut errors = std::mem::take(&mut r.errors);
    errors.extend(pads(d, pad_file, &modules));
    errors
}

fn cores(r: &mut Report<'_>, s: &DeviceFile, clocks: &BTreeSet<&str>) {
    let ids: BTreeSet<u8> = s.core.iter().map(|c| c.id).collect();
    r.check(ids.len() == s.core.len(), "core", || {
        "duplicate core id".to_owned()
    });
    r.check(
        s.core.iter().filter(|c| c.boot).count() == 1,
        "core",
        || "exactly one core must be the boot core".to_owned(),
    );
    for c in &s.core {
        let entry = format!("core {}", c.name);
        r.check(CORE_PROFILES.contains(&c.profile.as_str()), &entry, || {
            format!("unknown core profile `{}`", c.profile)
        });
        r.check(clocks.contains(c.clock.as_str()), &entry, || {
            format!("unknown clock `{}`", c.clock)
        });
        let lockstep = c.reset == CoreReset::Lockstep;
        r.check(
            lockstep == c.lockstep_of.is_some() && lockstep != c.programmable,
            &entry,
            || "a lockstep checker is not programmable and names the core it follows".to_owned(),
        );
        if let Some(of) = c.lockstep_of {
            r.check(of != c.id && ids.contains(&of), &entry, || {
                format!("lockstep partner {of} does not exist")
            });
        }
        r.check(!c.boot || c.reset == CoreReset::BootCode, &entry, || {
            "the boot core must leave reset in boot code".to_owned()
        });
    }
    r.check(!s.boot.locations.is_empty(), "boot", || {
        "no header location".to_owned()
    });
    r.check(s.boot.value & !s.boot.mask == 0, "boot", || {
        "header value has bits outside the mask".to_owned()
    });
    for a in &s.boot.locations {
        r.check(
            s.memory
                .iter()
                .any(|m| m.kind == MemoryKind::Flash && a.wrapping_sub(m.base) < m.size),
            "boot",
            || format!("location {a:#010x} is not in flash"),
        );
    }
    for a in &s.boot.skipped_with_hsm {
        r.check(s.boot.locations.contains(a), "boot", || {
            format!("skipped location {a:#010x} is not in the search list")
        });
    }
    for v in &s.boot.vector {
        r.check(ids.contains(&v.core), "boot", || {
            format!("vector for unknown core {}", v.core)
        });
    }
}

fn memories(r: &mut Report<'_>, s: &DeviceFile, modules: &BTreeSet<&str>) {
    for m in &s.memory {
        let entry = format!("memory {}", m.name);
        if let Some(w) = &m.wait_states {
            r.check(modules.contains(w.module.as_str()), &entry, || {
                format!("unknown peripheral `{}`", w.module)
            });
        }
        if let Some(of) = &m.mirror_of {
            let same = s
                .memory
                .iter()
                .any(|x| x.name == *of && x.size == m.size && *of != m.name);
            r.check(same, &entry, || {
                format!("no region `{of}` of the same size to mirror")
            });
        }
        if let Some(c) = m.core {
            r.check(s.core.iter().any(|x| x.id == c), &entry, || {
                format!("unknown core {c}")
            });
        }
    }
    let mut last: BTreeMap<&str, u32> = BTreeMap::new();
    for b in &s.flash_block {
        let entry = format!("flash_block {:#010x}", b.base);
        let inside = s.memory.iter().any(|m| {
            m.name == b.memory
                && b.base >= m.base
                && u64::from(b.base) + u64::from(b.size) <= u64::from(m.base) + u64::from(m.size)
        });
        r.check(inside, &entry, || {
            format!("not inside memory `{}`", b.memory)
        });
        let end = last.entry(&b.memory).or_insert(b.base);
        r.check(b.base >= *end, &entry, || {
            "overlaps the block before it".to_owned()
        });
        *end = b.base.saturating_add(b.size);
    }
}

fn overlaps(r: &mut Report<'_>, s: &DeviceFile) {
    let mut spans: Vec<(u64, u64, String)> = Vec::new();
    for m in &s.memory {
        spans.push((
            u64::from(m.base),
            u64::from(m.size),
            format!("memory {}", m.name),
        ));
    }
    for p in &s.peripheral {
        if let Some(b) = p.base {
            spans.push((
                u64::from(b) + u64::from(p.window),
                u64::from(p.size),
                format!("peripheral {}", p.name),
            ));
        }
    }
    spans.sort();
    let mut end = (0, String::new());
    for (base, size, name) in spans {
        r.check(size > 0, &name, || "size is zero".to_owned());
        r.check(base + size <= 1 << 32, &name, || {
            "runs past the address space".to_owned()
        });
        r.check(base >= end.0, &name, || {
            format!("address range overlaps {}", end.1)
        });
        if base + size > end.0 {
            end = (base + size, name);
        }
    }
}

/// Check the clock tree and return the names of its nodes.
fn clock_tree<'a>(
    r: &mut Report<'_>,
    t: &'a ClockTree,
    modules: &BTreeSet<&str>,
) -> BTreeSet<&'a str> {
    let mut inputs: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let mut names: Vec<&str> = t.source.iter().map(|x| x.name.as_str()).collect();
    let mut fields: Vec<(&str, &RegisterField)> = Vec::new();
    for x in &t.source {
        if let Some(m) = &x.module {
            r.check(
                modules.contains(m.as_str()),
                &format!("clock {}", x.name),
                || format!("unknown peripheral `{m}`"),
            );
        }
        if let Some([low, high]) = x.crystal_hz {
            r.check(0 < low && low <= high, &format!("clock {}", x.name), || {
                "bad crystal range".to_owned()
            });
        }
    }
    for x in &t.pll {
        names.push(&x.name);
        inputs.insert(&x.name, vec![&x.input]);
        r.check(
            modules.contains(x.module.as_str()),
            &format!("clock {}", x.name),
            || format!("unknown peripheral `{}`", x.module),
        );
    }
    for x in &t.selector {
        names.push(&x.name);
        inputs.insert(&x.name, x.input.iter().map(|i| i.clock.as_str()).collect());
        fields.extend(x.control.iter().map(|c| (x.name.as_str(), c)));
        let values: BTreeSet<u8> = x.input.iter().map(|i| i.value).collect();
        r.check(
            values.len() == x.input.len(),
            &format!("clock {}", x.name),
            || "duplicate selector value".to_owned(),
        );
    }
    for x in &t.divider {
        names.push(&x.name);
        inputs.insert(&x.name, vec![&x.input]);
        fields.extend(x.control.iter().map(|c| (x.name.as_str(), c)));
        r.check(
            x.control.is_some() != x.fixed.is_some() && x.fixed != Some(0),
            &format!("clock {}", x.name),
            || "a divider has either a register field or a fixed divisor above 0".to_owned(),
        );
    }
    let names = r.unique("clock", names.into_iter());
    for (name, f) in fields {
        let entry = format!("clock {name}");
        r.check(modules.contains(f.module.as_str()), &entry, || {
            format!("unknown peripheral `{}`", f.module)
        });
        r.check(f.first_bit <= f.last_bit && f.last_bit < 32, &entry, || {
            "bad bit range".to_owned()
        });
    }
    for (name, from) in &inputs {
        for i in from {
            r.check(names.contains(i), &format!("clock {name}"), || {
                format!("unknown clock `{i}`")
            });
        }
    }
    // Remove nodes whose inputs are all resolved. What is left is a loop.
    let mut open = inputs;
    loop {
        let before = open.len();
        let blocked: BTreeSet<&str> = open.keys().copied().collect();
        open.retain(|_, from| from.iter().any(|i| blocked.contains(i)));
        if open.len() == before {
            break;
        }
    }
    // What is left also holds the nodes behind the loop, so walk upstream to reach it.
    if let Some(mut name) = open.keys().next().copied() {
        for _ in 0..open.len() {
            name = open[name]
                .iter()
                .find(|i| open.contains_key(*i))
                .copied()
                .unwrap_or(name);
        }
        r.add(format!("clock {name}"), "the clock tree has a loop");
    }
    names
}

/// Purpose: Refuse a modeled block that would stand still because its clock was forgotten.
/// Rationale: Without a clock a model does nothing, and nothing else reports it. The eDMA of the
/// MPC5748G was such a block.
/// Constraints: A block that uses no time in the simulator needs an entry too, so that the
/// omission of a clock is always a decision with a source.
/// Reference: Req: MCU-003, plans/20261230_215228_e200-sim-parallel-build.md
fn clock_inputs(r: &mut Report<'_>, s: &DeviceFile, split: bool) {
    for p in s.peripheral.iter().filter(|p| p.model != "unmodeled") {
        let entry = format!("peripheral {}", p.name);
        let inputs = crate::wiring::clock_inputs(&p.model, split);
        for input in inputs {
            let known = p.clock.contains_key(*input) || p.no_clock.contains_key(*input);
            r.check(known, &entry, || {
                format!("the clock input `{input}` has no clock and no reason in `no_clock`")
            });
        }
        let any = !(inputs.is_empty() && p.clock.is_empty() && p.no_clock.is_empty());
        r.check(any, &entry, || {
            "the block has no clock and no reason in `no_clock`".to_owned()
        });
        for (input, reason) in &p.no_clock {
            r.check(!p.clock.contains_key(input), &entry, || {
                format!("the clock input `{input}` is in `clock` and in `no_clock`")
            });
            r.check(!reason.trim().is_empty(), &entry, || {
                format!("`no_clock` gives no reason for `{input}`")
            });
        }
    }
}

fn peripherals(r: &mut Report<'_>, s: &DeviceFile, clocks: &BTreeSet<&str>) {
    let domains = r.unique(
        "reset_domain",
        s.reset_domain.iter().map(|d| d.name.as_str()),
    );
    let vectors = s
        .peripheral
        .iter()
        .find(|p| p.model == "intc")
        .and_then(|p| p.int("vectors"));
    r.check(vectors.is_some(), "peripheral", || {
        "no `intc` instance with a `vectors` parameter".to_owned()
    });
    let mut irq: BTreeMap<u16, String> = BTreeMap::new();
    let mut dma: BTreeMap<(&str, u8), String> = BTreeMap::new();
    let mut pctl: BTreeMap<u8, &str> = BTreeMap::new();
    for p in &s.peripheral {
        let entry = format!("peripheral {}", p.name);
        r.check(MODELS.contains(&p.model.as_str()), &entry, || {
            format!("unknown model `{}`", p.model)
        });
        if let Some(d) = &p.reset {
            r.check(domains.contains(d.as_str()), &entry, || {
                format!("unknown reset domain `{d}`")
            });
        }
        for (input, c) in &p.clock {
            r.check(clocks.contains(c.as_str()), &entry, || {
                format!("clock input `{input}` names unknown clock `{c}`")
            });
        }
        for (line, v) in &p.irq {
            r.check(u32::from(*v) < vectors.unwrap_or(0), &entry, || {
                format!("interrupt `{line}` uses vector {v}, which the INTC does not have")
            });
            if let Some(other) = irq.insert(*v, format!("{}.{line}", p.name)) {
                r.add(
                    &entry,
                    format!("interrupt vector {v} is already used by {other}"),
                );
            }
        }
        for q in &p.dma {
            let slots = s
                .peripheral
                .iter()
                .find(|m| m.name == q.mux && m.model == "dmamux")
                .and_then(|m| m.int("slots"));
            r.check(slots.is_some_and(|n| u32::from(q.slot) < n), &entry, || {
                format!(
                    "DMA request `{}` names no slot {} of a DMAMUX `{}`",
                    q.signal, q.slot, q.mux
                )
            });
            if let Some(other) = dma.insert((&q.mux, q.slot), format!("{}.{}", p.name, q.signal)) {
                r.add(
                    &entry,
                    format!("{} slot {} is already used by {other}", q.mux, q.slot),
                );
            }
        }
        if let Some(n) = p.pctl
            && let Some(other) = pctl.insert(n, &p.name)
        {
            r.add(
                &entry,
                format!("peripheral control {n} is already used by {other}"),
            );
        }
    }
}

fn pads(d: &Device, file: &str, modules: &BTreeSet<&str>) -> Vec<DefinitionError> {
    let f = &d.pads;
    let mut r = Report {
        file,
        errors: Vec::new(),
    };
    let r = &mut r;
    r.check(f.schema == SCHEMA, "schema", || {
        format!("version {} is not supported, expected {SCHEMA}", f.schema)
    });
    r.check(f.device == d.silicon.name, "device", || {
        format!(
            "pads of `{}` used with device `{}`",
            f.device, d.silicon.name
        )
    });
    for section in ["pad", "input", "reset"] {
        r.check(f.source.contains_key(section), "source", || {
            format!("no citation for section `{section}`")
        });
    }
    let names = r.unique("pad", f.pad.iter().map(|p| p.name.as_str()));
    let mut mscr = BTreeMap::new();
    for p in &f.pad {
        let entry = format!("pad {}", p.name);
        if let Some(other) = mscr.insert(p.mscr, &p.name) {
            r.add(
                &entry,
                format!("MSCR {} is already used by {other}", p.mscr),
            );
        }
        let mut sss = BTreeSet::new();
        for o in &p.out {
            r.check(sss.insert(o.sss), &entry, || {
                format!("duplicate output SSS value {}", o.sss)
            });
            r.check(o.sss != 0, &entry, || "SSS 0 is GPIO".to_owned());
        }
        let used = p
            .out
            .iter()
            .map(|o| &o.module)
            .chain(p.analog.iter().map(|a| &a.module))
            .chain(p.direct.iter().map(|s| &s.module));
        for m in used {
            r.check(modules.contains(m.as_str()), &entry, || {
                format!("unknown peripheral `{m}`")
            });
        }
    }
    let mut imcr = BTreeSet::new();
    for i in &f.input {
        let entry = format!("input IMCR {} {}.{}", i.imcr, i.module, i.signal);
        r.check(imcr.insert(i.imcr), &entry, || {
            "duplicate IMCR number".to_owned()
        });
        r.check(modules.contains(i.module.as_str()), &entry, || {
            format!("unknown peripheral `{}`", i.module)
        });
        let mut sss = BTreeSet::new();
        for x in &i.select {
            r.check(sss.insert(x.sss), &entry, || {
                format!("duplicate input SSS value {}", x.sss)
            });
            let sources = usize::from(x.pad.is_some())
                + usize::from(x.level.is_some())
                + usize::from(x.from.is_some());
            r.check(sources == 1, &entry, || {
                format!("SSS value {} must have one source", x.sss)
            });
            if let Some(p) = &x.pad {
                r.check(names.contains(p.as_str()), &entry, || {
                    format!("unknown pad `{p}`")
                });
            }
            if let Some(s) = &x.from {
                r.check(modules.contains(s.module.as_str()), &entry, || {
                    format!("unknown peripheral `{}`", s.module)
                });
            }
        }
    }
    std::mem::take(&mut r.errors)
}
