//! FlexCAN and CAN bus tests. Register values and field positions come from the MPC5744P
//! Reference Manual Rev. 6, chapter 45. CRC values were computed by polynomial long division
//! over 0xC599, apart from the implementation.

mod comms_support;
use comms_support::*;
use e200_memory::{BusErrorKind, Width};
use sim_kernel::SimTime;
use sim_peripherals::comms::can::{
    CanBus, CanError, CanFault, CanFrame, CanWire, Transceiver, crc15, stuff,
};
use sim_peripherals::comms::flexcan::*;
use sim_peripherals::{Peripheral, Port};

const MCR: u32 = 0x00;
const CTRL1: u32 = 0x04;
const TIMER: u32 = 0x08;
const ECR: u32 = 0x1C;
const ESR1: u32 = 0x20;
const IMASK1: u32 = 0x28;
const IFLAG1: u32 = 0x30;
const CTRL2: u32 = 0x34;
const CRCR: u32 = 0x44;
const RXFGMASK: u32 = 0x48;
const RXFIR: u32 = 0x4C;
/// 40 MHz / 5 = 8 MHz quantum, 16 quanta: 500 kbit/s, 2 us per bit.
const TIMING: u32 = 0x04DB_0006;
const BIT: u64 = 2 * US;

fn mb(n: u32) -> u32 {
    0x80 + 16 * n
}
fn id_std(id: u32) -> u32 {
    id << 18
}

fn node(rig: &mut Rig, fidelity: CanFidelity) -> usize {
    let i = rig.add(Box::new(FlexCan::new(FlexCanConfig::mpc5744p(fidelity))));
    rig.clock(i, CLOCK_OSCILLATOR, 40_000_000);
    i
}

/// Start-up sequence of the example firmware, up to freeze mode.
fn configure(rig: &mut Rig, i: usize, ctrl1: u32) {
    rig.wr(i, MCR, rig_mcr(rig, i) & !(1 << 31));
    rig.run(10 * US);
    assert_eq!(rig.rd(i, MCR) & 0x0910_0000, 0x0900_0000, "freeze mode");
    rig.wr(i, CTRL1, ctrl1);
    for n in 0..64 {
        rig.wr(i, mb(n), 0);
    }
    rig.wr(i, 0x10, 0x1FFF_FFFF);
}
fn rig_mcr(rig: &Rig, i: usize) -> u32 {
    rig.models[i].peek(MCR, Width::Word).unwrap()
}

/// Leaves freeze mode and waits until the node has seen 11 recessive bits.
fn start(rig: &mut Rig, i: usize, mcr: u32) {
    rig.wr(i, MCR, mcr);
    rig.run(20 * BIT);
    let frozen = if mcr >> 28 & 1 != 0 { 0x0900_0000 } else { 0 };
    assert_eq!(rig.rd(i, MCR) & 0x0910_0000, frozen);
}

fn pair(fidelity: CanFidelity, mcr: u32) -> Rig {
    let mut rig = Rig::default();
    match fidelity {
        CanFidelity::Frame => rig.can = Some(CanBus::new(2)),
        CanFidelity::Bit => rig.wire = Some(CanWire::new(&[Transceiver::default(); 2])),
    }
    for _ in 0..2 {
        let i = node(&mut rig, fidelity);
        configure(&mut rig, i, TIMING);
    }
    start(&mut rig, 0, mcr);
    start(&mut rig, 1, mcr);
    rig
}

fn send(rig: &mut Rig, i: usize, n: u32, id: u32, data: [u32; 2], dlc: u32) {
    rig.wr(i, mb(n) + 4, id_std(id));
    rig.wr(i, mb(n) + 8, data[0]);
    rig.wr(i, mb(n) + 12, data[1]);
    rig.wr(i, mb(n), 0x0C00_0000 | dlc << 16);
}
fn listen(rig: &mut Rig, i: usize, n: u32, id: u32) {
    rig.wr(i, mb(n) + 4, id_std(id));
    rig.wr(i, mb(n), 0x0400_0000);
}
const HELLO: [u32; 2] = [0x4865_6C6C, 0x6F00_0000];

#[test]
fn crc_and_stuffing_by_definition() {
    for (id, ext, data, crc, wire) in [
        (0x555, false, &b"Hello"[..], 0x2619, 84),
        (0x000, false, &[][..], 0x0000, 50),
        (0x014, false, &[1][..], 0x7753, 55),
        (0x123, false, &[0; 8][..], 0x044E, 122),
        (0x7FF, false, &[0xFF; 8][..], 0x4C89, 123),
        (0x18FF_1234, true, &[0x11, 0x22][..], 0x75EC, 83),
    ] {
        let f = CanFrame::data(id, ext, data).unwrap();
        assert_eq!(f.crc(), crc, "CRC of {id:#x}");
        assert_eq!(f.wire_bits(), wire, "length of {id:#x}");
    }
    // The CRC of a message followed by its CRC is zero.
    let f = CanFrame::data(0x2A5, false, &[0xDE, 0xAD]).unwrap();
    assert_eq!(crc15(&f.bits()), 0);
    // 34 zeros: a one after every fifth zero, 6 in total.
    assert_eq!(stuff(&[false; 34]).iter().filter(|b| **b).count(), 6);
}

/// Verifies MCU-008.
#[test]
fn reset_values() {
    let m = FlexCan::new(FlexCanConfig::mpc5744p(CanFidelity::Frame));
    for (offset, value) in [
        (MCR, 0xD890_000F),
        (CTRL1, 0),
        (ECR, 0),
        (ESR1, 0),
        (0x24, 0),
        (IMASK1, 0),
        (0x2C, 0),
        (IFLAG1, 0),
        (CTRL2, 0x0080_0000),
        (0x38, 0),
        (CRCR, 0),
        (0xAE0, 0x800C_0080),
        (0xAFC, 0),
    ] {
        assert_eq!(m.peek(offset, Width::Word), Some(value), "{offset:#x}");
    }
    let m = FlexCan::new(FlexCanConfig::mpc5748g(1, CanFidelity::Frame));
    assert_eq!(m.peek(CTRL2, Width::Word), Some(0x0060_0000));
    assert_eq!(m.peek(0x50, Width::Word), Some(0));
}

/// Verifies MCU-008, MCU-024, MCU-033.
#[test]
fn access_rules() {
    let mut rig = Rig::default();
    let i = node(&mut rig, CanFidelity::Frame);
    let kind = |r: &mut Rig, offset, write: bool| {
        r.call(i, |m, c| {
            if write {
                m.write(offset, Width::Word, 0, c).err()
            } else {
                m.read(offset, Width::Word, c).err()
            }
        })
        .map(|e| e.kind)
    };
    // Message buffers are not accessible in disable mode, and 0x0C is no register.
    assert_eq!(kind(&mut rig, mb(0), false), Some(BusErrorKind::Denied));
    assert_eq!(kind(&mut rig, 0x0C, false), Some(BusErrorKind::Denied));
    configure(&mut rig, i, TIMING);
    assert_eq!(kind(&mut rig, mb(0), false), None);
    // MECR is locked while CTRL2[ECRWRE] is 0.
    assert_eq!(kind(&mut rig, 0xAE0, true), Some(BusErrorKind::Denied));
    // Freeze-only fields and masks do not change in normal mode.
    start(&mut rig, i, 0x0000_003F);
    assert_eq!(kind(&mut rig, 0x10, true), Some(BusErrorKind::Denied));
    rig.wr(i, CTRL1, 0xFFFF_4000);
    assert_eq!(rig.rd(i, CTRL1), TIMING | 0x4000);
    rig.wr(i, MCR, 0x0002_0020);
    assert_eq!(rig.rd(i, MCR), 0x0000_003F);

    let mut rig = Rig::default();
    let i = rig.add(Box::new(FlexCan::new(FlexCanConfig::mpc5748g(
        0,
        CanFidelity::Frame,
    ))));
    let e = rig
        .call(i, |m, c| m.read(0xB00, Width::Word, c))
        .unwrap_err();
    assert!(matches!(e.kind, BusErrorKind::Unsupported { .. }));
}

/// Verifies MCU-024.
#[test]
fn mode_handshakes() {
    let mut rig = Rig::default();
    let i = node(&mut rig, CanFidelity::Frame);
    rig.wr_w(i, MCR, Width::Byte, 0x50);
    // LPMACK stays for up to 2 CAN bits. Reset timing: 4 quanta of 25 ns per bit.
    assert_eq!(rig.rd(i, MCR) & 1 << 20, 1 << 20);
    rig.run(200 * NS);
    assert_eq!(rig.rd(i, MCR), 0x5980_000F);
    // Soft reset keeps CTRL1 and completes by itself.
    rig.wr(i, CTRL1, TIMING);
    rig.wr(i, IMASK1, 0xFF);
    rig.wr(i, MCR, 0x5200_003F);
    assert_eq!(rig.rd(i, MCR) >> 25 & 1, 1);
    rig.run(2 * BIT);
    assert_eq!(rig.rd(i, MCR), 0x5980_000F);
    assert_eq!((rig.rd(i, CTRL1), rig.rd(i, IMASK1)), (TIMING, 0));
    // Debug freeze needs MCR[FRZ].
    rig.wr(i, MCR, 0x4000_000F);
    rig.run(20 * BIT);
    assert_eq!(rig.rd(i, MCR) >> 24 & 1, 0);
    rig.call(i, |m, c| m.freeze(true, c));
    rig.run(BIT);
    assert_eq!(rig.rd(i, MCR) >> 24 & 1, 1);
}

/// The FlexCAN example: "Hello" with identifier 0x555.
fn hello(fidelity: CanFidelity) {
    let mut rig = pair(fidelity, 0x3F);
    listen(&mut rig, 1, 4, 0x555);
    rig.wr(1, IMASK1, 1 << 4);
    let t0 = rig.now.as_ps();
    send(&mut rig, 0, 0, 0x555, HELLO, 5);
    // 84 bits of 2 us. The transmitter's flag rises at the end of EOF.
    rig.run(84 * BIT - 2 * US);
    assert_eq!(rig.rd(0, IFLAG1), 0);
    rig.run(3 * US);
    assert_eq!(rig.rd(0, IFLAG1), 1);
    // CODE is INACTIVE again. DLC is unchanged.
    assert_eq!(rig.rd(0, mb(0)) >> 16, 0x0805);
    assert_eq!(rig.rd(0, CRCR), 0x2619);
    rig.run(3 * US);
    assert!(rig.irq_level(1, sim_peripherals::IrqLine(9)));
    assert_eq!(rig.rd(1, IFLAG1), 1 << 4);
    let cs = rig.rd(1, mb(4));
    assert_eq!(cs >> 16, 0x0205);
    assert_eq!(rig.rd(1, mb(4) + 4), id_std(0x555));
    assert_eq!([rig.rd(1, mb(4) + 8), rig.rd(1, mb(4) + 12)], HELLO);
    rig.wr(1, IFLAG1, 1 << 4);
    assert!(!rig.irq_level(1, sim_peripherals::IrqLine(9)));
    assert_eq!(rig.rd(1, ECR), 0);
    // Both nodes started their timers 20 bits apart, and stamp the second identifier bit.
    let stamps = [rig.rd(0, mb(0)) & 0xFFFF, cs & 0xFFFF];
    assert_eq!(stamps[0], stamps[1] + 20);
    assert!(t0 > 0);
}
/// Verifies MCU-024.
#[test]
fn hello_frame_level() {
    hello(CanFidelity::Frame);
}
/// Verifies BOARD-012, MCU-024.
#[test]
fn hello_bit_level() {
    hello(CanFidelity::Bit);
}

/// Verifies BOARD-014.
#[test]
fn frame_level_needs_few_events() {
    let mut rig = pair(CanFidelity::Frame, 0x3F);
    listen(&mut rig, 1, 4, 0x555);
    let before = rig.events;
    send(&mut rig, 0, 0, 0x555, HELLO, 5);
    rig.run(MS);
    // Start, end, two intermission ends and one move-in: far below 84 bits.
    assert!(rig.events - before <= 6, "{}", rig.events - before);
    assert!(CanBus::FIDELITY_NOTE.contains("no pin-level timing"));
    assert!(rig.outputs.iter().all(|o| o.3), "TX pin stays recessive");
}

/// Waveform of the zero frame: 34 zeros stuffed to 40 bits, acknowledged in bit 41.
/// Verifies BOARD-012, BOARD-013.
#[test]
fn bit_level_waveform() {
    let mut rig = pair(CanFidelity::Bit, 0x3F);
    let first = rig.outputs.len();
    send(&mut rig, 0, 0, 0, [0, 0], 0);
    rig.run(MS);
    let all: Vec<_> = rig.outputs[first..].to_vec();
    let tx: Vec<(u64, bool)> = all
        .iter()
        .filter(|o| o.1 == 0)
        .map(|o| (o.0.as_ps(), o.3))
        .collect();
    let t0 = tx[0].0;
    let mut want = vec![(0, false)];
    for k in 0..6 {
        want.push((6 * k + 5, true));
        want.push((6 * k + 6, false));
    }
    want.push((40, true));
    let got: Vec<(u64, bool)> = tx.iter().map(|e| ((e.0 - t0) / BIT, e.1)).collect();
    assert_eq!(got, want);
    assert!(tx.iter().all(|e| (e.0 - t0).is_multiple_of(BIT)));
    // The receiver synchronizes to the SOF edge and drives the ACK slot, bit 41.
    let ack: Vec<_> = all
        .iter()
        .filter(|o| o.1 == 1)
        .map(|o| (o.0.as_ps() - t0, o.3))
        .collect();
    assert_eq!(ack, [(41 * BIT, false), (42 * BIT, true)]);
    assert_eq!(rig.rd(0, IFLAG1), 1);
}

fn arbitration(fidelity: CanFidelity) {
    let mut rig = pair(fidelity, 0x3F);
    listen(&mut rig, 0, 5, 0x0F0);
    listen(&mut rig, 1, 5, 0x100);
    send(&mut rig, 0, 0, 0x100, [1, 0], 8);
    send(&mut rig, 1, 0, 0x0F0, [2, 0], 8);
    rig.run(250 * US + 8 * US);
    // 0x0F0 is lower and wins. The loser retries at once.
    assert_eq!((rig.rd(0, IFLAG1), rig.rd(1, IFLAG1)), (1 << 5, 1));
    assert_eq!(rig.rd(0, mb(5) + 8), 2);
    rig.run(300 * US);
    assert_eq!(rig.rd(0, IFLAG1), 1 << 5 | 1);
    assert_eq!(rig.rd(1, IFLAG1), 1 << 5 | 1);
    // Losing arbitration is no error.
    assert_eq!((rig.rd(0, ECR), rig.rd(1, ECR)), (0, 0));
    assert_eq!(rig.rd(0, ESR1) & 0xFC00, 0);
}
#[test]
fn arbitration_frame_level() {
    arbitration(CanFidelity::Frame);
}
/// Verifies BOARD-012.
#[test]
fn arbitration_bit_level() {
    arbitration(CanFidelity::Bit);
}

/// Verifies MCU-024.
#[test]
fn internal_arbitration_order() {
    // (CTRL1 extra, MCR extra, expected order of mailboxes)
    for (ctrl1, mcr, order) in [
        (0, 0, [2, 3, 1]),
        (0x10, 0, [1, 2, 3]),
        // LPRIOEN: PRIO is compared before the identifier.
        (0, 1 << 13, [3, 1, 2]),
    ] {
        let mut rig = Rig {
            can: Some(CanBus::new(2)),
            ..Default::default()
        };
        for _ in 0..2 {
            let i = node(&mut rig, CanFidelity::Frame);
            configure(&mut rig, i, TIMING | ctrl1);
        }
        for (n, id, prio) in [(1, 0x300, 1), (2, 0x100, 2), (3, 0x200, 0)] {
            rig.wr(0, mb(n) + 4, prio << 29 | id_std(id));
            rig.wr(0, mb(n), 0x0C00_0000);
        }
        start(&mut rig, 1, 0x3F);
        rig.wr(0, MCR, 0x3F | mcr);
        rig.run(2 * MS);
        let sent: Vec<u32> = rig
            .can
            .as_mut()
            .unwrap()
            .take_log()
            .iter()
            .map(|o| match o.frame.id {
                0x300 => 1,
                0x100 => 2,
                _ => 3,
            })
            .collect();
        assert_eq!(sent, order);
    }
}

/// Verifies MCU-024.
#[test]
fn masks_and_reception_queue() {
    // IRMQ: two mailboxes with one identifier queue up, then the last one overruns.
    let mut rig = pair(CanFidelity::Frame, 0x5000_003F);
    rig.run(20 * US);
    rig.wr(1, MCR, 0x5001_003F);
    for n in 0..64 {
        rig.wr(1, 0x880 + 4 * n, 0x1FFF_FFFF);
    }
    // Mailbox 9 accepts 0x120 to 0x127.
    rig.wr(1, 0x880 + 36, id_std(0x7F8));
    listen(&mut rig, 1, 2, 0x555);
    listen(&mut rig, 1, 5, 0x555);
    listen(&mut rig, 1, 9, 0x120);
    start(&mut rig, 0, 0x3F);
    start(&mut rig, 1, 0x0001_003F);
    for k in 1..=3 {
        send(&mut rig, 0, 0, 0x555, [k, 0], 4);
        rig.run(300 * US);
    }
    assert_eq!(rig.rd(1, mb(2) + 8), 1);
    assert_eq!(rig.rd(1, mb(5) + 8), 3);
    assert_eq!(rig.rd(1, mb(5)) >> 24, 0x6, "OVERRUN");
    send(&mut rig, 0, 0, 0x125, [7, 0], 4);
    rig.run(300 * US);
    assert_eq!(rig.rd(1, mb(9) + 4), id_std(0x125), "stored identifier");
    send(&mut rig, 0, 0, 0x128, [7, 0], 4);
    rig.wr(1, IFLAG1, u32::MAX);
    rig.run(300 * US);
    assert_eq!(rig.rd(1, IFLAG1), 0, "0x128 is outside the mask");
}

/// Verifies MCU-024.
#[test]
fn lock_holds_a_new_frame_back() {
    let mut rig = pair(CanFidelity::Frame, 0x3F);
    listen(&mut rig, 1, 4, 0x555);
    send(&mut rig, 0, 0, 0x555, [1, 0], 4);
    rig.run(300 * US);
    // Reading C/S locks mailbox 4.
    assert_eq!(rig.rd(1, mb(4)) >> 24, 2);
    rig.wr(1, IFLAG1, 1 << 4);
    send(&mut rig, 0, 0, 0x555, [2, 0], 4);
    rig.run(300 * US);
    assert_eq!((rig.rd(1, IFLAG1), rig.rd(1, mb(4) + 8)), (0, 1));
    // Reading TIMER unlocks it. The mailbox was serviced, so its code stays FULL.
    rig.rd(1, TIMER);
    assert_eq!((rig.rd(1, IFLAG1), rig.rd(1, mb(4) + 8)), (1 << 4, 2));
    assert_eq!(rig.rd(1, mb(4)) >> 24, 2);
}

/// Verifies MCU-024.
#[test]
fn receive_fifo() {
    let mut rig = pair(CanFidelity::Frame, 0x5000_003F);
    rig.run(20 * US);
    // RFEN, 8 filters of format A. Element 0: 0x111. Element 3: 0x55x.
    rig.wr(1, MCR, 0x7000_003F);
    rig.wr(1, RXFGMASK, u32::MAX);
    for e in 0..8 {
        rig.wr(1, 0xE0 + 4 * e, 0x111 << 19);
    }
    rig.wr(1, 0xE0 + 12, 0x555 << 19);
    start(&mut rig, 0, 0x3F);
    start(&mut rig, 1, 0x2000_003F);
    rig.wr(1, IMASK1, 1 << 5);
    for k in 1..=7 {
        send(&mut rig, 0, 0, 0x555, [k, 0], 4);
        rig.run(300 * US);
        let want = match k {
            1..=4 => 0x20,
            5..=6 => 0x60,
            _ => 0xE0,
        };
        assert_eq!(rig.rd(1, IFLAG1), want, "after frame {k}");
    }
    assert!(rig.irq_level(1, sim_peripherals::IrqLine(9)));
    for k in 1..=6 {
        assert_eq!(rig.rd(1, 0x88), k);
        assert_eq!(rig.rd(1, RXFIR), 3);
        rig.wr(1, IFLAG1, 0x20);
    }
    assert_eq!(rig.rd(1, IFLAG1), 0xC0);
    // Format B: element 1, second half, is filter 3. Format C: element 0, part 2.
    for (idam, filters, hit) in [
        (1, [0xFFFF_FFFF, 0xFFFF_0000 | 0x555 << 3], 3),
        (2, [0xFFFF_AAFF, 0xFFFF_FFFF], 2),
    ] {
        rig.wr(1, MCR, 0x7000_003F);
        rig.run(20 * US);
        rig.wr(1, MCR, 0x7000_003F | idam << 8);
        for e in 0..8 {
            rig.wr(1, 0xE0 + 4 * e, u32::MAX);
        }
        rig.wr(1, 0xE0, filters[0]);
        rig.wr(1, 0xE4, filters[1]);
        start(&mut rig, 1, 0x2000_003F | idam << 8);
        send(&mut rig, 0, 0, 0x555, [9, 0], 4);
        rig.run(300 * US);
        assert_eq!(rig.rd(1, RXFIR), hit);
        rig.wr(1, IFLAG1, 0xE0);
    }
}

/// Verifies MCU-024.
#[test]
fn remote_request_is_answered() {
    let mut rig = pair(CanFidelity::Frame, 0x3F);
    rig.wr(1, mb(3) + 4, id_std(0x321));
    rig.wr(1, mb(3) + 8, 0xCAFE_F00D);
    rig.wr(1, mb(3), 0x0A04_0000);
    // A remote frame leaves its own mailbox as an empty receive buffer.
    rig.wr(0, mb(1) + 4, id_std(0x321));
    rig.wr(0, mb(1), 0x0C10_0000);
    rig.run(400 * US);
    assert_eq!(rig.rd(0, mb(1)) >> 24, 2);
    assert_eq!(rig.rd(0, mb(1) + 8), 0xCAFE_F00D);
    assert_eq!(rig.rd(1, mb(3)) >> 24, 0xA);
}

/// Verifies MCU-024.
#[test]
fn abort() {
    let mut rig = pair(CanFidelity::Frame, 0x5000_003F);
    rig.run(20 * US);
    rig.wr(0, MCR, 0x5000_103F);
    start(&mut rig, 0, 0x103F);
    start(&mut rig, 1, 0x3F);
    send(&mut rig, 0, 0, 0x100, [0, 0], 8);
    send(&mut rig, 0, 1, 0x200, [0, 0], 8);
    rig.run(10 * US);
    // Mailbox 0 is on the bus: the request waits and the frame completes.
    rig.wr(0, mb(0), 0x0900_0000);
    // Mailbox 1 has not started: it is aborted at once.
    rig.wr(0, mb(1), 0x0900_0000);
    assert_eq!(rig.rd(0, IFLAG1), 2);
    assert_eq!(rig.rd(0, mb(1)) >> 24, 9);
    rig.run(300 * US);
    assert_eq!(rig.rd(0, IFLAG1), 3);
    assert_eq!(rig.rd(0, mb(0)) >> 24, 8);
    // Without an acknowledge the frame fails, and then the abort takes effect.
    rig.wr(0, IFLAG1, 3);
    rig.wr(1, MCR, 0x5000_003F);
    rig.run(10 * US);
    send(&mut rig, 0, 0, 0x100, [0, 0], 8);
    rig.run(10 * US);
    rig.wr(0, mb(0), 0x0900_0000);
    rig.run(300 * US);
    assert_eq!(rig.rd(0, mb(0)) >> 24, 9);
    assert_eq!(rig.rd(0, IFLAG1), 1);
}

fn lonely_node(fidelity: CanFidelity) {
    let mut rig = Rig::default();
    match fidelity {
        CanFidelity::Frame => rig.can = Some(CanBus::new(1)),
        CanFidelity::Bit => rig.wire = Some(CanWire::new(&[Transceiver::default()])),
    }
    let i = node(&mut rig, fidelity);
    configure(&mut rig, i, TIMING);
    start(&mut rig, i, 0x3F);
    send(&mut rig, i, 0, 0x555, HELLO, 5);
    rig.run(300 * US);
    let esr = rig.rd(i, ESR1);
    assert_eq!(esr & 0xFC02, 0x2002, "ACKERR and ERRINT");
    assert_eq!(rig.rd(i, ECR), 8);
    // ACK errors take the node to error-passive and no further.
    rig.run(20 * MS);
    assert_eq!(rig.rd(i, ECR), 128);
    assert_eq!(rig.rd(i, ESR1) & 0x30, 0x10);
    assert_eq!(rig.rd(i, IFLAG1), 0);
}
/// Verifies MCU-024.
#[test]
fn lonely_node_frame_level() {
    lonely_node(CanFidelity::Frame);
}
/// Verifies BOARD-012, MCU-024.
#[test]
fn lonely_node_bit_level() {
    lonely_node(CanFidelity::Bit);
}

/// Verifies MCU-024.
#[test]
fn bus_off_and_recovery_frame_level() {
    let mut rig = pair(CanFidelity::Frame, 0x3F);
    listen(&mut rig, 1, 4, 0x555);
    for _ in 0..32 {
        rig.can.as_mut().unwrap().inject(CanFault {
            bit: 20,
            error: CanError::Bit0,
        });
    }
    send(&mut rig, 0, 0, 0x555, HELLO, 5);
    // 32 failures of 8 points exceed 255.
    rig.run(4 * MS);
    assert_eq!(rig.rd(0, ESR1) & 0x24, 0x24, "bus-off and BOFFINT");
    assert_eq!(rig.rd(1, IFLAG1), 0);
    // Recovery: 128 times 11 bits of 2 us are 2.816 ms, and then the frame goes out.
    rig.run(3 * MS);
    assert_eq!(rig.rd(0, ESR1) & 0x30, 0);
    assert_eq!(rig.rd(0, ECR), 0);
    assert_eq!(rig.rd(1, IFLAG1), 1 << 4);
}

/// Verifies BOARD-012, MCU-024.
#[test]
fn bus_off_and_recovery_bit_level() {
    let mut rig = pair(CanFidelity::Bit, 0x3F);
    send(&mut rig, 0, 0, 0x555, HELLO, 5);
    rig.run(50 * US);
    let t = rig.now;
    // A bus stuck recessive makes every SOF of this node a bit error.
    rig.wire.as_mut().unwrap().force(t, Some(true));
    rig.run(20 * MS);
    assert_ne!(rig.rd(0, ESR1) & 0x4, 0, "BOFFINT");
    let t = rig.now;
    rig.wire.as_mut().unwrap().force(t, None);
    rig.run(4 * MS);
    assert_eq!(rig.rd(0, IFLAG1), 1);
    assert_eq!(rig.rd(0, ESR1) & 0x30, 0);
}

/// Verifies BOARD-012.
#[test]
fn corrupted_bit_is_repeated() {
    let mut rig = pair(CanFidelity::Bit, 0x3F);
    listen(&mut rig, 1, 4, 0x555);
    send(&mut rig, 0, 0, 0x555, HELLO, 5);
    // One dominant pulse over a recessive data bit.
    rig.run(70 * US);
    let t = rig.now;
    rig.wire.as_mut().unwrap().force(t, Some(false));
    rig.run(4 * US);
    let t = rig.now;
    rig.wire.as_mut().unwrap().force(t, None);
    rig.run(500 * US);
    assert_eq!((rig.rd(0, IFLAG1), rig.rd(1, IFLAG1)), (1, 1 << 4));
    // One failure (+8) and one success (-1).
    assert_eq!(rig.rd(0, ECR), 7);
    assert_ne!(rig.rd(0, ESR1) & 0xC000, 0);
}

/// Verifies MCU-024.
#[test]
fn loopback_and_self_reception() {
    for fidelity in [CanFidelity::Frame, CanFidelity::Bit] {
        for srxdis in [false, true] {
            let mut rig = Rig::default();
            let i = node(&mut rig, fidelity);
            configure(&mut rig, i, TIMING | 1 << 12);
            listen(&mut rig, i, 4, 0x555);
            let outputs = rig.outputs.len();
            start(&mut rig, i, 0x3F | u32::from(srxdis) << 17);
            send(&mut rig, i, 0, 0x555, HELLO, 5);
            rig.run(300 * US);
            let want = if srxdis { 1 } else { 0x11 };
            assert_eq!(rig.rd(i, IFLAG1), want, "{fidelity:?}");
            assert_eq!(rig.outputs.len(), outputs, "TX pin stays recessive");
            assert_eq!(rig.rd(i, ESR1) & 0xFC00, 0);
        }
    }
}

/// Verifies MCU-024.
#[test]
fn listen_only_never_acknowledges() {
    for fidelity in [CanFidelity::Frame, CanFidelity::Bit] {
        let mut rig = Rig::default();
        match fidelity {
            CanFidelity::Frame => rig.can = Some(CanBus::new(2)),
            CanFidelity::Bit => rig.wire = Some(CanWire::new(&[Transceiver::default(); 2])),
        }
        for ctrl1 in [TIMING, TIMING | 1 << 3] {
            let i = node(&mut rig, fidelity);
            configure(&mut rig, i, ctrl1);
        }
        start(&mut rig, 0, 0x3F);
        start(&mut rig, 1, 0x3F);
        listen(&mut rig, 1, 4, 0x555);
        send(&mut rig, 0, 0, 0x555, HELLO, 5);
        rig.run(250 * US);
        assert_eq!(rig.rd(0, ECR), 8, "{fidelity:?}: ACK error");
        assert_eq!(rig.rd(1, ESR1) & 0xFC30, 0x4010, "BIT0ERR, passive");
        assert_eq!((rig.rd(1, IFLAG1), rig.rd(1, ECR)), (0, 0));
    }
}

#[test]
fn different_bit_rate_breaks_traffic() {
    for fidelity in [CanFidelity::Frame, CanFidelity::Bit] {
        let mut rig = Rig::default();
        match fidelity {
            CanFidelity::Frame => rig.can = Some(CanBus::new(2)),
            CanFidelity::Bit => rig.wire = Some(CanWire::new(&[Transceiver::default(); 2])),
        }
        // Node 1 runs at 250 kbit/s.
        for ctrl1 in [TIMING, 0x09DB_0006] {
            let i = node(&mut rig, fidelity);
            configure(&mut rig, i, ctrl1);
        }
        start(&mut rig, 0, 0x3F);
        rig.wr(1, MCR, 0x3F);
        rig.run(60 * US);
        listen(&mut rig, 1, 4, 0x555);
        send(&mut rig, 0, 0, 0x555, HELLO, 5);
        rig.run(300 * US);
        assert_eq!((rig.rd(0, IFLAG1), rig.rd(1, IFLAG1)), (0, 0));
        assert_ne!(rig.rd(0, ECR), 0, "{fidelity:?}");
    }
}

/// Oscillators 0.5 % apart: resynchronization keeps the frame readable.
/// Verifies BOARD-012, BOARD-013.
#[test]
fn resynchronization_tolerates_drift() {
    let mut rig = Rig {
        wire: Some(CanWire::new(
            &[Transceiver {
                tx_delay_ps: 100 * NS,
                rx_delay_ps: 120 * NS,
                standby: false,
            }; 2],
        )),
        ..Default::default()
    };
    for hz in [40_000_000, 40_200_000] {
        let i = node(&mut rig, CanFidelity::Bit);
        rig.clock(i, CLOCK_OSCILLATOR, hz);
        configure(&mut rig, i, TIMING | 0x80);
    }
    start(&mut rig, 0, 0x3F);
    start(&mut rig, 1, 0x3F);
    listen(&mut rig, 1, 4, 0x123);
    send(&mut rig, 0, 0, 0x123, [0, 0], 8);
    rig.run(400 * US);
    assert_eq!((rig.rd(0, IFLAG1), rig.rd(1, IFLAG1)), (1, 1 << 4));
    assert_eq!((rig.rd(0, ECR), rig.rd(1, ECR)), (0, 0));
}

#[test]
fn state_survives_save_and_load_mid_frame() {
    for fidelity in [CanFidelity::Frame, CanFidelity::Bit] {
        let mut rig = pair(fidelity, 0x3F);
        listen(&mut rig, 1, 4, 0x555);
        send(&mut rig, 0, 0, 0x555, HELLO, 5);
        rig.run(71 * US);
        for i in 0..2 {
            let state = rig.models[i].save();
            let mut copy = Box::new(FlexCan::new(FlexCanConfig::mpc5744p(fidelity)));
            copy.load(&state).unwrap();
            assert_eq!(copy.save(), state);
            assert!(copy.load(&state[1..]).is_err());
            rig.models[i] = copy;
        }
        if let Some(b) = &rig.can {
            rig.can = Some(CanBus::load(&b.save()).unwrap());
        }
        if let Some(w) = &rig.wire {
            rig.wire = Some(CanWire::load(&w.save()).unwrap());
        }
        rig.run(200 * US);
        assert_eq!((rig.rd(0, IFLAG1), rig.rd(1, IFLAG1)), (1, 1 << 4));
        assert_eq!([rig.rd(1, mb(4) + 8), rig.rd(1, mb(4) + 12)], HELLO);
    }
}

/// Verifies MCU-024.
#[test]
fn fifo_dma_request_mpc5748g() {
    let mut rig = Rig {
        can: Some(CanBus::new(2)),
        ..Default::default()
    };
    node(&mut rig, CanFidelity::Frame);
    configure(&mut rig, 0, TIMING);
    let i = rig.add(Box::new(FlexCan::new(FlexCanConfig::mpc5748g(
        0,
        CanFidelity::Frame,
    ))));
    rig.clock(i, CLOCK_OSCILLATOR, 40_000_000);
    configure(&mut rig, 1, TIMING);
    // RFEN and DMA. All elements accept 0x555.
    rig.wr(1, MCR, 0x7000_803F);
    for e in 0..8 {
        rig.wr(1, 0xE0 + 4 * e, 0x555 << 19);
    }
    start(&mut rig, 0, 0x3F);
    start(&mut rig, 1, 0x2000_803F);
    send(&mut rig, 0, 0, 0x555, HELLO, 5);
    rig.run(200 * US);
    assert_eq!(rig.rd(1, IFLAG1), 0x20);
    assert_eq!(rig.rd(1, 0x88), HELLO[0]);
    // The read of 0x8C ends the DMA transfer and clears BUF5I.
    assert_eq!(rig.rd(1, 0x8C), HELLO[1]);
    assert_eq!(rig.rd(1, IFLAG1), 0);
    let _ = (Port(0), SimTime::ZERO);
}
