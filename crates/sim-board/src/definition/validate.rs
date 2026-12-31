//! The checks for package and board definitions.

use super::{BoardFile, PACKAGE_PREFIX, Package, PackageFile, Pin};
use sim_mcu::definition::{DefinitionError, Device, Pad, SCHEMA};
use sim_nets::PULL_OHMS;
use std::collections::{BTreeMap, BTreeSet};

/// Sections of a board file that must carry a citation.
const CITED: [&str; 2] = ["connector", "component"];

struct Report<'a> {
    file: &'a str,
    errors: Vec<DefinitionError>,
}

impl Report<'_> {
    fn check(&mut self, ok: bool, entry: &str, message: impl FnOnce() -> String) {
        if !ok {
            self.errors.push(DefinitionError {
                file: self.file.to_owned(),
                entry: entry.to_owned(),
                message: message(),
            });
        }
    }
}

/// Reference: Req: MCU-003, PAD-003, BOARD-001, plans/20261230_215228_e200-sim-parallel-build.md
pub(super) fn package(f: &PackageFile, d: &Device, file: &str) -> Vec<DefinitionError> {
    let mut r = Report {
        file,
        errors: Vec::new(),
    };
    header(&mut r, f.schema, &f.device, d);
    r.check(f.pin.len() == f.pins, "pins", || {
        format!("{} pins listed, {} expected", f.pin.len(), f.pins)
    });
    let mut bonded: BTreeMap<&str, &str> = BTreeMap::new();
    for (number, pin) in &f.pin {
        let entry = format!("pin {number}");
        signal(&mut r, &entry, pin, d);
        if let Pin::Pad(name) = pin {
            let other = bonded.insert(name, number);
            r.check(other.is_none(), &entry, || {
                format!(
                    "pad `{name}` is already on pin {}",
                    other.unwrap_or_default()
                )
            });
        }
    }
    let mut open = BTreeSet::new();
    for name in &f.unbonded {
        r.check(open.insert(name.as_str()), "unbonded", || {
            format!("pad `{name}` listed twice")
        });
        r.check(exact(d, name).is_some(), "unbonded", || {
            format!("unknown pad `{name}`")
        });
        r.check(!bonded.contains_key(name.as_str()), "unbonded", || {
            format!("pad `{name}` has a pin")
        });
    }
    for p in &d.pads.pad {
        let known = bonded.contains_key(p.name.as_str()) || open.contains(p.name.as_str());
        r.check(known, &format!("pad {}", p.name), || {
            "neither on a pin nor listed as unbonded".to_owned()
        });
    }
    r.errors
}

/// Reference: Req: MCU-003, BOARD-002, plans/20261230_215228_e200-sim-parallel-build.md
pub(super) fn board(
    f: &BoardFile,
    package: &Package,
    d: &Device,
    file: &str,
) -> Vec<DefinitionError> {
    let mut r = Report {
        file,
        errors: Vec::new(),
    };
    let r = &mut r;
    header(r, f.schema, &f.device, d);
    r.check(f.package == package.file.name, "package", || {
        format!("board uses `{}`, given `{}`", f.package, package.file.name)
    });
    for section in CITED {
        r.check(f.source.contains_key(section), "source", || {
            format!("no citation for section `{section}`")
        });
    }
    names(r, f, d);

    let bonded = |r: &mut Report<'_>, entry: &str, name: &str| {
        let pad = exact(d, name);
        r.check(pad.is_some(), entry, || format!("unknown pad `{name}`"));
        r.check(
            pad.is_none() || package.pin_of_pad(name).is_some(),
            entry,
            || format!("pad `{name}` has no pin in this package"),
        );
        pad
    };
    for c in &f.connector {
        for (number, pin) in &c.pin {
            let entry = format!("connector {}-{number}", c.name);
            signal(r, &entry, pin, d);
            if let Pin::Pad(name) = pin
                && exact(d, name).is_some()
            {
                bonded(r, &entry, name);
            }
        }
        for (number, jumper) in &c.open {
            let entry = format!("connector {}-{number}", c.name);
            r.check(c.pin.contains_key(number), &entry, || {
                "no such pin".to_owned()
            });
            r.check(f.jumper.iter().any(|j| j.name == *jumper), &entry, || {
                format!("unknown jumper `{jumper}`")
            });
        }
    }
    let single = f.led.iter().map(|x| ("led", &x.name, &x.pad));
    let single = single.chain(f.switch.iter().map(|x| ("switch", &x.name, &x.pad)));
    for (kind, name, pad) in single {
        bonded(r, &format!("{kind} {name}"), pad);
    }
    for x in &f.switch {
        let pulls = x.pull != sim_mcu::definition::Pull::None;
        r.check(
            !pulls || PULL_OHMS.contains(&x.pull_ohms),
            &format!("switch {}", x.name),
            || {
                format!(
                    "the net model cannot represent a pull of {} Ohm",
                    x.pull_ohms
                )
            },
        );
    }
    for x in &f.potentiometer {
        let entry = format!("potentiometer {}", x.name);
        if let Some(pad) = bonded(r, &entry, &x.pad) {
            let wired = |a: &sim_mcu::definition::AnalogInput| {
                a.module == x.module && a.channel == Some(x.channel)
            };
            r.check(pad.analog.iter().any(wired), &entry, || {
                format!(
                    "pad `{}` is not channel {} of {}",
                    x.pad, x.channel, x.module
                )
            });
        }
        r.check(x.low_mv < x.high_mv, &entry, || {
            "empty voltage range".to_owned()
        });
    }
    for x in &f.crystal {
        let known = d.silicon.clock.source.iter().any(|c| c.name == x.clock);
        r.check(known && x.hz > 0, &format!("crystal {}", x.name), || {
            format!("unknown clock source `{}` or zero frequency", x.clock)
        });
    }
    for x in f.can.iter().chain(&f.lin).chain(&f.uart) {
        let entry = format!("link {}", x.name);
        if let Some(pad) = bonded(r, &entry, &x.tx) {
            r.check(drives(pad, &x.module), &entry, || {
                format!("pad `{}` has no output of {}", x.tx, x.module)
            });
        }
        if let Some(pad) = bonded(r, &entry, &x.rx) {
            r.check(feeds(d, pad, &x.module), &entry, || {
                format!("pad `{}` has no input to {}", x.rx, x.module)
            });
        }
        if let Some(c) = &x.connector {
            r.check(f.connector.iter().any(|k| k.name == *c), &entry, || {
                format!("unknown connector `{c}`")
            });
        }
    }
    for x in &f.part {
        let entry = format!("part {}", x.name);
        r.check(d.peripheral(&x.module).is_some(), &entry, || {
            format!("unknown peripheral `{}`", x.module)
        });
        for (signal, name) in &x.pin {
            let Some(pad) = bonded(r, &entry, name) else {
                continue;
            };
            r.check(
                drives(pad, &x.module) || feeds(d, pad, &x.module),
                &entry,
                || {
                    format!(
                        "signal {signal}: pad `{name}` has no function of {}",
                        x.module
                    )
                },
            );
        }
    }
    std::mem::take(&mut r.errors)
}

fn header(r: &mut Report<'_>, schema: u32, device: &str, d: &Device) {
    r.check(schema == SCHEMA, "schema", || {
        format!("version {schema} is not supported, expected {SCHEMA}")
    });
    r.check(device == d.name(), "device", || {
        format!("made for `{device}`, given `{}`", d.name())
    });
}

/// Component, connector and pad names share one name space, because an alias is one word.
fn names(r: &mut Report<'_>, f: &BoardFile, d: &Device) {
    let mut seen = BTreeSet::from([PACKAGE_PREFIX]);
    let all = f
        .connector
        .iter()
        .map(|x| &x.name)
        .chain(f.jumper.iter().map(|x| &x.name))
        .chain(f.led.iter().map(|x| &x.name))
        .chain(f.switch.iter().map(|x| &x.name))
        .chain(f.potentiometer.iter().map(|x| &x.name))
        .chain(f.crystal.iter().map(|x| &x.name))
        .chain(f.can.iter().chain(&f.lin).chain(&f.uart).map(|x| &x.name))
        .chain(f.part.iter().map(|x| &x.name));
    for name in all {
        let free = seen.insert(name)
            && d.pad(name).is_none()
            && d.dedicated(name).is_none()
            && !name.contains('-');
        r.check(free, &format!("name {name}"), || {
            "a name must be unique, without `-`, and not a pad or signal of the device".to_owned()
        });
    }
}

fn signal(r: &mut Report<'_>, entry: &str, pin: &Pin, d: &Device) {
    match pin {
        Pin::Pad(n) => r.check(exact(d, n).is_some(), entry, || {
            format!("unknown pad `{n}`")
        }),
        Pin::Dedicated(n) => {
            r.check(d.dedicated(n).is_some(), entry, || {
                format!("unknown dedicated signal `{n}`")
            });
        }
        _ => {}
    }
}

/// A pad by the exact spelling that definition files use.
fn exact<'d>(d: &'d Device, name: &str) -> Option<&'d Pad> {
    d.pad(name).filter(|p| p.name == name)
}

fn drives(pad: &Pad, module: &str) -> bool {
    pad.out.iter().any(|o| o.module == module && !o.input)
}

fn feeds(d: &Device, pad: &Pad, module: &str) -> bool {
    let muxed = d.pads.input.iter().filter(|i| i.module == module);
    muxed
        .flat_map(|i| &i.select)
        .any(|s| s.pad.as_ref() == Some(&pad.name))
        || pad.direct.iter().any(|s| s.module == module)
        || pad.out.iter().any(|o| o.module == module && o.input)
}
