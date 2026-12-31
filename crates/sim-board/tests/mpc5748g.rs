//! The three cores of the MPC5748G. The words come from powerpc-eabivle-as 4.9.
//!
//! Reference: MPC5748GRM Rev. 7.1, 38.3.90 to 38.3.95 (CCTLn, CADDRn), 57.1.3 (boot header)
mod support;
use sim_board::Bench;
use sim_kernel::SimTime;
use sim_mcu::control::*;
use sim_nets::{Drive, Logic};
use support::*;

const FLASH: u32 = 0x0100_0000;
const HEADER: u32 = 0x00FA_0000;
const US: u64 = 1_000_000;

fn code(offset: u32, words: &[u32]) -> Segment {
    data(FLASH + offset, words)
}
fn data(address: u32, words: &[u32]) -> Segment {
    Segment {
        address,
        data: words.iter().flat_map(|w| w.to_be_bytes()).collect(),
        zero_fill: 0,
    }
}

/// Starts a program behind a boot header that enables the cores in `enabled`.
fn boot(enabled: &[u8], mut segments: Vec<Segment>) -> Bench {
    // Table 57-5: CPU2, CPU0 and CPU1 are bits 31, 30 and 28.
    let bit = |core: &u8| [2, 8, 1][usize::from(*core)];
    let flags: u32 = enabled.iter().map(bit).sum();
    let vectors = [FLASH, FLASH + 0x100, FLASH + 0x200];
    let header = [
        0x005A_0000 | flags,
        vectors[2],
        0,
        0,
        vectors[0],
        vectors[1],
    ];
    segments.push(data(HEADER, &header));
    let image = Image {
        entry: FLASH,
        segments,
        sha256: [7; 32],
    };
    let mut config = config(vec![device("dut", "DEVKIT-MPC5748G-rev-D")]);
    config.fidelity = Fidelity::Functional;
    loaded(config, &image)
}
fn core(n: u8) -> CoreRef {
    CoreRef {
        device: "dut".into(),
        core: n,
    }
}
fn gpr(b: &Bench, n: u8, r: u8) -> u64 {
    b.read_register(&core(n), Register::Gpr(r)).unwrap()
}
fn retired(b: &Bench) -> [u64; 3] {
    [0, 1, 2].map(|n| b.retired(&core(n)).unwrap())
}
fn run(b: &mut Bench, t: SimTime) {
    assert_eq!(b.run_until(t), Ok(StopReason::TimeReached));
}

/// Core 0 reads its MC_ME registers. The others load a number.
fn registers() -> Vec<Segment> {
    vec![
        code(
            0x0,
            &[
                0x707F_E7FB, // e_lis r3,65531
                0x7070_C000, // e_or2i r3,32768
                0x5943_01C6, // e_lhz r10,454(r3)
                0x5963_01C8, // e_lhz r11,456(r3)
                0x5983_01CA, // e_lhz r12,458(r3)
                0x51A3_01E4, // e_lwz r13,484(r3)
                0x51C3_01E8, // e_lwz r14,488(r3)
                0x51E3_01EC, // e_lwz r15,492(r3)
                0x5203_01C0, // e_lwz r16,448(r3)
                0xE800_4400, // se_b 0x24; se_nop
            ],
        ),
        code(
            0x100,
            &[
                0x4913_E800, // se_li r3,17; se_b 0x102
            ],
        ),
        code(
            0x200,
            &[
                0x4A23_E800, // se_li r3,34; se_b 0x202
            ],
        ),
    ]
}

/// Verifies MCU-013, FW-004: number, clock, start address and enable bit of each core.
/// Verifies MCU-007.
#[test]
fn the_boot_header_starts_the_cores_it_enables() {
    for enabled in [&[0][..], &[0, 1], &[0, 2], &[0, 1, 2]] {
        let mut b = boot(enabled, registers());
        run(&mut b, SimTime(100 * US));
        let on = |n: u8| enabled.contains(&n);
        // The FIRC runs at 16 MHz. S160 is not divided and S80 is halved after reset.
        for (n, clock) in [(0, 1600), (1, 1600), (2, 800)] {
            let expected = if on(n) { clock } else { 0 };
            assert_eq!(retired(&b)[usize::from(n)], expected, "core {n}");
        }
        for n in 0..3u8 {
            let start = FLASH + 0x100 * u32::from(n);
            let (run, address) = if on(n) { (8, start) } else { (0, 0) };
            assert_eq!(gpr(&b, 0, 10 + n), run, "CCTL{}", n + 1);
            assert_eq!(gpr(&b, 0, 13 + n), address.into(), "CADDR{}", n + 1);
            assert_eq!(gpr(&b, 0, 16) >> (n + 1) & 1, u64::from(on(n)), "CS");
        }
        assert_eq!(gpr(&b, 1, 3), if on(1) { 0x11 } else { 0 });
        assert_eq!(gpr(&b, 2, 3), if on(2) { 0x22 } else { 0 });
    }
}

/// Verifies MCU-013: core 0 enables core 2 in DRUN only, and then core 1 in RUN0 only.
#[test]
fn a_mode_change_starts_and_stops_cores() {
    let mut segments = registers();
    segments[0] = code(
        0x0,
        &[
            0x707F_E7FB, // e_lis r3,65531
            0x7070_C000, // e_or2i r3,32768
            0x4884_5C83, // se_li r4,8; e_sth r4,458(r3)
            0x01CA_70A0, // e_lis r5,256
            0xE100_70A0, // e_or2i r5,513
            0xC201_54A3, // e_stw r5,492(r3)
            0x01EC_70C6, // e_lis r6,12288
            0xE000_7800, // e_bl 46
            0x0029_7080, // e_li r4,24
            0x0018_5C83, // e_sth r4,454(r3)
            0x01C6_4904, // se_li r4,16
            0x5C83_01C8, // e_sth r4,456(r3)
            0x70A0_E100, // e_lis r5,256
            0x70A0_C101, // e_or2i r5,257
            0x54A3_01E8, // e_stw r5,488(r3)
            0x70C8_E000, // e_lis r6,16384
            0x7800_0007, // e_bl 46
            0xE800_0167, // se_b 44; change: se_mr r7,r6
            0x70EB_C2F0, // e_or2i r7,23280
            0x54E3_0004, // e_stw r7,4(r3)
            0x0167_70F4, // se_mr r7,r6; e_or2i r7,42255
            0xC50F_54E3, // e_stw r7,4(r3)
            0x0004_50E3, // wait: e_lwz r7,0(r3)
            0x0000_70E1, // e_and2is. r7,2048
            0xE800_7A02, // e_bne 5a
            0xFFF8_0004, // se_blr
        ],
    );
    let mut b = boot(&[0], segments);
    run(&mut b, SimTime(100 * US));
    assert_eq!((gpr(&b, 1, 3), gpr(&b, 2, 3)), (0x11, 0x22));
    let before = retired(&b);
    run(&mut b, SimTime(200 * US));
    let after = retired(&b);
    assert_eq!(after[0] - before[0], 1600);
    assert_eq!(after[1] - before[1], 1600);
    assert!(before[2] > 0);
    assert_eq!(after[2], before[2]);
}

/// The crystal starts. The clock monitor must not take that for a failure and ask for a reset.
/// Reference: Req: MCU-007, plans/20261230_215228_e200-sim-parallel-build.md
#[test]
fn a_starting_crystal_causes_no_reset() {
    let mut b = boot(
        &[0],
        vec![code(
            0x0,
            &[
                0x707F_E7FB, // e_lis r3,65531
                0x7070_C000, // e_or2i r3,32768
                0x5083_002C, // e_lwz r4,44(r3)
                0x7080_C020, // e_or2i r4,32
                0x5483_002C, // e_stw r4,44(r3)
                0x70E6_E000, // e_lis r7,12288
                0x70EB_C2F0, // e_or2i r7,23280
                0x54E3_0004, // e_stw r7,4(r3)
                0x70E6_E000, // e_lis r7,12288
                0x70F4_C50F, // e_or2i r7,42255
                0x54E3_0004, // e_stw r7,4(r3)
                0x50E3_0000, // wait: e_lwz r7,0(r3)
                0x70E1_E800, // e_and2is. r7,2048
                0x7A02_FFF8, // e_bne 2c
                0x53E3_0000, // e_lwz r31,0(r3)
                0x70DF_E7FB, // e_lis r6,65531
                0x70C0_C140, // e_or2i r6,320
                0x53C6_0010, // e_lwz r30,16(r6)
                0x200D_E800, // se_addi r29,1; se_b 4a
            ],
        )],
    );
    run(&mut b, SimTime(10_000 * US));
    assert_eq!((gpr(&b, 0, 31) >> 28, gpr(&b, 0, 31) >> 5 & 1), (3, 1));
    assert_eq!((gpr(&b, 0, 30), gpr(&b, 0, 29)), (0, 1));
    assert_eq!(b.resets(), []);
}

/// Each core adds 1000 to a word with a reservation. Then core 0 sends core 1 an interrupt.
fn sharing() -> Vec<Segment> {
    vec![
        code(
            0x0,
            &[
                0x707F_E7FB, // e_lis r3,65531
                0x7070_C000, // e_or2i r3,32768
                0x7128_E000, // e_lis r9,16384
                0x480E_480F, // se_li r30,0; se_li r31,0
                0x1BC9_0900, // e_stmw r30,0(r9)
                0x4884_5C83, // se_li r4,8; e_sth r4,456(r3)
                0x01C8_5C83, // e_sth r4,458(r3)
                0x01CA_70A0, // e_lis r5,256
                0xE100_70A0, // e_or2i r5,257
                0xC101_54A3, // e_stw r5,488(r3)
                0x01E8_70A0, // e_lis r5,256
                0xE100_70A0, // e_or2i r5,513
                0xC201_54A3, // e_stw r5,492(r3)
                0x01EC_70E6, // e_lis r7,12288
                0xE000_70EB, // e_or2i r7,23280
                0xC2F0_54E3, // e_stw r7,4(r3)
                0x0004_70E6, // e_lis r7,12288
                0xE000_70F4, // e_or2i r7,42255
                0xC50F_54E3, // e_stw r7,4(r3)
                0x0004_7800, // e_bl 300
                0x02B3_50A9, // all: e_lwz r5,0(r9)
                0x0000_7025, // e_cmp16i r5,3000
                0x9BB8_7A02, // e_bne 52
                0xFFF8_70FF, // e_lis r7,64516
                0xE404_70A0, // e_lis r5,0
                0xE000_70A8, // e_or2i r5,16385
                0xC001_5CA7, // e_sth r5,106(r7)
                0x006A_4826, // se_li r6,2
                0x34C7_0045, // e_stb r6,69(r7)
                0xE800_4400, // se_b 74; se_nop
            ],
        ),
        code(
            0x100,
            &[
                0x7128_E000, // e_lis r9,16384
                0x70FF_E404, // e_lis r7,64516
                0x70A0_E100, // e_lis r5,256
                0x70A2_C000, // e_or2i r5,4096
                0x7CBF_0BA6, // mtivpr r5
                0x7800_01ED, // e_bl 300
                0x4806_54C7, // se_li r6,0; e_stw r6,20(r7)
                0x0014_7C00, // wrteei 1
                0x8146_E800, // se_b 122
            ],
        ),
        code(
            0x200,
            &[
                0x7128_E000, // e_lis r9,16384
                0x7800_00FD, // e_bl 300
                0xE800_4400, // se_b 208; se_nop
            ],
        ),
        code(
            0x300,
            &[
                0x7100_03E8, // count: e_li r8,1000
                0x7D09_03A6, // mtctr r8
                0x7CA0_4828, // again: lwarx r5,0,r9
                0x2005_7CA0, // se_addi r5,1; stwcx. r5,0,r9
                0x492D_7A02, // e_bne 308
                0xFFF6_7A20, // e_bdnz 308
                0xFFF2_0004, // se_blr
            ],
        ),
        code(
            0x1040,
            &[
                0x53E7_0024, // e_lwz r31,36(r7)
                0x4816_34C7, // se_li r6,1; e_stb r6,69(r7)
                0x0045_54C7, // e_stw r6,52(r7)
                0x0034_53A9, // e_lwz r29,0(r9)
                0x0000_0008, // se_rfi
            ],
        ),
    ]
}

/// Verifies MCU-012, CPU-024 and SNAP-001 for several cores.
/// Verifies ARCH-004, MEM-015.
#[test]
fn cores_share_memory_and_interrupt_each_other() {
    let play = |pause: Option<u64>| {
        let mut b = boot(&[0], sharing());
        if let Some(at) = pause {
            run(&mut b, SimTime(at * US));
            let saved = b.snapshot().unwrap();
            b = boot(&[0], sharing());
            b.restore(&saved).unwrap();
        }
        run(&mut b, SimTime(5000 * US));
        b
    };
    let b = play(None);
    // The handler has seen software interrupt 1 and the sum of all three cores.
    assert_eq!(gpr(&b, 1, 29), 3000);
    assert_eq!(gpr(&b, 0, 29), 0);
    let state = b.snapshot().unwrap();
    assert!(state == play(None).snapshot().unwrap(), "two runs differ");
    assert!(
        state == play(Some(150)).snapshot().unwrap(),
        "a restored run differs"
    );
}

/// A program of DEVKIT-MPC5748G-Examples, built by `tools/firmware/build-mpc5748g.sh`.
fn example(name: &str) -> Option<Bench> {
    example_with(name, |_| ())
}
fn example_with(name: &str, change: impl FnOnce(&mut SimConfig)) -> Option<Bench> {
    let root = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../target/firmware/mpc5748g"
    );
    let path = std::path::Path::new(root).join(name).with_extension("elf");
    if !path.exists() {
        not_run(&format!("{} was not built", path.display()));
        return None;
    }
    let mut config = config(vec![device("dut", "DEVKIT-MPC5748G-rev-D")]);
    (config.strict, config.fidelity) = (true, Fidelity::Functional);
    change(&mut config);
    Some(loaded(config, &program(&path)))
}
/// The LEDs that are on. All of them are active low (DEVKIT-MPC5748G schematic, SCH-29030).
fn lit(b: &Bench) -> Vec<&'static str> {
    let leds = ["DS4", "DS5", "DS6", "DS7", "DS8", "DS9", "DS10", "DS11"];
    let on = |n: &&str| b.observe(&format!("dut.{n}")).unwrap().logic == Logic::Low;
    leds.into_iter().filter(on).collect()
}
/// Time between the last two edges of PG7.
fn clock_out(b: &Bench) -> u64 {
    let e = b.edges(0, 100_000).edges;
    e[e.len() - 1].time.0 - e[e.len() - 2].time.0
}

/// Verifies MCU-006. From the source: each core makes the pad of its LED an output,
/// which is low, and core 0 puts FIRC/10 on PG7. Nothing services SWT_0, which ends after
/// 0xA00 cycles of the 128 kHz SIRC (MPC5748GRM Rev. 7.1, 52.1.1) and resets the device every
/// 20 ms, so twice in 50 ms.
/// Verifies MCU-007, MCU-015.
#[test]
fn hello() {
    let Some(mut b) = example("hello") else {
        return;
    };
    run(&mut b, ms(1));
    b.capture(&["dut.PG7".into()]).unwrap();
    run(&mut b, SimTime(1010 * US));
    assert_eq!(clock_out(&b), 312_500);
    run(&mut b, ms(19));
    assert_eq!(lit(&b), ["DS4", "DS6", "DS8"]);
    run(&mut b, SimTime(20_100 * US));
    assert!(lit(&b).is_empty());
    run(&mut b, ms(22));
    assert_eq!(lit(&b), ["DS4", "DS6", "DS8"]);
    run(&mut b, ms(50));
    let [r] = b.resets() else {
        panic!("{:?}", b.resets());
    };
    assert!(r.cause.starts_with("time-out of SWT_0"), "{r:?}");
    assert_eq!((r.kind.as_str(), r.count), ("destructive", 2));
    assert_eq!((r.first.0 / (1000 * US), r.last.0 / (1000 * US)), (20, 40));
    assert!(b.qualifying());
}

/// Verifies MCU-007. A chip with UTEST_MISC[SWT_0_DIS] = 0 in a DCF record has no such reset.
#[test]
fn hello_without_a_watchdog() {
    let Some(mut b) = example_with("hello", |c| c.devices[0].watchdog = false) else {
        return;
    };
    run(&mut b, ms(50));
    assert_eq!(b.resets(), []);
    assert_eq!(lit(&b), ["DS4", "DS6", "DS8"]);
}

/// Verifies TIME-014. From the source: the same LEDs, with PLL_PHI0 = 160 MHz as system
/// clock and a tenth of it on PG7. The new mode (ME_DRUN_MC = 0x00130072) stops the SIRC, and with
/// it the watchdog, so there is no reset.
#[test]
fn hello_pll() {
    let Some(mut b) = example("hello_pll") else {
        return;
    };
    run(&mut b, ms(3));
    let before = retired(&b);
    b.capture(&["dut.PG7".into()]).unwrap();
    run(&mut b, ms(4));
    let after = retired(&b);
    assert_eq!(clock_out(&b), 31_250);
    let rates = [0, 1, 2].map(|n| after[n] - before[n]);
    assert_eq!(rates, [160_000, 160_000, 80_000]);
    run(&mut b, ms(50));
    assert_eq!(lit(&b), ["DS4", "DS6", "DS8"]);
    assert_eq!(b.resets(), []);
}

/// Verifies MEM-015. From the source: core 0 lights DS4 while SW2 is pressed and it
/// holds gate 0, and core 1 lights DS11 in the same way for SW4. The watchdog stops with the SIRC
/// as in hello_pll, so there is no reset.
#[test]
fn sema4() {
    let Some(mut b) = example("sema4") else {
        return;
    };
    let set = |b: &mut Bench, sw: &str, on: bool, until: u64| {
        let end = format!("dut.{sw}");
        b.drive(sw, &end, Drive::strong(on), None).unwrap();
        run(b, ms(until));
        lit(b)
    };
    run(&mut b, ms(5));
    assert!(lit(&b).is_empty());
    assert_eq!(set(&mut b, "SW2", true, 6), ["DS4"]);
    // Core 0 holds the gate, so core 1 has to wait.
    assert_eq!(set(&mut b, "SW4", true, 7), ["DS4"]);
    assert_eq!(set(&mut b, "SW2", false, 8), ["DS11"]);
    assert!(set(&mut b, "SW4", false, 9).is_empty());
    run(&mut b, ms(50));
    assert_eq!(b.resets(), []);
}

/// Runs an example with wires between its pins, and reads `length` bytes at `symbol` of core 0.
fn result(
    name: &str,
    wires: &[&[&str]],
    t: SimTime,
    symbol: &str,
    length: usize,
) -> Option<Vec<u8>> {
    let mut b = example(name)?;
    for (i, pins) in wires.iter().enumerate() {
        let pins: Vec<String> = pins.iter().map(|p| format!("dut.{p}")).collect();
        b.connect(&format!("wire{i}"), &pins).unwrap();
    }
    run(&mut b, t);
    assert!(b.resets().is_empty());
    let at = address(name, symbol);
    Some(b.read_memory(&core(0), at, length).unwrap())
}
/// Address of a symbol of core 0. The joined ELF has none.
fn address(name: &str, symbol: &str) -> u32 {
    let path = format!(
        "{}/../../target/firmware/mpc5748g/src/build/{name}/core0/flash/{name}.elf",
        env!("CARGO_MANIFEST_DIR")
    );
    let elf = e200_debug::Firmware::parse(&std::fs::read(path).unwrap()).unwrap();
    let all = elf.symbols();
    all.iter().find(|s| s.name == symbol).unwrap().address
}

/// Verifies ACC-012. The periods come from scenarios/mpc5748g-emios.yaml, in counts of 1 us.
#[test]
fn emios_measures_its_own_pwm() {
    let wires: &[&[&str]] = &[&["PF6", "PH3", "PH4"]];
    for (symbol, us) in [("period_in_usec", 200_u32), ("duty_in_usec", 19)] {
        let Some(v) = result("emios", wires, ms(60), symbol, 4) else {
            return;
        };
        assert_eq!(v, us.to_be_bytes(), "{symbol}");
    }
}

/// Verifies ACC-012. The master sends 0x5678 and the slave 0x1234. The names are swapped in spi.c.
#[test]
fn spi_exchanges_two_words() {
    let wires: &[&[&str]] = &[
        &["PG2", "PI14"],
        &["PG5", "PG12"],
        &["PG4", "PF7"],
        &["PG3", "PI15"],
    ];
    for (symbol, word) in [("RecDataMaster", 0x5678_u32), ("RecDataSlave", 0x1234)] {
        let Some(v) = result("spi", wires, ms(25), symbol, 4) else {
            return;
        };
        assert_eq!(v, word.to_be_bytes(), "{symbol}");
    }
}

/// Verifies ACC-012. The thirteenth byte is 0 whether or not the last transfer happens.
#[test]
fn edma_copies_a_text() {
    if let Some(v) = result("edma", &[], ms(40), "TCD0_Destination", 13) {
        assert_eq!(v, b"Hello World\n\0");
    }
}

/// Verifies ACC-012. smpu.c lets core 0 only read the last 4 KiB of the RAM, writes 0xAAAAAAAA there
/// before that and 0x55555555 after it, and expects to read the first value.
/// It cannot: the word belongs to core 2, whose start-up has not written it yet. The RAM has ECC
/// over 64 bits (RM 57.4.8.5), so the first write already ends in a machine check, and core 2
/// clears the word later.
/// The second run gives the word a valid ECC first. Then only the SMPU can refuse the second write.
#[test]
fn smpu_refuses_a_write() {
    let Some(mut b) = example("smpu") else {
        return;
    };
    run(&mut b, ms(30));
    assert!(b.resets().is_empty());
    assert_eq!(b.read_memory(&core(0), 0x400B_F000, 4).unwrap(), [0; 4]);

    let mut b = example_with("smpu", |c| c.strict = false).unwrap();
    // After the call of initSMPU(), and after the second write. The failed store is an asynchronous
    // machine check (e200z4 core manual, 5.7.2), so MCSRR0 is at the next instruction, and the
    // handler skips that one too.
    for (at, word) in [(0x0100_2CDA, [0; 4]), (0x0100_2CEC, [0xAA; 4])] {
        b.set_breakpoint(&core(0), BreakKind::Execute, at, 2)
            .unwrap();
        let stop = b.run_until(ms(30)).unwrap();
        assert!(matches!(stop, StopReason::Breakpoint { .. }), "{stop:?}");
        assert_eq!(b.read_memory(&core(0), 0x400B_F000, 4).unwrap(), word);
        b.write_memory(&core(0), 0x400B_F000, &[0xAA; 8]).unwrap();
    }
    assert_eq!(gpr(&b, 0, 3), 0x5555_5555);
}

/// Verifies ACC-012. IFER0 of the SIUL2 gets 0x55555555 through the mirror area, which locks it,
/// and GCR[HLB] locks the lock (RM 79.7). The three writes after that end in a machine check each.
/// Without protection the value would be 0x66666666, and 0x11111111 if the unlocking failed.
#[test]
fn reg_protection_keeps_a_locked_value() {
    let Some(mut b) = example("reg_protection") else {
        return;
    };
    run(&mut b, ms(30));
    assert!(b.resets().is_empty());
    let read = |at, n| b.read_memory(&core(0), at, n).unwrap();
    assert_eq!(read(0xFFFC_0038, 4), [0x55; 4]);
    assert_eq!(read(0xFFFC_3FFC, 4)[0] >> 7, 1);
}

/// Verifies ACC-012. Expected before the first run:
/// The receive buffer gets the low byte of each of the 256 commands in edma.c. Three of those are
/// not the number of their place: 120 at 129, 154 at 164 and 201 at 202.
#[test]
fn spi_dma_moves_256_bytes() {
    let wires: &[&[&str]] = &[
        &["PG2", "PI14"],
        &["PG5", "PG12"],
        &["PG4", "PF7"],
        &["PG3", "PI15"],
    ];
    let Some(v) = result("spi_dma", wires, ms(25), "ReceiveBuffer", 256) else {
        return;
    };
    let mut sent: Vec<u8> = (0..=255).collect();
    (sent[129], sent[164], sent[202]) = (120, 154, 201);
    assert_eq!(v, sent);
}

/// Verifies ACC-012. Expected before the first run:
/// The eDMA copies the 16 bytes at the output of the receive FIFO (RM Rev. 7.1, 43.4.33) once:
/// flags and length, the identifier 0x555 in bits 28 to 18, and "Hello". CSR[DREQ] then turns the
/// channel off, so the second frame stays in the FIFO.
/// main() never sets MSR[EE], so DMA_0_ISR does not run and DMA_INT keeps the flag of channel 0.
/// The program leaves RXFGMASK undefined (43.4.17). Only an identifier equal to the filter is
/// accepted with every mask, so the test sends no other one.
#[test]
fn flexcan_dma_receives_one_frame() {
    let Some(mut b) = example("flexcan_dma_receive") else {
        return;
    };
    for (t, data) in [(ms(20), b"Hello"), (ms(22), b"World")] {
        run(&mut b, t);
        let frame = CanFrame {
            time: t,
            id: 0x555,
            extended: false,
            remote: false,
            fd: false,
            brs: false,
            esi: false,
            data: data.to_vec(),
            source: "external".into(),
        };
        b.can_send("dut.CAN0", frame).unwrap();
    }
    run(&mut b, ms(25));
    assert!(b.resets().is_empty());
    let v = b
        .read_memory(&core(0), address("flexcan_dma_receive", "RxDATA"), 16)
        .unwrap();
    // IDE, RTR and DLC.
    assert_eq!(v[1] & 0x3F, 5);
    assert_eq!(v[4..8], (0x555_u32 << 18).to_be_bytes());
    assert_eq!(&v[8..13], b"Hello");
    let dma = |offset: u32| b.read_memory(&core(0), 0xFC0A_0000 + offset, 4).unwrap();
    assert_eq!(dma(0x0C)[3] & 1, 0, "DMA_ERQ");
    assert_eq!(dma(0x24)[3] & 1, 1, "DMA_INT");
}

/// Verifies ACC-012. Expected before the first run:
/// The program writes one page of the 32 KB block at 0x00FB8000 and then erases the block. Bit 9 of
/// LOCK0 and SEL0 is that block (RM Rev. 7.1, table 82-1). With the typical times of
/// the Data Sheet Rev. 6, table 29, the page takes 73 us and the erase 217 ms.
/// The first stop is the selection of the block, when the page is complete.
#[test]
fn flash_rw_programs_and_erases() {
    let Some(mut b) = example("flash_rw") else {
        return;
    };
    let (block, mcr) = (0x00FB_8000, 0xFFFE_0000);
    let page = |b: &Bench| b.read_memory(&core(0), block, 32).unwrap();
    b.set_breakpoint(&core(0), BreakKind::Write, mcr + 0x38, 4)
        .unwrap();
    let stop = b.run_until(ms(100)).unwrap();
    assert!(matches!(stop, StopReason::Watchpoint { .. }), "{stop:?}");
    let programmed: Vec<u8> = (1..=8).flat_map(|n| [n * 0x11; 4]).collect();
    assert_eq!(page(&b), programmed);
    b.clear_breakpoint(&core(0), BreakKind::Write, mcr + 0x38)
        .unwrap();
    let start = b.now();
    run(&mut b, SimTime(start.0 + ms(216).0));
    let done = |b: &Bench| b.read_memory(&core(0), mcr, 4).unwrap()[2] & 4;
    assert_eq!(done(&b), 0);
    run(&mut b, SimTime(start.0 + ms(218).0));
    assert_eq!(done(&b), 4);
    assert_eq!(page(&b), [0xFF; 32]);
    assert!(b.resets().is_empty());
}

/// Verifies ACC-012. The bits of a LIN frame, from scenarios/mpc5748g-linflexd-lin.yaml:
/// a break of 13 bits, a delimiter, and 11 characters with start and stop bit, least significant
/// bit first. The source wants 10417 baud. LINFlexD_0 has a clock of 40 and not 80 MHz
/// (RM Rev. 7.1, table 9-6), so the program sends 5208 baud, 192 us per bit.
#[test]
fn linflexd_lin_sends_a_frame() {
    const BIT: u64 = 192 * US;
    let Some(mut b) = example("linflexd_lin") else {
        return;
    };
    // The LIN transceiver of the board returns the bus to the receiver.
    b.connect("lin", &["dut.PB2".into(), "dut.PB3".into()])
        .unwrap();
    b.capture(&["dut.PB2".into()]).unwrap();
    run(&mut b, ms(60));
    assert!(b.resets().is_empty());
    let edges = b.edges(0, 1000).edges;
    let start = edges.iter().find(|e| e.logic == Logic::Low).unwrap().time.0;
    let level = |t: u64| {
        let e = edges.iter().rev().find(|e| e.time.0 <= t).unwrap();
        u8::from(e.logic == Logic::High)
    };
    let mut wanted = vec![0; 13];
    wanted.push(1);
    for byte in [&[0x55, 0xF5], &b"Hello   "[..], &[0xB3]].concat() {
        wanted.push(0);
        wanted.extend((0..8).map(|i| byte >> i & 1));
        wanted.push(1);
    }
    let bits: Vec<u8> = (0..124).map(|n| level(start + n * BIT + BIT / 2)).collect();
    assert_eq!(bits, wanted);
    // Every edge of the frame is at a whole bit, and the next break follows the last stop bit.
    let inside = edges
        .iter()
        .filter(|e| (start..start + 124 * BIT).contains(&e.time.0));
    assert!(inside.clone().count() > 60);
    for e in inside {
        assert_eq!((e.time.0 - start) % BIT, 0, "{e:?}");
    }
    let next = edges
        .iter()
        .find(|e| e.time.0 >= start + 124 * BIT)
        .unwrap();
    assert_eq!(next.logic, Logic::Low);
    assert!(next.time.0 < start + 125 * BIT);
}
