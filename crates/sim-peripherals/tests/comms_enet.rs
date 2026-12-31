//! Ethernet MAC tests. Line times: 100 Mbit/s is 80 ns per byte, with 8 bytes of preamble.

mod comms_support;
use comms_support::*;
use e200_memory::{BusErrorKind, Width};
use sim_peripherals::Peripheral;
use sim_peripherals::comms::enet::*;

const EIR: u32 = 0x4;
const EIMR: u32 = 0x8;
const RDAR: u32 = 0x10;
const TDAR: u32 = 0x14;
const ECR: u32 = 0x24;
const MMFR: u32 = 0x40;
const MSCR: u32 = 0x44;
const MIBC: u32 = 0x64;
const RCR: u32 = 0x84;
const TCR: u32 = 0xC4;
const PALR: u32 = 0xE4;
const PAUR: u32 = 0xE8;
const OPD: u32 = 0xEC;
const IALR: u32 = 0x11C;
const GALR: u32 = 0x124;
const GAUR: u32 = 0x120;
const TFWR: u32 = 0x144;
const RDSR: u32 = 0x180;
const TDSR: u32 = 0x184;
const MRBR: u32 = 0x188;
const RACC: u32 = 0x1C4;

const BABR: u32 = 0x4000_0000;
const GRA: u32 = 0x1000_0000;
const TXF: u32 = 0x0800_0000;
const TXB: u32 = 0x0400_0000;
const RXF: u32 = 0x0200_0000;
const RXB: u32 = 0x0100_0000;
const MII: u32 = 0x0080_0000;
const EBERR: u32 = 0x0040_0000;
const PLR: u32 = 0x0004_0000;
const WAKEUP: u32 = 0x0002_0000;

const ENHANCED: u32 = 0x10;
const ENABLE: u32 = 2;
/// MAX_FL 1518 and MII mode.
const RCR_MII: u32 = 1518 << 16 | 4;
const FULL_DUPLEX: u32 = 4;

const RAM: u32 = 0x4000_0000;
const TX_RING: u32 = RAM;
const RX_RING: u32 = RAM + 0x400;
const TX_DATA: u32 = RAM + 0x1000;
const RX_DATA: u32 = RAM + 0x4000;
const MAC: [u8; 6] = [0x00, 0x04, 0x9F, 0x22, 0x0E, 0xB0];
const PEER: [u8; 6] = [0x54, 0xEE, 0x75, 0x7A, 0xD0, 0x89];

const PHY: PhyConfig = PhyConfig {
    address: 3,
    id: 0x1234_5678,
};

fn poke(rig: &mut Rig, at: u32, bytes: &[u8]) {
    let at = (at - RAM) as usize;
    rig.ram[at..at + bytes.len()].copy_from_slice(bytes);
}
fn look(rig: &Rig, at: u32, n: usize) -> Vec<u8> {
    let at = (at - RAM) as usize;
    rig.ram[at..at + n].to_vec()
}
fn half(rig: &Rig, at: u32) -> u32 {
    look(rig, at, 2)
        .iter()
        .fold(0, |v, b| v << 8 | u32::from(*b))
}
/// Writes the first eight bytes of a descriptor.
fn descriptor(rig: &mut Rig, at: u32, status: u16, length: usize, data: u32) {
    let head = u64::from(status) << 48 | (length as u64) << 32 | u64::from(data);
    poke(rig, at, &head.to_be_bytes());
}

/// A MAC with one legacy ring each way: `n` receive buffers of 0x600 bytes, 100 Mbit/s MII.
fn configured(config: EnetConfig, rcr: u32, tcr: u32) -> Rig {
    let mut rig = Rig {
        ram_base: RAM,
        ram: vec![0; 0x8000],
        ..Rig::default()
    };
    rig.add(Box::new(Enet::new(config)));
    rig.clock(0, CLOCK_LINE, 25_000_000);
    rig.clock(0, CLOCK_MODULE, 50_000_000);
    for (r, v) in [
        (PALR, 0x0004_9F22),
        (PAUR, 0x0EB0_0000),
        (MIBC, 0),
        (RCR, rcr),
        (TCR, tcr),
        (RDSR, RX_RING),
        (TDSR, TX_RING),
        (MRBR, 0x600),
        (EIMR, 0x7FFF_8000),
    ] {
        rig.wr(0, r, v);
    }
    for i in 0..2 {
        let wrap = if i == 1 { 0x2000 } else { 0 };
        let data = RX_DATA + i * 0x600;
        descriptor(&mut rig, RX_RING + 8 * i, 0x8000 | wrap, 0, data);
    }
    rig
}
fn rig() -> Rig {
    let mut rig = configured(EnetConfig::mpc5744p(Some(PHY)), RCR_MII, FULL_DUPLEX);
    rig.wr(0, ECR, ENABLE);
    rig.wr(0, RDAR, 0);
    rig
}

fn body(to: [u8; 6], kind: u16, payload: &[u8]) -> Vec<u8> {
    let mut f = to.to_vec();
    f.extend(PEER);
    f.extend(kind.to_be_bytes());
    f.extend(payload);
    f
}
fn sealed(mut f: Vec<u8>) -> Vec<u8> {
    f.resize(f.len().max(60), 0);
    let fcs = crc32(&f);
    f.extend(fcs.to_le_bytes());
    f
}
fn receive(rig: &mut Rig, frame: &[u8]) {
    rig.call(0, |m, c| m.frame(0, frame, c));
}
fn send(rig: &mut Rig, frame: &[u8]) {
    poke(rig, TX_DATA, frame);
    descriptor(rig, TX_RING, 0xAC00, frame.len(), TX_DATA);
    rig.wr(0, TDAR, 0);
}

#[test]
fn crc_check_value() {
    // Published check value of CRC-32 for the digits 1 to 9.
    assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
}

/// Verifies MCU-008.
#[test]
fn reset_values() {
    let mut rig = Rig::default();
    let p = rig.add(Box::new(Enet::new(EnetConfig::mpc5744p(None))));
    let g = rig.add(Box::new(Enet::new(EnetConfig::mpc5748g(None))));
    for i in [p, g] {
        for (r, v) in [
            (EIR, 0),
            (EIMR, 0),
            (RDAR, 0),
            (TDAR, 0),
            (MMFR, 0),
            (MSCR, 0),
            (MIBC, 0xC000_0000),
            (RCR, 0x05EE_0001),
            (TCR, 0),
            (PAUR, 0x8808),
            (OPD, 0x0001_0000),
            (0x198, 4),
            (0x19C, 4),
            (0x1A0, 0),
            (0x1A4, 4),
            (0x1A8, 8),
            (0x1AC, 12),
            (0x1B0, 0x7FF),
            (0x204, 0),
            (0x2E0, 0),
            (0x40C, 0x3B9A_CA00),
            (0x624, 0),
        ] {
            assert_eq!(rig.rd(i, r), v, "register {r:#x}");
        }
    }
    assert_eq!(rig.rd(p, ECR), 0xF000_0000);
    assert_eq!(rig.rd(g, ECR), 0x7000_0000);
    rig.wr(p, MRBR, !0);
    rig.wr(g, MRBR, !0);
    assert_eq!((rig.rd(p, MRBR), rig.rd(g, MRBR)), (0x7F0, 0x3FF0));
    // The type and opcode fields are constant.
    rig.wr(p, PAUR, 0x1234_5678);
    rig.wr(p, OPD, 0x1234_5678);
    assert_eq!(rig.rd(p, PAUR), 0x1234_8808);
    assert_eq!(rig.rd(p, OPD), 0x0001_5678);
}

/// Verifies MCU-030.
#[test]
fn transmit_pads_and_times_the_frame() {
    let mut rig = rig();
    let t0 = rig.now.as_ps();
    let frame = body(PEER, 0x0806, &[7; 28]);
    send(&mut rig, &frame);
    assert_eq!(rig.rd(0, TDAR), 0x0100_0000);
    // 64 bytes and 8 bytes of preamble at 80 ns.
    rig.run_to(ps(t0 + 5759 * NS));
    assert_eq!(half(&rig, TX_RING), 0xAC00);
    rig.run(NS);
    assert_eq!(rig.frames.len(), 1);
    assert_eq!(rig.frames[0].2, sealed(frame));
    assert_eq!(half(&rig, TX_RING), 0x2C00, "R is cleared, the rest stays");
    assert_eq!(rig.rd(0, EIR), TXF | TXB);
    assert_eq!(rig.rd(0, TDAR), 0, "no further ready descriptor");
    assert!(rig.irq_level(0, IRQ_TX));
    assert!(!rig.irq_level(0, IRQ_RX));
    rig.wr(0, EIR, TXF | TXB);
    assert!(!rig.irq_level(0, IRQ_TX));
    assert_eq!(rig.rd(0, 0x204), 1);
    assert_eq!(rig.rd(0, 0x228), 1, "64-byte packets");
    assert_eq!(rig.rd(0, 0x244), 64);
    assert_eq!(rig.rd(0, 0x24C), 1);
    // One event for the whole frame.
    assert_eq!(rig.events, 1);
}

/// Verifies MCU-030.
#[test]
fn back_to_back_frames_keep_the_gap() {
    let mut rig = rig();
    let t0 = rig.now.as_ps();
    let frame = body(PEER, 0x0806, &[1; 86]);
    poke(&mut rig, TX_DATA, &frame);
    // The second frame is spread over two buffers.
    descriptor(&mut rig, TX_RING, 0x8C00, 100, TX_DATA);
    descriptor(&mut rig, TX_RING + 8, 0x8000, 40, TX_DATA);
    descriptor(&mut rig, TX_RING + 16, 0xAC00, 60, TX_DATA + 40);
    rig.wr(0, TDAR, 0);
    rig.run(MS);
    let times: Vec<u64> = rig.frames.iter().map(|f| f.0.as_ps() - t0).collect();
    // 104 bytes and the preamble, then 12 bytes of gap.
    assert_eq!(times, [112 * 80 * NS, (112 + 12 + 112) * 80 * NS]);
    assert_eq!(rig.frames[0].2, rig.frames[1].2);
    assert_eq!(rig.frames[0].2, sealed(frame));
    assert_eq!(half(&rig, TX_RING + 8), 0);
}

/// Verifies MCU-030.
#[test]
fn rmii_rates() {
    for (mode, factor) in [(0x100, 1), (0x300, 10)] {
        let rcr = RCR_MII | mode;
        let mut rig = configured(EnetConfig::mpc5748g(None), rcr, FULL_DUPLEX);
        rig.clock(0, CLOCK_LINE, 50_000_000);
        rig.wr(0, ECR, ENABLE);
        let t0 = rig.now.as_ps();
        send(&mut rig, &body(PEER, 0x0806, &[0; 46]));
        rig.run(MS);
        assert_eq!(rig.frames[0].0.as_ps() - t0, 5760 * NS * factor);
    }
}

/// Verifies MCU-030.
#[test]
fn receive_into_two_buffers() {
    let mut rig = rig();
    rig.wr(0, ECR, 0);
    rig.wr(0, MRBR, 64);
    rig.wr(0, ECR, ENABLE);
    rig.wr(0, RDAR, 0);
    let payload: Vec<u8> = (0..83).collect();
    let frame = sealed(body(MAC, 0x0800, &payload));
    assert_eq!(frame.len(), 101);
    receive(&mut rig, &frame);
    // E and L are clear in the first; W stays in the second, which holds the total length.
    assert_eq!(look(&rig, RX_RING, 4), [0x00, 0x00, 0, 64]);
    assert_eq!(look(&rig, RX_RING + 8, 4), [0x28, 0x00, 0, 101]);
    assert_eq!(look(&rig, RX_DATA, 64), frame[..64]);
    assert_eq!(
        look(&rig, RX_DATA + 0x600, 38),
        [&frame[64..], &[0]].concat()
    );
    assert_eq!(rig.rd(0, EIR), RXF | RXB);
    assert!(rig.irq_level(0, IRQ_RX));
    assert_eq!(rig.rd(0, RDAR), 0, "both buffers are full");
    // The next frame waits in the FIFO for buffers.
    receive(&mut rig, &frame[..]);
    rig.wr(0, EIR, !0);
    descriptor(&mut rig, RX_RING, 0x8000, 0, RX_DATA);
    descriptor(&mut rig, RX_RING + 8, 0xA000, 0, RX_DATA + 0x600);
    rig.wr(0, RDAR, 0);
    assert_eq!(look(&rig, RX_RING + 8, 4), [0x28, 0x00, 0, 101]);
}

/// Verifies MCU-030.
#[test]
fn address_filter() {
    let group = [0x01, 0x00, 0x5E, 0x00, 0x00, 0x01];
    let near = [0x00, 0x04, 0x9F, 0x22, 0x0E, 0xB1];
    let status = |set: &[(u32, u32)], to: [u8; 6]| {
        let mut rig = rig();
        for (r, v) in set {
            rig.wr(0, *r, *v);
        }
        receive(&mut rig, &sealed(body(to, 0x0806, &[0; 46])));
        half(&rig, RX_RING)
    };
    const WAITING: u32 = 0x8000;
    assert_eq!(status(&[], MAC), 0x0800);
    assert_eq!(status(&[], near), WAITING);
    assert_eq!(status(&[], group), WAITING);
    assert_eq!(status(&[], [0xFF; 6]), 0x0880);
    let promiscuous = (RCR, RCR_MII | 8);
    assert_eq!(status(&[promiscuous], near), 0x0900);
    assert_eq!(status(&[promiscuous], group), 0x0940);
    assert_eq!(status(&[promiscuous], [0xFF; 6]), 0x0880);
    assert_eq!(status(&[(RCR, RCR_MII | 0x10)], [0xFF; 6]), WAITING);
    assert_eq!(status(&[(RCR, RCR_MII | 0x18)], [0xFF; 6]), 0x0980);
    // The hash bit comes from an independent CRC-32 implementation.
    let bit = |bit: u32, upper: u32, lower: u32| {
        if bit > 31 {
            (upper, 1 << (bit - 32))
        } else {
            (lower, 1 << bit)
        }
    };
    let (register, value) = bit(HASH_GROUP, GAUR, GALR);
    assert_eq!(status(&[(register, value)], group), 0x0840);
    assert_eq!(status(&[(register, !value)], group), WAITING);
    let (register, value) = bit(HASH_NEAR, IALR - 4, IALR);
    assert_eq!(status(&[(register, value)], near), 0x0800);
}
const HASH_GROUP: u32 = 54;
const HASH_NEAR: u32 = 17;

/// Verifies MCU-030.
#[test]
fn length_crc_and_padding() {
    let mut rig = rig();
    rig.wr(0, RCR, RCR_MII | 0x4000_0000 | 0x1000);
    // Length 10 with padding removal: header and ten bytes remain.
    receive(&mut rig, &sealed(body(MAC, 10, &[5; 10])));
    assert_eq!(look(&rig, RX_RING, 4), [0x08, 0x00, 0, 24]);
    assert_eq!(rig.rd(0, EIR), RXF);
    // Length 60 does not match 50 bytes; the CRC is removed.
    receive(&mut rig, &sealed(body(MAC, 60, &[5; 50])));
    assert_eq!(look(&rig, RX_RING + 8, 4), [0x28, 0x00, 0, 64]);
    assert_eq!(rig.rd(0, EIR), RXF | PLR);
    assert!(rig.irq_level(0, IRQ_ERROR));

    let mut rig = self::rig();
    let mut bad = sealed(body(MAC, 0x0806, &[5; 50]));
    bad[20] ^= 1;
    receive(&mut rig, &bad);
    assert_eq!(half(&rig, RX_RING), 0x0804);
    assert_eq!((rig.rd(0, 0x290), rig.rd(0, 0x2D0)), (1, 1));
    assert_eq!(rig.rd(0, 0x2CC), 0);
    // 1519 bytes exceed MAX_FL.
    receive(&mut rig, &sealed(body(MAC, 0x0806, &[5; 1501])));
    assert_eq!(half(&rig, RX_RING + 8), 0x2820);
    assert_eq!(rig.rd(0, EIR), RXF | BABR);
    assert_eq!(rig.rd(0, 0x298), 1);
}

/// Published example of an IPv4 header checksum:
/// 4500 0073 0000 4000 4011 b861 c0a8 0001 c0a8 00c7.
fn udp() -> Vec<u8> {
    let mut ip = vec![
        0x45, 0x00, 0x00, 0x73, 0x00, 0x00, 0x40, 0x00, 0x40, 0x11, 0x00, 0x00, 0xC0, 0xA8, 0x00,
        0x01, 0xC0, 0xA8, 0x00, 0xC7,
    ];
    // Ports 1 and 2, length 95, checksum cleared, then zeros.
    ip.extend([0, 1, 0, 2, 0, 95, 0, 0]);
    ip.resize(115, 0);
    body(MAC, 0x0800, &ip)
}

/// Verifies MCU-030.
#[test]
fn checksum_insertion_and_verification() {
    let mut rig = rig();
    rig.wr(0, ECR, 0);
    rig.wr(0, TFWR, 0x100);
    rig.wr(0, RCR, RCR_MII | 1);
    rig.wr(0, ECR, ENHANCED | ENABLE);
    descriptor(&mut rig, RX_RING, 0xA000, 0, RX_DATA);
    // INT in the receive descriptor; INT, PINS and IINS in the transmit descriptor.
    poke(&mut rig, RX_RING + 8, &[0x00, 0x80]);
    poke(&mut rig, TX_RING + 8, &[0x58, 0x00, 0xFF, 0xFF]);
    rig.wr(0, RDAR, 0);
    send(&mut rig, &udp());
    rig.run(MS);
    let frame = look(&rig, RX_DATA, 133);
    assert_eq!(frame[24..26], [0xB8, 0x61]);
    // Pseudo-header: C0A8 + 0001 + C0A8 + 00C7 + 0011 + 005F = 18288 -> 8289;
    // UDP: 1 + 2 + 5F = 62. The sum is 82EB and its complement 7D14.
    assert_eq!(frame[40..42], [0x7D, 0x14]);
    assert_eq!(rig.rd(0, EIR), TXF | TXB | RXF);
    assert!(rig.frames.is_empty(), "loopback stays inside");
    // UC and INT; no checksum error; 7 header words and protocol 17.
    assert_eq!(half(&rig, RX_RING), 0x2800);
    assert_eq!(half(&rig, RX_RING + 8), 0x0180);
    assert_eq!(half(&rig, RX_RING + 0xA), 0);
    assert_eq!(half(&rig, RX_RING + 0xC), 7 << 11 | 17);
    assert_eq!(half(&rig, RX_RING + 0xE), 0x62 + 0x7D14);
    assert_eq!(half(&rig, RX_RING + 0x10), 0x8000);
    assert_eq!(half(&rig, TX_RING + 0xA), 0);
    assert_eq!(half(&rig, TX_RING + 0x10), 0x8000);
    assert!(rig.unsupported.is_empty());

    // Wrong checksums: reported, then discarded.
    let mut rig = self::rig();
    receive(&mut rig, &sealed(udp()));
    assert_eq!(half(&rig, RX_RING), 0x0800);
    rig.wr(0, RACC, 2);
    receive(&mut rig, &sealed(udp()));
    assert_eq!(half(&rig, RX_RING + 8), 0xA000);
}

/// Verifies MCU-030.
#[test]
fn ip_padding_and_alignment() {
    let mut rig = rig();
    rig.wr(0, RACC, 0x81);
    let mut ip = vec![
        0x45, 0, 0, 30, 0, 0, 0, 0, 64, 17, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8,
    ];
    ip.extend([9; 10]);
    receive(&mut rig, &sealed(body(MAC, 0x0800, &ip)));
    // Two bytes, 14 bytes of header and the datagram.
    assert_eq!(look(&rig, RX_RING, 4), [0x08, 0x00, 0, 46]);
    assert_eq!(look(&rig, RX_DATA, 4), [0, 0, MAC[0], MAC[1]]);
    assert_eq!(look(&rig, RX_DATA + 16, 30), ip);
}

/// Verifies MCU-030.
#[test]
fn pause_frames() {
    let mut rig = rig();
    rig.wr(0, RCR, RCR_MII | 0x20);
    let pause = |quanta: u8| {
        let to = [0x01, 0x80, 0xC2, 0x00, 0x00, 0x01];
        sealed(body(to, 0x8808, &[0, 1, 0, quanta]))
    };
    let t0 = rig.now.as_ps();
    receive(&mut rig, &pause(10));
    assert_eq!(rig.rd(0, TCR), FULL_DUPLEX | 0x10);
    assert_eq!(rig.rd(0, EIR), GRA);
    assert_eq!(half(&rig, RX_RING), 0x8000, "terminated in the MAC");
    send(&mut rig, &body(PEER, 0x0806, &[0; 46]));
    rig.run(MS);
    // 10 quanta of 5.12 us, then the frame.
    assert_eq!(rig.frames[0].0.as_ps() - t0, 51_200 * NS + 5760 * NS);
    assert_eq!(rig.rd(0, TCR), FULL_DUPLEX);
    assert_eq!(rig.rd(0, 0x2DC), 1);
    // A zero quantum ends the pause.
    receive(&mut rig, &pause(10));
    receive(&mut rig, &pause(0));
    assert_eq!(rig.rd(0, TCR), FULL_DUPLEX);

    // A requested pause frame.
    rig.wr(0, OPD, 0x1234);
    rig.wr(0, EIR, !0);
    rig.wr(0, TCR, FULL_DUPLEX | 8);
    assert_eq!(rig.rd(0, EIR), GRA);
    rig.run(MS);
    assert_eq!(rig.rd(0, TCR), FULL_DUPLEX);
    let mut expected = vec![0x01, 0x80, 0xC2, 0x00, 0x00, 0x01];
    expected.extend(MAC);
    expected.extend([0x88, 0x08, 0x00, 0x01, 0x12, 0x34]);
    assert_eq!(rig.frames[1].2, sealed(expected));
}

/// Verifies MCU-030.
#[test]
fn graceful_stop() {
    let mut rig = rig();
    send(&mut rig, &body(PEER, 0x0806, &[0; 46]));
    rig.run(US);
    rig.wr(0, TCR, FULL_DUPLEX | 1);
    assert_eq!(rig.rd(0, EIR), 0, "the current frame completes first");
    rig.run(MS);
    assert_eq!(rig.rd(0, EIR), TXF | TXB | GRA);
    send(&mut rig, &body(PEER, 0x0806, &[0; 46]));
    rig.run(MS);
    assert_eq!(rig.frames.len(), 1);
    rig.wr(0, TCR, FULL_DUPLEX);
    rig.run(MS);
    assert_eq!(rig.frames.len(), 2);
}

/// Verifies MCU-030.
#[test]
fn management_frames() {
    let mut rig = rig();
    let read = |rig: &mut Rig, phy: u32, register: u32| {
        rig.wr(0, EIR, MII);
        rig.wr(0, MMFR, 0x6002_0000 | phy << 23 | register << 18);
        // MDC is 50 MHz / 10; 64 bits take 12.8 us.
        rig.run(12_799 * NS);
        assert_eq!(rig.rd(0, EIR) & MII, 0);
        rig.run(NS);
        assert_eq!(rig.rd(0, EIR) & MII, MII);
        rig.rd(0, MMFR) & 0xFFFF
    };
    // Written while MSCR is zero, the frame starts with MSCR.
    rig.wr(0, MMFR, 0x6002_0000 | 3 << 23 | 2 << 18);
    rig.run(MS);
    assert_eq!(rig.rd(0, EIR), 0);
    rig.wr(0, MSCR, 4 << 1);
    rig.run(12_800 * NS);
    assert_eq!(rig.rd(0, MMFR) & 0xFFFF, 0x1234);
    assert_eq!(read(&mut rig, 3, 3), 0x5678);
    assert_eq!(read(&mut rig, 4, 3), 0xFFFF, "no PHY at this address");
    // All modes, negotiation done, link up.
    assert_eq!(read(&mut rig, 3, 1), 0x782D);
    rig.call(0, |m, c| m.trigger(SINK_LINK, false, c));
    rig.call(0, |m, c| m.trigger(SINK_LINK, true, c));
    // The link bit latches low.
    assert_eq!(read(&mut rig, 3, 1), 0x7829);
    assert_eq!(read(&mut rig, 3, 1), 0x782D);
    // Advertise 100 Mbit/s full duplex only.
    rig.wr(0, MMFR, 0x5002_0101 | 3 << 23 | 4 << 18);
    rig.run(MS);
    assert_eq!(read(&mut rig, 3, 4), 0x0101);
    assert!(rig.unsupported.is_empty());
    read(&mut rig, 3, 17);
    assert_eq!(rig.unsupported.len(), 1);
}

/// Verifies MCU-030.
#[test]
fn two_macs_over_a_cable() {
    let mut rig = rig();
    rig.add(Box::new(Enet::new(EnetConfig::mpc5748g(Some(PHY)))));
    rig.cable = Some([0, 1]);
    rig.wr(1, RCR, RCR_MII | 8);
    rig.wr(1, TCR, FULL_DUPLEX);
    rig.wr(1, MRBR, 0x600);
    rig.wr(1, RDSR, RX_RING + 0x100);
    descriptor(&mut rig, RX_RING + 0x100, 0xA000, 0, RX_DATA + 0x1000);
    rig.wr(1, ECR, ENABLE);
    rig.wr(1, RDAR, 0);
    let frame = body(PEER, 0x0806, &[3; 46]);
    send(&mut rig, &frame);
    rig.run(MS);
    assert_eq!(half(&rig, RX_RING + 0x100), 0x2900);
    assert_eq!(look(&rig, RX_DATA + 0x1000, 64), sealed(frame.clone()));
    // Without a link nothing leaves.
    rig.call(0, |m, c| m.trigger(SINK_LINK, false, c));
    send(&mut rig, &frame);
    rig.run(MS);
    assert_eq!(rig.frames.len(), 1);
}

/// Verifies MCU-030.
#[test]
fn magic_packet() {
    let mut rig = rig();
    rig.wr(0, ECR, 0x0E);
    assert_eq!(rig.rd(0, EIR), GRA);
    assert_eq!(rig.rd(0, RCR) >> 31, 1);
    let mut payload = vec![0xFF; 6];
    payload.extend(MAC.repeat(16));
    receive(&mut rig, &sealed(body(MAC, 0x0842, &payload[..90])));
    assert_eq!(rig.rd(0, EIR), GRA);
    receive(&mut rig, &sealed(body([0xFF; 6], 0x0842, &payload)));
    assert_eq!(rig.rd(0, EIR), GRA | WAKEUP);
    assert_eq!(half(&rig, RX_RING), 0x8000);
}

/// Verifies MCU-030, MCU-033.
#[test]
fn errors_and_disable() {
    // A descriptor outside memory.
    let mut rig = rig();
    rig.wr(0, ECR, 0);
    rig.wr(0, TDSR, 0x1000);
    rig.wr(0, ECR, ENABLE);
    rig.wr(0, TDAR, 0);
    assert_eq!(rig.rd(0, EIR), EBERR);
    assert_eq!(rig.rd(0, ECR) & ENABLE, 0);

    // Disabling aborts a frame and leaves its descriptor.
    let mut rig = self::rig();
    send(&mut rig, &body(PEER, 0x0806, &[0; 46]));
    rig.run(US);
    rig.wr(0, ECR, 0);
    rig.run(MS);
    assert!(rig.frames.is_empty());
    assert_eq!(half(&rig, TX_RING), 0xAC00);
    // RESET restores the registers.
    rig.wr(0, ECR, 1);
    assert_eq!(rig.rd(0, RCR), 0x05EE_0001);
    assert_eq!(rig.rd(0, ECR), 0xF000_0000);

    // Unmodeled functions are reported.
    let mut rig = Rig::default();
    let i = rig.add(Box::new(Enet::new(EnetConfig::mpc5748g(None))));
    for (r, v) in [(0x400, 1), (0x164, 8), (0xF0, 1), (0x24, 0x100), (0x204, 0)] {
        let e = rig.call(i, |m, c| m.write(r, Width::Word, v, c));
        let kind = e.unwrap_err().kind;
        assert!(matches!(kind, BusErrorKind::Unsupported { .. }), "{r:#x}");
    }
}

/// Verifies MCU-030.
#[test]
fn fifo_overflow() {
    let mut rig = rig();
    rig.wr(0, ECR, 0);
    descriptor(&mut rig, RX_RING, 0, 0, RX_DATA);
    rig.wr(0, ECR, ENABLE);
    // 2048 - 4 * 8 = 2016 bytes fit: one frame of 1518 bytes and 498 bytes of the next.
    let frame = sealed(body(MAC, 0x0806, &[1; 1500]));
    receive(&mut rig, &frame);
    receive(&mut rig, &frame);
    assert_eq!(rig.rd(0, 0x2D8), 1);
    descriptor(&mut rig, RX_RING, 0x8000, 0, RX_DATA);
    rig.wr(0, RDAR, 0);
    assert_eq!(look(&rig, RX_RING, 4), [0x08, 0, 0x05, 0xEE]);
    assert_eq!(look(&rig, RX_RING + 8, 4), [0x28, 0x02, 0x01, 0xF2]);
}

#[test]
fn state_round_trip_mid_frame() {
    let run = |split: bool| {
        let mut rig = rig();
        rig.wr(0, MSCR, 8);
        rig.wr(0, MMFR, 0x6186_0000);
        send(&mut rig, &body(PEER, 0x0806, &[9; 46]));
        rig.run(3 * US);
        if split {
            let state = rig.models[0].save();
            let mut other = Enet::new(EnetConfig::mpc5744p(Some(PHY)));
            other.load(&state).unwrap();
            assert_eq!(other.save(), state);
            rig.models[0] = Box::new(other);
        }
        rig.run(MS);
        (
            rig.frames.clone(),
            rig.ram.clone(),
            rig.rd(0, EIR),
            rig.rd(0, MMFR),
        )
    };
    assert_eq!(run(true), run(false));
    let mut enet = Enet::new(EnetConfig::mpc5744p(None));
    assert!(enet.load(&[1, 2, 3]).is_err());
}

/// Arbitrary guest accesses, descriptors and frames must not panic.
#[test]
fn random_use_does_not_panic() {
    let mut x = 0x2545_F491_4F6C_DD1Du64;
    let mut next = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let mut rig = rig();
    for round in 0..20_000 {
        let r = next();
        match r % 8 {
            0..=2 => {
                let offset = ((r >> 8) as u32 % 0x630) & !3;
                let value = (r >> 32) as u32;
                let _ = rig.call(0, |m, c| m.write(offset, Width::Word, value, c));
            }
            3 => {
                let at = ((r >> 8) as u32 % 0x500) & !7;
                let data = RAM + (r >> 40) as u32 % 0x7000;
                let status = (r >> 20) as u16 | 0x8000;
                descriptor(&mut rig, RAM + at, status, (r >> 50) as usize % 300, data);
            }
            4 => {
                let kind = [0x0800, 0x86DD, 0x8100, 0x8808, 40][(r >> 8) as usize % 5];
                let mut payload: Vec<u8> = (0..(r >> 16) % 200).map(|_| next() as u8).collect();
                if let Some(first) = payload.first_mut() {
                    *first = if r & 0x100 != 0 { 0x45 } else { 0x60 };
                }
                receive(&mut rig, &sealed(body(MAC, kind, &payload)));
            }
            5 => {
                rig.wr(0, RDAR, 0);
                rig.wr(0, TDAR, 0);
            }
            6 => rig.run((r >> 8) % (100 * US)),
            _ => {
                rig.wr(0, ECR, 0);
                for (r, v) in [
                    (RCR, RCR_MII | (r >> 8) as u32 & 0xF33B),
                    (RDSR, RX_RING),
                    (TDSR, TX_RING),
                    (MRBR, 0x100),
                ] {
                    rig.wr(0, r, v);
                }
                rig.wr(0, ECR, ENABLE | (r >> 40) as u32 & ENHANCED);
            }
        }
        if round % 100 == 0 {
            rig.bus_log.clear();
            rig.frames.clear();
            rig.unsupported.clear();
        }
    }
}
