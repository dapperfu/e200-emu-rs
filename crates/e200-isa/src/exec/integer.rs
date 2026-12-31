//! Integer arithmetic and comparison.
//!
//! Reference: Req: CPU-009, CPU-010, CPU-011, CPU-021, ISA-022, ISA-023, ISA-024, plans/20261230_215228_e200-sim-parallel-build.md
//! Reference: EREF 2.0 Rev. 0, chapter 5; VLEPEM Rev. 0, chapter 3

use super::{base, register_ops};
use crate::{CpuState, Exception, ExecEnv, Flow, Op, xer};
use std::cmp::Ordering;

/// Which status an addition records besides its result.
#[derive(Clone, Copy)]
struct Status {
    carry: bool,
    overflow: u32,
    record: u32,
}

/// Every add and subtract form is `a + b + carry_in`; subtraction complements an operand first.
fn sum(cpu: &mut CpuState, rd: u32, a: u32, b: u32, carry_in: bool, s: Status) {
    let wide = u64::from(a) + u64::from(b) + u64::from(carry_in);
    let r = wide as u32;
    cpu.set_gpr(rd, r);
    if s.carry {
        cpu.set_ca(wide >> 32 != 0);
    }
    if s.overflow != 0 {
        cpu.set_ov((a ^ r) & (b ^ r) & 0x8000_0000 != 0);
    }
    if s.record != 0 {
        cpu.record(r);
    }
}

/// Writes a result that has no carry, with the overflow the caller found.
fn put(cpu: &mut CpuState, rd: u32, r: u32, overflow: Option<bool>, record: u32) {
    cpu.set_gpr(rd, r);
    if let Some(ov) = overflow {
        cpu.set_ov(ov);
    }
    if record != 0 {
        cpu.record(r);
    }
}

const fn plain(overflow: u32, record: u32) -> Status {
    Status {
        carry: false,
        overflow,
        record,
    }
}

const fn carrying(overflow: u32, record: u32) -> Status {
    Status {
        carry: true,
        overflow,
        record,
    }
}

fn compare<T: Ord>(cpu: &mut CpuState, field: u32, a: T, b: T) {
    let c = match a.cmp(&b) {
        Ordering::Less => 8,
        Ordering::Greater => 4,
        Ordering::Equal => 2,
    };
    let so = u32::from(cpu.xer & xer::SO != 0);
    cpu.set_cr_field(field, c | so);
}

register_ops! {
    add(cpu, [rd, ra, rb, oe, record]) {
        sum(cpu, rd, cpu.gpr(ra), cpu.gpr(rb), false, plain(oe, record));
    }
    addc(cpu, [rd, ra, rb, oe, record]) {
        sum(cpu, rd, cpu.gpr(ra), cpu.gpr(rb), false, carrying(oe, record));
    }
    adde(cpu, [rd, ra, rb, oe, record]) {
        sum(cpu, rd, cpu.gpr(ra), cpu.gpr(rb), cpu.ca(), carrying(oe, record));
    }
    addme(cpu, [rd, ra, oe, record]) {
        sum(cpu, rd, cpu.gpr(ra), u32::MAX, cpu.ca(), carrying(oe, record));
    }
    addze(cpu, [rd, ra, oe, record]) {
        sum(cpu, rd, cpu.gpr(ra), 0, cpu.ca(), carrying(oe, record));
    }
    subf(cpu, [rd, ra, rb, oe, record]) {
        sum(cpu, rd, !cpu.gpr(ra), cpu.gpr(rb), true, plain(oe, record));
    }
    subfc(cpu, [rd, ra, rb, oe, record]) {
        sum(cpu, rd, !cpu.gpr(ra), cpu.gpr(rb), true, carrying(oe, record));
    }
    subfe(cpu, [rd, ra, rb, oe, record]) {
        sum(cpu, rd, !cpu.gpr(ra), cpu.gpr(rb), cpu.ca(), carrying(oe, record));
    }
    subfme(cpu, [rd, ra, oe, record]) {
        sum(cpu, rd, !cpu.gpr(ra), u32::MAX, cpu.ca(), carrying(oe, record));
    }
    subfze(cpu, [rd, ra, oe, record]) {
        sum(cpu, rd, !cpu.gpr(ra), 0, cpu.ca(), carrying(oe, record));
    }
    neg(cpu, [rd, ra, oe, record]) {
        sum(cpu, rd, !cpu.gpr(ra), 0, true, plain(oe, record));
    }

    /// Book E `addi` and `addis`, where register 0 reads as zero.
    addi(cpu, [rd, ra, imm]) {
        cpu.set_gpr(rd, base(cpu, ra).wrapping_add(imm));
    }
    /// VLE immediate additions, where register 0 is an ordinary operand.
    add_imm(cpu, [rd, ra, imm, record]) {
        sum(cpu, rd, cpu.gpr(ra), imm, false, plain(0, record));
    }
    sub_imm(cpu, [rd, ra, imm, record]) {
        sum(cpu, rd, cpu.gpr(ra), !imm, true, plain(0, record));
    }
    addic(cpu, [rd, ra, imm, record]) {
        sum(cpu, rd, cpu.gpr(ra), imm, false, carrying(0, record));
    }
    subfic(cpu, [rd, ra, imm, record]) {
        sum(cpu, rd, !cpu.gpr(ra), imm, true, carrying(0, record));
    }
    li(cpu, [rd, imm]) {
        cpu.set_gpr(rd, imm);
    }

    mulli(cpu, [rd, ra, imm]) {
        cpu.set_gpr(rd, cpu.gpr(ra).wrapping_mul(imm));
    }
    mullw(cpu, [rd, ra, rb, oe, record]) {
        let (r, ov) = (cpu.gpr(ra) as i32).overflowing_mul(cpu.gpr(rb) as i32);
        put(cpu, rd, r as u32, (oe != 0).then_some(ov), record);
    }
    mulhw(cpu, [rd, ra, rb, record]) {
        let p = i64::from(cpu.gpr(ra) as i32) * i64::from(cpu.gpr(rb) as i32);
        put(cpu, rd, (p >> 32) as u32, None, record);
    }
    mulhwu(cpu, [rd, ra, rb, record]) {
        let p = u64::from(cpu.gpr(ra)) * u64::from(cpu.gpr(rb));
        put(cpu, rd, (p >> 32) as u32, None, record);
    }
    /// Constraints: The architecture leaves the quotient undefined for a zero divisor and for
    /// 0x8000_0000 / -1. No e200 manual states what the cores return, so this returns zero.
    divw(cpu, [rd, ra, rb, oe, record]) {
        let q = (cpu.gpr(ra) as i32).checked_div(cpu.gpr(rb) as i32);
        put(cpu, rd, q.unwrap_or(0) as u32, (oe != 0).then_some(q.is_none()), record);
    }
    /// Constraints: The quotient for a zero divisor is undefined, as for `divw`.
    divwu(cpu, [rd, ra, rb, oe, record]) {
        let q = cpu.gpr(ra).checked_div(cpu.gpr(rb));
        put(cpu, rd, q.unwrap_or(0), (oe != 0).then_some(q.is_none()), record);
    }

    cmp(cpu, [bf, ra, rb]) {
        compare(cpu, bf, cpu.gpr(ra) as i32, cpu.gpr(rb) as i32);
    }
    cmpi(cpu, [bf, ra, imm]) {
        compare(cpu, bf, cpu.gpr(ra) as i32, imm as i32);
    }
    cmpl(cpu, [bf, ra, rb]) {
        compare(cpu, bf, cpu.gpr(ra), cpu.gpr(rb));
    }
    cmpli(cpu, [bf, ra, imm]) {
        compare(cpu, bf, cpu.gpr(ra), imm);
    }
    cmph(cpu, [bf, ra, rb]) {
        compare(cpu, bf, cpu.gpr(ra) as i16, cpu.gpr(rb) as i16);
    }
    cmphi(cpu, [bf, ra, imm]) {
        compare(cpu, bf, cpu.gpr(ra) as i16, imm as i16);
    }
    cmphl(cpu, [bf, ra, rb]) {
        compare(cpu, bf, cpu.gpr(ra) as u16, cpu.gpr(rb) as u16);
    }
    cmphli(cpu, [bf, ra, imm]) {
        compare(cpu, bf, cpu.gpr(ra) as u16, imm as u16);
    }

    isel(cpu, [rd, ra, rb, bc]) {
        let v = if cpu.cr_bit(bc) { base(cpu, ra) } else { cpu.gpr(rb) };
        cpu.set_gpr(rd, v);
    }
}
