//! INTC against MPC5744P RM Rev. 6 chapter 21 and MPC5748G RM chapter 23.
mod system_support;
use e200_memory::Width;
use sim_peripherals::system::{Intc, IntcConfig};
use system_support::Bench;

const CPR: u32 = 0x10;
const IACKR: u32 = 0x20;
const EOIR: u32 = 0x30;
const SSCIR: u32 = 0x40;
const PSR: u32 = 0x60;

fn p() -> Bench<Intc> {
    Bench::new(Intc::new(IntcConfig::MPC5744P))
}
fn src(b: &mut Bench<Intc>, v: u16, on: bool) {
    assert!(b.call(|d, c| d.set_source(v, on, c)));
}
fn vector(iackr: u32) -> u32 {
    iackr >> 2 & 0x3FF
}

/// Verifies MCU-008, MCU-033.
#[test]
fn reset_values_and_access_rules() {
    let mut b = p();
    assert_eq!(b.r(0), 0);
    assert_eq!(b.r(CPR), 0x1F);
    assert_eq!(b.r16(PSR), 0x8000);
    assert_eq!(b.r16(0x85E), 0x8000);
    assert!(b.denied(0x860, Width::Half));
    assert!(b.denied(0x14, Width::Word));
    b.w(CPR, 0xFFFF_FFFF);
    assert_eq!(b.r(CPR), 0x1F);
    b.w16(PSR + 2 * 100, 0xFFFF);
    assert_eq!(b.r16(PSR + 200), 0x811F);
    b.w16(PSR, 0xFFFF);
    assert_eq!(b.r16(PSR), 0x801F, "software flags have no SWT bit");
    assert!(b.write_unsupported(0x1000, 1));

    let mut g = Bench::new(Intc::new(IntcConfig::MPC5748G));
    for core in 0..3 {
        assert_eq!(g.r(CPR + 4 * core), 0xF);
    }
    g.w(0, u32::MAX);
    assert_eq!(g.r(0), 0x111);
    g.w16(PSR + 2 * 24, 0xFFFF);
    assert_eq!(g.r16(PSR + 48), 0xE10F);
    assert!(g.write_unsupported(4, 1));
    assert!(g.denied(0x1000, Width::Word));
}

/// Verifies MCU-012.
#[test]
fn software_vector_mode_nests_by_priority() {
    let mut b = p();
    b.w(IACKR, 0x0100_0000);
    b.w16(PSR + 2 * 100, 0x8001);
    b.w16(PSR + 2 * 200, 0x8003);
    b.w16(PSR + 2 * 150, 0x8003);
    src(&mut b, 100, true);
    assert!(!b.irq(0), "CPR masks everything at reset");
    b.w(CPR, 0);
    assert!(b.irq(0));
    assert_eq!(b.r(IACKR), 0x0100_0000 | 100 << 2);
    assert_eq!(b.r(CPR), 1);
    assert!(!b.irq(0));
    // Equal priorities: the lowest vector wins regardless of the order of arrival.
    b.w(CPR, 3);
    src(&mut b, 200, true);
    src(&mut b, 150, true);
    assert!(!b.irq(0));
    b.w(CPR, 1);
    assert_eq!(vector(b.r(IACKR)), 150);
    assert_eq!(b.r(CPR), 3);
    src(&mut b, 150, false);
    b.w(EOIR, 0);
    assert_eq!(b.r(CPR), 1);
    assert_eq!(vector(b.r(IACKR)), 200);
    src(&mut b, 200, false);
    b.w(EOIR, 0);
    src(&mut b, 100, false);
    b.w(EOIR, 0);
    assert_eq!(b.r(CPR), 0);
    assert!(!b.irq(0));
}

/// Verifies MCU-012.
#[test]
fn higher_priority_supersedes_only_in_software_mode() {
    for hardware in [false, true] {
        let mut b = p();
        b.w(0, hardware.into());
        b.w(CPR, 0);
        b.w16(PSR + 2 * 40, 0x8002);
        b.w16(PSR + 2 * 41, 0x8005);
        src(&mut b, 40, true);
        src(&mut b, 41, true);
        if hardware {
            assert_eq!(vector(b.r(IACKR)), 40);
            assert_eq!(b.r(CPR), 0, "IACKR reads have no side effect");
            assert_eq!(b.call(|d, c| d.acknowledge(0, c)), Some(40));
            assert_eq!(b.r(CPR), 2);
            assert_eq!(b.call(|d, c| d.acknowledge(0, c)), Some(41));
        } else {
            assert_eq!(b.call(|d, c| d.acknowledge(0, c)), None);
            assert_eq!(vector(b.r(IACKR)), 41);
            assert_eq!(b.r(CPR), 5);
        }
    }
}

/// Verifies MCU-012.
#[test]
fn negated_request_is_still_delivered() {
    // RM 21.6.1: there is no spurious vector.
    let mut b = p();
    b.w(CPR, 0);
    b.w16(PSR + 2 * 40, 0x8002);
    src(&mut b, 40, true);
    src(&mut b, 40, false);
    assert!(b.irq(0));
    assert_eq!(vector(b.r(IACKR)), 40);
    assert_eq!(b.r(CPR), 2);
    b.w(EOIR, 0);
    src(&mut b, 40, true);
    src(&mut b, 40, false);
    b.w(CPR, 0);
    assert!(!b.irq(0), "a CPR write evaluates the request again");
}

/// Verifies MCU-012.
#[test]
fn software_flags_and_swt() {
    let mut b = p();
    b.w(CPR, 0);
    b.w16(PSR + 2 * 3, 0x8004);
    b.w8(SSCIR + 3, 2);
    assert_eq!(b.r8(SSCIR + 3), 1);
    assert_eq!(vector(b.r(IACKR)), 3);
    assert_eq!(
        b.r8(SSCIR + 3),
        1,
        "the acknowledge does not clear the flag"
    );
    b.w8(SSCIR + 3, 1);
    assert_eq!(b.r8(SSCIR + 3), 0);
    b.w8(SSCIR + 3, 3);
    assert_eq!(b.r8(SSCIR + 3), 1, "SET wins over CLR");
    b.w8(SSCIR + 3, 1);
    b.w(EOIR, 0);
    assert!(!b.irq(0));

    b.w16(PSR + 2 * 300, 0x8106);
    assert_eq!(b.r16(PSR + 600), 0x8106);
    assert_eq!(vector(b.r(IACKR)), 300);
    assert_eq!(b.r16(PSR + 600), 0x8006, "the acknowledge clears SWT");
}

/// Verifies MCU-012.
#[test]
fn lifo_overflow_drops_the_oldest_and_underflow_pops_zero() {
    // Push priorities by hand as in RM 21.7.10. The LIFO holds 30 entries.
    let mut b = p();
    for pri in 0..31 {
        b.w(CPR, pri);
        b.r(IACKR);
    }
    for pri in (1..31).rev() {
        b.w(EOIR, 0);
        assert_eq!(b.r(CPR), pri);
    }
    b.w(EOIR, 0);
    assert_eq!(b.r(CPR), 0);
}

/// Verifies MCU-012.
#[test]
fn sources_are_steered_to_each_core() {
    let mut b = Bench::new(Intc::new(IntcConfig::MPC5748G));
    for core in 0..3 {
        b.w(CPR + 4 * core, 0);
    }
    b.w16(PSR + 2 * 500, 0x6007);
    src(&mut b, 500, true);
    assert_eq!([b.irq(0), b.irq(1), b.irq(2)], [false, true, true]);
    assert_eq!(vector(b.r(IACKR + 4)), 500);
    assert_eq!([b.irq(1), b.irq(2)], [false, true]);
    assert_eq!(b.r(CPR + 4), 7);
    assert_eq!(b.r(CPR + 8), 0);
    assert!(!b.dut.irq(7));
    assert!(!b.call(|d, c| d.set_source(1024, true, c)));
}

#[test]
fn state_survives_a_reload_inside_an_isr() {
    let mut b = p();
    b.w(CPR, 0);
    b.w16(PSR + 2 * 40, 0x8002);
    b.w16(PSR + 2 * 41, 0x8003);
    src(&mut b, 40, true);
    b.r(IACKR);
    src(&mut b, 41, true);
    b.reload(Intc::new(IntcConfig::MPC5744P));
    assert!(b.dut.irq(0));
    assert_eq!(vector(b.r(IACKR)), 41);
    b.w(EOIR, 0);
    b.w(EOIR, 0);
    assert_eq!(b.r(CPR), 0);
    let mut other = Intc::new(IntcConfig::MPC5748G);
    assert!(
        sim_peripherals::Peripheral::load(&mut other, &sim_peripherals::Peripheral::save(&b.dut))
            .is_err()
    );
}
