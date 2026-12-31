//! DSPI tests. Register layouts come from the MPC5744P Reference Manual Rev. 6, chapter 49.
//! Times follow from its equations with a 100 MHz protocol clock (10 ns per cycle).

mod comms_support;
use comms_support::*;
use e200_memory::{BusErrorKind, Width};
use sim_nets::Logic;
use sim_peripherals::comms::dspi::*;
use sim_peripherals::{Peripheral, Port};

const MCR: u32 = 0x00;
const TCR: u32 = 0x08;
const CTAR0: u32 = 0x0C;
const SR: u32 = 0x2C;
const RSER: u32 = 0x30;
const PUSHR: u32 = 0x34;
const POPR: u32 = 0x38;
const TXFR0: u32 = 0x3C;

const TCF: u32 = 1 << 31;
const TXRXS: u32 = 1 << 30;
const EOQF: u32 = 1 << 28;
const TFUF: u32 = 1 << 27;
const TFFF: u32 = 1 << 25;
const RFOF: u32 = 1 << 19;
const RFDF: u32 = 1 << 17;

const MASTER: u32 = 0x8001_0000;
const SLAVE: u32 = 0x0001_0000;
const PCS0: u32 = 1 << 16;
const EOQ: u32 = 1 << 27;
const CONT: u32 = 1 << 31;

/// CTAR: 8 bits, SCK / 8 (PBR 2, BR 4), tCSC 4, tASC 8, tDT 16 cycles.
fn ctar(cpol: u32, cpha: u32) -> u32 {
    7 << 27 | cpol << 26 | cpha << 25 | 1 << 12 | 2 << 8 | 3 << 4 | 1
}

fn module(rig: &mut Rig) -> usize {
    let i = rig.add(Box::new(Dspi::new(DspiConfig::mpc5744p(1))));
    rig.clock(i, CLOCK_PROTOCOL, 100_000_000);
    i
}

/// A master wired to a slave, both running.
fn pair(ctar: u32) -> (Rig, usize, usize) {
    let mut rig = Rig::default();
    let m = module(&mut rig);
    let s = module(&mut rig);
    rig.link(m, PORT_SCK, s, PORT_SCK_IN);
    rig.link(m, PORT_SOUT, s, PORT_SIN);
    rig.link(s, PORT_SOUT, m, PORT_SIN);
    rig.link(m, PORT_PCS, s, PORT_SS);
    rig.wr(s, MCR, SLAVE | 1);
    rig.wr(s, CTAR0, ctar);
    rig.wr(m, MCR, MASTER | 1);
    rig.wr(m, CTAR0, ctar);
    rig.wr(s, MCR, SLAVE);
    rig.wr(m, MCR, MASTER);
    // Separates the initial pin levels from the frames of a test.
    rig.run(US);
    (rig, m, s)
}

/// (ns, level) changes of a port at or after `from`.
fn trace(rig: &Rig, i: usize, port: Port, from: u64) -> Vec<(u64, bool)> {
    let edges = rig.edges(i, port).into_iter();
    edges
        .filter(|e| e.0 >= from)
        .map(|e| ((e.0 - from) / NS, e.1))
        .collect()
}
fn level(rig: &Rig, i: usize, port: Port, t: u64) -> bool {
    let edges = rig.edges(i, port);
    edges.iter().rev().find(|e| e.0 <= t).unwrap().1
}

/// Verifies MCU-008.
#[test]
fn reset_values() {
    let mut rig = Rig::default();
    let i = module(&mut rig);
    assert_eq!(rig.rd(i, MCR), 0x4001);
    for n in 0..4 {
        assert_eq!(rig.rd(i, CTAR0 + 4 * n), 0x7800_0000);
    }
    assert_eq!(rig.rd(i, SR), 0x0200_0000);
    for r in [TCR, RSER, PUSHR, POPR, TXFR0, TXFR0 + 16] {
        assert_eq!(rig.rd(i, r), 0, "{r:#x}");
    }
    for r in [0x1C, 0x50, 0x90] {
        let e = rig.call(i, |m, c| m.read(r, Width::Word, c)).unwrap_err();
        assert_eq!(e.kind, BusErrorKind::Denied, "{r:#x}");
    }
    let e = rig.call(i, |m, c| m.write(POPR, Width::Word, 0, c));
    assert_eq!(e.unwrap_err().kind, BusErrorKind::Denied);

    let g = rig.add(Box::new(Dspi::new(DspiConfig::mpc5748g_dspi(1))));
    assert_eq!(rig.rd(g, SR), 0x0201_0000);
    assert_eq!(rig.rd(g, 0x20), 0x7800_0000);
}

/// All clock modes: edge times, data valid around the sampling edge, both directions.
/// Verifies MCU-027.
#[test]
fn waveforms_of_all_clock_modes() {
    for (cpol, cpha) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
        let (mut rig, m, s) = pair(ctar(cpol, cpha));
        rig.run(US);
        rig.wr(s, PUSHR, 0x3A);
        let t0 = rig.now.as_ps();
        assert_eq!(level(&rig, m, PORT_SCK, t0), cpol != 0);
        assert!(level(&rig, m, PORT_PCS, t0));
        rig.wr(m, PUSHR, PCS0 | EOQ | 0xC5);
        rig.run(2 * US);

        // PCS low at once, first edge after 40 ns, 16 edges 40 ns apart, PCS high 80 ns later.
        assert_eq!(trace(&rig, m, PORT_PCS, t0), [(0, false), (720, true)]);
        let sck: Vec<_> = (0..16)
            .map(|k| (40 + 40 * k, (k % 2 == 0) != (cpol != 0)))
            .collect();
        assert_eq!(trace(&rig, m, PORT_SCK, t0), sck);

        for (i, data) in [(m, 0xC5u32), (s, 0x3A)] {
            for bit in 0..8u64 {
                let edge = t0 + (40 + 80 * bit + if cpha == 1 { 40 } else { 0 }) * NS;
                let expect = data >> (7 - bit) & 1 != 0;
                assert_eq!(level(&rig, i, PORT_SOUT, edge - 39 * NS), expect);
                assert_eq!(level(&rig, i, PORT_SOUT, edge + 39 * NS), expect);
            }
        }
        assert_eq!(rig.rd(m, POPR), 0x3A);
        assert_eq!(rig.rd(s, POPR), 0xC5);
        assert_eq!(rig.rd(m, SR) & (TCF | EOQF | TXRXS), TCF | EOQF);
        assert_eq!(rig.rd(s, SR) & (TCF | TFUF | TXRXS), TCF | TXRXS);
        assert_eq!(rig.rd(m, TCR), 1 << 16);
        assert!(rig.unsupported.is_empty());
    }
}

/// CTAR 0x78021004 of the SPI example: 16 bits, 100 MHz / (5 * 16) = 1.25 MBd.
/// Verifies MCU-027.
#[test]
fn example_firmware_exchange() {
    let (mut rig, m, s) = pair(0x7802_1004);
    rig.wr(s, PUSHR, 0x1234);
    let t0 = rig.now.as_ps();
    rig.wr(m, PUSHR, 0x0801_5678);
    rig.run(20 * US);
    assert_eq!(rig.rd(m, POPR), 0x1234);
    assert_eq!(rig.rd(s, POPR), 0x5678);
    let sck = trace(&rig, m, PORT_SCK, t0);
    assert_eq!((sck[0].0, sck[2].0 - sck[0].0), (40, 800));
    rig.wr(m, SR, 0xFCFE_0000);
    assert_eq!(rig.rd(m, SR) & (TCF | EOQF | RFDF | TXRXS), TXRXS);
}

/// Verifies MCU-027.
#[test]
fn double_baud_rate_duty_cycle() {
    // PBR 5, BR 2, DBR: five cycles per bit, 40/60 or 60/40.
    for (cpha, first) in [(0, 20), (1, 30)] {
        let (mut rig, m, _) = pair(1 << 31 | 7 << 27 | cpha << 25 | 2 << 16);
        let t0 = rig.now.as_ps();
        rig.wr(m, PUSHR, PCS0);
        rig.run(US);
        let sck = trace(&rig, m, PORT_SCK, t0);
        assert_eq!(sck[1].0 - sck[0].0, first);
        assert_eq!(sck[2].0 - sck[0].0, 50);
    }
}

/// Verifies MCU-027.
#[test]
fn lsb_first_and_ctar_select() {
    let (mut rig, m, s) = pair(ctar(0, 0));
    rig.wr(m, CTAR0 + 4, ctar(0, 0) | 1 << 24);
    // Slave sends 0x01 first bit last; the master reads it LSB first as 0x80.
    rig.wr(s, PUSHR, 0x01);
    rig.wr(m, PUSHR, 1 << 28 | PCS0 | 0x13);
    rig.run(2 * US);
    assert_eq!(rig.rd(s, POPR), 0xC8, "0x13 reversed");
    assert_eq!(rig.rd(m, POPR), 0x80);
    rig.wr(m, PUSHR, 5 << 28);
    assert_eq!(rig.unsupported.len(), 1);
}

/// Verifies MCU-027.
#[test]
fn chip_selects_and_continuous_format() {
    let (mut rig, m, _) = pair(ctar(0, 0));
    // All chip selects inactive high.
    rig.wr(m, MCR, 0x80FF_0000);
    rig.run(US);
    let t0 = rig.now.as_ps();
    rig.wr(m, PUSHR, CONT | 0x0009 << 16 | 1);
    rig.wr(m, PUSHR, 0x0009 << 16 | 2);
    rig.wr(m, PUSHR, 0x0001 << 16 | 3);
    rig.run(5 * US);
    // Frame: 40 + 15 * 40 + 80 = 720 ns. PCS stays through the second frame, then 160 ns tDT.
    let pcs3 = trace(&rig, m, Port(PORT_PCS.0 + 3), t0);
    assert_eq!(pcs3, [(0, false), (1440, true)]);
    let pcs0 = trace(&rig, m, PORT_PCS, t0);
    assert_eq!(
        pcs0,
        [(0, false), (1440, true), (1600, false), (2320, true)]
    );
    assert_eq!(trace(&rig, m, PORT_SCK, t0)[16].0, 760);
}

/// Verifies MCU-027.
#[test]
fn transmit_fifo_and_flags() {
    let (mut rig, m, _) = pair(ctar(0, 0));
    rig.wr(m, MCR, MASTER | 1);
    for k in 0..6 {
        rig.wr(m, PUSHR, PCS0 | k);
    }
    // Five entries fit; the sixth is ignored.
    assert_eq!(rig.rd(m, SR), TFFF | 5 << 12);
    assert_eq!(rig.rd(m, TXFR0 + 16), PCS0 | 4);
    rig.wr(m, SR, TFFF);
    assert_eq!(rig.rd(m, SR), 5 << 12);
    rig.wr(m, MCR, MASTER);
    // One entry moved to the shift register.
    assert_eq!(rig.rd(m, SR), TXRXS | TFFF | 4 << 12 | 1 << 8);
    rig.wr(m, SR, TFFF);
    assert_ne!(rig.rd(m, SR) & TFFF, 0, "not full");
    // HALT stops at the end of the frame.
    rig.wr(m, MCR, MASTER | 1);
    assert_ne!(rig.rd(m, SR) & TXRXS, 0);
    rig.run(10 * US);
    assert_eq!(rig.rd(m, SR), TCF | TFFF | RFDF | 4 << 12 | 1 << 8 | 1 << 4);
    rig.wr(m, MCR, MASTER | 1 | 1 << 11 | 1 << 10);
    assert_eq!(rig.rd(m, SR) & 0xFFFF, 0);
    rig.wr(m, SR, RFDF);
    assert_eq!(rig.rd(m, SR) & RFDF, 0);

    // Without the TX FIFO there is a single entry.
    rig.wr(m, MCR, MASTER | 1 << 13 | 1);
    rig.wr(m, PUSHR, 1);
    rig.wr(m, PUSHR, 2);
    assert_eq!(rig.rd(m, SR) >> 12 & 15, 1);
}

/// Verifies MCU-027.
#[test]
fn receive_overflow() {
    for (rooe, sixth) in [(0, 5), (1 << 24, 6)] {
        let (mut rig, m, s) = pair(ctar(0, 0));
        rig.wr(s, MCR, SLAVE | rooe);
        for k in 0..7 {
            rig.wr(m, PUSHR, PCS0 | k);
            rig.run(2 * US);
            // The sixth frame waits in the shift register, the seventh overflows.
            assert_eq!(rig.rd(s, SR) & RFOF != 0, k == 6);
        }
        assert_eq!(rig.rd(s, SR) >> 4 & 15, 5);
        let got: Vec<u32> = (0..6).map(|_| rig.rd(s, POPR)).collect();
        assert_eq!(got, [0, 1, 2, 3, 4, sixth]);
        assert_eq!(rig.rd(s, SR) >> 4 & 15, 0);
    }
}

/// Verifies MCU-027.
#[test]
fn slave_underflow_and_short_select() {
    let (mut rig, m, s) = pair(ctar(0, 1));
    rig.wr(m, PUSHR, PCS0 | 0x77);
    rig.run(2 * US);
    assert_ne!(rig.rd(s, SR) & TFUF, 0);
    assert_eq!(rig.rd(s, POPR), 0x77);
    rig.wr(s, SR, 0xFFFF_0000);
    // Four clocks, then SS goes high: nothing arrives. The next frame is clean.
    rig.links.clear();
    rig.call(s, |p, c| p.input(PORT_SS, Logic::Low, c));
    for k in 0..8 {
        rig.call(s, |p, c| {
            p.input(PORT_SCK_IN, Logic::from_bool(k % 2 == 0), c)
        });
    }
    rig.call(s, |p, c| p.input(PORT_SS, Logic::High, c));
    assert_eq!(rig.rd(s, SR) & (TCF | RFDF), 0);
    rig.call(s, |p, c| p.input(PORT_SS, Logic::Low, c));
    for k in 0..16 {
        rig.call(s, |p, c| {
            p.input(PORT_SIN, Logic::from_bool(k / 2 % 2 == 0), c)
        });
        rig.call(s, |p, c| {
            p.input(PORT_SCK_IN, Logic::from_bool(k % 2 == 0), c)
        });
    }
    assert_eq!(rig.rd(s, POPR), 0xAA);
}

/// Verifies MCU-027.
#[test]
fn slave_streams_while_selected() {
    let (mut rig, m, s) = pair(ctar(1, 0));
    for v in [0x11, 0x22, 0x33] {
        rig.wr(s, PUSHR, v);
    }
    rig.wr(m, PUSHR, CONT | PCS0 | 0xA1);
    rig.wr(m, PUSHR, CONT | PCS0 | 0xA2);
    rig.wr(m, PUSHR, PCS0 | 0xA3);
    rig.run(5 * US);
    let got = |rig: &mut Rig, i| [(); 3].map(|_| rig.rd(i, POPR));
    assert_eq!(got(&mut rig, m), [0x11, 0x22, 0x33]);
    assert_eq!(got(&mut rig, s), [0xA1, 0xA2, 0xA3]);
    assert_eq!(rig.rd(s, SR) & TFUF, 0);
}

/// Verifies MCU-010.
#[test]
fn interrupts_and_dma_requests() {
    let (mut rig, m, _) = pair(ctar(0, 0));
    rig.wr(m, RSER, TCF | EOQF | TFFF);
    assert!(rig.irq_level(m, IRQ_TFFF));
    rig.wr(m, RSER, TCF | EOQF | TFFF | 1 << 24 | RFDF | 1 << 16);
    assert!(!rig.irq_level(m, IRQ_TFFF));
    rig.wr(m, PUSHR, PCS0 | EOQ | 9);
    rig.run(2 * US);
    assert!(rig.irq_level(m, IRQ_TCF) && rig.irq_level(m, IRQ_EOQF));
    assert!(!rig.irq_level(m, IRQ_RFDF));
    rig.wr(m, SR, TCF | EOQF);
    assert!(!rig.irq_level(m, IRQ_TCF) && !rig.irq_level(m, IRQ_EOQF));
    // The end-of-service pulse clears RFDF only when the RX FIFO is empty.
    rig.call(m, |p, c| p.dma_done(DMA_RX, c));
    assert_ne!(rig.rd(m, SR) & RFDF, 0);
    rig.rd(m, POPR);
    assert_ne!(rig.rd(m, SR) & RFDF, 0);
    rig.call(m, |p, c| p.dma_done(DMA_RX, c));
    assert_eq!(rig.rd(m, SR) & RFDF, 0);
}

/// Verifies MCU-033.
#[test]
fn module_disable_and_unsupported_modes() {
    let mut rig = Rig::default();
    let i = module(&mut rig);
    rig.wr(i, PUSHR, 5);
    rig.wr(i, SR, TFFF);
    assert_eq!(rig.rd(i, SR), TFFF);
    for bit in [1 << 30, 1 << 26, 1 << 25, 1 << 28] {
        let e = rig.call(i, |m, c| m.write(MCR, Width::Word, MASTER | bit, c));
        let kind = e.unwrap_err().kind;
        assert!(matches!(kind, BusErrorKind::Unsupported { .. }));
    }
    let e = rig.call(i, |m, c| m.write(CTAR0, Width::Word, 2 << 27, c));
    assert!(matches!(
        e.unwrap_err().kind,
        BusErrorKind::Unsupported { .. }
    ));
}

#[test]
fn state_round_trip_mid_frame() {
    let run = |split: bool| {
        let (mut rig, m, s) = pair(ctar(0, 0));
        rig.wr(s, PUSHR, 0x5A);
        rig.wr(m, PUSHR, PCS0 | 0xC3);
        for at in [0, 300 * NS] {
            rig.run(at);
            if split {
                for i in [m, s] {
                    let state = rig.models[i].save();
                    let mut other = Dspi::new(DspiConfig::mpc5744p(1));
                    other.load(&state).unwrap();
                    assert_eq!(other.save(), state);
                    rig.models[i] = Box::new(other);
                }
            }
        }
        rig.run(2 * US);
        (rig.rd(m, POPR), rig.rd(s, POPR), rig.outputs.len())
    };
    let whole = run(false);
    assert_eq!((whole.0, whole.1), (0x5A, 0xC3));
    assert_eq!(run(true), whole);
}
