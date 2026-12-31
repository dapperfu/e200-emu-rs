//! LINFlexD tests. Bit times follow from LIN_CLK / (16 * LDIV). Field positions come from the
//! MPC5744P Reference Manual Rev. 6, chapter 52.

mod comms_support;
use comms_support::*;
use e200_memory::{BusErrorKind, Width};
use sim_nets::Logic;
use sim_peripherals::comms::linflexd::*;
use sim_peripherals::{Peripheral, Port};

const LINCR1: u32 = 0x00;
const LINIER: u32 = 0x04;
const LINSR: u32 = 0x08;
const LINESR: u32 = 0x0C;
const UARTCR: u32 = 0x10;
const UARTSR: u32 = 0x14;
const LINTCSR: u32 = 0x18;
const LINOCR: u32 = 0x1C;
const LINFBRR: u32 = 0x24;
const LINIBRR: u32 = 0x28;
const LINCFR: u32 = 0x2C;
const LINCR2: u32 = 0x30;
const BIDR: u32 = 0x34;
const BDRL: u32 = 0x38;
const BDRM: u32 = 0x3C;
const GCR: u32 = 0x8C;
const PTO: u32 = 0x90;

/// 80 MHz / (16 * 50) = 100 kbit/s: 10 us per bit.
const BIT: u64 = 10 * US;

fn port(rig: &mut Rig) -> usize {
    let i = rig.add(Box::new(Linflexd::new(LinflexConfig::mpc5744p())));
    rig.clock(i, CLOCK_LIN, 80_000_000);
    i
}

fn uart(rig: &mut Rig, uartcr: u32, gcr: u32) -> usize {
    let i = port(rig);
    rig.wr(i, LINCR1, 0x81);
    assert_eq!(rig.rd(i, LINSR) & 0xF000, 0x1000);
    rig.wr(i, UARTCR, 1);
    rig.wr(i, UARTCR, uartcr);
    rig.wr(i, LINIBRR, 50);
    rig.wr(i, GCR, gcr);
    rig.wr(i, LINCR1, 0x80);
    i
}

/// Bits of the TX pin, sampled in the middle of each bit from `t0`.
fn sampled(rig: &Rig, i: usize, t0: u64, bits: u64) -> String {
    let edges = rig.edges(i, PORT_TX);
    (0..bits)
        .map(|k| {
            let t = t0 + k * BIT + BIT / 2;
            let level = edges.iter().rev().find(|e| e.0 <= t).unwrap().1;
            if level { '1' } else { '0' }
        })
        .collect()
}

/// Verifies MCU-008.
#[test]
fn reset_values() {
    let m = Linflexd::new(LinflexConfig::mpc5744p());
    for (offset, value) in [
        (LINCR1, 0x82),
        (LINIER, 0),
        (LINSR, 0x40),
        (LINESR, 0),
        (UARTCR, 0),
        (UARTSR, 0x40),
        (LINTCSR, 0x200),
        (LINOCR, 0xFFFF),
        (0x20, 0x0E2C),
        (LINFBRR, 0),
        (LINCR2, 0x6000),
        (PTO, 0xFFF),
        (0x94, 0),
    ] {
        assert_eq!(m.peek(offset, Width::Word), Some(value), "{offset:#x}");
    }
    // A master-only instance has the short register map.
    let m = Linflexd::new(LinflexConfig::mpc5748g(2));
    assert_eq!(m.peek(LINCR1, Width::Word), Some(0x92));
    assert_eq!(m.peek(0x50, Width::Word), Some(0xFFF));
    assert_eq!(m.peek(0x40, Width::Word), None);
}

/// Verifies MCU-025.
#[test]
fn uart_waveform_edge_by_edge() {
    let mut rig = Rig::default();
    let i = uart(&mut rig, 0x33, 0);
    rig.run(3 * US);
    let t0 = rig.now.as_ps();
    let before = rig.edges(i, PORT_TX).len();
    rig.wr_w(i, BDRL + 3, Width::Byte, 0x4B);
    // 0x4B, least significant bit first: 1 1 0 1 0 0 1 0.
    rig.run(10 * BIT - 1);
    assert_eq!(rig.rd(i, UARTSR) & 2, 0);
    rig.run(1);
    assert_eq!(rig.rd(i, UARTSR) & 2, 2, "DTF at the end of the stop bit");
    let got: Vec<_> = rig.edges(i, PORT_TX)[before..]
        .iter()
        .map(|e| ((e.0 - t0) as f64 / BIT as f64, e.1))
        .collect();
    let want = [
        (0.0, false),
        (1.0, true),
        (3.0, false),
        (4.0, true),
        (5.0, false),
        (7.0, true),
        (8.0, false),
        (9.0, true),
    ];
    assert_eq!(got, want);
}

/// The example firmware's 19200 baud at 80 MHz: 16 * 260 + 6 = 4166 clocks of 12.5 ns.
/// Verifies MCU-025.
#[test]
fn fractional_baud_rate() {
    let mut rig = Rig::default();
    let i = port(&mut rig);
    rig.wr(i, LINCR1, 0x81);
    rig.wr(i, UARTCR, 1);
    rig.wr(i, UARTCR, 0x33);
    rig.wr(i, LINFBRR, 6);
    rig.wr(i, LINIBRR, 260);
    rig.wr(i, LINCR1, 0x80);
    let before = rig.edges(i, PORT_TX).len();
    rig.wr(i, BDRL, 0x55);
    rig.run(MS);
    let edges = &rig.edges(i, PORT_TX)[before..];
    assert_eq!(edges.len(), 10);
    for (k, e) in edges.iter().enumerate() {
        assert_eq!(e.0, k as u64 * 52_075_000);
    }
}

/// Verifies MCU-025.
#[test]
fn uart_formats() {
    for (uartcr, gcr, data, want) in [
        // 7 data bits and even parity: 0x43 has three ones.
        (0x31, 0, 0x43, "0110000111"),
        // 8 data bits, odd parity.
        (0x3F, 0, 0x43, "01100001001"),
        // 8 data bits, parity forced to one, two stop bits.
        (0x7F, 2, 0x00, "000000000111"),
        // MSB first, inverted.
        (0x33, 0x28, 0x43, "0101111001"),
        // 16 bits.
        (0x20B3, 0, 0x8001, "010000000000000011"),
    ] {
        let mut rig = Rig::default();
        let i = uart(&mut rig, uartcr, gcr);
        let t0 = rig.now.as_ps();
        rig.wr(i, BDRL, data);
        rig.run(30 * BIT);
        assert_eq!(sampled(&rig, i, t0, want.len() as u64), want, "{uartcr:#x}");
        // Two connected ports understand each other in every format.
        let mut rig = Rig::default();
        let a = uart(&mut rig, uartcr, gcr);
        let b = uart(&mut rig, uartcr | (gcr & 2) << 16, gcr | gcr >> 1 & 0x14);
        rig.link(a, PORT_TX, b, PORT_RX);
        rig.wr(a, BDRL, data);
        rig.run(30 * BIT);
        assert_eq!(rig.rd(b, UARTSR), 0x244, "{uartcr:#x}");
        assert_eq!(rig.rd(b, BDRM), data);
    }
}

/// Verifies MCU-025.
#[test]
fn uart_receive_flags() {
    let mut rig = Rig::default();
    let a = uart(&mut rig, 0x33, 0);
    let b = uart(&mut rig, 0x33, 0);
    rig.link(a, PORT_TX, b, PORT_RX);
    rig.wr(b, LINIER, 0x84);
    rig.wr(a, BDRL, 0xA5);
    // DRF rises at sample 10 of the stop bit: between 9.5 and 9.75 bits.
    rig.run(9 * BIT + BIT / 2);
    assert_eq!(rig.rd(b, UARTSR) & 4, 0);
    rig.run(BIT / 4);
    assert_eq!(rig.rd(b, UARTSR) & 0x204, 0x204);
    assert!(rig.irq_level(b, IRQ_RX));
    assert_eq!(rig.rd_w(b, BDRM + 3, Width::Byte), 0xA5);
    // DRF is cleared but RMB is not: the next byte is an overrun and replaces the old one.
    rig.wr(b, UARTSR, 4);
    assert!(!rig.irq_level(b, IRQ_RX));
    rig.run(BIT);
    rig.wr(a, UARTSR, 2);
    rig.wr(a, BDRL, 0x5A);
    rig.run(11 * BIT);
    assert_eq!(rig.rd(b, UARTSR) & 0x80, 0x80);
    assert!(rig.irq_level(b, IRQ_ERROR));
    assert_eq!(rig.rd_w(b, BDRM + 3, Width::Byte), 0x5A);
}

fn drive_bits(rig: &mut Rig, i: usize, bits: &str, bit: u64) {
    for b in bits.chars() {
        rig.call(i, |m, c| m.input(PORT_RX, Logic::from_bool(b == '1'), c));
        rig.run(bit);
    }
}

/// Verifies MCU-025.
#[test]
fn uart_line_errors() {
    let mut rig = Rig::default();
    // 8 data bits and even parity.
    let i = uart(&mut rig, 0x37, 0);
    rig.run(BIT);
    drive_bits(&mut rig, i, "01000000001", BIT);
    assert_eq!(rig.rd(i, UARTSR), 0x644, "PE0, RMB, DRF");
    assert_eq!(rig.rd(i, BDRM), 1);
    rig.wr(i, UARTSR, 0xFFFF);
    // Low stop bit.
    drive_bits(&mut rig, i, "0100000001", BIT);
    drive_bits(&mut rig, i, "01", BIT);
    assert_eq!(rig.rd(i, UARTSR) & 0x504, 0x104, "FEF and DRF");
    rig.wr(i, UARTSR, 0xFFFF);
    // A pulse of a quarter bit is no start bit.
    drive_bits(&mut rig, i, "0", BIT / 4);
    drive_bits(&mut rig, i, "1", 20 * BIT);
    assert_eq!(rig.rd(i, UARTSR), 0x40);
    // 100 low bits set SZF, the next 87 set it again.
    drive_bits(&mut rig, i, "0", 100 * BIT - 1);
    assert_eq!(rig.rd(i, UARTSR) & 0x8000, 0);
    rig.run(1);
    assert_eq!(rig.rd(i, UARTSR) & 0x8000, 0x8000);
    rig.wr(i, UARTSR, 0x8000);
    rig.run(87 * BIT);
    assert_eq!(rig.rd(i, UARTSR) & 0x8000, 0x8000);
}

/// Verifies MCU-025.
#[test]
fn uart_tolerates_clock_error_of_three_percent() {
    for bit in [BIT * 97 / 100, BIT * 103 / 100] {
        let mut rig = Rig::default();
        let i = uart(&mut rig, 0x33, 0);
        rig.run(BIT);
        for _ in 0..3 {
            drive_bits(&mut rig, i, "0101001011", bit);
            assert_eq!(rig.rd(i, UARTSR), 0x244);
            assert_eq!(rig.rd(i, BDRM), 0xA5);
            rig.wr(i, UARTSR, 0x204);
        }
    }
}

/// Verifies MCU-025.
#[test]
fn uart_buffer_of_four_bytes() {
    let mut rig = Rig::default();
    let a = uart(&mut rig, 0x6033 | 3 << 10, 0);
    let b = uart(&mut rig, 0x6033 | 3 << 10, 0);
    rig.link(a, PORT_TX, b, PORT_RX);
    rig.wr(a, BDRL, 0x4433_2211);
    rig.run(39 * BIT);
    assert_eq!(rig.rd(a, UARTSR) & 2, 0);
    rig.run(BIT);
    assert_eq!(rig.rd(a, UARTSR) & 2, 2);
    assert_eq!(rig.rd(b, UARTSR) & 4, 4);
    assert_eq!(rig.rd(b, BDRM), 0x4433_2211);
}

/// Verifies MCU-025.
#[test]
fn uart_fifo_and_dma_requests() {
    let mut rig = Rig::default();
    let a = uart(&mut rig, 0x333, 0);
    let b = uart(&mut rig, 0x333, 0);
    rig.link(a, PORT_TX, b, PORT_RX);
    let denied = |rig: &mut Rig, i, offset, w| {
        let e = rig.call(i, |m, c| m.read(offset, w, c)).unwrap_err();
        assert_eq!(e.kind, BusErrorKind::Denied);
    };
    denied(&mut rig, a, BDRL, Width::Byte);
    denied(&mut rig, b, BDRM, Width::Word);
    for v in 1..=5 {
        // The first byte moves to the shift register at once, so five fit.
        assert_eq!(rig.rd(a, UARTSR) & 2, 0);
        rig.wr_w(a, BDRL + 3, Width::Byte, v);
    }
    assert_eq!(rig.rd(a, UARTSR) & 2, 2, "TFF");
    assert_eq!(rig.rd(a, UARTCR) >> 13 & 7, 4, "TFC");
    assert_eq!(rig.rd(b, UARTSR) & 0x14, 4, "RFE");
    rig.run(51 * BIT);
    assert_eq!(rig.rd(b, UARTSR) & 0x94, 0x90, "RFNE and BOF");
    assert_eq!(rig.rd(b, UARTCR) >> 10 & 7, 4, "RFC");
    for v in 1..=4 {
        assert_eq!(rig.rd_w(b, BDRM + 3, Width::Byte), v);
    }
    assert_eq!(rig.rd(b, UARTSR) & 4, 4);
}

/// Verifies MCU-025.
#[test]
fn uart_timeout_and_output_compare() {
    let mut rig = Rig::default();
    let i = uart(&mut rig, 0x33, 0);
    rig.wr(i, PTO, 20);
    rig.wr(i, LINIER, 8);
    rig.run(20 * BIT - 1);
    assert_eq!(rig.rd(i, 0x94), 19);
    assert_eq!(rig.rd(i, UARTSR) & 8, 0);
    rig.run(1);
    assert_eq!((rig.rd(i, 0x94), rig.rd(i, UARTSR) & 8), (0, 8));
    assert!(rig.irq_level(i, IRQ_ERROR));
    // Output compare: MODE and TOCE with OC1 = 30.
    rig.wr(i, LINCR1, 0x81);
    rig.wr(i, LINTCSR, 0x500);
    rig.wr(i, LINOCR, 0xFF1E);
    rig.wr(i, LINCR1, 0x80);
    rig.run(30 * BIT - 1);
    assert_eq!(rig.rd(i, UARTSR) & 0x4000, 0);
    rig.run(1);
    assert_eq!(rig.rd(i, UARTSR) & 0x4000, 0x4000);
    assert_eq!(rig.rd(i, LINTCSR), 0x51E);
}

/// Verifies MCU-025.
#[test]
fn loopback() {
    let mut rig = Rig::default();
    let i = port(&mut rig);
    rig.wr(i, LINCR1, 0xA1);
    rig.wr(i, UARTCR, 1);
    rig.wr(i, UARTCR, 0x33);
    rig.wr(i, LINIBRR, 50);
    rig.wr(i, LINCR1, 0xA0);
    rig.wr(i, BDRL, 0x3C);
    rig.run(11 * BIT);
    assert_eq!(rig.rd(i, UARTSR) & 6, 6);
    assert_eq!(rig.rd(i, BDRM), 0x3C);
}

/// A LIN bus of two nodes: the wired-AND is formed by crossed links, because only one node
/// sends at a time and every sender must see its own level.
struct Cluster {
    rig: Rig,
}

impl Cluster {
    fn new(master_cr1: u32, slave_cr1: u32, setup: impl Fn(&mut Rig, usize)) -> Self {
        let mut rig = Rig {
            lin: Some([true; 2]),
            ..Default::default()
        };
        for cr1 in [master_cr1, slave_cr1] {
            let i = port(&mut rig);
            rig.wr(i, LINCR1, cr1 | 1);
            rig.wr(i, LINIBRR, 50);
            setup(&mut rig, i);
            rig.wr(i, LINCR1, cr1);
        }
        Cluster { rig }
    }
}

/// Master, 13 bit break. Slave with bypass.
const MASTER: u32 = 0x310;
const SLAVE: u32 = 0x80;

/// Verifies MCU-026.
#[test]
fn lin_master_sends_a_frame() {
    // Classic checksum of 0x55, 0xAA: 0xFF, inverted 0x00. Enhanced adds 0x92 for ID 0x12.
    // 0xFF + 0x92 = 0x191, with carry 0x92, inverted 0x6D.
    for (ccs, checksum) in [(0x100, 0x00), (0, 0x6D)] {
        let mut c = Cluster::new(MASTER, SLAVE, |_, _| ());
        let rig = &mut c.rig;
        let t0 = rig.now.as_ps();
        rig.wr(0, BDRL, 0xAA55);
        rig.wr(0, BIDR, 1 << 10 | 0x200 | ccs | 0x12);
        rig.wr(0, LINCR2, 0x4100);
        // Break 13, delimiter 1, sync, identifier: the slave has the header after 34 bits.
        rig.run(34 * BIT);
        assert_eq!(rig.rd(1, LINSR) & 0xF001, 0x7001);
        assert_eq!(rig.rd(1, BIDR) & 0x3F, 0x12);
        rig.wr(1, BIDR, 1 << 10 | ccs);
        rig.run(30 * BIT);
        assert_eq!(rig.rd(0, LINSR) & 0xF002, 0x2002, "DTF, Idle");
        assert_eq!(rig.rd(0, LINCFR), checksum);
        assert_eq!(rig.rd(1, LINSR) & 0xF205, 0x2204, "RMB, DRF, Idle");
        assert_eq!(rig.rd(1, BDRL), 0xAA55);
        assert_eq!((rig.rd(0, LINESR), rig.rd(1, LINESR)), (0, 0));
        // ID 0x12: ID1 and ID4 set. P0 = 0, P1 = 1, so the byte is 0x92.
        let wire = "0000000000000".to_string() + "1" + "0101010101" + "0010010011";
        assert_eq!(sampled(rig, 0, t0, 34), wire);
    }
}

/// Verifies MCU-026.
#[test]
fn lin_slave_filters_answer() {
    // Filter 0: list, ID 0x21, two bytes, transmit. Filters 2 and 3: mask, 0x30 to 0x33, receive.
    let mut c = Cluster::new(MASTER, 0x00, |rig, i| {
        if i == 0 {
            return;
        }
        rig.wr(i, 0x4C, 1 << 10 | 0x200 | 0x21);
        rig.wr(i, 0x54, 0x30);
        rig.wr(i, 0x58, 0x3C);
        rig.wr(i, 0x48, 2);
        rig.wr(i, 0x40, 0x5);
    });
    let rig = &mut c.rig;
    rig.wr(1, LINIER, 7);
    rig.wr(0, BIDR, 1 << 10 | 0x21);
    rig.wr(0, LINCR2, 0x4100);
    rig.run(34 * BIT);
    assert_eq!(rig.rd(1, 0x44), 1, "IFMI");
    assert!(rig.irq_level(1, IRQ_TX) && !rig.irq_level(1, IRQ_RX));
    rig.wr(1, BDRL, 0xBEEF);
    rig.wr(1, LINCR2, 0x6400);
    rig.run(32 * BIT);
    assert_eq!(rig.rd(1, LINSR) & 0xF003, 0x2002);
    assert_eq!(rig.rd(0, LINSR) & 0xF204, 0x2204);
    assert_eq!(rig.rd(0, BDRL), 0xBEEF);
    // The mask filter receives without a header interrupt.
    rig.wr(1, LINSR, 2);
    rig.wr(0, LINSR, 0x204);
    rig.wr(0, BDRL, 0x77);
    rig.wr(0, BIDR, 0x232);
    rig.wr(0, LINCR2, 0x4100);
    rig.run(34 * BIT);
    assert_eq!((rig.rd(1, 0x44), rig.rd(1, LINSR) & 1), (3, 0));
    rig.run(22 * BIT);
    assert_eq!(rig.rd(1, LINSR) & 4, 4);
    assert_eq!(rig.rd(1, BDRL) & 0xFF, 0x77);
    // No filter: the slave ignores the frame.
    rig.wr(1, LINSR, 0x204);
    rig.wr(0, BIDR, 0x211);
    rig.wr(0, LINCR2, 0x4100);
    rig.run(60 * BIT);
    assert_eq!(rig.rd(1, LINSR) & 0xF205, 0x2000);
    assert_eq!(rig.rd(1, LINESR), 0);
}

/// Verifies MCU-026.
#[test]
fn lin_response_timeout() {
    let mut c = Cluster::new(MASTER, 0x02, |_, _| ());
    let rig = &mut c.rig;
    rig.wr(0, BIDR, 1 << 10 | 0x21);
    rig.wr(0, LINCR2, 0x4100);
    // Header of 34 bits, then 14 * (2 + 1) bits without a response.
    rig.run((34 + 42) * BIT - 1);
    assert_eq!(rig.rd(0, LINESR), 0);
    assert_eq!(rig.rd(0, LINSR) & 0xF000, 0x7000);
    rig.run(1);
    assert_eq!(rig.rd(0, LINESR), 0x4000, "OCF");
    assert_eq!(rig.rd(0, LINSR) & 0xF000, 0x2000, "IOT returns to Idle");
}

/// Verifies MCU-026.
#[test]
fn lin_errors() {
    // The slave sees a wrong checksum type.
    let mut c = Cluster::new(MASTER, SLAVE, |_, _| ());
    let rig = &mut c.rig;
    rig.wr(0, BIDR, 0x200 | 0x12);
    rig.wr(0, LINCR2, 0x4100);
    rig.run(34 * BIT);
    rig.wr(1, BIDR, 0x100);
    rig.run(22 * BIT);
    assert_eq!(rig.rd(1, LINESR), 0x1000, "CEF");
    assert_eq!(rig.rd(1, LINSR) & 4, 0);

    // A stuck line: bit error in the sync field, and IOBE stops the frame.
    let mut rig = Rig::default();
    let i = port(&mut rig);
    rig.wr(i, LINCR1, MASTER | 1);
    rig.wr(i, LINIBRR, 50);
    rig.wr(i, LINCR1, MASTER);
    rig.wr(i, BIDR, 0x212);
    rig.wr(i, LINCR2, 0x4100);
    rig.run(16 * BIT);
    assert_eq!(rig.rd(i, LINESR), 0x2000, "BEF");
    assert_eq!(rig.rd(i, LINSR) & 0xF000, 0x2000);

    // Slave: identifier parity, sync value and short delimiter.
    let header = |bits: &str| {
        let mut rig = Rig::default();
        let i = port(&mut rig);
        rig.wr(i, LINCR1, SLAVE | 1);
        rig.wr(i, LINIBRR, 50);
        rig.wr(i, LINCR1, SLAVE);
        rig.run(BIT);
        drive_bits(&mut rig, i, bits, BIT / 2);
        rig.rd(i, LINESR)
    };
    let double = |s: &str| s.chars().flat_map(|c| [c, c]).collect::<String>();
    let (brk, sync) = ("00000000000001", "0101010101");
    let ok = double(&format!("{brk}{sync}0010010011"));
    assert_eq!(header(&ok), 0);
    let parity = double(&format!("{brk}{sync}0010010001"));
    assert_eq!(header(&parity) & 0x200, 0x200, "IDPEF");
    let bad_sync = double(&format!("{brk}0101010111"));
    assert_eq!(header(&bad_sync), 0x800, "SFEF");
    let delimiter = double("0000000000000") + "10011";
    assert_eq!(header(&delimiter), 0x400, "SDEF");
    // 10 dominant bits are no break for SSBL = 0.
    let short = double("00000000001") + &double(sync);
    assert_eq!(header(&short), 0);
}

/// Verifies MCU-026.
#[test]
fn lin_extended_frame() {
    let mut c = Cluster::new(MASTER, SLAVE, |_, _| ());
    let rig = &mut c.rig;
    // 10 bytes: the master stalls after 8 until DBEF is cleared.
    rig.wr(0, BDRL, 0x0403_0201);
    rig.wr(0, BDRM, 0x0807_0605);
    rig.wr(0, BIDR, 9 << 10 | 0x212);
    rig.wr(0, LINCR2, 0x4100);
    rig.run(34 * BIT);
    rig.wr(1, BIDR, 9 << 10);
    rig.run(85 * BIT);
    assert_eq!(rig.rd(0, LINSR) & 0xF00A, 0x8008, "DBEF");
    assert_eq!(rig.rd(1, LINSR) & 0x210, 0x210, "RMB and DBFF");
    assert_eq!(rig.rd(1, BDRM), 0x0807_0605);
    rig.wr(1, LINSR, 0x210);
    rig.wr(0, BDRL, 0x0A09);
    rig.wr(0, LINSR, 8);
    rig.run(31 * BIT);
    assert_eq!(rig.rd(0, LINSR) & 0xF002, 0x2002);
    assert_eq!(rig.rd(1, LINSR) & 0x204, 0x204);
    assert_eq!(rig.rd(1, BDRL) & 0xFFFF, 0x0A09);
    assert_eq!((rig.rd(0, LINESR), rig.rd(1, LINESR)), (0, 0));
}

/// Verifies MCU-026.
#[test]
fn lin_autosynchronization() {
    // The slave is configured 10 % too slow: LDIV 55. It measures 800 clocks per bit.
    // Its delimiter must last a slave bit, so the master sends two bits (TBDE).
    let slow = |ldiv| {
        move |rig: &mut Rig, i| match i {
            0 => rig.wr(i, LINCR2, 0xC000),
            _ => rig.wr(i, LINIBRR, ldiv),
        }
    };
    let mut c = Cluster::new(MASTER, SLAVE | 0x2000, slow(55));
    let rig = &mut c.rig;
    rig.wr(0, BDRL, 0x5A);
    rig.wr(0, BIDR, 0x212);
    rig.wr(0, LINCR2, 0x4100);
    rig.run(35 * BIT);
    assert_eq!((rig.rd(1, LINIBRR), rig.rd(1, LINFBRR)), (50, 0));
    assert_eq!(rig.rd(1, LINSR) & 0x8_0001, 0x8_0001);
    rig.wr(1, BIDR, 0);
    rig.run(22 * BIT);
    assert_eq!(rig.rd(1, BDRL), 0x5A);
    assert_eq!(rig.rd(1, LINSR) & 4, 4);
    // A 25 % longer bit is outside the tolerance.
    let mut c = Cluster::new(MASTER, SLAVE | 0x2000, slow(40));
    c.rig.wr(0, BIDR, 0x212);
    c.rig.wr(0, LINCR2, 0x4100);
    c.rig.run(35 * BIT);
    assert_eq!(c.rig.rd(1, LINESR) & 0x800, 0x800);
}

/// Verifies MCU-026.
#[test]
fn lin_wake_up() {
    // The slave sleeps with AUTOWU. The master sends the wake-up character 0xF0.
    let mut c = Cluster::new(MASTER, SLAVE, |_, _| ());
    let rig = &mut c.rig;
    rig.wr(1, LINCR1, SLAVE | 0x1001);
    rig.wr(1, LINCR1, SLAVE | 0x1002);
    assert_eq!(rig.rd(1, LINSR) & 0xF000, 0);
    rig.wr(1, LINIER, 0x20);
    rig.wr(0, BDRL, 0xF0);
    rig.wr(0, LINCR2, 0x5000);
    rig.run(20 * BIT);
    assert_eq!(rig.rd(0, LINCR2) & 0x1000, 0);
    assert_eq!(rig.rd(1, LINSR) & 0xF020, 0x2020);
    assert_eq!(rig.rd(1, LINCR1) & 2, 0);
    assert!(rig.irq_level(1, IRQ_RX));
}

#[test]
fn state_survives_save_and_load_mid_character() {
    let mut rig = Rig::default();
    let a = uart(&mut rig, 0x33, 0);
    let b = uart(&mut rig, 0x33, 0);
    rig.link(a, PORT_TX, b, PORT_RX);
    rig.wr(a, BDRL, 0xC5);
    rig.run(4 * BIT + 3 * US);
    for i in [a, b] {
        let state = rig.models[i].save();
        let mut copy = Box::new(Linflexd::new(LinflexConfig::mpc5744p()));
        copy.load(&state).unwrap();
        assert_eq!(copy.save(), state);
        rig.models[i] = copy;
    }
    rig.run(8 * BIT);
    assert_eq!(rig.rd(b, BDRM), 0xC5);
    assert_eq!(rig.rd(a, UARTSR) & 2, 2);
    let _ = Port(0);
}
