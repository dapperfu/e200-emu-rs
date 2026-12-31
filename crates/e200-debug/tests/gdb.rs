//! Verifies FW-009 to FW-014 with packet exchanges. The expected replies follow "Debugging with
//! GDB", appendix "GDB Remote Serial Protocol".
mod common;

use common::{Cores, Session, bodies, core, framed};
use e200_debug::gdb::{GdbStub, Status};
use proptest::prelude::*;
use sim_kernel::SimTime;
use sim_mcu::control::*;
use sim_mcu::fake::FakeSim;

/// One MPC5744P with 16 bytes at 0x1000 and the PC at their start.
fn fake(strict: bool) -> Session<FakeSim> {
    let mut sim = FakeSim::new(FakeSim::config(strict), &["dut.PC11", "dut.PC12"]);
    let image = Image {
        entry: 0x1000,
        segments: vec![Segment {
            address: 0x1000,
            data: (0x20..0x30).collect(),
            zero_fill: 0,
        }],
        sha256: [0; 32],
    };
    sim.load("dut", &image, BootMode::Entry).unwrap();
    Session::new(sim)
}

fn hex(s: &str) -> String {
    s.bytes().map(|b| format!("{b:02x}")).collect()
}
fn console(replies: &[String]) -> String {
    let hex: String = replies
        .iter()
        .filter_map(|r| r.strip_prefix('O'))
        .filter(|r| *r != "K")
        .collect();
    let digits: Vec<_> = hex.chars().map(|c| c.to_digit(16).unwrap() as u8).collect();
    let bytes = digits.chunks(2).map(|p| p[0] << 4 | p[1]).collect();
    String::from_utf8(bytes).unwrap()
}

#[test]
fn a_session_starts_with_acknowledgments_and_can_drop_them() {
    let mut s = fake(false);
    let sim = &mut s.sim;
    let mut talk = |bytes: &[u8]| String::from_utf8(s.stub.receive(sim, bytes)).unwrap();
    assert_eq!(talk(b"+$qC#b4"), "+$QC1#c5");
    // A damaged packet is refused, and `-` repeats the last reply once.
    assert_eq!(talk(b"$qC#b5"), "-");
    assert_eq!(talk(b"--"), "$QC1#c5");
    // Packets may arrive in pieces.
    assert_eq!(talk(b"+$q"), "");
    assert_eq!(talk(b"C#b"), "");
    assert_eq!(talk(b"4"), "+$QC1#c5");
    assert_eq!(talk(b"+$QStartNoAckMode#b0"), "+$OK#9a");
    assert_eq!(talk(b"+$qC#b4"), "$QC1#c5");
    assert_eq!(talk(b"-"), "");
}

/// Verifies DBG-004.
#[test]
fn capabilities_and_threads_are_reported() {
    let mut s = fake(false);
    let reply = s.ask("qSupported:multiprocess+;swbreak+;hwbreak+");
    for f in [
        "PacketSize=4000",
        "QStartNoAckMode+",
        "vContSupported+",
        "qXfer:features:read+",
    ] {
        assert!(reply.split(';').any(|x| x == f), "{f} in {reply}");
    }
    assert_eq!(s.ask("vCont?"), "vCont;c;C;s;S");
    assert_eq!(s.ask("?"), "T0520:00001000;thread:1;");
    assert_eq!(s.ask("qfThreadInfo"), "m1");
    assert_eq!(s.ask("qsThreadInfo"), "l");
    assert_eq!(s.ask("qAttached"), "1");
    assert_eq!(s.ask("qSymbol::"), "OK");
    assert_eq!(s.ask("qThreadExtraInfo,1"), hex("dut.core0 e200z4251n3"));
    assert_eq!(
        (s.ask("Hg1"), s.ask("Hc-1"), s.ask("Hg0")),
        ("OK".into(), "OK".into(), "OK".into())
    );
    assert_eq!(
        (s.ask("T1"), s.ask("T2"), s.ask("Hg2")),
        ("OK".into(), "E03".into(), "E03".into())
    );
    // Unknown packets get the empty reply.
    for p in [
        "vMustReplyEmpty",
        "qTStatus",
        "x1000,4",
        "vFlashErase:0,1",
        "QNonStop:1",
        "J",
        "Z5,0,4",
    ] {
        assert_eq!(s.ask(p), "", "{p}");
    }
}

/// Verifies DBG-002.
#[test]
fn the_target_description_is_read_in_parts() {
    let mut s = fake(false);
    let mut parts = String::new();
    loop {
        let r = s.ask(&format!(
            "qXfer:features:read:target.xml:{:x},100",
            parts.len()
        ));
        parts += &r[1..];
        if r.starts_with('l') {
            break;
        }
        assert_eq!(r.len(), 0x101);
    }
    let xml = parts;
    assert!(xml.contains("<architecture>powerpc:vle</architecture>"));
    assert!(xml.contains(
        "<feature name=\"org.gnu.gdb.power.core\"><reg name=\"r0\" bitsize=\"32\" regnum=\"0\""
    ));
    assert!(xml.contains("name=\"pc\" bitsize=\"32\" regnum=\"32\""));
    assert!(!xml.contains("power.spe"));
    // A longer request gets as much as fits.
    let r = s.ask("qXfer:features:read:target.xml:0,4000");
    assert!(r.len() > 0x1000 && xml.starts_with(&r[1..]));
    assert_eq!(s.ask("qXfer:features:read:target.xml:ffffff,100"), "l");
    assert_eq!(s.ask("qXfer:features:read:other.xml:0,100"), "E02");
    let threads = s.ask("qXfer:threads:read::0,1000");
    assert!(
        threads.contains("<thread id=\"1\" name=\"dut.core0 e200z4251n3\"/>"),
        "{threads}"
    );
}

#[test]
fn registers_are_read_and_written() {
    let mut s = fake(false);
    assert_eq!(s.ask("P3=deadbeef"), "OK");
    assert_eq!(s.ask("p3"), "deadbeef");
    assert_eq!(s.ask("p20"), "00001000");
    let all = s.ask("g");
    // 38 registers of 4 bytes. r3 and the PC are where the numbering says.
    assert_eq!(all.len(), 38 * 8);
    assert_eq!(
        (&all[24..32], &all[32 * 8..33 * 8]),
        ("deadbeef", "00001000")
    );
    let new = format!("{}00002000{}", &all[..32 * 8], &all[33 * 8..]);
    assert_eq!(s.ask(&format!("G{new}")), "OK");
    assert_eq!(s.sim.read_register(&core(0), Register::Pc), Ok(0x2000));
    assert!(!s.sim.qualifying());
    for bad in ["p", "p1000", "pzz", "P3=12", "P3", "G00", "P1000=00000000"] {
        assert_eq!(s.ask(bad), "E16", "{bad}");
    }
}

#[test]
fn memory_is_read_and_written() {
    let mut s = fake(false);
    assert_eq!(s.ask("m1000,4"), "20212223");
    // A read past the end returns what exists.
    assert_eq!(s.ask("m100c,40"), "2c2d2e2f");
    assert_eq!(s.ask("m1010,4"), "E16");
    assert_eq!(s.ask("mfffffffe,4"), "E0e");
    assert_eq!(s.ask("M1000,2:abcd"), "OK");
    assert_eq!(s.ask("X1002,0:"), "OK");
    // Binary data: an escaped `}` and an asterisk that is no run length.
    let out = s.stub.receive(&mut s.sim, &framed(b"X1002,2:}\x5D*"));
    assert_eq!(bodies(&out), ["OK"]);
    assert_eq!(s.ask("m1000,5"), "abcd7d2a24");
    for bad in [
        "M1000,2:ab",
        "M1000,1:zz",
        "X1000,2:a",
        "m1000",
        "m,4",
        "m1000,4,4",
    ] {
        assert_eq!(s.ask(bad), "E16", "{bad}");
    }
}

/// Verifies DBG-005.
#[test]
fn strict_mode_refuses_every_change() {
    let mut s = fake(true);
    for p in ["P3=00000001", "M1000,1:00", "X1000,1:a", "c2000", "s2000"] {
        assert_eq!(s.ask(p), "E01", "{p}");
        assert_eq!(s.stub.status(), Status::Stopped);
    }
    let all = s.ask("g");
    assert_eq!(s.ask(&format!("G{all}")), "OK", "nothing changes");
    assert_eq!(s.ask(&format!("G11111111{}", &all[8..])), "E01");
    assert!(s.sim.qualifying());
    assert_eq!(
        (s.ask("p0"), s.ask("m1000,1")),
        ("00000000".into(), "20".into())
    );
    // GDB and LLDB each have a way to receive the reason.
    s.ask("QEnableErrorStrings");
    assert_eq!(
        s.ask("M1000,1:00"),
        format!("E01;{}", hex("strict mode does not allow a memory write"))
    );
    assert!(
        s.ask("qSupported:error-message+")
            .ends_with(";error-message+")
    );
    assert_eq!(
        s.ask("M1000,1:00"),
        "E.strict mode does not allow a memory write"
    );
}

/// Verifies DBG-003.
#[test]
fn steps_and_breakpoints_stop_where_they_should() {
    let mut s = fake(false);
    s.ask("qSupported:swbreak+;hwbreak+");
    assert_eq!(s.ask("s"), "T0520:00001004;thread:1;");
    assert_eq!(s.ask("vCont;s:1;c"), "T0520:00001008;thread:1;");
    assert_eq!(s.ask("Z0,100c,2"), "OK");
    assert_eq!(s.ask("vCont;s:1"), "T05swbreak:;20:0000100c;thread:1;");
    // The same place with both kinds stays set until both are removed.
    assert_eq!(
        (s.ask("Z1,100c,2"), s.ask("z0,100c,2")),
        ("OK".into(), "OK".into())
    );
    assert_eq!(s.ask("P20=00001008"), "OK");
    assert_eq!(s.ask("s"), "T05hwbreak:;20:0000100c;thread:1;");
    assert_eq!(
        (s.ask("z1,100c,2"), s.ask("z1,100c,2")),
        ("OK".into(), "OK".into())
    );
    assert_eq!(s.ask("s1008"), "T0520:0000100c;thread:1;");
    for bad in ["Z0,1000", "Z0,1000,3", "Z2,1000,0", "Z0,1000,4;X1,0"] {
        assert_eq!(s.ask(bad), "E16", "{bad}");
    }
}

/// Verifies DBG-003.
#[test]
fn watchpoints_name_the_access() {
    let mut s = fake(false);
    let mut hit = |kind: &str, write| {
        assert_eq!(s.ask(&format!("Z{kind},40000000,4")), "OK");
        let at = SimTime(s.sim.now().0 + 5);
        let core = core(0);
        let reason = StopReason::Watchpoint {
            core,
            address: 0x4000_0002,
            write,
        };
        s.sim.script_stop(at, reason).unwrap();
        let reply = s.ask("c");
        assert_eq!(s.ask(&format!("z{kind},40000000,4")), "OK");
        reply
    };
    assert_eq!(hit("2", true), "T05watch:40000002;20:00001000;thread:1;");
    assert_eq!(hit("3", false), "T05rwatch:40000002;20:00001000;thread:1;");
    assert_eq!(hit("4", true), "T05awatch:40000002;20:00001000;thread:1;");
}

#[test]
fn continue_runs_in_slices_until_an_interrupt() {
    let mut s = fake(false);
    s.stub.slice = SimTime(1000);
    let out = s.stub.receive(&mut s.sim, &framed(b"c"));
    assert_eq!(
        (out.as_slice(), s.stub.status()),
        (&b"+"[..], Status::Running)
    );
    for n in 1..=3 {
        assert_eq!(s.stub.poll(&mut s.sim), b"");
        assert_eq!(s.sim.now(), SimTime(n * 1000));
    }
    // A packet that arrives now is answered after the stop.
    assert_eq!(s.stub.receive(&mut s.sim, &framed(b"qC")), b"+");
    let out = s.stub.receive(&mut s.sim, b"\x03");
    assert_eq!(bodies(&out), ["T0220:00001000;thread:1;", "QC1"]);
    assert_eq!(s.stub.status(), Status::Stopped);
    assert_eq!(s.sim.now(), SimTime(3000));
    // An interrupt that comes too late has no reply, and `poll` does nothing.
    assert_eq!(s.stub.receive(&mut s.sim, b"\x03"), b"");
    assert_eq!(s.stub.poll(&mut s.sim), b"");
    // Both bytes in one read.
    let out = s
        .stub
        .receive(&mut s.sim, &[&framed(b"vCont;c")[..], b"\x03"].concat());
    assert_eq!(bodies(&out), ["T0220:00001000;thread:1;"]);
}

/// Verifies DBG-003.
#[test]
fn stops_without_a_breakpoint_are_explained() {
    let mut s = fake(false);
    let message = "register SIUL2.MIDR1".to_string();
    s.sim
        .script_stop(SimTime(10), StopReason::Unsupported { message })
        .unwrap();
    let r = s.send("c");
    assert_eq!(r.last().unwrap(), "T0620:00001000;thread:1;");
    assert!(console(&r).contains("not modeled: register SIUL2.MIDR1"));
    assert_eq!(s.ask("?"), "T0620:00001000;thread:1;");
    // The simulation cannot go on, and says so.
    assert_eq!(s.ask("c"), "E10");

    let mut config = FakeSim::config(false);
    config.limits.time = Some(SimTime(5000));
    let mut sim = FakeSim::new(config, &[]);
    sim.load("dut", &Image::default(), BootMode::Entry).unwrap();
    let mut s = Session::new(sim);
    s.stub.slice = SimTime(1000);
    let r = s.send("c");
    assert_eq!(r.last().unwrap(), "T1820:00000000;thread:1;");
    assert_eq!(s.sim.now(), SimTime(5000));
}

#[test]
fn monitor_commands_answer_on_the_console() {
    let mut s = fake(false);
    let mut monitor = |c: &str| {
        let r = s.send(&format!("qRcmd,{}", hex(c)));
        assert_eq!(r.last().unwrap(), "OK", "{c}");
        console(&r)
    };
    assert_eq!(monitor("time"), "0 ps, 0 events pending\n");
    assert!(monitor("state").starts_with("Ready\n"));
    assert!(monitor("pads PC11").starts_with("dut.PC11 "));
    assert_eq!(monitor("pads PC1").lines().count(), 2);
    assert!(monitor("pads nothing").contains("no endpoint"));
    assert_eq!(monitor("reset"), "reset\n");
    assert!(monitor("help").contains("pads"));
    assert!(monitor("frob").contains("unknown command 'frob'"));
    assert_eq!(s.ask("qRcmd,7"), "E16");
}

#[test]
fn leaving_removes_the_breakpoints() {
    for (packet, reply, status) in [
        ("D", vec!["OK"], Status::Detached),
        ("k", vec![], Status::Killed),
        ("vKill;1", vec!["OK"], Status::Killed),
    ] {
        let mut s = Session::new(Cores::new(&["e200z4204n3", "e200z210n3"]));
        s.ask("Z0,2000,2");
        assert_eq!(s.sim.breaks.len(), 2);
        assert_eq!(s.send(packet), reply);
        assert_eq!(s.stub.status(), status);
        assert!(s.sim.breaks.is_empty());
        assert_eq!(s.stub.receive(&mut s.sim, b"$qC#b4"), b"");
    }
}

/// Verifies DBG-003, DBG-004.
#[test]
fn each_core_is_a_thread() {
    let mut s = Session::new(Cores::new(&["e200z4204n3", "e200z4204n3", "e200z210n3"]));
    assert_eq!(s.ask("qfThreadInfo"), "m1,2,3");
    s.ask("Hg3");
    assert_eq!(
        (s.ask("p5"), s.ask("m100,2")),
        ("02000005".into(), "0202".into())
    );
    assert_eq!(s.ask("P5=00000001"), "OK");
    assert_eq!(s.sim.registers.get(&(2, "Gpr(5)".into())), Some(&1));
    // A breakpoint covers all cores.
    s.ask("Z0,2000,4");
    let at = |c| (c, BreakKind::Execute, 0x2000, 4);
    assert_eq!(s.sim.breaks, [at(0), at(1), at(2)]);
    // The stop names its core and selects it.
    s.sim.next = Some(StopReason::Breakpoint {
        core: core(1),
        pc: 0x2000,
    });
    assert_eq!(s.ask("vCont;c"), "T0520:01001000;thread:2;");
    assert_eq!(s.ask("qC"), "QC2");
    // One core steps while the others run on.
    assert_eq!(s.ask("vCont;s:3;c"), "T0520:02001000;thread:3;");
    assert_eq!(s.ask("vCont;c:1;s"), "T0520:02001000;thread:3;");
    s.ask("Hc1");
    assert_eq!(s.ask("s"), "T0520:00001000;thread:1;");
    assert_eq!(s.sim.steps, [2, 2, 0]);
    // Holding the other cores is not possible, and the user is told once.
    let r = s.send("vCont;s:2");
    assert!(console(&r).contains("other cores run too"));
    assert_eq!(s.ask("vCont;s:2"), "T0520:01001000;thread:2;");
    for bad in ["vCont;s:4", "vCont;q", "vCont;", "vCont;t"] {
        assert!(s.ask(bad).starts_with('E'), "{bad}");
        assert_eq!(s.stub.status(), Status::Stopped);
    }
    // A reset loses the breakpoints of this double, and the stub sets them again.
    assert_eq!(s.send("R00"), Vec::<String>::new());
    assert_eq!(s.sim.resets, [Some("dut".to_string())]);
    assert_eq!(s.sim.breaks, [at(0), at(1), at(2)]);
}

#[test]
fn a_failed_breakpoint_is_set_on_no_core() {
    let mut s = Session::new(Cores::new(&["e200z4204n3", "e200z210n3"]));
    s.sim.no_breaks = Some(1);
    assert_eq!(s.ask("Z0,2000,4"), "E5f");
    assert!(s.sim.breaks.is_empty());
}

#[test]
fn a_step_on_a_waiting_core_can_be_interrupted() {
    let mut s = Session::new(Cores::new(&["e200z4204n3"]));
    s.sim.waits = 3;
    assert_eq!(s.ask("s"), "T0520:00001000;thread:1;");
    s.sim.waits = 1000;
    s.stub.receive(&mut s.sim, &framed(b"s"));
    s.stub.poll(&mut s.sim);
    assert_eq!(
        bodies(&s.stub.receive(&mut s.sim, b"\x03")),
        ["T0220:00001000;thread:1;"]
    );
}

/// Verifies DBG-002.
#[test]
fn spe_cores_show_the_upper_halves() {
    let mut s = Session::new(Cores::new(&["e200z6", "e200z6"]));
    s.sim
        .registers
        .insert((0, "Gpr(3)".into()), 0x1122_3344_5566_7788);
    // ev3h is register 38 + 3.
    assert_eq!(
        (s.ask("p3"), s.ask("p29")),
        ("55667788".into(), "11223344".into())
    );
    assert_eq!(
        (s.ask("P29=aabbccdd"), s.ask("P3=00000001")),
        ("OK".into(), "OK".into())
    );
    assert_eq!(
        s.sim.registers.get(&(0, "Gpr(3)".into())),
        Some(&0xAABB_CCDD_0000_0001)
    );
    // 70 registers of 4 bytes, the accumulator with 8 and SPEFSCR.
    assert_eq!(s.ask("g").len(), 8 * 70 + 16 + 8);
    // A register that a core does not have is unavailable.
    s.ask("Hg2");
    assert_eq!(s.ask("p46"), "x".repeat(16));
    // LLDB would show these digits as a value.
    s.ask("QEnableErrorStrings");
    assert_eq!(
        s.ask("p46"),
        format!("E5f;{}", hex("the value of acc is not known"))
    );
    assert_eq!(s.ask("k"), "X09");
}

/// `inline.elf` on an e200z4 core. The addresses come from its objdump listing: `_start` writes 1
/// to `x` (0x0100_0048) at 0x0100_0032 and the old value at 0x0100_0036.
#[test]
fn compiled_code_is_debugged_on_a_core() {
    let fw = e200_debug::Firmware::parse(include_bytes!("data/inline.elf")).unwrap();
    let mut s = Session::new(common::flat::Flat::new(&fw.image, false));
    assert_eq!(s.ask("?"), "T0520:01000028;thread:1;");
    assert_eq!(s.ask("m1000028,6"), "7060e1004814");
    // Instructions of four and two bytes.
    assert_eq!(s.ask("s"), "T0520:0100002c;thread:1;");
    assert_eq!(s.ask("p3"), "01000000");
    assert_eq!(s.ask("s"), "T0520:0100002e;thread:1;");
    assert_eq!(s.ask("Z2,1000048,4"), "OK");
    assert_eq!(s.ask("c"), "T05watch:1000048;20:01000036;thread:1;");
    assert_eq!(s.ask("m1000048,4"), "00000001");
    assert_eq!(s.ask("z2,1000048,4"), "OK");
    // Line 9 is inlined into `_start` at two addresses. From here the later one comes first.
    let debug = fw.debug_info().unwrap();
    let (_, places) = debug.addresses("inline.c", 9).unwrap().unwrap();
    for a in &places {
        assert_eq!(s.ask(&format!("Z0,{a:x},2")), "OK");
    }
    // A breakpoint set at the PC is reported before its instruction runs. Debuggers remove it
    // for the step.
    assert_eq!(s.ask("s"), "T0520:01000036;thread:1;");
    assert_eq!(s.ask("s"), "T0520:0100003a;thread:1;");
    assert_eq!(s.ask("c"), "T0520:0100003c;thread:1;");
    assert_eq!(s.ask("z0,100003c,2"), "OK");
    // Around the loop to the other place, with x = 1 loaded into r5.
    assert_eq!(s.ask("c"), "T0520:01000036;thread:1;");
    assert_eq!(s.ask("p5"), "00000001");
}

#[test]
fn a_session_needs_a_known_device_and_profile() {
    let sim = Cores::new(&["e200z6"]);
    assert!(GdbStub::new(&sim, "other").is_err());
    assert!(GdbStub::new(&Cores::new(&["e200q9"]), "dut").is_err());
}

fn packets() -> impl Strategy<Value = Vec<u8>> {
    let name = prop::sample::select(vec![
        "?",
        "g",
        "G",
        "p",
        "P",
        "m",
        "M",
        "X",
        "Z0",
        "Z2",
        "z0",
        "c",
        "s",
        "C",
        "S",
        "H",
        "T",
        "D",
        "R",
        "vCont;",
        "vCont;c",
        "vCont;s:",
        "qSupported:",
        "qXfer:features:read:",
        "qRcmd,",
        "qThreadExtraInfo,",
        "QStartNoAckMode",
        "qfThreadInfo",
        "k",
    ]);
    let tail = prop_oneof![
        proptest::collection::vec(any::<u8>(), 0..24),
        "[0-9a-f,:;=*-]{0,24}".prop_map(String::into_bytes),
    ];
    (name, tail).prop_map(|(n, t)| framed(&[n.as_bytes(), &t].concat()))
}

proptest! {
    /// QUAL-012: any input, in any pieces, leaves the stub working or ended.
    #[test]
    fn random_input_does_not_panic(
        parts in proptest::collection::vec(
            prop_oneof![packets(), proptest::collection::vec(any::<u8>(), 0..64), Just(vec![3])],
            0..24,
        ),
        strict in any::<bool>(),
    ) {
        let mut s = fake(strict);
        s.stub.slice = SimTime(10_000);
        for p in parts {
            s.stub.receive(&mut s.sim, &p);
            s.stub.poll(&mut s.sim);
        }
        prop_assert!(!strict || s.sim.qualifying());
        // Close whatever packet is open, stop, and talk again.
        s.stub.receive(&mut s.sim, b"#00\x03");
        if s.stub.status() == Status::Stopped {
            prop_assert_eq!(bodies(&s.stub.receive(&mut s.sim, b"$qC#b4")), ["QC1"]);
        }
    }
}
