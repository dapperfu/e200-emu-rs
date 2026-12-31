//! I2C tests. Times follow from table 44-9 of the MPC5748G Reference Manual Rev. 7.1 for
//! IBFD = 0x20: divider 160, SDA hold 17, START hold 78, STOP hold 81, at 40 MHz (25 ns).

mod comms_support;
use comms_support::*;
use e200_memory::{BusErrorKind, Width};
use sim_nets::{Drive, Logic};
use sim_peripherals::comms::i2c::*;
use sim_peripherals::{Peripheral, Port};

const IBAD: u32 = 0;
const IBFD: u32 = 1;
const IBCR: u32 = 2;
const IBSR: u32 = 3;
const IBDR: u32 = 4;
const IBIC: u32 = 5;
const IBDBG: u32 = 6;

const IBIE: u32 = 0x40;
const MSSL: u32 = 0x20;
const TX: u32 = 0x10;
const NOACK: u32 = 0x08;
const RSTA: u32 = 0x04;
const DMAEN: u32 = 0x02;

const TCF: u32 = 0x80;
const IAAS: u32 = 0x40;
const IBB: u32 = 0x20;
const IBAL: u32 = 0x10;
const SRW: u32 = 0x04;
const IBIF: u32 = 0x02;
const RXAK: u32 = 0x01;

const CYCLE: u64 = 25 * NS;
/// Longer than a byte with START: 1518 cycles.
const BYTE: u64 = 1600 * CYCLE;
const SCL: usize = 0;
const SDA: usize = 1;

fn rd(rig: &mut Rig, i: usize, r: u32) -> u32 {
    rig.rd_w(i, r, Width::Byte)
}
fn wr(rig: &mut Rig, i: usize, r: u32, v: u32) {
    rig.wr_w(i, r, Width::Byte, v);
}
fn clear(rig: &mut Rig, i: usize) {
    wr(rig, i, IBSR, IBIF | IBAL);
}

/// Modules on one bus with slave addresses 0x10, 0x11 and so on.
fn bus(n: usize) -> Rig {
    let mut rig = Rig::default();
    for (out, input) in [(PORT_SCL, PORT_SCL_IN), (PORT_SDA, PORT_SDA_IN)] {
        rig.wires.push(OpenDrain {
            nodes: (0..n).map(|i| (i, out, input, true)).collect(),
            external: true,
        });
    }
    for i in 0..n {
        rig.add(Box::new(I2c::new()));
        rig.clock(i, CLOCK_MODULE, 40_000_000);
        wr(&mut rig, i, IBFD, 0x20);
        wr(&mut rig, i, IBAD, (0x10 + i as u32) << 1);
        wr(&mut rig, i, IBCR, 0);
    }
    rig.run(MS);
    rig
}

fn start(rig: &mut Rig, m: usize, address: u32) {
    wr(rig, m, IBCR, MSSL | TX);
    wr(rig, m, IBDR, address);
}
/// (cycle, level) changes of an output after `from`.
fn trace(rig: &Rig, i: usize, port: Port, from: u64) -> Vec<(u64, bool)> {
    let edges = rig.edges(i, port).into_iter();
    edges
        .filter(|e| e.0 >= from)
        .map(|e| ((e.0 - from) / CYCLE, e.1))
        .collect()
}

/// Verifies MCU-008, MCU-033.
#[test]
fn reset_values_and_access_sizes() {
    let mut rig = Rig::default();
    let i = rig.add(Box::new(I2c::new()));
    assert_eq!(rig.rd(i, 0), 0x0000_8080);
    assert_eq!(rig.rd(i, 4), 0);
    rig.wr_w(i, 0, Width::Half, 0xFF20);
    assert_eq!(rig.rd(i, 0), 0xFE20_8080);
    for (r, v) in [(IBFD, 0xC0), (IBDBG, 1)] {
        let e = rig.call(i, |m, c| m.write(r, Width::Byte, v, c));
        let kind = e.unwrap_err().kind;
        assert!(matches!(kind, BusErrorKind::Unsupported { .. }));
    }
    let e = rig.call(i, |m, c| m.read(8, Width::Byte, c)).unwrap_err();
    assert_eq!(e.kind, BusErrorKind::Denied);
}

/// Verifies MCU-028.
#[test]
fn master_waveform() {
    let mut rig = bus(1);
    let t0 = rig.now.as_ps();
    // Address 0x55 with write: 1010_1010.
    start(&mut rig, 0, 0xAA);
    rig.run(BYTE);
    let mut scl = vec![(78, false)];
    for k in 0..9 {
        scl.push((158 + 160 * k, true));
        scl.push((238 + 160 * k, false));
    }
    assert_eq!(trace(&rig, 0, PORT_SCL, t0), scl);
    // START, then bit 7 is one after the hold time, and seven more bits that alternate.
    let mut sda = vec![(0, false), (95, true)];
    sda.extend((1..8).map(|k| (95 + 160 * k, k % 2 == 0)));
    sda.push((95 + 160 * 8, true));
    assert_eq!(trace(&rig, 0, PORT_SDA, t0), sda);
    // Nobody acknowledges.
    assert_eq!(rd(&mut rig, 0, IBSR), TCF | IBB | IBIF | RXAK);

    let t1 = rig.now.as_ps();
    wr(&mut rig, 0, IBCR, TX);
    rig.run(BYTE);
    assert_eq!(trace(&rig, 0, PORT_SCL, t1), [(80, true)]);
    assert_eq!(trace(&rig, 0, PORT_SDA, t1), [(17, false), (161, true)]);
    assert_eq!(rd(&mut rig, 0, IBSR) & (IBB | IBAL), 0);
    // Open drain: the pins are pulled low or released, never driven high.
    let low = Drive::strong(false);
    assert!(
        rig.drives
            .iter()
            .all(|d| d.3 == low || d.3 == Drive::Released)
    );
}

/// Verifies MCU-028.
#[test]
fn master_writes_to_slave() {
    let mut rig = bus(3);
    start(&mut rig, 0, 0x11 << 1);
    rig.run(BYTE);
    assert_eq!(rd(&mut rig, 0, IBSR), TCF | IBB | IBIF);
    assert_eq!(rd(&mut rig, 1, IBSR), TCF | IAAS | IBB | IBIF);
    assert_eq!(rd(&mut rig, 2, IBSR), TCF | IBB, "not addressed");
    wr(&mut rig, 1, IBCR, 0);
    assert_eq!(rd(&mut rig, 1, IBSR) & IAAS, 0);
    clear(&mut rig, 1);
    // The slave holds SCL low until its dummy read.
    clear(&mut rig, 0);
    wr(&mut rig, 0, IBDR, 0xC3);
    assert_eq!(rd(&mut rig, 0, IBSR) & TCF, 0);
    rig.run(3 * BYTE);
    assert_eq!(rd(&mut rig, 0, IBSR) & (TCF | IBIF), 0);
    rd(&mut rig, 1, IBDR);
    rig.run(BYTE);
    assert_eq!(rd(&mut rig, 0, IBSR), TCF | IBB | IBIF);
    assert_eq!(rd(&mut rig, 1, IBSR), TCF | IBB | IBIF);
    // The slave refuses the second byte.
    wr(&mut rig, 1, IBCR, NOACK);
    assert_eq!(rd(&mut rig, 1, IBDR), 0xC3);
    wr(&mut rig, 0, IBDR, 0x5A);
    rig.run(BYTE);
    assert_eq!(rd(&mut rig, 0, IBSR) & RXAK, RXAK);
    assert_eq!(rd(&mut rig, 1, IBDR), 0x5A);
    wr(&mut rig, 0, IBCR, 0);
    rig.run(BYTE);
    for i in 0..3 {
        assert_eq!(rd(&mut rig, i, IBSR) & (IBB | IBAL), 0);
    }
}

/// RM 44.7.3.2 and 44.7.3.3: two bytes read, the last one without acknowledge.
/// Verifies MCU-028.
#[test]
fn master_reads_from_slave_after_repeated_start() {
    let mut rig = bus(2);
    start(&mut rig, 0, 0x11 << 1);
    rig.run(BYTE);
    wr(&mut rig, 1, IBCR, 0);
    rd(&mut rig, 1, IBDR);
    let t0 = rig.now.as_ps();
    wr(&mut rig, 0, IBCR, MSSL | TX | RSTA);
    wr(&mut rig, 0, IBDR, 0x11 << 1 | 1);
    rig.run(2 * BYTE);
    // SCL high after half a period, START half a period later, SCL low after the START hold.
    let scl = trace(&rig, 0, PORT_SCL, t0);
    assert_eq!(scl[..2], [(80, true), (238, false)]);
    assert_eq!(rd(&mut rig, 1, IBSR), TCF | IAAS | IBB | SRW | IBIF);
    wr(&mut rig, 1, IBCR, TX);
    wr(&mut rig, 1, IBDR, 0x96);
    wr(&mut rig, 0, IBCR, MSSL);
    rd(&mut rig, 0, IBDR);
    rig.run(BYTE);
    assert_eq!(rd(&mut rig, 1, IBSR) & (TCF | RXAK), TCF);
    wr(&mut rig, 1, IBDR, 0x0F);
    wr(&mut rig, 0, IBCR, MSSL | NOACK);
    assert_eq!(rd(&mut rig, 0, IBDR), 0x96);
    rig.run(BYTE);
    assert_eq!(rd(&mut rig, 1, IBSR) & RXAK, RXAK);
    wr(&mut rig, 0, IBCR, NOACK);
    assert_eq!(rd(&mut rig, 0, IBDR), 0x0F);
    // The slave releases SCL with a dummy read in receive mode; then STOP completes.
    rig.run(BYTE);
    assert_ne!(rd(&mut rig, 0, IBSR) & IBB, 0);
    wr(&mut rig, 1, IBCR, 0);
    rd(&mut rig, 1, IBDR);
    rig.run(BYTE);
    assert_eq!(rd(&mut rig, 0, IBSR) & (IBB | IBAL), 0);
    assert_eq!(rd(&mut rig, 1, IBSR) & (IBB | IBAL), 0);
}

/// Verifies MCU-028.
#[test]
fn arbitration_between_masters() {
    let mut rig = bus(3);
    // Both start at the same clock edge. 0x12 << 1 = 0x24 beats 0x2C at bit 3.
    for (m, address) in [(0, 0x2C), (1, 0x24)] {
        start(&mut rig, m, address);
    }
    let t0 = rig.now.as_ps();
    rig.run(BYTE);
    assert_eq!(rd(&mut rig, 0, IBSR) & (IBAL | IBIF), IBAL | IBIF);
    assert_eq!(rd(&mut rig, 0, IBCR) & MSSL, 0);
    assert_eq!(rd(&mut rig, 1, IBSR), TCF | IBB | IBIF);
    assert_eq!(rd(&mut rig, 2, IBSR) & IAAS, IAAS);
    // The loser clocks to the end of the byte.
    assert_eq!(trace(&rig, 0, PORT_SCL, t0).len(), 1 + 2 * 9 + 1);

    // A master that addresses the loser finds it as a slave.
    let mut rig = bus(2);
    start(&mut rig, 0, 0x7E);
    start(&mut rig, 1, 0x10 << 1);
    rig.run(BYTE);
    assert_eq!(rd(&mut rig, 0, IBSR), TCF | IAAS | IBB | IBAL | IBIF);
    assert_eq!(rd(&mut rig, 1, IBSR) & RXAK, 0);
}

/// Verifies MCU-028.
#[test]
fn arbitration_loss_conditions() {
    // START on a busy bus.
    let mut rig = bus(2);
    start(&mut rig, 0, 0xA0);
    rig.run(10 * CYCLE);
    wr(&mut rig, 1, IBCR, MSSL | TX);
    assert_eq!(rd(&mut rig, 1, IBSR), TCF | IBB | IBAL | IBIF);
    assert_eq!(rd(&mut rig, 1, IBCR), TX);
    // Repeated START in slave mode.
    clear(&mut rig, 1);
    wr(&mut rig, 1, IBCR, RSTA);
    assert_ne!(rd(&mut rig, 1, IBSR) & IBAL, 0);
    // An external device pulls SDA low during a one.
    rig.run(90 * CYCLE);
    rig.pull(SDA, false);
    rig.run(100 * CYCLE);
    assert_ne!(rd(&mut rig, 0, IBSR) & IBAL, 0);
    assert_eq!(rd(&mut rig, 0, IBCR) & MSSL, 0);
}

/// Verifies MCU-028.
#[test]
fn clock_stretching() {
    let mut rig = bus(1);
    let t0 = rig.now.as_ps();
    start(&mut rig, 0, 0xAA);
    rig.run(100 * CYCLE);
    rig.pull(SCL, false);
    rig.run(200 * CYCLE);
    rig.pull(SCL, true);
    rig.run(BYTE);
    // Released at 158, but the high phase starts when the wire rises at 300.
    let scl = trace(&rig, 0, PORT_SCL, t0);
    assert_eq!(scl[1..4], [(158, true), (380, false), (460, true)]);
}

/// Verifies MCU-010.
#[test]
fn interrupts_and_dma() {
    let mut rig = bus(2);
    wr(&mut rig, 0, IBIC, 0x80);
    wr(&mut rig, 0, IBCR, IBIE | MSSL | TX | DMAEN);
    wr(&mut rig, 0, IBDR, 0x11 << 1);
    rig.run(BYTE);
    assert_eq!(
        rd(&mut rig, 0, IBSR) & IBIF,
        0,
        "DMA replaces the byte interrupt"
    );
    assert!(!rig.irq_level(0, IRQ_I2C));
    assert_eq!(rig.dma_log, [(0, DMA_TX, true)]);
    wr(&mut rig, 1, IBCR, NOACK);
    rd(&mut rig, 1, IBDR);
    wr(&mut rig, 0, IBDR, 0x77);
    assert_eq!(rig.dma_log[1..], [(0, DMA_TX, false)]);
    rig.run(BYTE);
    // A missing acknowledge still interrupts.
    assert!(rig.irq_level(0, IRQ_I2C));
    clear(&mut rig, 0);
    assert!(!rig.irq_level(0, IRQ_I2C));
    rd(&mut rig, 1, IBDR);
    wr(&mut rig, 0, IBCR, IBIE);
    rig.run(BYTE);
    assert!(rig.irq_level(0, IRQ_I2C), "bus idle");
    assert_eq!(rd(&mut rig, 0, IBSR) & IBB, 0);
}

/// Verifies MCU-028.
#[test]
fn bus_free_time_before_the_next_start() {
    let mut rig = bus(1);
    start(&mut rig, 0, 0xAA);
    rig.run(BYTE);
    wr(&mut rig, 0, IBCR, TX);
    rig.run(162 * CYCLE);
    let t0 = rig.now.as_ps();
    assert_eq!(rd(&mut rig, 0, IBSR) & IBB, 0);
    wr(&mut rig, 0, IBCR, MSSL | TX);
    rig.run(BYTE);
    // STOP came at 161; half a period later is 79 cycles from now.
    assert_eq!(trace(&rig, 0, PORT_SDA, t0)[0], (79, false));
}

#[test]
fn state_round_trip_mid_byte() {
    let run = |split: bool| {
        let mut rig = bus(2);
        start(&mut rig, 0, 0x11 << 1);
        rig.run(700 * CYCLE);
        if split {
            for i in 0..2 {
                let state = rig.models[i].save();
                let mut other = I2c::new();
                other.load(&state).unwrap();
                assert_eq!(other.save(), state);
                rig.models[i] = Box::new(other);
            }
        }
        rig.run(BYTE);
        (
            rd(&mut rig, 0, IBSR),
            rd(&mut rig, 1, IBSR),
            rig.outputs.len(),
        )
    };
    assert_eq!(run(true), run(false));
    assert!(I2c::new().load(&[0]).is_err());
}

/// Verifies MCU-028.
#[test]
fn disable_releases_the_bus() {
    let mut rig = bus(1);
    start(&mut rig, 0, 0x00);
    rig.run(500 * CYCLE);
    wr(&mut rig, 0, IBCR, 0x80);
    assert_eq!(rd(&mut rig, 0, IBSR), TCF);
    for port in [PORT_SCL, PORT_SDA] {
        assert!(rig.edges(0, port).last().unwrap().1);
    }
    rig.call(0, |m, c| m.input(PORT_SCL_IN, Logic::HighZ, c));
}
