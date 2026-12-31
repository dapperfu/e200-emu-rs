//! Injected faults of memory cells, from the cell to the reaction of the firmware. The words of
//! the program come from powerpc-eabivle-as.
//!
//! Sources: MPC5744PRM Rev. 6, 7.12.2, 31.5.10 and chapters 68 and 69; Addendum Rev. 2,
//! Table 2-22
mod support;
use sim_board::Bench;
use sim_kernel::SimTime;
use sim_mcu::control::*;
use sim_scenario::{Factory, Verdict, run as run_scenario};
use support::*;

const FLASH: u32 = 0x0100_0000;
const SRAM: u32 = 0x4000_0000;
const MEMU: u32 = 0xFFF5_0000;
const FCCU: u32 = 0xFBF5_8000;
const C55FMC: u32 = 0xFFFE_0000;

fn us(n: u64) -> SimTime {
    SimTime(n * 1_000_000)
}

/// Purpose: Read one address until an error is handled.
/// Constraints: `first` loads r3 with the address. The FCCU gives an NMI for fault 15 at once
/// and a short reset for fault 22, and alarms for the others. The handler records the machine
/// check syndrome in r10 and r11, the MEMU in r12 to r16 and the FCCU in r17 to r19. It clears
/// all of them, reads them again into r20 to r23 and steps over a load that failed.
fn reader(first: u32) -> Image {
    let handler = [
        0x7D5C_8AA6, // mfmcsr r10
        0x7D7D_8AA6, // mfmcar r11
        0x5184_0004, // e_lwz r12,4(r4)
        0x51A4_0020, // e_lwz r13,32(r4)
        0x51C4_0024, // e_lwz r14,36(r4)
        0x51E4_0070, // e_lwz r15,112(r4)
        0x5204_0074, // e_lwz r16,116(r4)
        0x5225_0080, // e_lwz r17,128(r5)
        0x5245_0084, // e_lwz r18,132(r5)
        0x5265_00C0, // e_lwz r19,192(r5)
        0x7D5C_8BA6, // mtmcsr r10
        0x7000_0000, // e_li r0,0
        0x5404_0020, // e_stw r0,32(r4)
        0x5404_0070, // e_stw r0,112(r4)
        0x5584_0004, // e_stw r12,4(r4)
        0x54E5_0090, // e_stw r7,144(r5)
        0x5625_0080, // e_stw r17,128(r5)
        0x54E5_0090, // e_stw r7,144(r5)
        0x5645_0084, // e_stw r18,132(r5)
        0x5284_0004, // e_lwz r20,4(r4)
        0x52A5_0080, // e_lwz r21,128(r5)
        0x52C5_0084, // e_lwz r22,132(r5)
        0x52E5_00C0, // e_lwz r23,192(r5)
        0x1FDE_0001, // e_add16i r30,r30,1
        0x700F_9800, // e_cmp16i r15,0
        0x7A12_0010, // e_beq b4 <handler+0x74>
        0x7C1A_8AA6, // mfmcsrr0 r0
        0x1C00_0004, // e_add16i r0,r0,4
        0x7C1A_8BA6, // mtmcsrr0 r0
        0x000B_4400, // se_rfmci; se_nop
    ];
    let start = [
        first,
        0x709F_E7F5, // e_lis r4,65525
        0x70BF_E3F5, // e_lis r5,64501
        0x70B0_C000, // e_or2i r5,32768
        0x70F5_E334, // e_lis r7,43828
        0x70F3_C0FE, // e_or2i r7,39166
        0x7000_E100, // e_lis r0,256
        0x7C1F_0BA6, // mtivpr r0
        0x73C0_0000, // e_li r30,0
        0x7000_00BC, // e_li r0,188
        0x5405_00F0, // e_stw r0,240(r5)
        0x7012_E137, // e_lis r0,37175
        0x700A_C6AF, // e_or2i r0,22191
        0x5405_0004, // e_stw r0,4(r5)
        0x7000_0001, // e_li r0,1
        0x5405_0000, // e_stw r0,0(r5)
        0x701F_E7BF, // e_lis r0,65471
        0x700F_C7FF, // e_or2i r0,32767
        0x5405_00A4, // e_stw r0,164(r5)
        0x7002_0000, // e_li r0,4096
        0x5405_0050, // e_stw r0,80(r5)
        0x7000_E000, // e_lis r0,0
        0x7010_C000, // e_or2i r0,32768
        0x5405_010C, // e_stw r0,268(r5)
        0x7002_0000, // e_li r0,4096
        0x5405_0098, // e_stw r0,152(r5)
        0x7010_E25A, // e_lis r0,33370
        0x7002_C32B, // e_or2i r0,4907
        0x5405_0004, // e_stw r0,4(r5)
        0x7000_0002, // e_li r0,2
        0x5405_0000, // e_stw r0,0(r5)
        0x50C3_0000, // e_lwz r6,0(r3)
        0x1FFF_0001, // e_add16i r31,r31,1
        0x701E_9800, // e_cmp16i r30,0
        0x7A12_FFF4, // e_beq 17c <loop>
        0x7800_0000, // e_b 18c <done>
    ];
    let code = |offset: u32, words: &[u32]| Segment {
        address: FLASH + offset,
        data: words.iter().flat_map(|w| w.to_be_bytes()).collect(),
        zero_fill: 0,
    };
    Image {
        entry: FLASH + 0x100,
        segments: vec![
            code(0x10, &[0x7800_0030]), // e_b handler
            code(0x40, &handler),
            code(0x100, &start),
            Segment {
                address: SRAM,
                data: vec![0x5A; 16],
                zero_fill: 0,
            },
        ],
        sha256: [7; 32],
    }
}
const READ_SRAM: u32 = 0x7068_E000; // e_lis r3,0x4000
const READ_FLASH: u32 = 0x7060_E102; // e_lis r3,0x0102
const READ_DATA_FLASH: u32 = 0x7060_E080; // e_lis r3,0x0080

fn started(first: u32) -> Bench {
    let mut config = devkit();
    config.strict = true;
    let mut b = Bench::new(config).unwrap();
    b.load("dut", &reader(first), BootMode::Entry).unwrap();
    b
}
fn run(b: &mut Bench, t: SimTime) {
    assert_eq!(b.run_until(t), Ok(StopReason::TimeReached));
}
fn core() -> CoreRef {
    CoreRef {
        device: "dut".into(),
        core: 0,
    }
}
fn gpr(b: &Bench, n: u8) -> u32 {
    b.read_register(&core(), Register::Gpr(n)).unwrap() as u32
}
fn word(b: &Bench, address: u32) -> u32 {
    let bytes = b.read_memory(&core(), address, 4).unwrap();
    u32::from_be_bytes(bytes.try_into().unwrap())
}

/// Verifies MEM-012, MCU-031, SAFE-001, SAFE-002.
#[test]
fn a_corrected_sram_error_gives_the_configured_nmi() {
    let mut b = started(READ_SRAM);
    b.fault_cells("dut", SRAM + 4, 1, Some(us(100))).unwrap();
    run(&mut b, us(100));
    assert!(gpr(&b, 31) > 10, "the loop runs");
    assert_eq!((gpr(&b, 30), b.cell_faults().len()), (0, 1));
    run(&mut b, us(200));
    assert_eq!(gpr(&b, 30), 1, "one handler run");
    assert_eq!(gpr(&b, 6), 0x5A5A_5A5A, "the load gives good data");
    // MCSR: NMI alone. ERR_FLAG[SR_CE], a valid entry with BAD_BIT 0xFF, no uncorrectable one.
    assert_eq!(gpr(&b, 10), 1 << 20);
    assert_eq!(
        [12, 13, 14, 15].map(|n| gpr(&b, n)),
        [0x10, 0x8000_00FF, SRAM, 0]
    );
    // NCF[15] and the fault state.
    assert_eq!((gpr(&b, 17), gpr(&b, 18), gpr(&b, 19) & 7), (1 << 15, 0, 3));
    // All clear again.
    assert_eq!((gpr(&b, 20), gpr(&b, 21), gpr(&b, 23) & 7), (0, 0, 0));
    assert!(b.qualifying() && b.resets().is_empty());
}

/// Verifies MEM-012, MCU-031.
#[test]
fn an_uncorrectable_sram_error_is_a_machine_check_and_two_faults() {
    let mut b = started(READ_SRAM);
    b.fault_cells("dut", SRAM, 2, Some(us(100))).unwrap();
    run(&mut b, us(200));
    assert_eq!((gpr(&b, 30), gpr(&b, 6)), (1, 0x5A5A_5A5A));
    // MCSR: MAV, LD, BUS_DRERR. G is clear without a guarded page.
    assert_eq!((gpr(&b, 10) & !(1 << 13), gpr(&b, 11)), (0x8_8008, SRAM));
    assert_eq!([12, 13, 15, 16].map(|n| gpr(&b, n)), [8, 0, 1 << 31, SRAM]);
    // NCF[16], NCF[44] and the alarm state.
    assert_eq!(
        (gpr(&b, 17), gpr(&b, 18), gpr(&b, 19) & 7),
        (1 << 16, 1 << 12, 2)
    );
    assert_eq!([20, 21, 22].map(|n| gpr(&b, n)), [0; 3]);
    assert_eq!(gpr(&b, 23) & 7, 0);
}

/// Verifies MEM-012, MCU-031, MCU-007.
#[test]
fn an_uncorrectable_flash_error_gives_the_configured_reset() {
    let mut b = started(READ_FLASH);
    b.fault_cells("dut", 0x0102_0000, 2, Some(us(100))).unwrap();
    run(&mut b, us(110));
    let resets = b.resets();
    assert_eq!((resets.len(), resets[0].kind.as_str()), (1, "functional"));
    assert!(resets[0].cause.contains("FCCU"), "{}", resets[0].cause);
}

/// Verifies MEM-012. The single error of the code flash is corrected on the way.
#[test]
fn a_corrected_flash_error_reaches_the_flash_table() {
    let mut b = started(READ_FLASH);
    b.fault_cells("dut", 0x0102_0000, 1, Some(us(100))).unwrap();
    run(&mut b, us(200));
    assert_eq!((gpr(&b, 30), gpr(&b, 6)), (0, u32::MAX));
    assert_eq!(word(&b, MEMU + 4), 0x1000);
    assert_eq!(word(&b, MEMU + 0xC20), 0x8000_00FF);
    assert_eq!(word(&b, MEMU + 0xC24), 0x0102_0000);
    assert_eq!(word(&b, FCCU + 0x80), 1 << 21);
    assert_eq!(word(&b, C55FMC) >> 13 & 5, 0, "SBC needs UT0[SBCE]");
}

/// Verifies MEM-012. RM 31.5.10: the program must look at MCR[EER].
#[test]
fn a_data_flash_error_shows_in_the_flash_controller_only() {
    let mut b = started(READ_DATA_FLASH);
    b.fault_cells("dut", 0x0080_0000, 2, Some(us(100))).unwrap();
    run(&mut b, us(200));
    assert_eq!((gpr(&b, 30), gpr(&b, 6)), (0, u32::MAX));
    assert_eq!([MEMU + 4, FCCU + 0x80].map(|a| word(&b, a)), [0; 2]);
    assert_eq!(word(&b, C55FMC) >> 15 & 1, 1);
}

/// Verifies SNAP-001, MEM-012.
#[test]
fn a_snapshot_keeps_the_fault() {
    let mut b = started(READ_SRAM);
    b.fault_cells("dut", SRAM, 2, Some(us(100))).unwrap();
    run(&mut b, us(50));
    let early = b.snapshot().unwrap();
    run(&mut b, us(100));
    let armed = b.snapshot().unwrap();
    run(&mut b, us(200));
    let end = b.snapshot().unwrap();
    for part in [early, armed] {
        let mut c = started(READ_SRAM);
        c.restore(&part).unwrap();
        run(&mut c, us(200));
        assert_eq!(c.cell_faults(), b.cell_faults());
        assert!(c.snapshot().unwrap() == end, "the runs differ");
    }
}

/// Verifies MEM-012, SAFE-002.
#[test]
fn injected_faults_are_checked_and_declared() {
    let mut b = started(READ_SRAM);
    for (address, bits) in [
        (SRAM, 0),
        (SRAM, 3),
        (0x5080_0000, 2),
        (MEMU, 1),
        (0xFFFF_C000, 1),
    ] {
        assert!(b.fault_cells("dut", address, bits, None).is_err());
    }
    assert!(b.fault_cells("other", SRAM, 1, None).is_err());
    assert!(b.cell_faults().is_empty());
    let fault = |address, wrong_bits| FaultSpec::MemoryCell {
        device: "dut".into(),
        address,
        wrong_bits,
    };
    let refused = b.fault("cell", Some(fault(MEMU, 1)), None).unwrap_err();
    let reason = "no memory with ECC at 0xFFF50000 on MPC5744P";
    assert_eq!(refused.to_string(), reason);
    b.fault("cell", Some(fault(0x5080_0008, 1)), None).unwrap();
    let declared: Vec<String> = b.cell_faults().iter().map(|f| f.to_string()).collect();
    assert_eq!(
        declared,
        ["injected memory cell fault: dut at 0x50800008, 1 wrong bits, from 0 ps on"]
    );
    let trace = b.trace(0, 100).events;
    assert!(
        trace
            .iter()
            .any(|e| e.text.contains("injected memory cell fault"))
    );
    b.load("dut", &reader(READ_SRAM), BootMode::Entry).unwrap();
    assert!(b.cell_faults().is_empty());
}

/// Purpose: A loop over a faulty cell reports in every round, also when all registers stay as
/// they are. Skipping idle rounds must not lose a report.
/// Rationale: The MEMU drops a known address, so one program clears the entry in each round and
/// counts the flags in r31.
/// Verifies MEM-012, TIME-004.
#[test]
fn an_idle_loop_over_a_faulty_cell_is_not_skipped() {
    let quiet = [
        0x7068_E000, // e_lis r3,0x4000
        0x50C3_0000, // loop: e_lwz r6,0(r3)
        0x79FF_FFFC, // e_b loop
    ];
    let clearing = [
        0x7068_E000, // e_lis r3,0x4000
        0x709F_E7F5, // e_lis r4,0xFFF5
        0x7000_0000, // e_li r0,0
        0x50C3_0000, // loop: e_lwz r6,0(r3)
        0x50E4_0004, // e_lwz r7,4(r4)           ERR_FLAG
        0x5404_0020, // e_stw r0,0x20(r4)        SR_CERR_STS0
        0x54E4_0004, // e_stw r7,4(r4)
        0x7CE7_2470, // e_srwi r7,r7,4
        0x7FFF_3A14, // add r31,r31,r7
        0x79FF_FFE8, // e_b loop
    ];
    let image = |words: &[u32]| Image {
        entry: FLASH,
        segments: vec![
            Segment {
                address: FLASH,
                data: words.iter().flat_map(|w| w.to_be_bytes()).collect(),
                zero_fill: 0,
            },
            Segment {
                address: SRAM,
                data: vec![0x5A; 16],
                zero_fill: 0,
            },
        ],
        sha256: [7; 32],
    };
    for (words, address) in [
        (&quiet[..], SRAM),
        (&clearing[..], SRAM),
        // The loop itself: every fetch meets the fault.
        (&quiet[..], FLASH),
    ] {
        let result = |skip: bool, slices: &[u64]| {
            let mut b = Bench::new(devkit()).unwrap();
            b.load("dut", &image(words), BootMode::Entry).unwrap();
            b.skip_idle(skip);
            b.fault_cells("dut", address, 1, Some(us(100))).unwrap();
            for t in slices {
                run(&mut b, us(*t));
            }
            let registers = (0..0x340).map(|n| MEMU + 4 * n);
            let memu: Vec<_> = registers
                .map(|a| b.read_memory(&core(), a, 4).ok())
                .collect();
            (gpr(&b, 31), memu, b.snapshot().unwrap())
        };
        let plain = result(false, &[300]);
        assert!(
            words.len() > 3 || plain.1[1] != Some(vec![0; 4]),
            "the error was seen"
        );
        for slices in [&[300][..], &[50, 100, 101, 250, 300]] {
            let skipping = result(true, slices);
            assert_eq!((skipping.0, &skipping.1), (plain.0, &plain.1));
            assert!(skipping.2 == plain.2, "{address:X}: the snapshots differ");
        }
        if words.len() > 3 {
            assert!(plain.0 > 50, "{} reports", plain.0);
        }
    }
}

/// Purpose: A program that lets the FCCU answer a corrected SRAM error with an NMI, turns LED_RED
/// off and reads the SRAM. The NMI handler turns LED_RED on.
/// Reference: MPC5744PRM Rev. 6, 69.6.2; Addendum Rev. 2, Table 2-22 (fault 15)
fn lamp() -> Image {
    let handler = [
        0x7000_0000, // e_li r0,0
        0x3408_132B, // e_stb r0,0x132B(r8)     GPDO43, active low
        0x7800_0000, // e_b .
    ];
    let start = [
        0x711F_E7FC, // e_lis r8,0xFFFC
        0x7000_0001, // e_li r0,1
        0x3408_132B, // e_stb r0,0x132B(r8)
        0x7000_E200, // e_lis r0,0x0200         OBE
        0x5408_02EC, // e_stw r0,0x2EC(r8)      MSCR43
        0x70BF_E3F5, // e_lis r5,0xFBF5
        0x70B0_C000, // e_or2i r5,0x8000
        0x7000_E100, // e_lis r0,0x0100
        0x7C1F_0BA6, // mtivpr r0
        0x7000_00BC, // e_li r0,0xBC
        0x5405_00F0, // e_stw r0,0xF0(r5)       TRANS_LOCK
        0x7012_E137, // e_lis r0,0x9137
        0x700A_C6AF, // e_or2i r0,0x56AF
        0x5405_0004, // e_stw r0,4(r5)          CTRLK
        0x7000_0001, // e_li r0,1
        0x5405_0000, // e_stw r0,0(r5)          to CONFIG
        0x701F_E7FF, // e_lis r0,0xFFFF
        0x700F_C7FF, // e_or2i r0,0x7FFF
        0x5405_00A4, // e_stw r0,0xA4(r5)       NCF_TOE0: fault 15 without the alarm state
        0x7000_0000, // e_li r0,0
        0x7010_C000, // e_or2i r0,0x8000
        0x5405_010C, // e_stw r0,0x10C(r5)      NMI_EN0, fault 15
        0x7010_E25A, // e_lis r0,0x825A
        0x7002_C32B, // e_or2i r0,0x132B
        0x5405_0004, // e_stw r0,4(r5)          CTRLK
        0x7000_0002, // e_li r0,2
        0x5405_0000, // e_stw r0,0(r5)          to NORMAL
        0x7068_E000, // e_lis r3,0x4000
        0x50C3_0000, // e_lwz r6,0(r3)
        0x79FF_FFFC, // e_b .-4
    ];
    let mut image = reader(READ_SRAM);
    let code = |offset: u32, words: &[u32]| Segment {
        address: FLASH + offset,
        data: words.iter().flat_map(|w| w.to_be_bytes()).collect(),
        zero_fill: 0,
    };
    image.segments[1] = code(0x40, &handler);
    image.segments[2] = code(0x100, &start);
    image
}

struct Lamp;

impl Factory for Lamp {
    fn fidelity(&self, config: &SimConfig) -> Fidelity {
        config.fidelity
    }
    fn image(&mut self, _: &[u8]) -> Result<Image, String> {
        Ok(lamp())
    }
    fn build(&mut self, config: &SimConfig) -> Result<Box<dyn SimControl>, String> {
        let bench = Bench::new(config.clone()).map_err(|e| e.to_string())?;
        Ok(Box::new(bench))
    }
}

/// Purpose: A scenario injects a corrected SRAM error and sees the answer that the firmware
/// configured in the FCCU, here an NMI whose handler lights an LED. Without the fault the LED
/// stays dark, and the report lists the fault in its own field.
/// Reference: Req: MEM-012, MCU-031, plans/20261230_215228_e200-sim-parallel-build.md
/// Verifies MEM-012, MCU-031, SAFE-001, SAFE-002.
#[test]
fn a_scenario_sees_the_configured_answer_to_a_corrected_error() {
    let play = |stimulus: &str| {
        let text = format!(
            "schema: 1
name: cell
devices:
  dut:
    device: MPC5744P
    revision: \"2\"
    board: DEVKIT-MPC5744P
    boot: entry
    firmware: {{path: lamp}}
duration: 300us
strict: true
stimuli:
  - {{id: upset, at: 100us, {stimulus}}}
assertions:
  - {{id: dark, level_at: {{signal: dut.LED_RED, at: 99us, equals: dark}}}}
  - {{id: lit, response: {{after: {{stimulus: upset}}, within: 10us, signal: dut.LED_RED, becomes: lit}}}}
  - {{id: no-reset, resets: {{device: dut, count: 0}}}}
"
        );
        let mut files = |_: &str| Ok(vec![0]);
        run_scenario("cell", &text, &mut files, &mut Lamp)
    };
    let r = play("fault: {memory_cell: {device: dut, address: 0x40000004, wrong_bits: 1}}");
    assert_eq!(r.verdict, Verdict::Pass, "{r:#?}");
    let f = &r.memory_cell_faults[..];
    assert_eq!(f.len(), 1);
    assert_eq!(
        (f[0].time_ps.as_str(), f[0].device.as_str()),
        ("100000000", "dut")
    );
    assert_eq!((f[0].address, f[0].wrong_bits), (0x4000_0004, 1));
    assert!(r.to_json().contains("\"memory_cell_faults\": ["));
    assert!(r.evidence.unwrap().qualifying);

    let r = play("drive: {signal: dut.SW1, value: high}");
    let verdicts: Vec<_> = r.assertions.iter().map(|a| a.verdict).collect();
    assert_eq!(verdicts, [Verdict::Pass, Verdict::Fail, Verdict::Pass]);
    assert!(!r.to_json().contains("memory_cell_faults"));
}
