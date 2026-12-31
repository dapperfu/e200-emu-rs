use e200_core::{Model, spr};
use e200_isa::{CoreProfile, Feature};
use sim_mcu::control::{Control, ControlError, CoreRef, Register, SimControl};
use std::fmt::Write as _;

/// Number of the PC in the protocol.
pub const PC: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    Whole(Register),
    /// The low or the high word of a GPR.
    Low(u8),
    High(u8),
}

#[derive(Clone, Debug)]
struct Entry {
    name: String,
    bits: u8,
    place: Place,
}

/// The register numbers of the protocol and the description sent to the debugger.
///
/// Purpose: Give one numbering for all cores of a device, because GDB takes one description.
/// Rationale: GDB knows the first two features by name. The SPR feature is specific to this
/// project, and its registers are read one by one, so `g` stays short.
/// Constraints: A register that a core lacks reads as unavailable.
/// Reference: Debugging with GDB, appendix "Target Descriptions", PowerPC Features
/// Reference: Req: FW-014, plans/20261230_215228_e200-sim-parallel-build.md
#[derive(Clone, Debug)]
pub struct Registers {
    entries: Vec<Entry>,
    /// Registers in the reply to `g`. They come first.
    general: usize,
    xml: String,
}

struct Builder {
    entries: Vec<Entry>,
    xml: String,
}

impl Builder {
    fn add(&mut self, name: &str, bits: u8, place: Place, extra: &str) {
        // Writing to a String cannot fail.
        let _ = write!(
            self.xml,
            "<reg name=\"{name}\" bitsize=\"{bits}\" regnum=\"{}\" {extra}/>",
            self.entries.len()
        );
        self.entries.push(Entry {
            name: name.into(),
            bits,
            place,
        });
    }
    fn feature(&mut self, name: &str, fill: impl FnOnce(&mut Self)) {
        let _ = write!(self.xml, "<feature name=\"{name}\">");
        fill(self);
        self.xml.push_str("</feature>");
    }
}

impl Registers {
    pub fn new(profiles: &[&CoreProfile]) -> Self {
        let any = |f| profiles.iter().any(|p| p.has(f));
        // VLE cores also run Book E code when they have it. The debugger picks the encoding
        // from the section flags.
        let arch = if any(Feature::Vle) { "vle" } else { "common" };
        let mut b = Builder {
            entries: vec![],
            xml: format!(
                "<?xml version=\"1.0\"?><!DOCTYPE target SYSTEM \"gdb-target.dtd\">\
                 <target version=\"1.0\"><architecture>powerpc:{arch}</architecture>"
            ),
        };
        const GENERAL: &str = "type=\"uint32\" group=\"general\"";
        b.feature("org.gnu.gdb.power.core", |b| {
            for n in 0..32u8 {
                // `dwarf_regnum` and `generic` are for LLDB. GDB skips them.
                let sp = if n == 1 { " generic=\"sp\"" } else { "" };
                let extra = format!("{GENERAL} dwarf_regnum=\"{n}\"{sp}");
                b.add(&format!("r{n}"), 32, Place::Low(n), &extra);
            }
            let code = "type=\"code_ptr\" group=\"general\"";
            b.add(
                "pc",
                32,
                Place::Whole(Register::Pc),
                &format!("{code} generic=\"pc\""),
            );
            b.add("msr", 32, Place::Whole(Register::Msr), GENERAL);
            b.add("cr", 32, Place::Whole(Register::Cr), GENERAL);
            // The number the compilers use in .debug_frame. The ABI supplement has 108.
            let lr = format!("{code} dwarf_regnum=\"65\" generic=\"ra\"");
            b.add("lr", 32, Place::Whole(Register::Lr), &lr);
            b.add("ctr", 32, Place::Whole(Register::Ctr), GENERAL);
            b.add("xer", 32, Place::Whole(Register::Xer), GENERAL);
        });
        let spe = any(Feature::Spe);
        if spe {
            b.feature("org.gnu.gdb.power.spe", |b| {
                for n in 0..32u8 {
                    b.add(
                        &format!("ev{n}h"),
                        32,
                        Place::High(n),
                        "type=\"uint32\" group=\"spe\"",
                    );
                }
                b.add(
                    "acc",
                    64,
                    Place::Whole(Register::Acc),
                    "type=\"uint64\" group=\"spe\"",
                );
                let spefscr = Place::Whole(Register::Spefscr);
                b.add("spefscr", 32, spefscr, "type=\"uint32\" group=\"spe\"");
            });
        }
        let general = b.entries.len();
        b.feature("org.e200-rs.spr", |b| {
            for n in 0..1024 {
                // XER, LR, CTR and, with SPE, SPEFSCR are listed above. 260 to 263 are user mode
                // copies of SPRG4 to SPRG7.
                if matches!(n, 1 | 8 | 9 | 260..=263) || spe && n == 512 {
                    continue;
                }
                let found = profiles
                    .iter()
                    .find_map(|p| spr::find(p, Model::of(p)?, n))
                    .filter(|d| d.rule != spr::Rule::WriteOnly);
                if let Some(d) = found {
                    let place = Place::Whole(Register::Spr(n));
                    let extra = "type=\"uint32\" group=\"system\" save-restore=\"no\"";
                    b.add(&d.name.to_lowercase(), 32, place, extra);
                }
            }
        });
        b.xml.push_str("</target>");
        Registers {
            entries: b.entries,
            general,
            xml: b.xml,
        }
    }

    pub fn xml(&self) -> &str {
        &self.xml
    }
    pub fn general(&self) -> std::ops::Range<usize> {
        0..self.general
    }
    /// Size of a register in bytes.
    pub fn size(&self, number: usize) -> Option<usize> {
        self.entries.get(number).map(|e| usize::from(e.bits / 8))
    }
    pub fn name(&self, number: usize) -> Option<&str> {
        self.entries.get(number).map(|e| e.name.as_str())
    }

    pub fn read(&self, sim: &dyn SimControl, core: &CoreRef, number: usize) -> Option<Vec<u8>> {
        let e = self.entries.get(number)?;
        let value = match e.place {
            Place::Whole(r) => sim.read_register(core, r),
            Place::Low(n) => sim.read_register(core, Register::Gpr(n)),
            Place::High(n) => sim.read_register(core, Register::Gpr(n)).map(|v| v >> 32),
        };
        let bytes = value.ok()?.to_be_bytes();
        bytes.get(8 - usize::from(e.bits / 8)..).map(<[u8]>::to_vec)
    }

    /// Writes a register. `bytes` must have the size of the register.
    pub fn write(
        &self,
        sim: &mut dyn SimControl,
        core: &CoreRef,
        number: usize,
        bytes: &[u8],
    ) -> Control<()> {
        let Some(e) = self.entries.get(number) else {
            return Err(ControlError::UnknownName {
                name: format!("register {number}"),
            });
        };
        let value = bytes.iter().fold(0, |v, b| v << 8 | u64::from(*b));
        let mut half = |n, keep: u64, value: u64| {
            let old = sim.read_register(core, Register::Gpr(n))?;
            sim.write_register(core, Register::Gpr(n), old & keep | value)
        };
        match e.place {
            Place::Low(n) => half(n, 0xFFFF_FFFF << 32, value),
            Place::High(n) => half(n, 0xFFFF_FFFF, value << 32),
            Place::Whole(r) => sim.write_register(core, r, value),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(names: &[&str]) -> Registers {
        let p: Vec<_> = names
            .iter()
            .map(|n| CoreProfile::by_name(n).unwrap())
            .collect();
        Registers::new(&p)
    }
    fn number(r: &Registers, name: &str) -> Option<usize> {
        (0..r.entries.len()).find(|n| r.name(*n) == Some(name))
    }

    #[test]
    fn numbering_depends_on_the_profile() {
        let z4 = of(&["e200z4251n3"]);
        assert_eq!(z4.general(), 0..38);
        assert_eq!(number(&z4, "pc"), Some(PC));
        assert_eq!(number(&z4, "ev0h"), None);
        // This core has floating point but no SPE, so its status register is among the SPRs.
        assert!(number(&z4, "spefscr").is_some_and(|n| n >= 38));
        let z6 = of(&["e200z6"]);
        assert_eq!(z6.general(), 0..72);
        assert_eq!(
            (number(&z6, "ev0h"), number(&z6, "acc")),
            (Some(38), Some(70))
        );
        assert_eq!(
            (z6.size(70), z6.size(71), z6.size(5000)),
            (Some(8), Some(4), None)
        );
        // Both cores of a mixed device share one description.
        assert_eq!(of(&["e200z0", "e200z6"]).general(), 0..72);
    }

    #[test]
    fn names_are_unique_and_the_document_is_balanced() {
        for p in e200_isa::PROFILES {
            let r = Registers::new(&[p]);
            let mut names: Vec<_> = r.entries.iter().map(|e| &e.name).collect();
            names.sort();
            let all = names.len();
            names.dedup();
            assert_eq!(names.len(), all, "{}", p.name);
            assert_eq!(r.xml.matches("<reg ").count(), all);
            assert_eq!(
                r.xml.matches("<feature ").count(),
                r.xml.matches("</feature>").count()
            );
        }
    }
}
