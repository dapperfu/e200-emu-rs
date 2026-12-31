//! Verifies CPU-001, CPU-003, CPU-005, CPU-018, CPU-019, CPU-026, MODE-009, MEM-004, MEM-005,
//! TIME-015: registers, timers, protection and debug events, from the register descriptions of
//! the manuals.
mod common;
use common::*;
use e200_core::{
    Core, CoreConfig, CoreError, Fidelity, Interrupt, ResetRequest, RunState, StopReason,
    TimingMode, Watchpoint, spr,
};
use e200_isa::{CoreProfile, PROFILES, msr};

#[test]
fn every_profile_builds_and_resets() {
    for p in PROFILES {
        let core = Core::new(p, CoreConfig::default()).unwrap();
        assert_eq!((core.cpu.pc, core.cpu.msr), (0, 0));
        // DBSR[MRR] reports the reset.
        assert_eq!(core.debug_read_spr(304), Some(0x1000_0000), "{}", p.name);
        for (n, name) in [(8, "LR"), (26, "SRR0"), (1023, "SVR")] {
            assert_eq!(spr::find(p, core.model(), n).unwrap().name, name);
        }
    }
}

#[test]
fn cycle_accurate_mode_is_refused() {
    let config = CoreConfig {
        timing: TimingMode::CycleAccurate,
        ..Default::default()
    };
    assert_eq!(
        Core::new(CoreProfile::by_name(Z4).unwrap(), config).unwrap_err(),
        CoreError::TimingUnavailable(TimingMode::CycleAccurate)
    );
    assert_eq!(
        TimingMode::InstructionTimed.fidelity(),
        Fidelity::Unqualified
    );
}

#[test]
fn spr_faults_follow_number_and_privilege() {
    let mut r = Rig::new(Z4);
    let (pil, ppr) = (0x0800_0020, 0x0400_0020);
    // 700 = 0x2BC has bit 0x10 set, 712 = 0x2C8 has not. Neither exists.
    for (word, user, esr) in [
        (mfspr(700), 0, pil),
        (mfspr(700), msr::PR, ppr),
        (mfspr(712), msr::PR, pil),
        (mfspr(1008), msr::PR, ppr),
        // PVR is read-only.
        (mtspr(287), 0, pil),
        // No decrementer and no IVORs on this core.
        (mfspr(22), 0, pil),
        (mfspr(400), 0, pil),
    ] {
        r.core.cpu.msr = user;
        assert_eq!(r.fault(word), (Interrupt::Program, esr), "{word:X}");
    }
    // USPRG0 is a user register.
    r.core.cpu.msr = msr::PR;
    r.core.cpu.set_gpr(5, 77);
    assert!(r.exec(mtspr(256)).retired);
    assert_eq!(r.spr(256), 77);
}

/// Verifies ARCH-009, SAFE-003.
#[test]
fn unknown_values_and_functions_stop_instead_of_guessing() {
    let mut r = Rig::new(Z4);
    // No manual gives a PVR for this core.
    let s = r.exec(mfspr(287));
    assert!(unsupported(&s));
    let stop = s.stop.unwrap();
    assert_eq!((stop.pc, stop.core), (START, Z4));
    // DBCR3 is not modeled.
    r.core.cpu.set_gpr(5, 0);
    assert!(r.exec(mtspr(561)).retired);
    r.core.cpu.set_gpr(5, 1);
    assert!(unsupported(&r.exec(mtspr(561))));
}

#[test]
fn cache_control_completes_at_once() {
    let mut r = Rig::new(Z4);
    r.core.cpu.set_gpr(5, 3); // invalidate and enable
    for n in [1010, 1011] {
        assert!(r.exec(mtspr(n)).retired);
        assert_eq!(r.spr(n as u16), 1);
    }
    let r = Rig::new("e200z6_vle");
    assert_eq!((r.spr(515), r.spr(287)), (0x6858_3820, 0x8112_0000));
}

#[test]
fn decrementer_counts_reloads_and_interrupts() {
    let mut r = Rig::new("e200z446n3");
    r.set(1008, 0x4000); // HID0[TBEN]
    r.set(54, 5);
    r.set(22, 3);
    r.set(340, 0x0440_0000); // DIE and ARE
    r.core.cpu.msr = msr::EE;
    assert_eq!(r.core.ticks_to_timer_event(), Some(3));
    r.core.idle(2);
    assert_eq!((r.spr(22), r.spr(336)), (1, 0));
    r.core.idle(1);
    assert_eq!((r.spr(22), r.spr(336)), (5, 0x0800_0000));
    let t = r.step().interrupt.unwrap();
    assert_eq!((t.kind, t.vector), (Interrupt::Decrementer, 0x40A0));
    // The entry took one cycle.
    assert_eq!((r.spr(22), r.spr(268)), (4, 4));
    // TSR is write one to clear.
    r.set(336, 0x0800_0000);
    assert_eq!(r.spr(336), 0);
    // Without auto-reload it stops at zero and does not repeat.
    r.set(340, 0);
    r.core.idle(100);
    assert_eq!((r.spr(22), r.spr(336)), (0, 0x0800_0000));
    r.set(336, u32::MAX);
    r.core.idle(100);
    assert_eq!(r.spr(336), 0);
}

#[test]
fn interval_timer_follows_the_selected_bit() {
    let mut r = Rig::new("e200z446n3");
    r.set(1008, 0x4000);
    // FP = 3 and FPEXT = 15 select bit 63, the least significant: a period of two ticks.
    r.set(340, 0x0380_0000 | 0xF << 13);
    r.core.idle(1);
    assert_eq!(r.spr(336), 0x0400_0000);
    r.set(336, u32::MAX);
    r.core.idle(1);
    assert_eq!(r.spr(336), 0);
    assert_eq!(r.core.ticks_to_timer_event(), Some(1));
    // FP = 2 selects bit 62, which is set at 2 and next rises at 6.
    r.set(340, 0x0280_0000 | 0xF << 13);
    assert_eq!(r.core.ticks_to_timer_event(), Some(4));
    r.core.idle(3);
    assert_eq!(r.spr(336), 0);
    r.core.idle(1);
    assert_eq!(r.spr(336), 0x0400_0000);
}

#[test]
fn watchdog_sequence_ends_in_a_reset_request() {
    let mut r = Rig::new("e200z446n3");
    r.set(1008, 0x4000);
    // WP = 3 and WPEXT = 15: bit 63. WRC = 2, WIE.
    r.set(340, 0xE800_0000 | 0xF << 17);
    r.set(340, 0xC800_0000 | 0xF << 17);
    assert_eq!(r.spr(340) >> 28 & 3, 2, "WRC is write once");
    r.core.idle(1);
    assert_eq!(r.spr(336), 0x8000_0000); // ENW
    r.core.idle(2);
    assert_eq!(r.spr(336), 0xC000_0000); // WIS
    r.core.cpu.msr = msr::CE;
    r.core.idle(1);
    let s = r.step();
    assert_eq!(s.interrupt.unwrap().kind, Interrupt::Watchdog);
    assert_eq!(s.reset, Some(ResetRequest::Watchdog(2)));
    assert_eq!(r.spr(336), 0xE000_0000); // WRS = WRC
}

#[test]
fn time_base_needs_its_enable_and_clock_selection() {
    let mut r = Rig::new("e200z446n3");
    r.core.idle(10);
    assert_eq!(r.spr(268), 0);
    r.set(1008, 0x6000); // TBEN and SEL_TBCLK
    r.core.idle(10);
    r.core.tick_timebase(3);
    assert_eq!(r.spr(268), 3);
}

#[test]
fn wait_and_low_power_end_with_an_interrupt() {
    let mut r = Rig::new(Z4);
    r.core.cpu.msr = msr::EE;
    let s = r.exec(WAIT);
    assert_eq!((s.retired, s.state), (true, RunState::Waiting));
    let s = r.step();
    assert_eq!((s.retired, s.cycles), (false, 0));
    r.core.set_external(true);
    assert_eq!(r.step().interrupt.unwrap().return_pc, START + 4);
    assert_eq!(r.core.state(), RunState::Running);

    let mut r = Rig::new("e200z446n3");
    r.set(1008, 0x0080_0000); // DOZE
    r.core.cpu.set_gpr(3, msr::WE | msr::EE);
    assert_eq!(r.exec(MTMSR_R3).state, RunState::LowPower);
    r.core.set_external(true);
    assert!(r.step().interrupt.is_some());
    assert_eq!((r.core.state(), r.core.cpu.msr), (RunState::Running, 0));
}

#[test]
fn tlb_miss_loads_the_assist_registers() {
    let mut r = Rig::new("e200z446n3");
    r.set(628, 1 << 28 | 0x300 | 0x20); // MAS4 defaults: TLB1, 64 KB, VLE
    r.core.cpu.set_gpr(4, 0x5_1234);
    r.core.cpu.msr = msr::DS;
    assert_eq!(r.fault(STW), (Interrupt::DataTlb, 0x0080_0020));
    assert_eq!((r.spr(61), r.core.cpu.pc), (0x5_1234, 0x40D0));
    // V, TS and the default size, then the page number with the default attributes.
    assert_eq!((r.spr(625), r.spr(626)), (0x8000_1300, 0x5_1020));
    // A hit without permission: SR and SX only.
    r.page(1, 0x5_0000, 0x5_0000, 0x11, 0x20);
    assert_eq!(r.fault(STW), (Interrupt::DataStorage, 0x0080_0020));
    r.core.cpu.msr = msr::PR;
    assert_eq!(r.fault(LWZ), (Interrupt::DataStorage, 0x20));
}

#[test]
fn fetch_faults_name_the_missing_half() {
    let mut r = Rig::new("e200z446n3");
    // A 32-bit instruction whose second half is on the next, unmapped page.
    r.put(0xFFFE, &[0x1863]);
    let t = r.at(0xFFFE).interrupt.unwrap();
    assert_eq!((t.kind, t.return_pc), (Interrupt::InsnTlb, 0xFFFE));
    // ESR[MIF], and MAS2 holds the page that is missing.
    assert_eq!((r.spr(62), r.spr(626) & 0xFFFF_FC00), (2, 0x1_0000));
    // The next page is not VLE: byte ordering.
    r.page(1, 0x1_0000, 0x1_0000, 0x3F, 0);
    assert_eq!(r.at(0xFFFE).interrupt.unwrap().kind, Interrupt::InsnStorage);
    assert_eq!(r.spr(62), 0x0002_0020);
    // A halfword address on a page that is not VLE.
    r.exec(NOP);
    assert_eq!(
        r.at(0x1_0002).interrupt.unwrap().kind,
        Interrupt::InsnStorage
    );
    assert_eq!(r.spr(62), 2);
}

#[test]
fn page_attributes_select_byte_order_and_encoding() {
    let mut r = Rig::new("e200z446n3");
    r.put(0x2000, &[0x1122_3344]);
    r.page(1, 0x2_0000, 0, 0x3F, 0x21);
    r.core.cpu.set_gpr(4, 0x2_2000);
    r.exec(LWZ);
    assert_eq!(r.core.cpu.gpr(5), 0x4433_2211);
    // addi r3,r3,1 in its Book E form.
    r.page(2, 0x3_0000, 0, 0x3F, 0);
    r.put(0x1000, &[0x3863_0001]);
    assert!(r.at(0x3_1000).retired);
    assert_eq!((r.core.cpu.gpr(3), r.core.cpu.pc), (1, 0x3_1004));
}

/// Verifies MEM-006.
#[test]
fn mpu_denies_what_no_entry_permits() {
    let mut r = Rig::new(Z4);
    // Instruction entry 0: supervisor, everywhere. Data entry 0: supervisor read, 0x2000-0x2FFF.
    r.mas([0xA100_0100, 0, 0xFFFF, 0]);
    assert!(r.exec(MPUWE).retired);
    r.mas([0xA000_0100, 0, 0x2FFF, 0x2000]);
    assert!(r.exec(MPUWE).retired);
    r.set(1014, 1);
    r.core.cpu.set_gpr(4, 0x2000);
    assert!(r.exec(LWZ).retired);
    assert_eq!(r.fault(STW), (Interrupt::DataStorage, 0x0080_0020));
    r.core.cpu.set_gpr(4, 0x3000);
    assert_eq!(r.fault(LWZ), (Interrupt::DataStorage, 0x20));
    assert_eq!(r.spr(61), 0x3000);
    r.exec(NOP);
    r.core.cpu.msr = msr::PR;
    assert_eq!(r.fault(NOP).0, Interrupt::InsnStorage);
}

#[test]
fn debug_events_save_the_documented_address() {
    let mut r = Rig::new(Z4);
    let arm = |r: &mut Rig, event: u32| {
        r.set(304, u32::MAX);
        r.set(308, 0x4000_0000 | event);
        r.core.cpu.msr = msr::DE;
    };
    // IAC1 on the second instruction: taken before it runs.
    r.put(START, &[NOP, NOP, NOP]);
    r.set(312, START + 2);
    arm(&mut r, 0x0080_0000);
    assert!(r.at(START).retired);
    let t = r.step().interrupt.unwrap();
    assert_eq!((t.kind, t.return_pc), (Interrupt::Debug, START + 2));
    assert_eq!(r.spr(304), 0x0080_0000);
    assert_eq!(r.core.cpu.dsrr, [START + 2, msr::DE]);
    // ICMP: after the instruction.
    arm(&mut r, 0x0800_0000);
    assert!(r.at(START).retired);
    assert_eq!(r.step().interrupt.unwrap().return_pc, START + 2);
    // DAC1 on a store: the store completes first.
    r.set(316, 0x2000);
    r.core.cpu.set_gpr(4, 0x2000);
    r.core.cpu.set_gpr(5, 9);
    arm(&mut r, 0x0004_0000);
    assert!(r.exec(STW).retired);
    assert_eq!(r.step().interrupt.unwrap().return_pc, START + 4);
    assert_eq!(r.core.debug_read_byte(&r.ram, 0x2003), Some(9));
    assert_eq!(r.spr(304), 0x0004_0000); // DACW
    // BRT: before the branch has any effect.
    r.core.cpu.lr = 0x3000;
    arm(&mut r, 0x0400_0000);
    let t = r.exec(SE_BLR).interrupt.unwrap();
    assert_eq!((t.kind, t.return_pc), (Interrupt::Debug, START));
}

#[test]
fn debug_event_with_de_clear_is_recorded_as_imprecise() {
    let mut r = Rig::new(Z4);
    r.set(304, u32::MAX);
    r.set(312, START);
    r.set(308, 0x4080_0000);
    assert!(r.exec(NOP).retired);
    assert_eq!(r.spr(304), 0x8080_0000); // IDE and IAC
    r.core.cpu.msr = msr::DE;
    assert_eq!(r.step().interrupt.unwrap().kind, Interrupt::Debug);
}

/// Verifies INT-008, QUAL-018.
#[test]
fn debugger_stops_do_not_change_the_run() {
    let mut plain = Rig::new(Z4);
    let mut hooked = Rig::new(Z4);
    for r in [&mut plain, &mut hooked] {
        r.put(START, &[ADDI_R3_1, STW, NOP]);
        r.core.cpu.set_gpr(4, 0x2000);
    }
    hooked.core.debugger.breakpoints.push(START + 4);
    hooked.core.debugger.watchpoints.push(Watchpoint {
        addr: 0x2002,
        len: 1,
        load: false,
        store: true,
    });
    let mut reasons = vec![];
    while hooked.core.retired() < 3 {
        reasons.extend(hooked.step().stop.map(|s| s.reason));
    }
    while plain.core.retired() < 3 {
        plain.step();
    }
    assert_eq!(
        reasons,
        [
            StopReason::Breakpoint,
            StopReason::Watchpoint { ea: 0x2000 }
        ]
    );
    hooked.core.debugger = Default::default();
    assert_eq!(plain.core, hooked.core);
}
