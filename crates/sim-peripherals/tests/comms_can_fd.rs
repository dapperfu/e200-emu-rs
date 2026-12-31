//! CAN FD tests of the FlexCAN of the MPC5748G. Register fields, message buffer places, frame
//! layout and rate switching come from the MPC5748G Reference Manual Rev. 7.1, chapter 43. Frame
//! lengths are counted by hand. CRC values were computed by polynomial long division over the
//! polynomials of section 43.4.39, apart from the implementation.

mod comms_support;
use comms_support::*;
use e200_memory::{BusErrorKind, Width};
use sim_peripherals::comms::can::{CanBus, CanError, CanFault, CanFormat, CanFrame};
use sim_peripherals::comms::flexcan::*;
use sim_peripherals::{CapabilityStatus, Peripheral};

const MCR: u32 = 0x00;
const CTRL1: u32 = 0x04;
const TIMER: u32 = 0x08;
const ECR: u32 = 0x1C;
const ESR1: u32 = 0x20;
const IFLAG1: u32 = 0x30;
const CTRL2: u32 = 0x34;
const CRCR: u32 = 0x44;
const CBT: u32 = 0x50;
const IFLAG3: u32 = 0x74;
const FDCTRL: u32 = 0xC00;
const FDCBT: u32 = 0xC04;
const FDCRC: u32 = 0xC08;

const FDEN: u32 = 1 << 11;
const FREEZE: u32 = 0x5000_0000;
const ISO: u32 = 1 << 12;
const FDRATE: u32 = 1 << 31;
/// EDL and BRS of the control and status word.
const EDL: u32 = 1 << 31;
const BRS: u32 = 1 << 30;
const ESI: u32 = 1 << 29;

/// 40 MHz: 1 + 47 + 16 + 16 = 80 quanta, 500 kbit/s. The sample point is after 1.6 us.
const NOMINAL: u32 = 1 << 31 | 15 << 16 | 46 << 10 | 15 << 5 | 15;
/// 1 + 7 + 8 + 4 = 20 quanta, 2 Mbit/s. The sample point is after 400 ns.
const DATA: u32 = 3 << 16 | 7 << 10 | 7 << 5 | 3;
/// The same 20 quanta with a prescaler of 2: 1 Mbit/s.
const SLOW_DATA: u32 = 1 << 20 | DATA;
const BIT: u64 = 2 * US;
/// The same 500 kbit/s in CTRL1: 5 * (1 + 7 + 4 + 4) cycles.
const CLASSIC: u32 = 0x04DB_0006;

const SIZE_64: u32 = FDRATE | 3 << 16;

struct Setup {
    fdctrl: u32,
    fdcbt: u32,
    ctrl1: u32,
    ctrl2: u32,
    ecr: u32,
}
const PLAIN: Setup = Setup {
    fdctrl: SIZE_64,
    fdcbt: DATA,
    ctrl1: 0,
    ctrl2: ISO,
    ecr: 0,
};

fn freeze(rig: &mut Rig, i: usize) {
    rig.wr(i, MCR, FREEZE | 0x5F);
    rig.run(10 * BIT);
    assert_eq!(rig.rd(i, MCR) & 0x0910_0000, 0x0900_0000, "freeze mode");
}

fn fd_node(rig: &mut Rig, s: &Setup) -> usize {
    let config = FlexCanConfig::mpc5748g(1, CanFidelity::Frame);
    let i = rig.add(Box::new(FlexCan::new(config)));
    rig.clock(i, CLOCK_OSCILLATOR, 40_000_000);
    freeze(rig, i);
    rig.wr(i, MCR, FREEZE | FDEN | 0x5F);
    for (offset, value) in [
        (CTRL1, s.ctrl1),
        (CTRL2, 0x0060_0000 | s.ctrl2),
        (CBT, NOMINAL),
        (FDCTRL, s.fdctrl),
        (FDCBT, s.fdcbt),
        (ECR, s.ecr),
        (0x10, 0x1FFF_FFFF),
    ] {
        rig.wr(i, offset, value);
    }
    i
}

fn classic_node(rig: &mut Rig) -> usize {
    let config = FlexCanConfig::mpc5744p(CanFidelity::Frame);
    let i = rig.add(Box::new(FlexCan::new(config)));
    rig.clock(i, CLOCK_OSCILLATOR, 40_000_000);
    freeze(rig, i);
    rig.wr(i, CTRL1, CLASSIC);
    rig.wr(i, 0x10, 0x1FFF_FFFF);
    i
}

fn bus(nodes: usize) -> Rig {
    Rig {
        can: Some(CanBus::new(nodes)),
        ..Default::default()
    }
}

fn start(rig: &mut Rig) {
    for i in 0..rig.models.len() {
        let fden = rig.rd(i, MCR) & FDEN;
        rig.wr(i, MCR, fden | 0x5F);
    }
    rig.run(20 * BIT);
    for i in 0..rig.models.len() {
        assert_eq!(rig.rd(i, MCR) & 0x0910_0000, 0, "node {i} runs");
    }
}

fn pair(a: &Setup, b: &Setup) -> Rig {
    let mut rig = bus(2);
    fd_node(&mut rig, a);
    fd_node(&mut rig, b);
    start(&mut rig);
    rig
}

/// Message buffer `n` of block 0 with 64-byte payload: 8 + 64 bytes each.
fn mb64(n: u32) -> u32 {
    0x80 + 72 * n
}

/// 64 bytes without five equal bits in a row, also next to their neighbors.
fn payload() -> Vec<u32> {
    let n = [0x5, 0x6, 0x9, 0xA];
    (0..16)
        .map(|k| 0x5A69_0096 | n[k >> 2] << 12 | n[k & 3] << 8)
        .collect()
}

fn send(rig: &mut Rig, i: usize, at: u32, cs: u32, id: u32, data: &[u32]) {
    rig.wr(i, at + 4, id << 18);
    for (k, w) in data.iter().enumerate() {
        rig.wr(i, at + 8 + 4 * k as u32, *w);
    }
    rig.wr(i, at, 0x0C00_0000 | cs);
}
fn listen(rig: &mut Rig, i: usize, at: u32, id: u32) {
    rig.wr(i, at + 4, id << 18);
    rig.wr(i, at, 0x0400_0000);
}
fn read_error(rig: &mut Rig, i: usize, offset: u32) -> Option<BusErrorKind> {
    rig.call(i, |m, c| m.read(offset, Width::Word, c))
        .err()
        .map(|e| e.kind)
}
fn is_unsupported(kind: Option<BusErrorKind>) -> bool {
    matches!(kind, Some(BusErrorKind::Unsupported { .. }))
}
fn fd(iso: bool, brs: bool) -> CanFormat {
    CanFormat::Fd {
        iso,
        brs,
        esi: false,
    }
}

/// Verifies MCU-008, MCU-024.
#[test]
fn registers() {
    let m = FlexCan::new(FlexCanConfig::mpc5748g(1, CanFidelity::Frame));
    for (offset, value) in [(FDCTRL, 0x8000_0100), (FDCBT, 0), (FDCRC, 0)] {
        assert_eq!(m.peek(offset, Width::Word), Some(value), "{offset:#x}");
    }
    let mut rig = bus(1);
    let i = fd_node(&mut rig, &PLAIN);
    // Only the documented fields exist. TDCVAL is read-only.
    rig.wr(i, FDCTRL, u32::MAX);
    rig.wr(i, FDCBT, u32::MAX);
    assert_eq!(rig.rd(i, FDCTRL), 0x80DB_9F00);
    assert_eq!(rig.rd(i, FDCBT), 0x3FF7_7CE7);
    // RFEN and SMP cannot be set while FDEN is set.
    rig.wr(i, MCR, FREEZE | FDEN | 1 << 29 | 0x5F);
    rig.wr(i, CTRL1, 1 << 7);
    assert_eq!(rig.rd(i, MCR) & (FDEN | 1 << 29), FDEN);
    assert_eq!(rig.rd(i, CTRL1), 0);
    // A soft reset clears FDEN, and keeps both registers.
    rig.wr(i, MCR, FREEZE | FDEN | 1 << 25);
    rig.run(10 * BIT);
    assert_eq!(rig.rd(i, MCR) & FDEN, 0);
    assert_eq!(rig.rd(i, FDCTRL), 0x80DB_9F00);
    assert_eq!(rig.rd(i, FDCBT), 0x3FF7_7CE7);
    // Outside freeze mode only FDRATE changes.
    start(&mut rig);
    rig.wr(i, FDCTRL, 0);
    rig.wr(i, FDCBT, 0);
    assert_eq!(rig.rd(i, FDCTRL), 0x00DB_9F00);
    assert_eq!(rig.rd(i, FDCBT), 0x3FF7_7CE7);
}

/// The manual of the MPC5744P has neither MCR[FDEN] nor the CAN FD registers.
/// Verifies MCU-008, MCU-033.
#[test]
fn mpc5744p_has_no_can_fd() {
    let mut rig = bus(1);
    let i = classic_node(&mut rig);
    rig.wr(i, MCR, FREEZE | FDEN | 0x5F);
    assert_eq!(rig.rd(i, MCR) & FDEN, 0);
    for offset in [FDCTRL, FDCBT, FDCRC] {
        assert_eq!(
            read_error(&mut rig, i, offset),
            Some(BusErrorKind::Denied),
            "{offset:#x}"
        );
    }
}

/// The bit-level engine has no CAN FD, and says so.
/// Verifies MCU-033.
#[test]
fn bit_level_refuses_can_fd() {
    let mut rig = Rig::default();
    let config = FlexCanConfig::mpc5748g(1, CanFidelity::Bit);
    let i = rig.add(Box::new(FlexCan::new(config)));
    rig.clock(i, CLOCK_OSCILLATOR, 40_000_000);
    freeze(&mut rig, i);
    let r = rig.call(i, |m, c| m.write(MCR, Width::Word, FREEZE | FDEN, c));
    assert!(is_unsupported(r.err().map(|e| e.kind)));
    let status = |fidelity| {
        let m = FlexCan::new(FlexCanConfig::mpc5748g(1, fidelity));
        let list = m.capabilities();
        list.into_iter()
            .find(|c| c.feature == "CAN FD")
            .map(|c| c.status)
    };
    assert_eq!(
        status(CanFidelity::Bit),
        Some(CapabilityStatus::Unsupported)
    );
    assert_eq!(status(CanFidelity::Frame), Some(CapabilityStatus::Modeled));
}

/// Verifies MCU-024.
#[test]
fn frame_lengths_by_hand() {
    // Bits from SOF to the last EOF bit. The last 10 bits follow the CRC sequence.
    for (what, id, format, data, wire) in [
        // 22 bits and 3 stuff bits, 17 CRC bits with 5 fixed stuff bits.
        ("zero", 0, fd(false, false), &[][..], 25 + 22 + 10),
        // 4 more bits, and one more fixed stuff bit.
        ("zero, ISO", 0, fd(true, false), &[], 25 + 27 + 10),
        // Five zeros end the data field: the fixed stuff bit is the only one.
        ("run", 0x555, fd(true, true), &[0xE0], 30 + 27 + 10),
        // 16 bytes still have CRC_17, and 20 bytes have CRC_21 with 6 or 7 fixed stuff bits.
        ("16", 0x555, fd(false, true), &[0x55; 16], 150 + 22 + 10),
        ("20", 0x555, fd(false, true), &[0x55; 20], 182 + 27 + 10),
        ("64", 0x555, fd(true, true), &[0x55; 64], 534 + 32 + 10),
    ] {
        let f = CanFrame::with_format(id, false, format, data).unwrap();
        assert_eq!(f.wire_bits(), wire, "{what}");
        assert_eq!(f.data_len(), data.len());
    }
    // 19 more bits in the extended format: SRR and 18 identifier bits.
    let f = CanFrame::with_format(0x1555_5555, true, fd(true, true), &[0x55; 64]).unwrap();
    assert_eq!(f.wire_bits(), 553 + 32 + 10);
    // No length code stands for 9 bytes.
    assert!(CanFrame::with_format(1, false, fd(true, true), &[0; 9]).is_none());
    assert!(CanFrame::with_format(1, false, CanFormat::Classic, &[0; 12]).is_none());
}

/// Two nodes exchange 64 bytes at 500 kbit/s and 2 Mbit/s.
/// Verifies MCU-024, BOARD-011.
#[test]
fn sixty_four_bytes_with_rate_switch() {
    // ISO: 534 bits, then 32 bits of the CRC field. The BRS bit is bit 16, the delimiter 566.
    //   16 nominal bits                 32.0 us
    //   BRS: 1.6 us, then 0.1 us         1.7 us
    //   bits 17 to 565 at 0.5 us       274.5 us
    //   delimiter: 0.4 us, then 0.4 us   0.8 us
    //   9 nominal bits                  18.0 us
    // The original format has 5 bits less, 2.5 us.
    for (iso, length, bits) in [(true, 327_000, 576), (false, 324_500, 571)] {
        let setup = Setup {
            ctrl2: if iso { ISO } else { 0 },
            ..PLAIN
        };
        let mut rig = pair(&setup, &setup);
        listen(&mut rig, 1, mb64(4), 0x555);
        send(
            &mut rig,
            0,
            mb64(1),
            EDL | BRS | 0xF << 16,
            0x555,
            &payload(),
        );
        let timer = rig.rd(0, TIMER);
        rig.run(length * NS - 1);
        assert_eq!(rig.rd(0, IFLAG1), 0);
        rig.run(1);
        assert_eq!(rig.rd(0, IFLAG1), 1 << 1);
        // The timer counts every bit of the frame.
        assert_eq!(rig.rd(0, TIMER), timer + bits);
        rig.run(2 * BIT);
        assert_eq!(rig.rd(1, IFLAG1), 1 << 4);
        // FULL, with EDL and BRS set and ESI clear, and the length code 15.
        assert_eq!(rig.rd(1, mb64(4)) >> 16, 0xC20F);
        assert_eq!(rig.rd(1, mb64(4) + 4), 0x555 << 18);
        let got: Vec<u32> = (0..16).map(|k| rig.rd(1, mb64(4) + 8 + 4 * k)).collect();
        assert_eq!(got, payload());
        assert_eq!((rig.rd(0, ECR), rig.rd(1, ECR)), (0, 0));
        // The CRC of the original format is known. The one of the ISO format is not.
        if iso {
            assert!(is_unsupported(read_error(&mut rig, 0, FDCRC)));
            assert!(is_unsupported(read_error(&mut rig, 0, CRCR)));
        } else {
            assert_eq!(rig.rd(0, FDCRC), 1 << 24 | 0x1D_C875);
            assert_eq!(rig.rd(0, CRCR), 1 << 16 | 0x1D_C875 & 0x7FFF);
        }
        // The bus log keeps the bit rate switch.
        let log = rig.can.as_mut().unwrap().take_log();
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].frame.format, fd(iso, true));
        assert_eq!(log[0].end.as_ps() - log[0].start.as_ps(), length * NS);
    }
}

#[test]
fn crc_17_by_hand() {
    for (id, format, data, crc) in [
        (0, fd(false, false), &[][..], 0x1_9532),
        (0x555, fd(false, true), &[0xE0], 0x1_18A4),
    ] {
        let f = CanFrame::with_format(id, false, format, data).unwrap();
        assert_eq!(f.sent_crc(), Some(crc));
    }
}

/// FDCTRL[FDRATE] = 0 sends all bits at the nominal rate, and BRS dominant.
/// Verifies MCU-024.
#[test]
fn nominal_rate_only() {
    let mut rig = pair(&PLAIN, &PLAIN);
    listen(&mut rig, 1, mb64(4), 0x555);
    rig.wr(0, FDCTRL, 0);
    send(
        &mut rig,
        0,
        mb64(1),
        EDL | BRS | 0xF << 16,
        0x555,
        &payload(),
    );
    rig.run(576 * BIT - 1);
    assert_eq!(rig.rd(0, IFLAG1), 0);
    rig.run(1);
    assert_eq!(rig.rd(0, IFLAG1), 1 << 1);
    rig.run(2 * BIT);
    assert_eq!(rig.rd(1, mb64(4)) >> 16, 0x820F);
}

/// Table 43-12: blocks with 8, 16 and 32 bytes hold buffers 0-31, 32-52 and 53-64.
/// Verifies MCU-024.
#[test]
fn memory_partition() {
    let mixed = Setup {
        fdctrl: FDRATE | 1 << 19 | 2 << 22,
        ..PLAIN
    };
    let mut rig = pair(&mixed, &mixed);
    // Buffer 64 is the twelfth of block 2: 0x480 + 11 * 40.
    listen(&mut rig, 1, 0x638, 0x101);
    // Buffer 52 is the last of block 1: 0x280 + 20 * 24.
    listen(&mut rig, 1, 0x460, 0x102);
    listen(&mut rig, 1, 0x270, 0x103);
    let data = payload();
    for (id, dlc, at) in [(0x101, 13, 0x480), (0x102, 10, 0x298), (0x103, 8, 0x90)] {
        send(&mut rig, 0, at, EDL | dlc << 16, id, &data[..2]);
        rig.run(2 * MS);
    }
    // Senders: buffers 53, 33 and 1. Receivers: 64, 52 and 31.
    let flags = |rig: &mut Rig, i| [IFLAG1, 0x2C, IFLAG3].map(|r| rig.rd(i, r));
    assert_eq!(flags(&mut rig, 0), [1 << 1, 1 << 1 | 1 << 21, 0]);
    assert_eq!(flags(&mut rig, 1), [1 << 31, 1 << 20, 1 << 0]);
    assert_eq!(rig.rd(1, 0x638 + 12), data[1]);
    // 21 * 24 bytes leave 8 bytes of block 1 unused.
    assert!(is_unsupported(read_error(&mut rig, 1, 0x478)));
    assert_eq!(read_error(&mut rig, 1, 0x474), None);
}

/// Verifies MCU-024.
#[test]
fn padding_and_truncation() {
    // Node 0 has 8-byte buffers and sends 16 bytes. Node 1 has 64-byte buffers.
    let small = Setup {
        fdctrl: FDRATE,
        ..PLAIN
    };
    let mut rig = pair(&small, &PLAIN);
    listen(&mut rig, 1, mb64(4), 0x123);
    send(
        &mut rig,
        0,
        0x90,
        EDL | 10 << 16,
        0x123,
        &[0x0102_0304, 0x0506_0708],
    );
    rig.run(MS);
    let got: Vec<u32> = (0..5).map(|k| rig.rd(1, mb64(4) + 8 + 4 * k)).collect();
    assert_eq!(got, [0x0102_0304, 0x0506_0708, 0xCCCC_CCCC, 0xCCCC_CCCC, 0]);
    // The other way only the first 8 bytes fit, and the next buffer keeps its content.
    listen(&mut rig, 0, 0xC0, 0x321);
    rig.wr(0, 0xD8, 0x1234_5678);
    send(&mut rig, 1, mb64(0), EDL | 0xF << 16, 0x321, &payload());
    rig.run(3 * MS);
    assert_eq!(rig.rd(0, 0xC0) >> 16, 0x820F);
    assert_eq!([rig.rd(0, 0xC8), rig.rd(0, 0xCC)], payload()[..2]);
    assert_eq!((rig.rd(0, 0xD0), rig.rd(0, 0xD8)), (0, 0x1234_5678));
}

/// Table 43-23: ESI is set by software or by the error-passive state.
/// Verifies MCU-024.
#[test]
fn error_state_indicator() {
    for (ecr, written, seen) in [(0, 0, 0), (128, 0, ESI), (0, ESI, ESI), (128, ESI, ESI)] {
        let mut rig = pair(&Setup { ecr, ..PLAIN }, &PLAIN);
        listen(&mut rig, 1, mb64(4), 0x100);
        send(
            &mut rig,
            0,
            mb64(1),
            EDL | written | 8 << 16,
            0x100,
            &[1, 2],
        );
        rig.run(MS);
        assert_eq!(rig.rd(1, IFLAG1), 1 << 4);
        assert_eq!(rig.rd(1, mb64(4)) & ESI, seen, "TEC {ecr}, {written:#x}");
    }
}

/// A frame with RTR is always classic, and classic frames still pass between CAN FD nodes.
/// Verifies MCU-024.
#[test]
fn classic_and_remote_frames_between_fd_nodes() {
    let mut rig = pair(&PLAIN, &PLAIN);
    listen(&mut rig, 1, mb64(4), 0x555);
    send(
        &mut rig,
        0,
        mb64(1),
        5 << 16,
        0x555,
        &[0x4865_6C6C, 0x6F00_0000],
    );
    // "Hello" with 0x555 has 84 bits, as in the classic tests.
    rig.run(84 * BIT);
    assert_eq!(rig.rd(0, IFLAG1), 1 << 1);
    // Both CRC registers show the CRC of a classic frame.
    assert_eq!(rig.rd(0, CRCR), 1 << 16 | 0x2619);
    assert_eq!(rig.rd(0, FDCRC), 1 << 24 | 0x2619);
    rig.run(2 * BIT);
    assert_eq!(rig.rd(1, mb64(4)) >> 16, 0x0205);
    send(&mut rig, 0, mb64(2), EDL | BRS | 1 << 20, 0x555, &[]);
    rig.run(MS);
    let log = rig.can.as_mut().unwrap().take_log();
    assert_eq!(log[1].frame.format, CanFormat::Classic);
    assert!(log[1].frame.remote);
}

/// Verifies MCU-024.
#[test]
fn transceiver_delay_compensation() {
    let tdc = Setup {
        fdctrl: SIZE_64 | 1 << 15 | 16 << 8,
        ..PLAIN
    };
    let mut rig = pair(&tdc, &PLAIN);
    // Only a frame with BRS is measured.
    send(&mut rig, 0, mb64(1), EDL | 8 << 16, 0x100, &[1, 2]);
    rig.run(MS);
    assert_eq!(rig.rd(0, FDCTRL) & 0x3F, 0);
    // No loop delay on this bus: the value is the offset, in cycles.
    send(&mut rig, 0, mb64(1), EDL | BRS | 8 << 16, 0x100, &[1, 2]);
    rig.run(MS);
    assert_eq!(rig.rd(0, FDCTRL), tdc.fdctrl | 16);
}

/// A classic node destroys CAN FD frames, and classic frames still pass.
/// Verifies MCU-024, BOARD-011, BOARD-015.
#[test]
fn classic_node_on_a_can_fd_network() {
    let mut rig = bus(3);
    fd_node(&mut rig, &PLAIN);
    fd_node(&mut rig, &PLAIN);
    classic_node(&mut rig);
    start(&mut rig);
    listen(&mut rig, 1, mb64(4), 0x100);
    listen(&mut rig, 2, 0xC0, 0x100);
    send(&mut rig, 0, mb64(1), 8 << 16, 0x100, &[1, 2]);
    rig.run(MS);
    assert_eq!((rig.rd(1, IFLAG1), rig.rd(2, IFLAG1)), (1 << 4, 1 << 4));
    rig.wr(1, IFLAG1, 1 << 4);
    rig.wr(2, IFLAG1, 1 << 4);
    // One attempt: the error comes long before the end of the frame.
    send(&mut rig, 0, mb64(1), EDL | 8 << 16, 0x100, &[1, 2]);
    rig.run(40 * BIT);
    assert_eq!(
        (rig.rd(0, ECR), rig.rd(1, ECR), rig.rd(2, ECR)),
        (8, 1 << 8, 1 << 8)
    );
    assert_eq!(rig.rd(0, ESR1) & 0xDC10_FC02, 0x8002, "BIT1ERR");
    assert_eq!(rig.rd(2, ESR1) & 0xDC10_FC02, 0x0402, "STFERR");
    // The sender repeats the frame until it is bus-off.
    rig.run(5 * MS);
    assert_ne!(rig.rd(0, ESR1) & 4, 0, "BOFFINT");
    assert_eq!((rig.rd(1, IFLAG1), rig.rd(2, IFLAG1)), (0, 0));
}

/// A listen-only classic node cannot disturb the others.
/// Verifies BOARD-015.
#[test]
fn silent_classic_node() {
    let mut rig = bus(3);
    fd_node(&mut rig, &PLAIN);
    fd_node(&mut rig, &PLAIN);
    let i = classic_node(&mut rig);
    rig.wr(i, CTRL1, CLASSIC | 1 << 3);
    start(&mut rig);
    listen(&mut rig, 1, mb64(4), 0x100);
    listen(&mut rig, 2, 0xC0, 0x100);
    send(&mut rig, 0, mb64(1), EDL | BRS | 8 << 16, 0x100, &[1, 2]);
    rig.run(MS);
    assert_eq!((rig.rd(0, IFLAG1), rig.rd(1, IFLAG1)), (1 << 1, 1 << 4));
    assert_eq!(rig.rd(2, IFLAG1), 0, "it cannot read the frame");
    assert_eq!(rig.rd(2, ESR1) & 0xFC02, 0x0402, "STFERR");
    assert_eq!(rig.rd(2, ECR), 0);
}

/// Errors in the data phase have flags, counters and an interrupt of their own.
/// Verifies MCU-024.
#[test]
fn data_phase_errors() {
    let masked = Setup {
        ctrl2: ISO | 1 << 31,
        ..PLAIN
    };
    let mut rig = pair(&masked, &PLAIN);
    listen(&mut rig, 1, mb64(4), 0x555);
    rig.can.as_mut().unwrap().inject(CanFault {
        bit: 100,
        error: CanError::Bit0,
    });
    send(
        &mut rig,
        0,
        mb64(1),
        EDL | BRS | 0xF << 16,
        0x555,
        &payload(),
    );
    // 16 nominal bits, BRS 1.7 us, bits 17 to 99 at 0.5 us, bit 100 with the switch back 0.8 us,
    // and 14 nominal bits of error flag and delimiter: 32 + 1.7 + 41.5 + 0.8 + 28 = 104 us.
    rig.run(104 * US - 1);
    assert_eq!(rig.rd(0, ECR), 0);
    rig.run(1);
    assert_eq!((rig.rd(0, ECR), rig.rd(1, ECR)), (0x0008_0008, 0x0100_0100));
    assert!(rig.irq_level(0, IRQ_ERROR));
    // BIT0ERR and STFERR, each also as a flag of the data phase.
    assert_eq!(rig.rd(0, ESR1) & 0xDC10_FC02, 0x4010_4002);
    assert_eq!(rig.rd(1, ESR1) & 0xDC10_FC02, 0x0410_0402);
    // The read cleared the error flags. Writing 1 clears ERRINT_FAST.
    assert_eq!(rig.rd(0, ESR1) & 0xDC10_FC02, 0x0010_0002);
    rig.wr(0, ESR1, 1 << 20);
    assert!(!rig.irq_level(0, IRQ_ERROR));
    // The repetition succeeds, and all counters go down by one.
    rig.run(400 * US);
    assert_eq!(rig.rd(1, IFLAG1), 1 << 4);
    assert_eq!((rig.rd(0, ECR), rig.rd(1, ECR)), (0x0007_0007, 0));
    // Software can only clear the counters of the data phase.
    freeze(&mut rig, 0);
    rig.wr(0, ECR, 0x0005_0009);
    assert_eq!(rig.rd(0, ECR), 0x0007_0009);
    rig.wr(0, ECR, 0);
    assert_eq!(rig.rd(0, ECR), 0);
}

/// Nodes with another data bit rate or the other CAN FD format do not understand each other.
/// Verifies MCU-024, BOARD-015.
#[test]
fn incompatible_can_fd_nodes() {
    let slow = Setup {
        fdcbt: SLOW_DATA,
        ..PLAIN
    };
    let original = Setup { ctrl2: 0, ..PLAIN };
    for (other, cs, passes) in [
        (&slow, EDL | BRS, false),
        // Without a rate switch the data bit rate does not matter.
        (&slow, EDL, true),
        (&original, EDL, false),
        (&original, 0, true),
    ] {
        let mut rig = pair(&PLAIN, other);
        listen(&mut rig, 1, mb64(4), 0x100);
        send(&mut rig, 0, mb64(1), cs | 8 << 16, 0x100, &[1, 2]);
        rig.run(MS);
        assert_eq!(rig.rd(1, IFLAG1) != 0, passes, "{cs:#x}");
        assert_eq!(rig.rd(0, ECR) == 0, passes);
    }
}

/// Verifies MCU-033.
#[test]
fn protocol_exception_is_reported() {
    let mut rig = pair(&PLAIN, &PLAIN);
    freeze(&mut rig, 1);
    rig.wr(1, MCR, FREEZE | 0x5F);
    rig.wr(1, CTRL2, 1 << 14);
    start(&mut rig);
    send(&mut rig, 0, mb64(1), 8 << 16, 0x100, &[1, 2]);
    rig.run(MS);
    assert!(rig.unsupported.is_empty());
    send(&mut rig, 0, mb64(1), EDL | 8 << 16, 0x100, &[1, 2]);
    rig.run(40 * BIT);
    assert!(rig.unsupported[0].contains("PREXCEN"));
}

/// Verifies MCU-024.
#[test]
fn loopback() {
    let setup = Setup {
        ctrl1: 1 << 12,
        ..PLAIN
    };
    let mut rig = Rig::default();
    fd_node(&mut rig, &setup);
    listen(&mut rig, 0, mb64(4), 0x555);
    start(&mut rig);
    send(
        &mut rig,
        0,
        mb64(1),
        EDL | BRS | 0xF << 16,
        0x555,
        &payload(),
    );
    rig.run(327 * US - 1);
    assert_eq!(rig.rd(0, IFLAG1), 0);
    rig.run(1);
    assert_eq!(rig.rd(0, IFLAG1), 1 << 1);
    rig.run(BIT);
    assert_eq!(rig.rd(0, IFLAG1), 1 << 1 | 1 << 4);
    assert_eq!(rig.rd(0, mb64(4) + 68), payload()[15]);
}

/// Verifies SNAP-005.
#[test]
fn state_survives_save_and_load_in_the_data_phase() {
    let mut rig = pair(&PLAIN, &PLAIN);
    listen(&mut rig, 1, mb64(4), 0x555);
    send(
        &mut rig,
        0,
        mb64(1),
        EDL | BRS | 0xF << 16,
        0x555,
        &payload(),
    );
    rig.run(200 * US);
    for i in 0..2 {
        let state = rig.models[i].save();
        let config = FlexCanConfig::mpc5748g(1, CanFidelity::Frame);
        let mut copy = Box::new(FlexCan::new(config));
        copy.load(&state).unwrap();
        assert_eq!(copy.save(), state);
        rig.models[i] = copy;
    }
    let state = rig.can.as_ref().unwrap().save();
    rig.can = Some(CanBus::load(&state).unwrap());
    rig.run(127 * US);
    assert_eq!(rig.rd(0, IFLAG1), 1 << 1);
    rig.run(2 * BIT);
    assert_eq!(rig.rd(1, mb64(4) + 68), payload()[15]);
}

/// A sender that leaves in the data phase destroys its frame.
/// Verifies BOARD-011.
#[test]
fn sender_vanishes_in_the_data_phase() {
    let mut rig = pair(&PLAIN, &PLAIN);
    send(
        &mut rig,
        0,
        mb64(1),
        EDL | BRS | 0xF << 16,
        0x555,
        &payload(),
    );
    // 32 + 1.7 + 0.5 * 40 us: bit 57 begins. Losing the clock takes the node off the bus.
    rig.run(53_700 * NS);
    rig.call(0, |m, c| m.clock_changed(CLOCK_OSCILLATOR, None, c));
    // The error is in bit 62: 45 bits of 0.5 us, 0.8 us, and 14 nominal bits.
    let end = 32_000 + 1_700 + 22_500 + 800 + 28_000;
    rig.run((end - 53_700) * NS - 1);
    assert_eq!(rig.rd(1, ECR), 0);
    rig.run(1);
    assert_eq!(rig.rd(1, ECR), 0x0100_0100);
}
