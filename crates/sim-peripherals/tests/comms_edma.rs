//! eDMA and DMAMUX tests. Transfer sequences are the examples of the MPC5744P Reference Manual
//! Rev. 6, section 22.5; cycle counts follow from section 22.4.4.

mod comms_support;
use comms_support::*;
use e200_memory::{BusErrorKind, Width};
use sim_peripherals::comms::dmamux::*;
use sim_peripherals::comms::edma::*;
use sim_peripherals::comms::linflexd::{self, LinflexConfig, Linflexd};
use sim_peripherals::{IrqLine, Peripheral};

const CR: u32 = 0x00;
const ES: u32 = 0x04;
const ERQ: u32 = 0x0C;
const EEI: u32 = 0x14;
const SERQ: u32 = 0x18;
const CERQ: u32 = 0x19;
const CINT: u32 = 0x1C;
const CERR: u32 = 0x1D;
const SSRT: u32 = 0x1E;
const CDNE: u32 = 0x1F;
const INT: u32 = 0x24;
const ERR: u32 = 0x2C;
const HRS: u32 = 0x34;
const DCHPRI: u32 = 0x100;

const START: u32 = 1;
const INTMAJOR: u32 = 2;
const INTHALF: u32 = 4;
const DREQ: u32 = 8;
const ESG: u32 = 0x10;
const MAJORELINK: u32 = 0x20;
const ACTIVE: u32 = 0x40;
const DONE: u32 = 0x80;

/// 100 MHz bus clock.
const CYCLE: u64 = 10 * NS;

#[derive(Clone, Copy)]
struct Tcd {
    saddr: u32,
    attr: u32,
    soff: i16,
    nbytes: u32,
    slast: i32,
    daddr: u32,
    citer: u32,
    doff: i16,
    dlast: i32,
    biter: u32,
    csr: u32,
}

impl Tcd {
    /// 32-bit copy of `words` from 0x1000 to 0x2000 in one minor loop.
    fn copy(words: u32) -> Self {
        Tcd {
            saddr: 0x1000,
            attr: 0x0202,
            soff: 4,
            nbytes: 4 * words,
            slast: 0,
            daddr: 0x2000,
            citer: 1,
            doff: 4,
            dlast: 0,
            biter: 1,
            csr: 0,
        }
    }
    fn words(&self) -> [u32; 8] {
        [
            self.saddr,
            self.attr << 16 | u32::from(self.soff as u16),
            self.nbytes,
            self.slast as u32,
            self.daddr,
            self.citer << 16 | u32::from(self.doff as u16),
            self.dlast as u32,
            self.biter << 16 | self.csr,
        ]
    }
}

fn dma() -> (Rig, usize) {
    let mut rig = Rig {
        ram_base: 0x1000,
        ram: (0..0x4000u32).map(|i| (i ^ i >> 8) as u8).collect(),
        ..Rig::default()
    };
    let i = rig.add(Box::new(Edma::new()));
    rig.clock(i, CLOCK_BUS, 100_000_000);
    (rig, i)
}

fn tcd(ch: u32) -> u32 {
    0x1000 + 32 * ch
}
fn load(rig: &mut Rig, i: usize, ch: u32, t: Tcd) {
    for (k, w) in t.words().into_iter().enumerate() {
        rig.wr(i, tcd(ch) + 4 * k as u32, w);
    }
}
fn csr(rig: &mut Rig, i: usize, ch: u32) -> u32 {
    rig.rd_w(i, tcd(ch) + 0x1E, Width::Half)
}
fn start(rig: &mut Rig, i: usize, ch: u32) {
    rig.wr_w(i, SSRT, Width::Byte, ch);
}
/// (is write, address, bytes) of every bus access.
fn accesses(rig: &Rig) -> Vec<(bool, u32, u32)> {
    let log = rig.bus_log.iter();
    log.map(|e| (e.1, e.2, e.3.bytes())).collect()
}
/// First destination address byte of every write.
fn writes(rig: &Rig) -> Vec<u32> {
    let log = rig.bus_log.iter().filter(|e| e.1);
    log.map(|e| e.2).collect()
}

/// Verifies MCU-008, MCU-033.
#[test]
fn reset_values() {
    let (mut rig, i) = dma();
    assert_eq!(rig.rd(i, CR), 0x400);
    for r in [ES, ERQ, EEI, SERQ, CINT, INT, ERR, HRS] {
        assert_eq!(rig.rd(i, r), 0, "{r:#x}");
    }
    // Priority equals the channel number; the group shows in bits 5:4.
    assert_eq!(rig.rd(i, DCHPRI), 0x0001_0203);
    assert_eq!(rig.rd(i, DCHPRI + 0x1C), 0x1C1D_1E1F);
    for w in 0..256 {
        assert_eq!(rig.rd(i, 0x1000 + 4 * w), 0);
    }
    let e = rig
        .call(i, |m, c| m.read(0x40, Width::Word, c))
        .unwrap_err();
    assert_eq!(e.kind, BusErrorKind::Denied);
    let e = rig.call(i, |m, c| m.read(0x140, Width::Byte, c));
    assert!(matches!(
        e.unwrap_err().kind,
        BusErrorKind::Unsupported { .. }
    ));
}

/// Verifies MCU-008.
#[test]
fn command_registers() {
    let (mut rig, i) = dma();
    rig.wr_w(i, SERQ, Width::Byte, 5);
    rig.wr_w(i, SERQ, Width::Byte, 31);
    assert_eq!(rig.rd(i, ERQ), 0x8000_0020);
    rig.wr_w(i, CERQ, Width::Byte, 0x80 | 5);
    assert_eq!(rig.rd(i, ERQ), 0x8000_0020, "NOP");
    rig.wr_w(i, CERQ, Width::Byte, 5);
    assert_eq!(rig.rd(i, ERQ), 0x8000_0000);
    // One word write: SERQ nop, CERQ all, SEEI channel 3, CEEI nop.
    rig.wr(i, SERQ, 0x8040_0380);
    assert_eq!((rig.rd(i, ERQ), rig.rd(i, EEI)), (0, 8));
}

/// RM 22.5.4.1: sixteen bytes, byte source, word destination.
/// Verifies MCU-029.
#[test]
fn single_request_example() {
    let (mut rig, i) = dma();
    let t = Tcd {
        saddr: 0x1000,
        attr: 0x0002,
        soff: 1,
        nbytes: 16,
        slast: -16,
        daddr: 0x2000,
        citer: 1,
        doff: 4,
        dlast: -16,
        biter: 1,
        csr: INTMAJOR | START,
    };
    load(&mut rig, i, 0, t);
    rig.run(3 * CYCLE);
    assert_eq!(csr(&mut rig, i, 0), INTMAJOR | ACTIVE);
    rig.run(US);
    let mut expect = vec![];
    for w in 0..4 {
        expect.extend((0..4).map(|b| (false, 0x1000 + 4 * w + b, 1)));
        expect.push((true, 0x2000 + 4 * w, 4));
    }
    assert_eq!(accesses(&rig), expect);
    assert_eq!(rig.ram[0x1000..0x1010], rig.ram[..0x10].to_vec());
    assert_eq!(rig.rd(i, tcd(0)), 0x1000);
    assert_eq!(rig.rd(i, tcd(0) + 0x10), 0x2000);
    assert_eq!(csr(&mut rig, i, 0), DONE | INTMAJOR);
    assert_eq!(rig.rd(i, INT), 1);
    assert!(rig.irq_level(i, IrqLine(0)));
    rig.wr_w(i, CINT, Width::Byte, 0);
    assert!(!rig.irq_level(i, IrqLine(0)));
    rig.wr_w(i, CDNE, Width::Byte, 0);
    assert_eq!(csr(&mut rig, i, 0), INTMAJOR);
}

/// RM 22.5.4.2: two requests; and 12 cycles from a cold hardware start.
/// Verifies MCU-029.
#[test]
fn hardware_requests_and_timing() {
    let (mut rig, i) = dma();
    let t = Tcd {
        attr: 0x0002,
        soff: 1,
        nbytes: 16,
        slast: -32,
        dlast: -32,
        citer: 2,
        biter: 2,
        csr: INTMAJOR | DREQ,
        ..Tcd::copy(4)
    };
    load(&mut rig, i, 0, t);
    rig.call(i, |m, c| m.trigger(0, true, c));
    assert_eq!(rig.rd(i, HRS), 0);
    rig.run(US);
    assert!(rig.bus_log.is_empty(), "request is not enabled");
    rig.wr(i, ERQ, 1);
    assert_eq!(rig.rd(i, HRS), 1);
    let t0 = rig.now.as_ps();
    rig.run(10 * CYCLE);
    rig.call(i, |m, c| m.trigger(0, false, c));
    rig.run(US);
    // 3 cycles arbitration, 4 entry, then the first read.
    assert_eq!(rig.bus_log[0].0.as_ps() - t0, 7 * CYCLE);
    assert_eq!(rig.rd(i, tcd(0)), 0x1010);
    assert_eq!(rig.rd(i, tcd(0) + 0x10), 0x2010);
    assert_eq!(rig.rd_w(i, tcd(0) + 0x14, Width::Half), 1);
    assert_eq!(csr(&mut rig, i, 0) & (DONE | ACTIVE), 0);
    rig.call(i, |m, c| m.trigger(0, true, c));
    rig.run(US);
    assert_eq!(rig.rd(i, tcd(0)), 0x1000);
    assert_eq!(rig.rd(i, tcd(0) + 0x10), 0x2000);
    assert_eq!(rig.rd_w(i, tcd(0) + 0x14, Width::Half), 2);
    assert_eq!((rig.rd(i, INT), rig.rd(i, ERQ)), (1, 0), "DREQ");
    assert_eq!(rig.ram[0x1000..0x1020], rig.ram[..0x20].to_vec());
    assert_eq!(rig.bus_log.len(), 40);

    // One read and one write take 11 cycles from a software start and 12 from a request.
    for (hardware, cycles) in [(false, 11), (true, 12)] {
        let (mut rig, i) = dma();
        load(
            &mut rig,
            i,
            0,
            Tcd {
                csr: INTMAJOR | DREQ,
                ..Tcd::copy(1)
            },
        );
        if hardware {
            rig.wr(i, ERQ, 1);
            rig.call(i, |m, c| m.trigger(0, true, c));
        } else {
            start(&mut rig, i, 0);
        }
        rig.run(US);
        assert_eq!(rig.irqs[0].0.as_ps(), cycles * CYCLE);
        assert_eq!(rig.irqs.len(), 1);
    }
}

/// Verifies MCU-029.
#[test]
fn half_interrupt_and_linking_counts() {
    let (mut rig, i) = dma();
    let t = Tcd {
        citer: 4,
        biter: 4,
        csr: INTHALF,
        ..Tcd::copy(1)
    };
    load(&mut rig, i, 2, t);
    start(&mut rig, i, 2);
    rig.run(US);
    assert_eq!(rig.rd(i, INT), 0);
    start(&mut rig, i, 2);
    rig.run(US);
    assert_eq!(rig.rd(i, INT), 4, "CITER == BITER / 2");
}

/// RM table 22-9: a 16-byte circular source queue.
/// Verifies MCU-029.
#[test]
fn modulo() {
    let (mut rig, i) = dma();
    let t = Tcd {
        saddr: 0x1070,
        attr: 4 << 11 | 0x0202,
        ..Tcd::copy(6)
    };
    load(&mut rig, i, 0, t);
    start(&mut rig, i, 0);
    rig.run(US);
    let reads: Vec<u32> = rig.bus_log.iter().filter(|e| !e.1).map(|e| e.2).collect();
    assert_eq!(reads, [0x1070, 0x1074, 0x1078, 0x107C, 0x1070, 0x1074]);
}

/// Verifies MCU-029.
#[test]
fn sizes_and_bursts() {
    // 32-byte burst to 16-bit destination.
    let (mut rig, i) = dma();
    let t = Tcd {
        attr: 0x0501,
        soff: 32,
        nbytes: 32,
        doff: -2,
        daddr: 0x2100,
        ..Tcd::copy(8)
    };
    load(&mut rig, i, 0, t);
    start(&mut rig, i, 0);
    rig.run(US);
    let a = accesses(&rig);
    assert_eq!(a[..4], [0, 8, 16, 24].map(|o| (false, 0x1000 + o, 8)));
    assert_eq!(a.len(), 20);
    assert_eq!((a[4], a[19]), ((true, 0x2100, 2), (true, 0x20E2, 2)));
    assert_eq!(rig.ram[0x1100..0x1102], rig.ram[..2].to_vec());
    assert_eq!(rig.ram[0x10E2..0x10E4], rig.ram[30..32].to_vec());
    assert_eq!(rig.rd(i, tcd(0)), 0x1020);
}

/// Verifies MCU-029.
#[test]
fn minor_loop_offsets() {
    let (mut rig, i) = dma();
    rig.wr(i, CR, 0x480);
    // Both offsets of -8 after an 8-byte minor loop. The last loop uses SLAST only.
    let mloff = (-8i32 as u32 & 0xF_FFFF) << 10;
    let t = Tcd {
        nbytes: 3 << 30 | mloff | 8,
        citer: 2,
        biter: 2,
        slast: 0x40,
        ..Tcd::copy(2)
    };
    load(&mut rig, i, 0, t);
    start(&mut rig, i, 0);
    rig.run(US);
    assert_eq!(rig.rd(i, tcd(0)), 0x1000);
    assert_eq!(rig.rd(i, tcd(0) + 0x10), 0x2000);
    start(&mut rig, i, 0);
    rig.run(US);
    assert_eq!(rig.rd(i, tcd(0)), 0x1048);
    assert_eq!(rig.rd(i, tcd(0) + 0x10), 0x2008);
}

/// RM 22.5.6: CITER 4 with minor links to channel 12 and a major link to channel 7.
/// Verifies MCU-029.
#[test]
fn channel_linking() {
    let (mut rig, i) = dma();
    let iter = 0x8000 | 12 << 9 | 4;
    let t = Tcd {
        citer: iter,
        biter: iter,
        csr: 7 << 8 | MAJORELINK,
        ..Tcd::copy(1)
    };
    load(&mut rig, i, 1, t);
    load(
        &mut rig,
        i,
        12,
        Tcd {
            daddr: 0x3000,
            dlast: -4,
            ..Tcd::copy(1)
        },
    );
    load(
        &mut rig,
        i,
        7,
        Tcd {
            daddr: 0x4000,
            dlast: -4,
            ..Tcd::copy(1)
        },
    );
    for _ in 0..4 {
        start(&mut rig, i, 1);
        rig.run(US);
    }
    assert_eq!(
        writes(&rig),
        [
            0x2000, 0x3000, 0x2004, 0x3000, 0x2008, 0x3000, 0x200C, 0x4000
        ]
    );
    assert_eq!(rig.rd_w(i, tcd(1) + 0x14, Width::Half), iter);
}

/// Verifies MCU-029.
#[test]
fn continuous_link_runs_the_whole_major_loop() {
    for (cr, gap) in [(0x400, 9 + 2), (0x440, 9)] {
        let (mut rig, i) = dma();
        rig.wr(i, CR, cr);
        let iter = 0x8000 | 3 << 9 | 3;
        load(
            &mut rig,
            i,
            3,
            Tcd {
                citer: iter,
                biter: iter,
                ..Tcd::copy(1)
            },
        );
        start(&mut rig, i, 3);
        rig.run(US);
        let w: Vec<_> = rig.bus_log.iter().filter(|e| e.1).collect();
        assert_eq!(writes(&rig), [0x2000, 0x2004, 0x2008]);
        // Nine cycles per request, two more when a link takes part in arbitration.
        assert_eq!(w[1].0.as_ps() - w[0].0.as_ps(), gap * CYCLE);
        assert_eq!(csr(&mut rig, i, 3), DONE);
    }
}

/// Verifies MCU-029.
#[test]
fn scatter_gather() {
    let (mut rig, i) = dma();
    let second = Tcd {
        saddr: 0x1010,
        daddr: 0x3000,
        csr: START | INTMAJOR,
        ..Tcd::copy(2)
    };
    for (k, w) in second.words().into_iter().enumerate() {
        rig.ram[0x800 + 4 * k..0x804 + 4 * k].copy_from_slice(&w.to_be_bytes());
    }
    let first = Tcd {
        dlast: 0x1800,
        csr: ESG,
        ..Tcd::copy(1)
    };
    load(&mut rig, i, 4, first);
    start(&mut rig, i, 4);
    rig.run(US);
    let a = accesses(&rig);
    assert_eq!(a[2..6], [0, 8, 16, 24].map(|o| (false, 0x1800 + o, 8)));
    assert_eq!(writes(&rig), [0x2000, 0x3000, 0x3004]);
    assert_eq!(rig.rd(i, INT), 1 << 4);
    assert_eq!(csr(&mut rig, i, 4), DONE | INTMAJOR);
    // ESG and MAJORELINK cannot be set while DONE is set.
    rig.wr_w(i, tcd(4) + 0x1E, Width::Half, DONE | ESG | MAJORELINK);
    assert_eq!(csr(&mut rig, i, 4), DONE);

    load(
        &mut rig,
        i,
        5,
        Tcd {
            dlast: 0x1810,
            csr: ESG,
            ..Tcd::copy(1)
        },
    );
    start(&mut rig, i, 5);
    rig.run(US);
    assert_eq!(rig.rd(i, ES), 0x8000_0000 | 5 << 8 | 4, "SGE");
}

/// Verifies MCU-029.
#[test]
fn configuration_errors() {
    let good = Tcd::copy(2);
    let cases = [
        (
            Tcd {
                saddr: 0x1002,
                ..good
            },
            0x80,
        ),
        (Tcd { soff: 2, ..good }, 0x40),
        (
            Tcd {
                daddr: 0x2001,
                ..good
            },
            0x20,
        ),
        (Tcd { doff: 1, ..good }, 0x10),
        (Tcd { nbytes: 6, ..good }, 0x08),
        (Tcd { citer: 0, ..good }, 0x08),
        (
            Tcd {
                attr: 0x0402,
                ..good
            },
            0x80,
        ),
    ];
    for (t, bit) in cases {
        let (mut rig, i) = dma();
        rig.wr(i, EEI, 1 << 9);
        load(&mut rig, i, 9, t);
        start(&mut rig, i, 9);
        rig.run(US);
        assert_eq!(rig.rd(i, ES), 0x8000_0000 | 9 << 8 | bit);
        assert_eq!(rig.rd(i, ERR), 1 << 9);
        assert!(rig.bus_log.is_empty());
        assert_eq!(csr(&mut rig, i, 9), 0);
        assert!(rig.irq_level(i, IRQ_ERROR));
        rig.wr_w(i, CERR, Width::Byte, 9);
        assert!(!rig.irq_level(i, IRQ_ERROR));
        assert_eq!(rig.rd(i, ES) >> 31, 0);
    }
}

/// Verifies MCU-029.
#[test]
fn bus_errors_stop_after_the_next_access() {
    // Destination fails: the write at 0x9000 and one more read happen.
    let (mut rig, i) = dma();
    rig.wr(i, CR, 0x410);
    load(
        &mut rig,
        i,
        0,
        Tcd {
            daddr: 0x9000,
            csr: INTMAJOR,
            ..Tcd::copy(4)
        },
    );
    start(&mut rig, i, 0);
    rig.run(US);
    assert_eq!(
        accesses(&rig),
        [(false, 0x1000, 4), (true, 0x9000, 4), (false, 0x1004, 4)]
    );
    assert_eq!(rig.rd(i, ES), 0x8000_0001);
    assert_eq!(csr(&mut rig, i, 0), INTMAJOR, "no DONE");
    assert_eq!(rig.rd(i, INT), 0);
    // Halt on error blocks further service until HALT is cleared.
    assert_eq!(rig.rd(i, CR), 0x430);
    load(&mut rig, i, 1, Tcd::copy(1));
    start(&mut rig, i, 1);
    rig.run(US);
    assert_eq!(rig.bus_log.len(), 3);
    rig.wr(i, CR, 0x400);
    rig.run(US);
    assert_eq!(rig.bus_log.len(), 5);

    // Source fails: the write still executes.
    let (mut rig, i) = dma();
    load(
        &mut rig,
        i,
        0,
        Tcd {
            saddr: 0x9000,
            ..Tcd::copy(4)
        },
    );
    start(&mut rig, i, 0);
    rig.run(US);
    assert_eq!(accesses(&rig), [(true, 0x2000, 4)]);
    assert_eq!(rig.rd(i, ES), 0x8000_0002);
}

fn four_channels(rig: &mut Rig, i: usize) {
    for ch in [2, 5, 17, 30] {
        load(
            rig,
            i,
            ch,
            Tcd {
                daddr: 0x2000 + 0x10 * ch,
                ..Tcd::copy(1)
            },
        );
    }
    // Requests appear together: HALT holds the engine.
    let cr = rig.rd(i, CR);
    rig.wr(i, CR, cr | 0x20);
    for ch in [2, 5, 17, 30] {
        start(rig, i, ch);
    }
    rig.wr(i, CR, cr);
    rig.run(US);
}

fn order(rig: &Rig) -> Vec<u32> {
    writes(rig).iter().map(|a| (a - 0x2000) / 0x10).collect()
}

/// Verifies MCU-029.
#[test]
fn arbitration() {
    let (mut rig, i) = dma();
    four_channels(&mut rig, i);
    assert_eq!(order(&rig), [30, 17, 5, 2]);

    let (mut rig, i) = dma();
    rig.wr(i, CR, 0x100);
    // Swap the priorities of channels 2 and 5.
    rig.wr_w(i, DCHPRI + 2, Width::Byte, 5);
    rig.wr_w(i, DCHPRI + 5, Width::Byte, 2);
    four_channels(&mut rig, i);
    assert_eq!(order(&rig), [2, 5, 30, 17]);
    assert_eq!(rig.rd(i, ERR), 0);

    // Round robin in both levels.
    let (mut rig, i) = dma();
    rig.wr(i, CR, 0x40C);
    four_channels(&mut rig, i);
    assert_eq!(order(&rig), [30, 5, 17, 2]);

    // Equal channel priority: lowest channel first, with an error.
    let (mut rig, i) = dma();
    rig.wr_w(i, DCHPRI + 2, Width::Byte, 5);
    four_channels(&mut rig, i);
    assert_eq!(order(&rig), [30, 17, 2, 5]);
    assert_eq!(rig.rd(i, ES), 0x8000_4000);

    let (mut rig, i) = dma();
    rig.wr(i, CR, 0);
    four_channels(&mut rig, i);
    assert_eq!(rig.rd(i, ES), 0x8000_8000);
}

/// Verifies MCU-029.
#[test]
fn preemption() {
    for (ecp, dpa, preempts) in [(0x80, 0, true), (0, 0, false), (0x80, 0x40, false)] {
        let (mut rig, i) = dma();
        rig.wr_w(i, DCHPRI + 1, Width::Byte, ecp | 1);
        rig.wr_w(i, DCHPRI + 6, Width::Byte, dpa | 6);
        load(&mut rig, i, 1, Tcd::copy(8));
        load(
            &mut rig,
            i,
            6,
            Tcd {
                daddr: 0x3000,
                ..Tcd::copy(1)
            },
        );
        start(&mut rig, i, 1);
        // Reads at cycles 6 and 8, writes at 7 and 9. The third sequence is chosen by then.
        rig.run(9 * CYCLE);
        start(&mut rig, i, 6);
        rig.run(4 * CYCLE);
        assert_eq!(csr(&mut rig, i, 1) & ACTIVE, ACTIVE);
        assert_eq!(csr(&mut rig, i, 6) & ACTIVE != 0, preempts);
        rig.run(US);
        let w = writes(&rig);
        assert_eq!(w.len(), 9);
        let at = w.iter().position(|&a| a == 0x3000).unwrap();
        assert_eq!(at, if preempts { 3 } else { 8 });
        assert_eq!(rig.ram[0x1000..0x1020], rig.ram[..0x20].to_vec());
    }
}

/// Verifies MCU-029.
#[test]
fn cancel() {
    for (bit, es) in [(1 << 17, 0), (1 << 16, 0x8001_0000)] {
        let (mut rig, i) = dma();
        load(&mut rig, i, 0, Tcd::copy(64));
        start(&mut rig, i, 0);
        // The read of the third sequence is done; its write still follows.
        rig.run(10 * CYCLE);
        assert_eq!(rig.rd(i, tcd(0) + 8), 248, "remaining bytes");
        assert_eq!(rig.rd(i, tcd(0)), 0x100C);
        rig.wr(i, CR, 0x400 | bit);
        rig.run(US);
        assert_eq!(writes(&rig), [0x2000, 0x2004, 0x2008]);
        assert_eq!(rig.rd(i, CR), 0x400);
        assert_eq!(rig.rd(i, ES), es);
        assert_eq!(csr(&mut rig, i, 0) & ACTIVE, 0);
        assert_eq!(rig.rd(i, tcd(0) + 8), 256);
    }
}

/// Verifies MCU-029.
#[test]
fn bandwidth_control_and_debug_halt() {
    let (mut rig, i) = dma();
    rig.wr(i, CR, 0x402);
    load(
        &mut rig,
        i,
        0,
        Tcd {
            csr: 2 << 14,
            ..Tcd::copy(2)
        },
    );
    rig.call(i, |m, c| m.freeze(true, c));
    start(&mut rig, i, 0);
    rig.run(US);
    assert!(rig.bus_log.is_empty());
    rig.call(i, |m, c| m.freeze(false, c));
    rig.run(US);
    let t: Vec<u64> = rig.bus_log.iter().map(|e| e.0.as_ps() / CYCLE).collect();
    // No stall after the first access; four cycles after the others.
    assert_eq!([t[1] - t[0], t[2] - t[1], t[3] - t[2]], [1, 5, 5]);
}

#[test]
fn state_round_trip_and_clock_change_mid_transfer() {
    let run = |split: bool| {
        let (mut rig, i) = dma();
        load(
            &mut rig,
            i,
            0,
            Tcd {
                csr: INTMAJOR,
                ..Tcd::copy(8)
            },
        );
        start(&mut rig, i, 0);
        rig.run(12 * CYCLE);
        if split {
            let state = rig.models[i].save();
            let mut other = Edma::new();
            other.load(&state).unwrap();
            assert_eq!(other.save(), state);
            rig.models[i] = Box::new(other);
        }
        rig.run(US);
        rig.bus_log
    };
    assert_eq!(run(true), run(false));
    assert!(Edma::new().load(&[1, 2, 3]).is_err());

    let (mut rig, i) = dma();
    load(&mut rig, i, 0, Tcd::copy(8));
    start(&mut rig, i, 0);
    rig.run(12 * CYCLE);
    let before = rig.bus_log.len();
    rig.call(i, |m, c| m.clock_changed(CLOCK_BUS, None, c));
    rig.run(US);
    assert_eq!(rig.bus_log.len(), before);
    rig.clock(i, CLOCK_BUS, 50_000_000);
    rig.run(US);
    assert_eq!(rig.bus_log.len(), 16);
    let n = rig.bus_log.len();
    assert_eq!(
        rig.bus_log[n - 1].0.as_ps() - rig.bus_log[n - 2].0.as_ps(),
        20 * NS
    );
}

fn with_mux(cfg: DmaMuxConfig) -> (Rig, usize, usize) {
    let (mut rig, d) = dma();
    let m = rig.add(Box::new(DmaMux::new(cfg)));
    for ch in 0..16 {
        rig.routes.push(Route {
            from: (m, ch),
            to: (d, ch),
        });
        rig.routes.push(Route {
            from: (d, ch),
            to: (m, SINK_DONE + ch),
        });
    }
    (rig, d, m)
}

/// Verifies MCU-029.
#[test]
fn always_on_source_and_periodic_trigger() {
    let (mut rig, d, m) = with_mux(DmaMuxConfig::mpc5744p());
    let t = Tcd {
        citer: 3,
        biter: 3,
        csr: DREQ,
        ..Tcd::copy(1)
    };
    load(&mut rig, d, 1, t);
    rig.wr(d, ERQ, 2);
    assert_eq!(rig.rd(m, 0), 0);
    // Enable without trigger: the major loop runs without a break.
    rig.wr_w(m, 1, Width::Byte, 0x80 | 24);
    rig.run(US);
    assert_eq!(rig.bus_log.len(), 6);
    assert_eq!(rig.rd(d, ERQ), 0);

    rig.wr_w(m, 1, Width::Byte, 0);
    rig.wr(d, ERQ, 2);
    rig.wr_w(m, 1, Width::Byte, 0xC0 | 24);
    rig.run(US);
    assert_eq!(rig.bus_log.len(), 6);
    for k in 1..=3 {
        rig.call(m, |p, c| p.trigger(SINK_PERIODIC + 1, true, c));
        rig.call(m, |p, c| p.trigger(SINK_PERIODIC + 1, false, c));
        rig.run(US);
        assert_eq!(rig.bus_log.len(), 6 + 2 * k, "one minor loop per trigger");
    }

    // A trigger without a request is ignored.
    rig.wr_w(m, 2, Width::Byte, 0xC0 | 7);
    rig.call(m, |p, c| p.trigger(SINK_PERIODIC + 2, true, c));
    rig.call(m, |p, c| p.trigger(7, true, c));
    assert_eq!(rig.rd(d, HRS), 0);
    rig.wr(d, ERQ, 4);
    assert_eq!(rig.rd(d, HRS), 0);
}

/// A LINFlexD in UART mode with a transmit FIFO is fed by the eDMA through the multiplexer.
/// Verifies MCU-029.
#[test]
fn uart_transmit_by_dma() {
    let (mut rig, d, m) = with_mux(DmaMuxConfig::mpc5744p());
    let u = rig.add(Box::new(Linflexd::new(LinflexConfig::mpc5744p())));
    rig.clock(u, linflexd::CLOCK_LIN, 80_000_000);
    rig.map.push((0xF000_0000, 0x200, u));
    rig.dma.push((u, linflexd::DMA_TX, m, 20));
    rig.ram[..4].copy_from_slice(b"Hi!\n");
    rig.wr(u, 0x00, 0x81);
    rig.wr(u, 0x10, 1);
    // UART mode, 8 data bits, transmitter on, transmit FIFO.
    rig.wr(u, 0x10, 1 | 1 << 1 | 1 << 4 | 1 << 8);
    rig.wr(u, 0x28, 5);
    rig.wr(u, 0x00, 0x80);
    let t = Tcd {
        attr: 0,
        soff: 1,
        nbytes: 1,
        daddr: 0xF000_003B,
        doff: 0,
        citer: 4,
        biter: 4,
        csr: DREQ | INTMAJOR,
        ..Tcd::copy(1)
    };
    load(&mut rig, d, 0, t);
    rig.wr_w(m, 0, Width::Byte, 0x80 | 20);
    rig.wr(d, ERQ, 1);
    // DMATXE bit 0.
    rig.wr(u, 0x98, 1);
    rig.run(MS);
    assert_eq!(rig.rd(d, INT), 1);
    assert_eq!(rig.rd(d, ERR), 0);
    // 1 MBd: 10 bits per character.
    let edges = rig.edges(u, linflexd::PORT_TX);
    let first = edges.iter().find(|e| !e.1).unwrap().0;
    let level = |t: u64| edges.iter().rev().find(|e| e.0 <= t).unwrap().1;
    let mut text = vec![];
    for c in 0..4 {
        let bit = |b: u64| level(first + (10 * c + b) * US + US / 2);
        assert!(!bit(0) && bit(9));
        text.push((0..8).fold(0, |v, b| v | u8::from(bit(b + 1)) << b));
    }
    assert_eq!(text, b"Hi!\n");
}
