//! Access times that the manuals state for SRAM. docs/timing.html lists the sources and what they
//! leave open. The words are worked out by hand from the instruction formats.
//!
//! Sources: MPC5744PRM Rev. 6, 14.4.8, 30.2.1 and 30.3.1.2; MPC5748GRM Rev. 7.1, 72.4.1.2
//! Reference: Req: MEM-016, MODE-008, plans/20261230_215228_e200-sim-parallel-build.md
mod support;
use sim_board::Bench;
use sim_mcu::control::*;
use support::*;

const SRAM: u32 = 0x4000_0000;
const PRAM: u32 = 0xFC02_0000;
/// Both devices start with the internal oscillator of 16 MHz.
const CYCLE: u64 = 62_500;

/// Writes r5 to the controller at r3. The time of a stop is the start of the last instruction, so
/// this and the measured part end with the second word of a doubleword, which costs nothing.
const SET: [u32; 4] = [
    0x54A3_0000, // e_stw r5,0(r3)
    0x1D08_0001, // e_add16i r8,r8,1
    0x1D08_0001,
    0x1D08_0001,
];
/// Three loads and one store, in four doublewords of code.
const STRAIGHT: [u32; 8] = [
    0x50C4_0000, // e_lwz r6,0(r4)
    0x50C4_0004, // e_lwz r6,4(r4)
    0x50E4_0000, // e_lwz r7,0(r4)
    0x54E4_0008, // e_stw r7,8(r4)
    0x1D08_0001, // e_add16i r8,r8,1
    0x1D08_0001,
    0x1D08_0001,
    0x1D08_0001,
];
/// A loop inside one doubleword.
const LOOP: [u32; 2] = [
    0x1D08_0001, // again: e_add16i r8,r8,1
    0x79FF_FFFC, // e_b again
];

struct Case {
    board: &'static str,
    core: u8,
    fidelity: Fidelity,
    /// Address of the controller, address of the data.
    pram: u32,
    data: u32,
    words: &'static [u32],
    count: u64,
}
const P: Case = Case {
    board: "DEVKIT-MPC5744P-rev-E1",
    core: 0,
    fidelity: Fidelity::InstructionTimed,
    pram: PRAM,
    data: SRAM + 0x100,
    words: &STRAIGHT,
    count: 8,
};
const G: Case = Case {
    board: "DEVKIT-MPC5748G-rev-D",
    ..P
};

fn segment(address: u32, words: &[u32]) -> Segment {
    Segment {
        address,
        data: words.iter().flat_map(|w| w.to_be_bytes()).collect(),
        zero_fill: 0,
    }
}

impl Case {
    fn config(&self) -> SimConfig {
        let mut c = config(vec![device("dut", self.board)]);
        c.fidelity = self.fidelity;
        c
    }
    fn cpu(&self) -> CoreRef {
        CoreRef {
            device: "dut".into(),
            core: self.core,
        }
    }
    /// A bench that has run `SET` from SRAM.
    fn start(&self, ft_dis: u64) -> Bench {
        let code = SRAM + 0x1000;
        let words = [&SET[..], self.words].concat();
        let mut segments = vec![
            segment(code, &words),
            segment(self.data, &[0x1111_1111, 0x2222_2222, 0, 0]),
        ];
        let mut b = Bench::new(self.config()).unwrap();
        let mode = if self.core == 0 {
            BootMode::Entry
        } else {
            // MPC5748GRM Table 57-5: the header starts CPU2 alone.
            segments.push(segment(0x00FA_0000, &[0x005A_0001, code, 0, 0, 0, 0]));
            BootMode::BootHeader
        };
        let image = Image {
            entry: code,
            segments,
            sha256: [7; 32],
        };
        b.load("dut", &image, mode).unwrap();
        for (r, v) in [(3, self.pram.into()), (4, self.data.into()), (5, ft_dis)] {
            b.write_register(&self.cpu(), Register::Gpr(r), v).unwrap();
        }
        self.run(&mut b, SET.len() as u64);
        b
    }
    fn run(&self, b: &mut Bench, n: u64) -> u64 {
        let from = b.now();
        let stop = b.run_instructions(&self.cpu(), n, ms(1)).unwrap();
        assert_eq!(stop, StopReason::InstructionLimit);
        b.now().0 - from.0
    }
    /// Clocks that FT_DIS = 1 adds.
    fn added(&self) -> u64 {
        let [without, with] = [0x200, 0x201].map(|v| {
            let mut b = self.start(v);
            let t = self.run(&mut b, self.count);
            let gpr = |r| b.read_register(&self.cpu(), Register::Gpr(r)).unwrap();
            if self.words == STRAIGHT {
                assert_eq!((gpr(6), gpr(7)), (0x2222_2222, 0x1111_1111));
            }
            t
        });
        assert_eq!((with - without) % CYCLE, 0);
        (with - without) / CYCLE
    }
}

/// Verifies MEM-016.
#[test]
fn ft_dis_adds_a_clock_to_each_sram_read() {
    // Three loads and four doublewords of code. The store costs nothing.
    assert_eq!(P.added(), 3 + 4);
    assert_eq!(G.added(), 3 + 4);
    // Five rounds. Each goes back, and so reads its doubleword again.
    let around = Case {
        words: &LOOP,
        count: 10,
        ..P
    };
    assert_eq!(around.added(), 5);
}

/// Verifies MEM-016: the data memory of the core has no wait state, and each controller of the
/// MPC5748G sets its own SRAM.
#[test]
fn a_controller_sets_only_its_own_sram() {
    let local = Case {
        data: 0x5080_0000,
        ..P
    };
    assert_eq!(local.added(), 4);
    let data = 0x4004_0000;
    let code = Case { data, ..G };
    assert_eq!(code.added(), 4);
    let pram = PRAM + 0x4000;
    assert_eq!(Case { data, pram, ..G }.added(), 3);
    let data = 0x4008_0000;
    let pram = PRAM + 0xC000;
    assert_eq!(Case { data, pram, ..G }.added(), 3);
}

/// Verifies MODE-008, MEM-016: functional timing has no access times, and no number is made up for
/// the Z2 core, whose clock is slower than that of the SRAM.
#[test]
fn other_cases_stay_without_wait_states() {
    let fidelity = Fidelity::Functional;
    assert_eq!(Case { fidelity, ..P }.added(), 0);
    assert_eq!(Case { fidelity, ..G }.added(), 0);
    assert_eq!(Case { core: 2, ..G }.added(), 0);
}

/// Verifies MEM-016, SNAP-001.
#[test]
fn a_restored_run_keeps_the_wait_state() {
    let mut first = P.start(0x201);
    P.run(&mut first, 3);
    let saved = first.snapshot().unwrap();
    let mut second = Bench::new(P.config()).unwrap();
    second.restore(&saved).unwrap();
    assert_eq!(P.run(&mut first, 5), P.run(&mut second, 5));
    assert!(first.snapshot().unwrap() == second.snapshot().unwrap());
}

const FLASH: u32 = 0x0100_0000;
const PFCR1: u32 = 0xFC03_0000;
const ADD: u32 = 0x1D08_0001; // e_add16i r8,r8,1

/// Runs `SET` with a value for PFCR1 and seven more words in the first line of flash, then `words`.
fn from_flash(pfcr1: u64, fidelity: Fidelity, words: &[u32]) -> (Case, Bench) {
    let case = Case { fidelity, ..P };
    let line = [&SET[..], &[ADD; 4], words].concat();
    let image = Image {
        entry: FLASH,
        segments: vec![segment(FLASH, &line)],
        sha256: [7; 32],
    };
    let mut b = Bench::new(case.config()).unwrap();
    b.load("dut", &image, BootMode::Entry).unwrap();
    for (r, v) in [(3, PFCR1.into()), (5, pfcr1)] {
        b.write_register(&case.cpu(), Register::Gpr(r), v).unwrap();
    }
    case.run(&mut b, 8);
    (case, b)
}

/// Verifies MEM-016. RWSC is 6, so a miss costs 7 clocks (MPC5744PRM 31.4.1 and 31.5.8.1).
#[test]
fn straight_code_in_flash() {
    let clocks = |pfcr1, fidelity| {
        let (case, mut b) = from_flash(pfcr1, fidelity, &[ADD; 16]);
        case.run(&mut b, 16) / CYCLE
    };
    let timed = Fidelity::InstructionTimed;
    // Without buffers each of the 8 doublewords comes from the array. With them each of the 2
    // lines does. With prefetch the hits in the line before have fetched it.
    assert_eq!(clocks(0x601, timed), 16 + 8 * 7);
    assert_eq!(clocks(0x603, timed), 16 + 2 * 7);
    assert_eq!(clocks(0x1_0617, timed), 16);
    for v in [0x601, 0x603, 0x1_0617] {
        assert_eq!(clocks(v, Fidelity::Functional), 16);
    }
}

/// Verifies MEM-016: a loop of eight lines stays in the buffers, one of nine does not.
#[test]
fn loops_of_eight_and_nine_lines() {
    for (lines, misses) in [(8, 0), (9, 3)] {
        let mut words = vec![ADD; lines * 8 - 1];
        // e_b to the first word.
        words.push(0x7800_0000 | (4 - 32 * lines as i32) as u32 & 0x01FF_FFFE);
        let (case, mut b) = from_flash(0x603, Fidelity::InstructionTimed, &words);
        let round = words.len() as u64;
        case.run(&mut b, 2 * round);
        // The branch takes 3 clocks. Of nine lines, three share a set and replace each other.
        let clocks = case.run(&mut b, round) / CYCLE;
        assert_eq!(clocks, round - 1 + 3 + misses * 7, "{lines} lines");
    }
}
