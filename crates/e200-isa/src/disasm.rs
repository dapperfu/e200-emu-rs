use crate::{FieldKind, Op};
use std::fmt::Write as _;

/// Purpose: Render an instruction from the operand syntax in the inventory.
/// Constraints: `{name}` prints a register for the register kinds and for two-letter names that
/// start with `r`, and a decimal number otherwise. Formats after a colon:
/// `0` prints register 0 as the literal 0 (rA|0 operands), `cr` a CR field, `x` hexadecimal,
/// `hi` the upper halfword of a shifted immediate, `pc` a branch target, which is relative
/// unless the form has a nonzero `absolute` operand.
/// Reference: Req: ISA-005, plans/20261230_215228_e200-sim-parallel-build.md
pub fn disassemble(op: &Op) -> String {
    let mut out = op.def.mnemonic.to_string();
    if op.def.syntax.is_empty() {
        return out;
    }
    out.push(' ');
    let mut rest = op.def.syntax;
    while let Some((text, tail)) = rest.split_once('{') {
        out.push_str(text);
        let (operand, after) = tail.split_once('}').unwrap_or((tail, ""));
        write_operand(&mut out, op, operand);
        rest = after;
    }
    out.push_str(rest);
    out
}

fn write_operand(out: &mut String, op: &Op, operand: &str) {
    let (name, format) = operand.split_once(':').unwrap_or((operand, ""));
    let find = |name: &str| {
        let i = op.def.fields.iter().position(|f| f.name == name)?;
        Some((op.def.fields[i].kind, *op.args.get(i)?))
    };
    let Some((kind, v)) = find(name) else {
        out.push('?');
        return;
    };
    let is_register = matches!(kind, FieldKind::Gpr4 | FieldKind::AltGpr4)
        || name.len() == 2 && name.starts_with('r');
    let absolute = find("absolute").is_some_and(|(_, v)| v != 0);
    // Writing to a String cannot fail.
    let _ = match format {
        "0" if v == 0 => write!(out, "0"),
        "cr" => write!(out, "cr{v}"),
        "x" => write!(out, "0x{v:x}"),
        "hi" if kind == FieldKind::Signed => write!(out, "{}", v as i32 >> 16),
        "hi" => write!(out, "{}", v >> 16),
        "pc" => {
            let from = if absolute { 0 } else { op.pc };
            write!(out, "0x{:x}", from.wrapping_add(v))
        }
        _ if is_register => write!(out, "r{v}"),
        _ if kind == FieldKind::Signed => write!(out, "{}", v as i32),
        _ => write!(out, "{v}"),
    };
}
