//! Verifies CPU-004, CPU-006, CPU-020, CPU-028, CPU-029, CPU-030, MODE-007, MODE-008, IMPL-011,
//! SNAP-001, SNAP-007, SNAP-010: whole programs on the standalone core.
mod common;
use common::*;
use e200_core::{Autovector, Core, FlatRam, TimingMode};

/// Counts r3 up forever, with an entry to a handler that counts r6 on the way.
///   0x100  e_addi r3,r3,1 ; se_sc ; se_b 0x100
///   0x4080 e_addi r6,r6,1 ; se_rfi
fn counting() -> Rig {
    let mut r = Rig::new(Z4);
    r.put(START, &[ADDI_R3_1, SE_SC, 0xE8FD]);
    r.put(IVPR + 0x80, &[0x18C6_8001, SE_RFI]);
    r
}

#[test]
fn bounded_run_retires_the_requested_count() {
    let mut r = counting();
    // One loop is addi, sc, addi, rfi, b.
    let (n, _) = r
        .core
        .run_instructions(&mut r.ram, &mut Autovector, 5 * 100 + 1);
    assert_eq!((n, r.core.retired()), (501, 501));
    assert_eq!((r.core.cpu.gpr(3), r.core.cpu.gpr(6)), (101, 100));
    assert_eq!(r.core.cpu.pc, START + 4);
}

/// Verifies SNAP-002.
#[test]
fn snapshot_resumes_identically() {
    let mut r = counting();
    r.core.run_instructions(&mut r.ram, &mut Autovector, 37);
    let image = postcard::to_stdvec(&(&r.core, &r.ram)).unwrap();
    let (core, ram): (Core, FlatRam) = postcard::from_bytes(&image).unwrap();
    assert_eq!((&core, &ram), (&r.core, &r.ram));
    let mut copy = Rig { core, ram };
    for x in [&mut r, &mut copy] {
        x.core.run_instructions(&mut x.ram, &mut Autovector, 1000);
    }
    assert_eq!((copy.core, copy.ram), (r.core, r.ram));
}

#[test]
fn decoded_instructions_follow_memory() {
    let mut warm = counting();
    let mut cold = counting();
    for i in 0..200 {
        for (r, clear) in [(&mut warm, false), (&mut cold, true)] {
            if i == 100 {
                // Any master can replace code: e_addi r3,r3,2.
                r.put(START, &[0x1863_8002]);
            }
            if clear {
                r.core.clear_decoded();
            }
            r.step();
        }
        assert_eq!(warm.core, cold.core);
    }
    // 20 loops add one, then 20 loops add two.
    assert_eq!(warm.core.cpu.gpr(3), 60);
}

#[test]
fn program_can_modify_itself() {
    let mut r = Rig::new(Z4);
    // The store replaces the instruction after it, which has already run once.
    r.put(START, &[STW, ADDI_R3_1]);
    r.at(START + 4);
    assert_eq!(r.core.cpu.gpr(3), 1);
    r.core.cpu.set_gpr(4, START + 4);
    r.core.cpu.set_gpr(5, 0x1863_8010); // e_addi r3,r3,16
    r.at(START);
    r.step();
    assert_eq!(r.core.cpu.gpr(3), 17);
}

/// Verifies MEM-016, MODE-006.
#[test]
fn timed_mode_adds_latency_and_wait_states() {
    // MPC5744PRM 15.4: a load takes 2 cycles, an add 1, a taken branch at most 3.
    for (word, timed) in [(LWZ, 2), (ADDI_R3_1, 1), (0xE800, 3)] {
        for (mode, cycles) in [
            (TimingMode::Functional, 1),
            (TimingMode::InstructionTimed, timed),
        ] {
            let mut r = Rig::timed(Z4, mode);
            r.core.cpu.set_gpr(4, 0x2000);
            assert_eq!(r.exec(word).cycles, cycles, "{word:X} {mode:?}");
        }
    }
    let mut r = Rig::timed(Z4, TimingMode::InstructionTimed);
    r.ram.wait_states = 3;
    r.core.cpu.set_gpr(4, 0x2000);
    // One fetch and one load, each with three wait states.
    assert_eq!(r.exec(LWZ).cycles, 2 + 3 + 3);
    r.put(START, &[NOP, NOP]);
    r.core.cpu.pc = START;
    // Both halfwords come from the word that is already fetched.
    assert_eq!((r.step().cycles, r.step().cycles), (1, 1));
}

/// Verifies QUAL-002: no register or memory content makes the emulator panic.
#[test]
fn random_programs_do_not_panic() {
    let mut seed = 0x1234_5678_9ABC_DEF1_u64;
    let mut random = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as u32
    };
    for p in e200_isa::PROFILES {
        for _ in 0..20 {
            let mut r = Rig::timed(p.name, TimingMode::InstructionTimed);
            let image: Vec<u8> = (0..0x1000).flat_map(|_| random().to_be_bytes()).collect();
            r.ram.load(0, &image).unwrap();
            for n in 0..1024 {
                r.core.debug_write_spr(n, random());
            }
            for n in 0..32 {
                r.core.cpu.set_gpr(n, random() & 0x3FFF);
            }
            for _ in 0..500 {
                r.core.cpu.pc = random() & 0x3FFE;
                r.core.step(&mut r.ram);
                r.core.idle(u64::from(random()));
                if random() % 16 == 0 {
                    r.core.nmi();
                    r.core.machine_check();
                    r.core.set_external(random() & 1 != 0);
                }
                if r.core.state() != e200_core::RunState::Running {
                    r.core.reset(e200_core::ResetKind::External);
                }
            }
        }
    }
}
