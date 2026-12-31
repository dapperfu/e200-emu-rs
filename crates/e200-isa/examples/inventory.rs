//! Prints the instruction inventory as Markdown.
//!
//! `inventory` prints the coverage of every core profile, `inventory forms` every form.
//!
//! Reference: Req: ISA-005, ISA-006, plans/20261230_215228_e200-sim-parallel-build.md

use e200_isa::{INSNS, PROFILES, coverage};
use std::collections::BTreeSet;

fn main() {
    if std::env::args().nth(1).as_deref() == Some("forms") {
        println!("| Id | Syntax | Mask | Value | Needs | Privileged | Reference |");
        println!("|---|---|---|---|---|---|---|");
        for d in INSNS {
            let digits = usize::from(d.width / 4);
            println!(
                "| {} | {} {} | {:0digits$X} | {:0digits$X} | {:?} | {} | {} |",
                d.id, d.mnemonic, d.syntax, d.mask, d.value, d.requires, d.privileged, d.reference
            );
        }
        return;
    }
    for p in PROFILES {
        println!("{}", coverage::report(p, &BTreeSet::new()));
    }
}
