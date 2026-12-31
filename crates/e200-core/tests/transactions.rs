//! What a core does on its bus, and what it has beside the instructions.
mod common;
use common::*;
use e200_core::{Interrupt, RunState};
use e200_isa::msr;
use e200_memory::{Access, Attrs, Bus, BusError, BusResponse, Width};

/// Register offsets of e_lbz, e_lhz, e_lwz, e_stb, e_sth and e_stw with r5 and the address in r4
/// (VLEPEM Rev. 0, D form).
const LOADS: [(u32, Width); 3] = [
    (0x30A4_0000, Width::Byte),
    (0x58A4_0000, Width::Half),
    (0x50A4_0000, Width::Word),
];
const STORES: [(u32, Width); 3] = [
    (0x34A4_0000, Width::Byte),
    (0x5CA4_0000, Width::Half),
    (0x54A4_0000, Width::Word),
];
/// e_stmw r29,0(r4)
const STMW_R29: u32 = 0x1BA4_0900;

/// RAM that writes down every data transaction. A read counts up what the next one returns, like a
/// register with a side effect.
struct Log {
    ram: e200_core::FlatRam,
    seen: Vec<(Access, u32, Width, u64)>,
    reads: u64,
}

impl Bus for Log {
    fn read(
        &mut self,
        addr: u32,
        width: Width,
        access: Access,
        attrs: Attrs,
    ) -> Result<BusResponse, BusError> {
        if access != Access::Read {
            return self.ram.read(addr, width, access, attrs);
        }
        self.reads += 1;
        self.seen.push((access, addr, width, self.reads));
        Ok(BusResponse {
            data: self.reads,
            wait_states: 0,
        })
    }
    fn write(
        &mut self,
        addr: u32,
        width: Width,
        data: u64,
        _: Attrs,
    ) -> Result<BusResponse, BusError> {
        self.seen.push((Access::Write, addr, width, data));
        Ok(BusResponse::default())
    }
    fn write_conditional(&mut self, _: u32, _: Width, _: u64, _: Attrs) -> Result<bool, BusError> {
        Ok(false)
    }
    fn peek(&self, addr: u32, width: Width) -> Option<u64> {
        self.ram.peek(addr, width)
    }
}

/// Each access of a program reaches the target once, with its own width and in program order.
/// Verifies MEM-009.
#[test]
fn accesses_keep_width_count_and_order() {
    for name in MODELS {
        let mut r = Rig::new(name);
        let both = LOADS.iter().chain(&STORES);
        let mut code: Vec<u32> = both.map(|(word, _)| *word).collect();
        code.extend([LMW_R29, STMW_R29]);
        r.put(START, &code);
        r.core.cpu.pc = START;
        r.core.cpu.set_gpr(4, 0x8000);
        let Rig { mut core, ram } = r;
        let mut bus = Log {
            ram,
            seen: vec![],
            reads: 0,
        };
        for _ in 0..code.len() {
            assert!(core.step(&mut bus).retired, "{name}");
        }
        // r5 has the third read. The multiples take r29 to r31, in ascending order of register
        // and address (VLEPEM Rev. 0, e_lmw and e_stmw).
        let mut want = vec![];
        want.extend(
            (1..)
                .zip(LOADS)
                .map(|(n, l)| (Access::Read, 0x8000, l.1, n)),
        );
        want.extend(STORES.map(|s| (Access::Write, 0x8000, s.1, 3)));
        for access in [Access::Read, Access::Write] {
            let words = (0..3).map(|i| (access, 0x8000 + 4 * i, Width::Word, 4 + u64::from(i)));
            want.extend(words);
        }
        // A core with a 64-bit data path may save two registers in one transfer (for example
        // e200z4RM Rev. 0, 1.3, load/store unit), so a doubleword counts as its two words.
        let words = bus.seen.into_iter().flat_map(|(access, at, width, data)| {
            if width == Width::Double {
                let low = (access, at + 4, Width::Word, data & 0xFFFF_FFFF);
                vec![(access, at, Width::Word, data >> 32), low]
            } else {
                vec![(access, at, width, data)]
            }
        });
        assert_eq!(words.collect::<Vec<_>>(), want, "{name}");
    }
}

/// The decrementer and the time base run on while no instruction retires, and end the wait.
/// Verifies TIME-016.
#[test]
fn timers_run_on_while_the_core_waits() {
    let mut r = Rig::new("e200z446n3");
    r.set(1008, 0x4000); // HID0[TBEN]
    r.set(340, 0x0400_0000); // TCR[DIE]
    r.core.cpu.msr = msr::EE;
    assert_eq!(r.exec(WAIT).state, RunState::Waiting);
    r.set(22, 1000);
    let (retired, base) = (r.core.retired(), r.spr(268));
    r.core.idle(999);
    assert_eq!((r.spr(22), r.spr(268) - base), (1, 999));
    assert_eq!(
        (r.step().retired, r.core.state()),
        (false, RunState::Waiting)
    );
    r.core.idle(1);
    assert_eq!(r.core.retired(), retired);
    let taken = r.step().interrupt.unwrap();
    assert_eq!(
        (taken.kind, taken.return_pc),
        (Interrupt::Decrementer, START + 4)
    );
}

/// Which of the optional registers each core has, from the register lists of the core manuals:
/// chapter 2 of e200z0CORERM, e200z1CORERM, e200z3CORERM, e200z6RM, e200z4RM and e200z760RM, and
/// MPC5744PRM Rev. 6, table 7-2. MAS0 belongs to the MMU, and on the e200z4251n3 to the MPU.
/// Verifies ISA-018.
#[test]
fn registers_follow_the_facilities_of_the_core() {
    const NUMBERS: [u16; 6] = [22, 400, 512, 570, 574, 624];
    #[rustfmt::skip]
    let cores = [
        //               DEC    IVOR0  SPEFSCR MCSRR0 DSRR0 MAS0
        // The offsets of the e200z0 are constants that can be read (table 3-3).
        ("e200z0h",     [false, true,  false, false, true, false]),
        ("e200z1",      [true,  false, false, false, true, true]),
        ("e200z335",    [true,  true,  true,  false, true, true]),
        ("e200z6_vle",  [true,  true,  true,  false, true, true]),
        ("e200z446n3",  [true,  true,  true,  true,  true, true]),
        ("e200z760n3",  [true,  true,  true,  true,  true, true]),
        ("e200z4251n3", [false, false, true,  true,  true, true]),
    ];
    for (name, want) in cores {
        let r = Rig::new(name);
        let seen = NUMBERS.map(|n| r.core.debug_read_spr(n).is_some());
        assert_eq!(seen, want, "{name}");
    }
}
