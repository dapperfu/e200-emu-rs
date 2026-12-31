//! Verifies CPU-009, CPU-010, CPU-011, CPU-014, CPU-015, CPU-016, CPU-020, CPU-021, CPU-022.
//!
//! The cases are in data/semantics.txt. Each names the state it changes; everything else must
//! keep its value.
mod common;

use common::Env;
use e200_isa::{CpuState, Decoder, Exception, Flow, disassemble};

const PC: u32 = 0x1000;

fn hex(s: &str) -> u32 {
    u32::from_str_radix(s, 16).unwrap()
}

fn register<'a>(cpu: &'a mut CpuState, name: &str) -> Option<&'a mut u32> {
    Some(match name {
        "cr" => &mut cpu.cr,
        "xer" => &mut cpu.xer,
        "lr" => &mut cpu.lr,
        "ctr" => &mut cpu.ctr,
        "msr" => &mut cpu.msr,
        _ => {
            let (base, n) = name.split_at_checked(name.len() - 1)?;
            let pair = match base {
                "srr" => &mut cpu.srr,
                "csrr" => &mut cpu.csrr,
                "dsrr" => &mut cpu.dsrr,
                "mcsrr" => &mut cpu.mcsrr,
                _ => return None,
            };
            &mut pair[n.parse::<usize>().unwrap()]
        }
    })
}

/// Applies `name=value` for registers and memory. Returns false for any other name.
fn apply(cpu: &mut CpuState, env: &mut Env, name: &str, value: &str) -> bool {
    if let Some(r) = register(cpu, name) {
        *r = hex(value);
    } else if let Some(n) = name.strip_prefix('r').and_then(|n| n.parse().ok()) {
        cpu.set_gpr(n, hex(value));
    } else if let Some(a) = name.strip_prefix('m') {
        for i in (0..value.len()).step_by(2) {
            let b = hex(&value[i..i + 2]) as u8;
            env.memory.insert(hex(a) + i as u32 / 2, b);
        }
    } else {
        return false;
    }
    true
}

fn pairs(s: &str) -> impl Iterator<Item = (&str, &str)> {
    s.split_whitespace()
        .map(|p| p.split_once('=').unwrap_or((p, "")))
}

fn describe(result: &Result<Flow, Exception>) -> String {
    match result {
        Ok(Flow::Next) => String::new(),
        Ok(Flow::Branch(a)) => format!("to={a:x}"),
        Ok(Flow::Return(a)) => format!("ret={a:x}"),
        Ok(Flow::Wait) => "wait".into(),
        Err(e) => {
            let text = format!("{e:?}");
            let name = text.split([' ', '{', '(']).next().unwrap();
            format!("exc={name}")
        }
    }
}

#[test]
fn listed_cases() {
    let decoders = [false, true].map(|vle| Decoder::new(common::everything(), vle));
    let mut wrong = vec![];
    let mut count = 0;
    for line in include_str!("data/semantics.txt").lines() {
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        let mut columns = line.split('|').map(str::trim);
        let mut column = || columns.next().unwrap_or("");
        let (mode, word, _, before, after) = (column(), column(), column(), column(), column());
        let (mut cpu, mut env) = (CpuState::default(), Env::default());
        cpu.pc = PC;
        cpu.msr = 0;
        for (n, v) in pairs(before) {
            assert!(apply(&mut cpu, &mut env, n, v), "{line}");
        }
        let (mut expected, mut expected_env) = (cpu.clone(), Env::default());
        expected_env.memory = env.memory.clone();

        let op = decoders[usize::from(mode == "vle")]
            .decode(hex(word), PC)
            .unwrap_or_else(|e| panic!("{line}: {e:?}"));
        let result = op.execute(&mut cpu, &mut env);

        let mut flow = String::new();
        for (n, v) in pairs(after) {
            if v == "?" {
                let r = n[1..].parse().unwrap();
                expected.set_gpr(r, cpu.gpr(r));
            } else if !apply(&mut expected, &mut expected_env, n, v) {
                flow = if v.is_empty() {
                    n.into()
                } else {
                    format!("{n}={v}")
                };
            }
        }
        count += 1;
        let same = cpu == expected && env.memory == expected_env.memory;
        if !same || describe(&result) != flow {
            wrong.push(format!(
                "{line}\n  {} gave {result:?} {cpu:x?}",
                disassemble(&op)
            ));
        }
    }
    assert!(count > 300, "only {count} cases");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

fn run(word: u32, vle: bool, cpu: &mut CpuState, env: &mut Env) -> Result<Flow, Exception> {
    let d = Decoder::new(common::everything(), vle);
    d.decode(word, PC).unwrap().execute(cpu, env)
}

/// A reservation is taken by lwarx, used once by stwcx., and reported in CR0.
#[test]
fn reservation_pair() {
    let (mut cpu, mut env) = (CpuState::default(), Env::default());
    apply(&mut cpu, &mut env, "m2000", "00000007");
    cpu.set_gpr(4, 0x2000);
    cpu.set_gpr(5, 9);
    run(0x7C60_2028, true, &mut cpu, &mut env).unwrap(); // lwarx r3,0,r4
    assert_eq!(cpu.gpr(3), 7);
    run(0x7CA0_212D, true, &mut cpu, &mut env).unwrap(); // stwcx. r5,0,r4
    assert_eq!((cpu.cr, env.memory[&0x2003]), (0x2000_0000, 9));
    cpu.set_gpr(5, 11);
    run(0x7CA0_212D, true, &mut cpu, &mut env).unwrap();
    assert_eq!((cpu.cr, env.memory[&0x2003]), (0, 9));
}

/// Each system form asks the core for the documented service with the right operands.
/// Verifies CPU-017, CPU-018, CPU-019.
#[test]
fn system_forms_reach_the_core() {
    // Words from GNU as unless the hand-encoding is noted in tests/encodings.rs.
    let cases = [
        (0x7C7A_02A6, "read spr 26"),                  // mfspr r3,26
        (0x7C70_43A6, "write spr 272 77"),             // mtspr 272,r3
        (0x7C70_029C, "read pmr 16"),                  // mfpmr r3,16
        (0x7C70_639C, "write pmr 400 77"),             // mtpmr 400,r3
        (0x7C00_04AC, "Memory"),                       // msync
        (0x7C40_06AC, "MemoryBarrier { mo: 2 }"),      // mbar 2
        (0x7C00_0764, "Read"),                         // tlbre
        (0x7C00_07A4, "Write"),                        // tlbwe
        (0x7C00_046C, "Sync"),                         // tlbsync
        (0x7C00_1F24, "Search { ea: 119 }"),           // tlbsx 0,r3
        (0x7C00_1E24, "Invalidate { ea: 119 }"),       // tlbivax 0,r3
        (0x7E00_0764, "MpuRead"),                      // mpure
        (0x7E00_07A4, "MpuWrite"),                     // mpuwe
        (0x7E00_046C, "MpuSync"),                      // mpusync
        (0x7C03_206C, "DataStore 1077"),               // dcbst r3,r4
        (0x7C03_20AC, "DataFlush 1077"),               // dcbf r3,r4
        (0x7C03_23AC, "DataInvalidate 1077"),          // dcbi r3,r4
        (0x7C03_27EC, "DataZero 1077"),                // dcbz r3,r4
        (0x7C03_27AC, "InsnInvalidate 1077"),          // icbi r3,r4
        (0x7C23_222C, "DataTouch 1077"),               // dcbt 1,r3,r4
        (0x7C03_214C, "DataLockSet { ct: 0 } 1077"),   // dcbtls 0,r3,r4
        (0x7C03_21CC, "InsnLockClear { ct: 0 } 1077"), // icblc 0,r3,r4
        (0x0001, "Context"),                           // se_isync
    ];
    for (word, expected) in cases {
        let (mut cpu, mut env) = (CpuState::default(), Env::default());
        cpu.set_gpr(3, 0x77);
        cpu.set_gpr(4, 0x1000);
        assert_eq!(run(word, true, &mut cpu, &mut env), Ok(Flow::Next));
        assert_eq!(env.calls, [expected], "{word:08x}");
        let moved = if expected.starts_with("read") {
            0xA5
        } else {
            0x77
        };
        assert_eq!(cpu.gpr(3), moved, "{word:08x}");
    }
}

/// Every form that the manuals mark supervisor-only faults in user mode and changes nothing.
/// Verifies CPU-008.
#[test]
fn privileged_forms_fault_in_user_mode() {
    let vle = [
        0x0008,
        0x0009,
        0x000A,
        0x000B, // se_rfi, se_rfci, se_rfdi, se_rfmci
        0x7C60_00A6,
        0x7C60_0124,
        0x7C60_0106,
        0x7C00_8146, // mfmsr, mtmsr, wrtee, wrteei
        0x7C60_0286,
        0x7C60_0386,
        0x7C03_23AC, // mfdcr, mtdcr, dcbi
        0x7C00_0764,
        0x7C00_07A4,
        0x7C00_046C,
        0x7C00_1F24,
        0x7C00_1E24, // tlb forms
        0x7E00_0764,
        0x7E00_07A4,
        0x7E00_046C, // mpu forms
    ];
    let booke = [0x4C00_0064, 0x4C00_0066, 0x4C00_004E, 0x4C00_004C]; // rfi, rfci, rfdi, rfmci
    let words = vle.map(|w| (w, true)).into_iter();
    for (word, is_vle) in words.chain(booke.map(|w| (w, false))) {
        let (mut cpu, mut env) = (CpuState::default(), Env::default());
        cpu.msr = e200_isa::msr::PR;
        let before = cpu.clone();
        let result = run(word, is_vle, &mut cpu, &mut env);
        assert_eq!(result, Err(Exception::Privileged), "{word:08x}");
        assert_eq!(cpu, before);
        assert!(env.calls.is_empty());
    }
}
