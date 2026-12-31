//! Logical, extend, count, shift, rotate and single-bit instructions.
//!
//! Reference: Req: CPU-009, CPU-010, CPU-021, ISA-022, ISA-023, ISA-024, plans/20261230_215228_e200-sim-parallel-build.md
//! Reference: EREF 2.0 Rev. 0, chapter 5; VLEPEM Rev. 0, chapter 3

use super::register_ops;
use crate::{CpuState, Exception, ExecEnv, Flow, Op, xer};

fn put(cpu: &mut CpuState, ra: u32, v: u32, record: u32) {
    cpu.set_gpr(ra, v);
    if record != 0 {
        cpu.record(v);
    }
}

/// Bit `n` in manual numbering, where bit 0 is the most significant.
const fn bit(n: u32) -> u32 {
    0x8000_0000 >> (n & 31)
}

/// Ones from bit `mb` through bit `me`, wrapping around when `mb > me`.
const fn mask(mb: u32, me: u32) -> u32 {
    let (from_mb, to_me) = (u32::MAX >> (mb & 31), u32::MAX << (31 - (me & 31)));
    if mb <= me {
        from_mb & to_me
    } else {
        from_mb | to_me
    }
}

/// Shifts by 32 to 63 fill the result with the sign. CA reports a negative value that lost ones.
fn shift_right_algebraic(cpu: &mut CpuState, ra: u32, v: u32, n: u32, record: u32) {
    let r = (v as i32 >> n.min(31)) as u32;
    let lost = v & !u32::MAX.unbounded_shl(n);
    cpu.set_ca(v & 0x8000_0000 != 0 && lost != 0);
    put(cpu, ra, r, record);
}

register_ops! {
    and(cpu, [ra, rs, rb, record]) {
        put(cpu, ra, cpu.gpr(rs) & cpu.gpr(rb), record);
    }
    andc(cpu, [ra, rs, rb, record]) {
        put(cpu, ra, cpu.gpr(rs) & !cpu.gpr(rb), record);
    }
    or(cpu, [ra, rs, rb, record]) {
        put(cpu, ra, cpu.gpr(rs) | cpu.gpr(rb), record);
    }
    orc(cpu, [ra, rs, rb, record]) {
        put(cpu, ra, cpu.gpr(rs) | !cpu.gpr(rb), record);
    }
    xor(cpu, [ra, rs, rb, record]) {
        put(cpu, ra, cpu.gpr(rs) ^ cpu.gpr(rb), record);
    }
    eqv(cpu, [ra, rs, rb, record]) {
        put(cpu, ra, !(cpu.gpr(rs) ^ cpu.gpr(rb)), record);
    }
    nand(cpu, [ra, rs, rb, record]) {
        put(cpu, ra, !(cpu.gpr(rs) & cpu.gpr(rb)), record);
    }
    nor(cpu, [ra, rs, rb, record]) {
        put(cpu, ra, !(cpu.gpr(rs) | cpu.gpr(rb)), record);
    }
    andi(cpu, [ra, rs, imm, record]) {
        put(cpu, ra, cpu.gpr(rs) & imm, record);
    }
    ori(cpu, [ra, rs, imm, record]) {
        put(cpu, ra, cpu.gpr(rs) | imm, record);
    }
    xori(cpu, [ra, rs, imm, record]) {
        put(cpu, ra, cpu.gpr(rs) ^ imm, record);
    }

    extsb(cpu, [ra, rs, record]) {
        put(cpu, ra, cpu.gpr(rs) as i8 as u32, record);
    }
    extsh(cpu, [ra, rs, record]) {
        put(cpu, ra, cpu.gpr(rs) as i16 as u32, record);
    }
    extzb(cpu, [ra, rs]) {
        cpu.set_gpr(ra, cpu.gpr(rs) & 0xFF);
    }
    extzh(cpu, [ra, rs]) {
        cpu.set_gpr(ra, cpu.gpr(rs) & 0xFFFF);
    }
    cntlzw(cpu, [ra, rs, record]) {
        put(cpu, ra, cpu.gpr(rs).leading_zeros(), record);
    }

    slw(cpu, [ra, rs, rb, record]) {
        put(cpu, ra, cpu.gpr(rs).unbounded_shl(cpu.gpr(rb) & 63), record);
    }
    srw(cpu, [ra, rs, rb, record]) {
        put(cpu, ra, cpu.gpr(rs).unbounded_shr(cpu.gpr(rb) & 63), record);
    }
    sraw(cpu, [ra, rs, rb, record]) {
        shift_right_algebraic(cpu, ra, cpu.gpr(rs), cpu.gpr(rb) & 63, record);
    }
    slwi(cpu, [ra, rs, sh, record]) {
        put(cpu, ra, cpu.gpr(rs).unbounded_shl(sh), record);
    }
    srwi(cpu, [ra, rs, sh, record]) {
        put(cpu, ra, cpu.gpr(rs).unbounded_shr(sh), record);
    }
    srawi(cpu, [ra, rs, sh, record]) {
        shift_right_algebraic(cpu, ra, cpu.gpr(rs), sh, record);
    }

    rlwinm(cpu, [ra, rs, sh, mb, me, record]) {
        put(cpu, ra, cpu.gpr(rs).rotate_left(sh & 31) & mask(mb, me), record);
    }
    rlwnm(cpu, [ra, rs, rb, mb, me, record]) {
        put(cpu, ra, cpu.gpr(rs).rotate_left(cpu.gpr(rb) & 31) & mask(mb, me), record);
    }
    rlwimi(cpu, [ra, rs, sh, mb, me, record]) {
        let m = mask(mb, me);
        let v = cpu.gpr(rs).rotate_left(sh & 31) & m | cpu.gpr(ra) & !m;
        put(cpu, ra, v, record);
    }

    bclri(cpu, [rx, n]) {
        cpu.set_gpr(rx, cpu.gpr(rx) & !bit(n));
    }
    bseti(cpu, [rx, n]) {
        cpu.set_gpr(rx, cpu.gpr(rx) | bit(n));
    }
    bgeni(cpu, [rx, n]) {
        cpu.set_gpr(rx, bit(n));
    }
    /// A length of zero encodes a mask of 32 ones.
    bmaski(cpu, [rx, n]) {
        cpu.set_gpr(rx, if n == 0 { u32::MAX } else { !u32::MAX.unbounded_shl(n) });
    }
    btsti(cpu, [rx, n]) {
        let so = u32::from(cpu.xer & xer::SO != 0);
        let c = if cpu.gpr(rx) & bit(n) == 0 { 2 } else { 4 };
        cpu.set_cr_field(0, c | so);
    }
}
