//! Verifies CPU-008, CPU-015, CPU-016, CPU-022, CPU-023, CPU-024, CPU-025: entry, return,
//! priority and syndrome. Expected values are worked by hand from the interrupt tables of the
//! core manuals.
mod common;
use common::*;
use e200_core::{Interrupt, InterruptAck, ResetKind, RunState, mcsr};
use e200_isa::msr;

/// CE, EE, ME, DE and RI.
const ALL_ON: u32 = 0x0002_9202;

/// Verifies ISA-010, ISA-011, ISA-013, ISA-014, ISA-015, ISA-016.
#[test]
fn system_call_vectors_and_returns_on_every_model() {
    for name in MODELS {
        let mut r = Rig::new(name);
        let user = msr::EE | msr::ME | msr::PR;
        r.core.cpu.msr = user;
        let s = r.exec(SE_SC);
        let t = s.interrupt.unwrap();
        assert_eq!(
            (t.kind, t.vector),
            (Interrupt::SystemCall, IVPR + 0x80),
            "{name}"
        );
        assert!(s.retired, "{name}");
        assert_eq!(r.core.cpu.srr, [START + 2, user]);
        assert_eq!(r.core.cpu.msr, msr::ME, "{name}");
        r.put(IVPR + 0x80, &[SE_RFI]);
        assert!(r.step().retired);
        assert_eq!((r.core.cpu.pc, r.core.cpu.msr), (START + 2, user));
    }
}

#[test]
fn program_interrupt_syndromes() {
    for name in MODELS {
        for (word, user, cause) in [
            (SE_ILLEGAL, 0, 0x0800_0020),
            (MTMSR_R3, msr::PR, 0x0400_0020),
            (TRAP, 0, 0x0200_0020),
        ] {
            let mut r = Rig::new(name);
            r.core.cpu.msr = user;
            assert_eq!(
                r.fault(word),
                (Interrupt::Program, cause),
                "{name} {word:X}"
            );
            assert_eq!((r.core.cpu.srr[0], r.core.cpu.pc), (START, IVPR + 0x60));
        }
    }
    // The z0 has no decrementer and reports its number as unimplemented: PUO.
    assert_eq!(Rig::new("e200z0h").fault(mfspr(22)).1, 0x0004_0020);
}

/// Verifies MEM-007.
#[test]
fn alignment_sets_dear_and_store_bit() {
    let mut r = Rig::new(Z4);
    r.core.cpu.set_gpr(4, 0x2002);
    assert_eq!(r.fault(LMW_R29), (Interrupt::Alignment, 0x20));
    assert_eq!((r.spr(61), r.core.cpu.pc), (0x2002, IVPR + 0x50));
    assert_eq!(r.fault(DCBZ), (Interrupt::Alignment, 0x0080_0020));
    assert_eq!(r.fault(LWARX), (Interrupt::Alignment, 0x20));
    // An ordinary load may be misaligned, also across a doubleword.
    r.put(0x2004, &[0x1122_3344, 0x5566_7788]);
    r.core.cpu.set_gpr(4, 0x2004);
    assert!(r.exec(LWZ_2).retired);
    assert_eq!(r.core.cpu.gpr(5), 0x3344_5566);
}

#[test]
fn spe_needs_its_enable_and_word_alignment() {
    let mut r = Rig::new("e200z446n3");
    r.set(528, IVPR + 0x200);
    r.put(0x2004, &[0x1122_3344, 0x5566_7788]);
    r.core.cpu.set_gpr(4, 0x2004);
    // ESR[SPE] and ESR[VLEMI].
    assert_eq!(r.fault(EVLDD_R6), (Interrupt::SpeUnavailable, 0xA0));
    assert_eq!(r.core.cpu.pc, IVPR + 0x200);
    r.core.cpu.msr = msr::SPE;
    assert!(r.exec(EVLDD_R6).retired);
    assert_eq!(r.core.cpu.gpr64(6), 0x1122_3344_5566_7788);
    r.core.cpu.set_gpr(4, 0x2006);
    assert_eq!(r.fault(EVLDD_R6), (Interrupt::Alignment, 0xA0));
    // The MPC57xx cores run floating point whatever MSR[SPE] says, and leave the bit alone.
    let mut r = Rig::new(Z4);
    r.core.cpu.set_gpr(6, 0x3F80_0000);
    r.core.cpu.set_gpr(7, 0x3F80_0000);
    assert!(r.exec(EFSADD).retired);
    assert_eq!((r.core.cpu.gpr(5), r.core.cpu.msr), (0x4000_0000, 0));
}

#[test]
fn dcbz_clears_a_line_when_the_data_cache_is_on() {
    let mut r = Rig::new("e200z760n3");
    r.put(0x2020, &[0x1111_1111; 9]);
    r.core.cpu.set_gpr(4, 0x2024);
    assert_eq!(r.fault(DCBZ).0, Interrupt::Alignment);
    r.set(1010, 1);
    assert!(r.exec(DCBZ).retired);
    for (at, v) in [(0x2020, 0), (0x203C, 0), (0x2040, 0x1111_1111)] {
        r.core.cpu.set_gpr(4, at);
        r.exec(LWZ);
        assert_eq!(r.core.cpu.gpr(5), v);
    }
}

struct Vectored(Vec<Interrupt>, u32);
impl InterruptAck for Vectored {
    fn acknowledge(&mut self, kind: Interrupt) -> Option<u32> {
        self.0.push(kind);
        Some(self.1)
    }
}

#[test]
fn external_interrupt_needs_ee_and_uses_the_supplied_vector() {
    for (name, vector) in [
        // IVPR[0:19] || offset[0:9] || 00
        ("e200z0h", 0x4A34),
        // IVPR[0:15] || offset[0:11] || 0000
        ("e200z446n3", 0x0A30),
        // IVPR[0:15] || (IVPR | offset)[16:29] || 00
        (Z4, 0x4A34),
    ] {
        let mut r = Rig::new(name);
        r.put(START, &[NOP, NOP]);
        let mut ack = Vectored(vec![], 0xA34);
        r.core.cpu.pc = START;
        r.core.set_external(true);
        assert!(r.core.step_with(&mut r.ram, &mut ack).retired);
        assert!(ack.0.is_empty());
        r.core.cpu.msr = msr::EE;
        let t = r.core.step_with(&mut r.ram, &mut ack).interrupt.unwrap();
        assert_eq!((t.vector, t.return_pc), (vector, START + 2), "{name}");
        assert_eq!(ack.0, [Interrupt::External]);
        // EE is clear, so the level does not interrupt the handler.
        assert!(!r.core.interrupt_pending());
    }
}

#[test]
fn asynchronous_priority_and_msr_per_class() {
    let mut r = Rig::new(Z4);
    r.set(1008, 0x8000_0000); // HID0[EMCP]
    r.set(308, 0x4000_0000); // DBCR0[IDM]
    r.set(304, u32::MAX);
    r.core.cpu.msr = ALL_ON;
    r.core.set_external(true);
    r.core.set_critical(true);
    r.core.unconditional_debug();
    r.core.machine_check();
    r.core.nmi();
    let take = |r: &mut Rig| {
        let t = r.step().interrupt.unwrap();
        (t.kind, t.vector - IVPR, r.core.cpu.msr)
    };
    // A machine check clears CE, EE, ME and RI and keeps DE.
    assert_eq!(take(&mut r), (Interrupt::NonMaskable, 0x10, 0x200));
    // ME now holds back the machine check input, and DE is still set.
    assert_eq!(take(&mut r), (Interrupt::Debug, 0x90, 0));
    r.core.cpu.msr = ALL_ON;
    assert_eq!(take(&mut r), (Interrupt::MachineCheck, 0x10, 0x200));
    assert_eq!(r.core.cpu.mcsrr[1], ALL_ON);
    assert_eq!(r.spr(572), mcsr::MCP | mcsr::NMI);
    r.set(572, u32::MAX);
    r.set(304, u32::MAX);
    r.core.cpu.msr = ALL_ON;
    // Critical keeps ME, DE and RI.
    assert_eq!(take(&mut r), (Interrupt::Critical, 0, 0x1202));
    assert_eq!(r.core.cpu.csrr[1], ALL_ON);
    r.core.set_critical(false);
    r.core.cpu.msr = ALL_ON;
    // External also keeps CE.
    assert_eq!(take(&mut r), (Interrupt::External, 0x40, 0x0002_1202));
}

#[test]
fn each_return_restores_its_own_save_registers() {
    let mut r = Rig::new(Z4);
    r.core.cpu.srr = [0x1000, msr::EE];
    r.core.cpu.csrr = [0x1100, msr::CE];
    r.core.cpu.dsrr = [0x1200, msr::DE];
    r.core.cpu.mcsrr = [0x1300, msr::ME];
    for (word, pc, m) in [
        (SE_RFI, 0x1000, msr::EE),
        (SE_RFCI, 0x1100, msr::CE),
        (SE_RFDI, 0x1200, msr::DE),
        (SE_RFMCI, 0x1300, msr::ME),
    ] {
        r.core.cpu.msr = 0;
        assert!(r.exec(word).retired);
        assert_eq!((r.core.cpu.pc, r.core.cpu.msr), (pc, m));
    }
}

#[test]
fn rfdi_is_illegal_without_the_debug_facility() {
    let mut r = Rig::new("e200z446n3");
    assert_eq!(r.fault(SE_RFDI).0, Interrupt::Program);
    r.set(1008, 0x100); // HID0[DAPUEN]
    assert!(r.exec(SE_RFDI).retired);
}

#[test]
fn reserved_msr_bits_stay_clear() {
    let mut r = Rig::new(Z4);
    r.core.cpu.set_gpr(3, u32::MAX);
    assert!(r.exec(MTMSR_R3).retired);
    // SPE WE CE EE PR FP ME FE0 DE FE1 IS DS PMM RI
    assert_eq!(r.core.cpu.msr, 0x0206_FB36);
}

/// Verifies ISA-017.
#[test]
fn load_bus_error_per_model() {
    const OUTSIDE: u32 = 0x2_0000;
    for (name, msr_in, kind, esr) in [
        // XTE with EE set, a machine check without.
        ("e200z0h", msr::EE | msr::ME, Interrupt::DataStorage, 0x21),
        ("e200z0h", msr::ME, Interrupt::MachineCheck, 0),
        // The z6 always reports XTE.
        ("e200z6_vle", msr::ME, Interrupt::DataStorage, 0x21),
        // An error report does not wait for ME.
        ("e200z446n3", 0, Interrupt::MachineCheck, 0),
        (Z4, 0, Interrupt::MachineCheck, 0),
    ] {
        let mut r = Rig::new(name);
        if r.core.profile().tlb_entries > 0 {
            r.page(1, OUTSIDE, OUTSIDE, 0x3F, 0x20);
        }
        r.core.cpu.set_gpr(4, OUTSIDE);
        r.core.cpu.msr = msr_in;
        assert_eq!(r.fault(LWZ), (kind, esr), "{name}");
        if name == Z4 {
            assert_eq!(r.core.cpu.mcsrr[0], START);
            // MAV, LD and BUS_DRERR.
            assert_eq!((r.spr(572), r.spr(573)), (0x0008_8008, OUTSIDE));
        }
    }
}

/// A read error outside the RAM, with MSR[ME] clear. Returns MCSR as the handler samples it.
fn load_error(r: &mut Rig, address: u32) -> u32 {
    r.core.cpu.set_gpr(4, address);
    r.core.cpu.msr = 0;
    assert_eq!(r.fault(LWZ).0, Interrupt::MachineCheck);
    assert!(r.exec(mfspr(572)).retired);
    r.core.cpu.gpr(5)
}

/// The three core families that log an address. Expected bits: e200z4RM Rev. 0, 2.4.7;
/// e200z759n3CRM Rev. 2, 2.4.7; MPC5744PRM Rev. 6, 15.8.3.
/// Verifies CPU-019, CPU-025.
#[test]
fn mcar_holds_the_first_address_until_software_clears_mav() {
    const FIRST: u32 = 0x2_0000;
    const SECOND: u32 = 0x3_0000;
    // MAV, LD and BUS_DRERR.
    const LOAD: u32 = 0x0008_8008;
    for name in ["e200z446n3", "e200z760n3", Z4] {
        let mut r = Rig::new(name);
        if r.core.profile().tlb_entries > 0 {
            r.page(1, FIRST, FIRST, 0x3F, 0x20);
            r.page(2, SECOND, SECOND, 0x3F, 0x20);
        }
        assert_eq!(load_error(&mut r, FIRST) & LOAD, LOAD, "{name}");
        assert_eq!(r.spr(573), FIRST, "{name}");
        // Nothing was cleared, so the second error does not change the address.
        let sampled = load_error(&mut r, SECOND);
        assert_eq!((sampled & LOAD, r.spr(573)), (LOAD, FIRST), "{name}");
        // The handler writes back what it sampled.
        assert!(r.exec(mtspr(572)).retired);
        assert_eq!(r.spr(572), 0, "{name}");
        assert_eq!(load_error(&mut r, SECOND) & LOAD, LOAD, "{name}");
        assert_eq!(r.spr(573), SECOND, "{name}");
    }
}

/// Every bit that is set takes a machine check with MSR[ME], except the status bits.
/// Expected behavior: e200z4RM Rev. 0, 5.4; MPC5744PRM Rev. 6, 15.8.3.
/// Verifies CPU-024.
#[test]
fn an_error_report_left_in_mcsr_takes_another_machine_check() {
    let mut r = Rig::new(Z4);
    r.put(IVPR + 0x10, &[NOP]);
    load_error(&mut r, 0x2_0000);
    // Only BUS_DRERR is cleared. LD remains.
    r.core.cpu.set_gpr(5, 0x0000_0008);
    assert!(r.exec(mtspr(572)).retired);
    assert_eq!(r.spr(572), 0x0008_8000);
    r.core.cpu.msr = msr::ME;
    assert_eq!(r.step().interrupt.unwrap().kind, Interrupt::MachineCheck);
    // MAV alone is a status bit.
    r.core.cpu.set_gpr(5, 0x0000_8000);
    assert!(r.exec(mtspr(572)).retired);
    assert_eq!(r.spr(572), 0x0008_0000);
    r.core.cpu.msr = msr::ME;
    assert!(r.exec(NOP).retired);
}

/// The older cores store what software writes, in the bits that their manual shows:
/// e200z0CORERM Rev. 0, 2.3.7; e200z1CORERM Rev. 0, 2.4.7; e200z3CORERM Rev. 2, 2.9.4.3;
/// e200z6RMAD Rev. 0, 2.7.2.3. The others clear every bit written as one.
/// Verifies CPU-019.
#[test]
fn a_write_of_mcsr_stores_or_clears_per_core() {
    for (name, value) in [
        ("e200z0", 0xB800_001C),
        ("e200z0h", 0xB810_001C),
        ("e200z1", 0xB800_001C),
        ("e200z3", 0xB800_001C),
        ("e200z335", 0xB810_001C),
        ("e200z6_vle", 0xB800_001C),
        ("e200z446n3", 0),
        ("e200z760n3", 0),
        (Z4, 0),
    ] {
        let mut r = Rig::new(name);
        r.core.cpu.set_gpr(5, u32::MAX);
        assert!(r.exec(mtspr(572)).retired, "{name}");
        assert_eq!(r.spr(572), value, "{name}");
        r.core.cpu.set_gpr(5, 0);
        assert!(r.exec(mtspr(572)).retired, "{name}");
        assert_eq!(r.spr(572), 0, "{name}");
    }
}

/// Verifies ISA-017.
#[test]
fn old_cores_checkstop_without_me() {
    let mut r = Rig::new("e200z0h");
    r.core.cpu.set_gpr(4, 0x2_0000);
    assert_eq!(r.exec(LWZ).state, RunState::Checkstop);
    let s = r.step();
    assert!(!s.retired && s.cycles == 0);
    r.core.reset(ResetKind::External);
    r.put(START, &[NOP]);
    assert!(r.step().retired);
}

#[test]
fn buffered_store_error_is_asynchronous() {
    let mut r = Rig::new(Z4);
    r.core.cpu.set_gpr(4, 0x2_0000);
    assert!(r.exec(STW).retired);
    r.put(START + 4, &[NOP]);
    // Held back until ME is set.
    assert!(r.step().retired);
    r.core.cpu.msr = msr::ME;
    let t = r.step().interrupt.unwrap();
    assert_eq!((t.kind, t.return_pc), (Interrupt::MachineCheck, START + 6));
    // MAV and BUS_WRERR.
    assert_eq!((r.spr(572), r.spr(573)), (0x0008_0004, 0x2_0000));
}

#[test]
fn unreachable_handler_is_a_machine_check() {
    let mut r = Rig::new(Z4);
    r.set(63, 0x10_0000);
    r.exec(SE_SC);
    let t = r.step().interrupt.unwrap();
    assert_eq!((t.kind, t.return_pc), (Interrupt::MachineCheck, 0x10_0080));
    // EXCP_ERR, MAV, IF and BUS_IRERR.
    assert_eq!(r.spr(572), 0x0809_0010);
}

#[test]
fn reservation_ends_with_the_store_and_with_an_interrupt() {
    let mut r = Rig::new(Z4);
    r.core.cpu.set_gpr(4, 0x2000);
    r.exec(STWCX);
    assert_eq!(r.core.cpu.cr >> 28, 0);
    r.exec(LWARX);
    assert_eq!(r.spr(1009), 0x80); // HID1[ATS]
    r.core.cpu.set_gpr(5, 0x1234);
    r.exec(STWCX);
    assert_eq!((r.core.cpu.cr >> 28, r.spr(1009)), (2, 0));
    r.exec(STWCX);
    assert_eq!(r.core.cpu.cr >> 28, 0);
    // Only HID0[ICR] makes an interrupt cancel the reservation.
    for (hid0, left) in [(0, 0x80), (0x2_0000, 0)] {
        r.set(1008, hid0);
        r.core.cpu.msr = 0;
        r.exec(LWARX);
        r.core.cpu.msr = msr::EE;
        r.core.set_external(true);
        assert!(r.step().interrupt.is_some());
        assert_eq!(r.spr(1009), left);
    }
}
