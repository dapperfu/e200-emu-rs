//! Access to the registers that [`Register`] names, for debuggers and for injected faults.
use crate::control::Register;
use e200_core::Core;

/// Purpose: Read a register without a side effect. `None` when the core has none of that number.
/// Reference: Req: DBG-005, SAFE-012, plans/20261231_155226_lockstep-and-fault-injection.md
pub fn read(core: &Core, register: Register) -> Option<u64> {
    let cpu = &core.cpu;
    Some(match register {
        Register::Gpr(r) if r < 32 => cpu.gpr64(r.into()),
        Register::Gpr(_) => return None,
        Register::Pc => cpu.pc.into(),
        Register::Lr => cpu.lr.into(),
        Register::Ctr => cpu.ctr.into(),
        Register::Cr => cpu.cr.into(),
        Register::Xer => cpu.xer.into(),
        Register::Msr => cpu.msr.into(),
        Register::Acc => cpu.acc,
        Register::Spefscr => cpu.spefscr.into(),
        Register::Spr(s) => core.debug_read_spr(s)?.into(),
    })
}

/// Purpose: Change a register. False when that is not possible, and then nothing has changed.
/// Constraints: Registers other than the general ones and the accumulator take the low word.
/// Reference: Req: DBG-005, SAFE-012, plans/20261231_155226_lockstep-and-fault-injection.md
pub fn write(core: &mut Core, register: Register, value: u64) -> bool {
    let word = value as u32;
    let cpu = &mut core.cpu;
    match register {
        Register::Gpr(r) if r < 32 => cpu.set_gpr64(r.into(), value),
        Register::Gpr(_) => return false,
        Register::Pc => cpu.pc = word & !1,
        Register::Lr => cpu.lr = word,
        Register::Ctr => cpu.ctr = word,
        Register::Cr => cpu.cr = word,
        Register::Xer => cpu.xer = word,
        Register::Msr => cpu.msr = word,
        Register::Acc => cpu.acc = value,
        Register::Spefscr => cpu.spefscr = word,
        Register::Spr(s) => return core.debug_write_spr(s, word),
    }
    true
}
