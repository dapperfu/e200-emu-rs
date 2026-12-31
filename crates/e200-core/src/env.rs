use crate::debug::Debugger;
use crate::model::Model;
use crate::system::{Page, System, mcsr, num, unsupported};
use crate::timing::Work;
use e200_isa::{CacheOp, CpuState, Decoder, Exception, ExecEnv, Feature, SyncOp, TlbOp, msr};
use e200_memory::{
    Access, Attrs, Bus, BusError, BusErrorKind, Mpu, Permission, Tlb, TlbFault, Width,
};

/// What the core must know about a fault beyond the exception itself.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Detail {
    pub mcsr: u32,
    /// Real address for MCAR.
    pub mcar: Option<u32>,
    /// A precise bus error that is reported as a storage interrupt.
    pub external: bool,
    pub insn_lock: bool,
    /// The second half of an instruction faulted.
    pub second_half: bool,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Fetched {
    pub word: u32,
    pub real: u32,
    pub vle: bool,
}

/// The services of one instruction.
pub(crate) struct Env<'a> {
    pub sys: &'a mut System,
    pub bus: &'a mut dyn Bus,
    pub debugger: &'a Debugger,
    pub work: Work,
    pub detail: Detail,
    /// Data address compare status collected so far.
    pub dac: u32,
    pub watch: Option<u32>,
    /// The instruction is a load or store multiple on a core with a 64-bit data path.
    pub pairs: bool,
    held: Option<Held>,
}

/// The first word of a pair that a store multiple writes as one doubleword.
struct Held {
    ea: u32,
    page: Page,
    value: u64,
}

/// Smallest page. A protection change can happen only at a multiple of it.
const PAGE: u32 = 1024;

/// Registers with the longer access time: debug, cache, protection and timer control.
fn slow_spr(n: u16) -> bool {
    matches!(n, 304..=319 | 561..=569 | 574..=602 | 624..=630 | 959 | 1010..=1016)
}

impl<'a> Env<'a> {
    pub fn new(sys: &'a mut System, bus: &'a mut dyn Bus, debugger: &'a Debugger) -> Self {
        Env {
            sys,
            bus,
            debugger,
            work: Work::default(),
            detail: Detail::default(),
            dac: 0,
            watch: None,
            pairs: false,
            held: None,
        }
    }

    fn attrs(&self, cpu: &CpuState, page: &Page, reservation: bool) -> Attrs {
        Attrs {
            master: self.sys.config.master,
            supervisor: cpu.msr & msr::PR == 0,
            cache_inhibited: page.cache_inhibited,
            guarded: page.guarded,
            reservation,
        }
    }

    /// Reads the instruction at the PC.
    ///
    /// Purpose: Find the length from the first halfword, then read and check the rest.
    /// Constraints: A word-aligned instruction is read as one word.
    /// Reference: e200z4RM Rev. 0, 2.4.6 and 5.7.4; e200z0CORERM Rev. 0, 5.7
    /// Reference: Req: CPU-004, CPU-005, CPU-006, plans/20261230_215228_e200-sim-parallel-build.md
    #[inline]
    pub fn fetch(&mut self, cpu: &CpuState) -> Result<Fetched, Exception> {
        let pc = cpu.pc;
        let mode = |byte_ordering, mismatched_vle| Exception::InsnStorage {
            byte_ordering,
            mismatched_vle,
        };
        let page = self.sys.translate(cpu, pc, 2, Permission::Execute)?;
        let done = |word| Fetched {
            word,
            real: page.real,
            vle: page.vle,
        };
        if !page.vle {
            if pc & 2 != 0 {
                return Err(mode(false, true));
            }
            if page.little_endian {
                return Err(unsupported("little-endian instruction page".into()));
            }
            return Ok(done(self.fetch_word(cpu, &page)?));
        }
        if page.little_endian {
            return Err(mode(true, false));
        }
        let word = self.fetch_word(cpu, &page)?;
        let first = if pc & 2 == 0 {
            word >> 16
        } else {
            word & 0xFFFF
        };
        if Decoder::vle_length(first as u16) == 2 {
            return Ok(done(first));
        }
        let next = pc.wrapping_add(2);
        let mut second = page;
        second.real = page.real.wrapping_add(2);
        if next & (PAGE - 1) == 0 || self.sys.mpu.as_ref().is_some_and(Mpu::enabled) {
            second = self
                .sys
                .translate(cpu, next, 2, Permission::Execute)
                .inspect_err(|_| self.detail.second_half = next & (PAGE - 1) == 0)?;
            if !second.vle || second.little_endian {
                return Err(mode(true, false));
            }
        }
        if pc & 2 == 0 {
            return Ok(done(word));
        }
        let rest = self.fetch_word(cpu, &second)? >> 16;
        Ok(done(first << 16 | rest))
    }

    #[inline]
    fn fetch_word(&mut self, cpu: &CpuState, page: &Page) -> Result<u32, Exception> {
        let addr = page.real & !3;
        let attrs = self.attrs(cpu, page, false);
        match self.bus.read(addr, Width::Word, Access::Fetch, attrs) {
            Ok(r) => {
                if self.sys.fetched != Some(addr) {
                    self.work.wait_states = self.work.wait_states.saturating_add(r.wait_states);
                    self.sys.fetched = Some(addr);
                }
                Ok(r.data as u32)
            }
            Err(e) => {
                let ea = cpu.pc;
                let m = self.sys.model;
                if let BusErrorKind::Unsupported { .. } = e.kind {
                    return Err(unsupported(e.to_string()));
                }
                self.detail.mcsr = mcsr::BUS_IRERR | if m.has_mcsrr() { mcsr::IF } else { 0 };
                if self.precise_storage(cpu) {
                    self.detail.external = true;
                    return Err(Exception::InsnStorage {
                        byte_ordering: false,
                        mismatched_vle: false,
                    });
                }
                Err(Exception::MachineCheck {
                    ea: Some(ea),
                    store: false,
                })
            }
        }
    }

    /// Whether a precise bus error is a storage interrupt instead of a machine check.
    ///
    /// Reference: e200z0CORERM Rev. 0, 5.7; e200z3CORERM Rev. 2, 4.6; e200z6RM Rev. 0, 5.6.3
    fn precise_storage(&self, cpu: &CpuState) -> bool {
        match self.sys.model {
            Model::Z0 | Model::Z1 | Model::Z3 => cpu.msr & msr::EE != 0,
            Model::Z6 => true,
            _ => false,
        }
    }

    /// Turns a bus error of a data access into its exception. `Ok` means the error belongs to
    /// a buffered store: the instruction completes and a machine check becomes pending.
    ///
    /// Reference: e200z3CORERM Rev. 2, 4.6; e200z4RM Rev. 0, 5.7.2, tables 5-10 and 5-11;
    /// MPC5744PRM Rev. 6, 15.8
    /// Reference: Req: CPU-022, CPU-023, CPU-025, plans/20261230_215228_e200-sim-parallel-build.md
    fn data_error(
        &mut self,
        cpu: &CpuState,
        e: BusError,
        ea: u32,
        page: &Page,
        store: bool,
        conditional: bool,
    ) -> Result<(), Exception> {
        if let BusErrorKind::Unsupported { .. } = e.kind {
            return Err(unsupported(e.to_string()));
        }
        let m = self.sys.model;
        let guarded = page.guarded && page.cache_inhibited;
        let buffered = store
            && !conditional
            && match m {
                Model::Z0 | Model::Z1 => false,
                Model::Z3 => !page.guarded,
                Model::Z6 => !page.guarded && !page.cache_inhibited,
                _ => !guarded,
            };
        if buffered {
            if m.has_mcsrr() {
                self.sys.log_machine_check(mcsr::BUS_WRERR, Some(e.addr));
            } else {
                self.sys.checks |= mcsr::BUS_WRERR;
            }
            return Ok(());
        }
        let cause = if store {
            mcsr::BUS_WRERR
        } else {
            mcsr::BUS_DRERR
        };
        self.detail.mcsr = cause;
        if m.has_mcsrr() {
            self.detail.mcsr |= if store { mcsr::ST } else { mcsr::LD };
            if page.guarded {
                self.detail.mcsr |= mcsr::G;
            }
            self.detail.mcar = Some(e.addr);
        } else if self.precise_storage(cpu) {
            self.detail.external = true;
            return Err(Exception::DataStorage {
                ea,
                store,
                byte_ordering: false,
                cache_lock: false,
            });
        }
        Err(Exception::MachineCheck {
            ea: Some(ea),
            store,
        })
    }

    /// Checks, translates and performs one data access. Returns the loaded value.
    ///
    /// Purpose: Apply alignment, address compare, translation and byte order in one place.
    /// Constraints: Load and store multiple and the SPE doublewords check their own alignment.
    /// Both pages of a crossing access are checked before the first byte moves. A
    /// misaligned access reaches the bus as naturally aligned parts, lowest address first.
    /// Reference: e200z4RM Rev. 0, 3.5, 5.7.3 and 5.7.6; MPC5744PRM Rev. 6, 15.8
    /// Reference: Req: CPU-015, CPU-022, plans/20261230_215228_e200-sim-parallel-build.md
    fn data(
        &mut self,
        cpu: &CpuState,
        ea: u32,
        width: Width,
        value: Option<u64>,
        reservation: bool,
    ) -> Result<u64, Exception> {
        let (n, store) = (width.bytes(), value.is_some());
        if reservation && !ea.is_multiple_of(n) {
            return Err(Exception::Alignment { ea, store });
        }
        if self.sys.debugs() {
            self.dac |= self.sys.compare(cpu.msr).data(ea, store);
        }
        if self.debugger.watches(ea, n, store) {
            self.watch = Some(ea);
        }
        self.work.words += n.div_ceil(4);
        let want = if store {
            Permission::Write
        } else {
            Permission::Read
        };
        let page = self.sys.translate(cpu, ea, n, want)?;
        let next = (ea & !(PAGE - 1)).wrapping_add(PAGE);
        let head = next.wrapping_sub(ea);
        let mut second = page;
        if head < n {
            second = self.sys.translate(cpu, next, n - head, want)?;
            if second.little_endian != page.little_endian {
                return Err(Exception::DataStorage {
                    ea,
                    store,
                    byte_ordering: true,
                    cache_lock: false,
                });
            }
        }
        let order = |v: u64| match page.little_endian {
            true => v.swap_bytes() >> (64 - 8 * n),
            false => v,
        };
        let out = order(value.unwrap_or(0) & width.mask());
        if store && self.pairs {
            return self.store_paired(cpu, ea, page, out).map(|()| 0);
        }
        let (mut done, mut loaded) = (0, 0u64);
        while done < n {
            let at = ea.wrapping_add(done);
            let part = [Width::Double, Width::Word, Width::Half]
                .into_iter()
                .find(|w| at.is_multiple_of(w.bytes()) && w.bytes() <= n - done)
                .unwrap_or(Width::Byte);
            let (p, real) = if done < head {
                (&page, page.real.wrapping_add(done))
            } else {
                (&second, second.real.wrapping_add(done - head))
            };
            let attrs = self.attrs(cpu, p, reservation);
            let below = 8 * (n - done - part.bytes());
            let r = if store {
                self.bus
                    .write(real, part, out >> below & part.mask(), attrs)
            } else {
                self.bus.read(real, part, Access::Read, attrs)
            };
            match r {
                Ok(r) => {
                    loaded |= (r.data & part.mask()) << below;
                    self.work.wait_states = self.work.wait_states.saturating_add(r.wait_states);
                }
                Err(e) => self.data_error(cpu, e, at, p, store, false)?,
            }
            done += part.bytes();
        }
        Ok(order(loaded))
    }

    /// Writes a word of a store multiple, together with the word before it when both lie in one
    /// doubleword.
    ///
    /// Rationale: Start-up code relies on this. SRAM with ECC over 64 bits accepts only a full
    /// doubleword while its content is undefined.
    /// Reference: MPC5744PRM Rev. 6, 15.4 (two words per cycle) and 30.3.2.2
    /// Reference: Req: CPU-022, MEM-010, plans/20261230_215228_e200-sim-parallel-build.md
    fn store_paired(
        &mut self,
        cpu: &CpuState,
        ea: u32,
        page: Page,
        value: u64,
    ) -> Result<(), Exception> {
        match self.held.take() {
            Some(h) if ea & 7 == 4 && h.ea == ea & !7 => {
                self.store_aligned(cpu, h.ea, &h.page, Width::Double, h.value << 32 | value)
            }
            before => {
                self.held = before;
                self.flush(cpu)?;
                if ea & 7 != 0 {
                    return self.store_aligned(cpu, ea, &page, Width::Word, value);
                }
                self.held = Some(Held { ea, page, value });
                Ok(())
            }
        }
    }

    /// Writes a word that still waits for its partner. The core calls this after each
    /// instruction.
    #[inline]
    pub fn flush(&mut self, cpu: &CpuState) -> Result<(), Exception> {
        match self.held.take() {
            Some(h) => self.store_aligned(cpu, h.ea, &h.page, Width::Word, h.value),
            None => Ok(()),
        }
    }

    fn store_aligned(
        &mut self,
        cpu: &CpuState,
        ea: u32,
        page: &Page,
        width: Width,
        value: u64,
    ) -> Result<(), Exception> {
        let attrs = self.attrs(cpu, page, false);
        match self.bus.write(page.real, width, value, attrs) {
            Ok(r) => {
                self.work.wait_states = self.work.wait_states.saturating_add(r.wait_states);
                Ok(())
            }
            Err(e) => self.data_error(cpu, e, ea, page, true, false),
        }
    }

    fn supervisor(cpu: &CpuState) -> Result<(), Exception> {
        match cpu.msr & msr::PR {
            0 => Ok(()),
            _ => Err(Exception::Privileged),
        }
    }

    /// Lock operations. Without a modeled cache a lock has nothing to hold.
    fn lock(&mut self, cpu: &CpuState, ea: u32, insn: bool, set: bool) -> Result<(), Exception> {
        if matches!(self.sys.model, Model::Z0 | Model::Z1 | Model::Z3) {
            return Ok(());
        }
        if cpu.msr & (msr::PR | msr::UCLE) == msr::PR {
            self.detail.insn_lock = insn;
            return Err(Exception::DataStorage {
                ea,
                store: false,
                byte_ordering: false,
                cache_lock: true,
            });
        }
        self.sys.translate(cpu, ea, 1, Permission::Read)?;
        let split = self.sys.model != Model::Z6;
        let register = if insn && split {
            num::L1CSR1
        } else {
            num::L1CSR0
        };
        if set && self.sys.get(register) & 1 == 0 {
            return Err(unsupported("cache lock with the cache disabled".into()));
        }
        Ok(())
    }

    /// Writes one line of zeros, where the core permits it.
    fn zero_line(&mut self, cpu: &CpuState, ea: u32) -> Result<(), Exception> {
        let aligned = Exception::Alignment { ea, store: true };
        let enabled =
            matches!(self.sys.model, Model::Z6 | Model::Z7) && self.sys.get(num::L1CSR0) & 1 != 0;
        if !enabled {
            return Err(aligned);
        }
        let page = self.sys.translate(cpu, ea, 1, Permission::Write)?;
        if page.cache_inhibited || page.write_through {
            return Err(aligned);
        }
        for i in 0..4 {
            let at = (ea & !31).wrapping_add(8 * i);
            self.data(cpu, at, Width::Double, Some(0), false)?;
        }
        Ok(())
    }

    fn tlb_unit(&mut self, cpu: &CpuState) -> Result<&mut Tlb, Exception> {
        Self::supervisor(cpu)?;
        self.sys.tlb.as_mut().ok_or(match self.sys.model {
            Model::Z0 => Exception::UnimplementedOperation,
            _ => Exception::Illegal,
        })
    }
    fn mpu_unit(&mut self, cpu: &CpuState) -> Result<&mut Mpu, Exception> {
        Self::supervisor(cpu)?;
        self.sys.mpu.as_mut().ok_or(Exception::Illegal)
    }

    /// Unmodeled registers of a number space, and the invalid-number rule for the rest.
    fn other_space(cpu: &CpuState, what: &str, n: u16, known: bool) -> Exception {
        if cpu.msr & msr::PR != 0 && (what == "DCR" || n & 0x10 != 0) {
            Exception::Privileged
        } else if known {
            unsupported(format!("{what} {n}"))
        } else {
            Exception::Illegal
        }
    }
}

impl System {
    /// MCAR keeps the address of the first error until software clears MCSR[MAV].
    pub fn log_machine_check(&mut self, cause: u32, real: Option<u32>) {
        if let Some(a) = real
            && self.get(num::MCSR) & mcsr::MAV == 0
        {
            self.set(num::MCAR, a);
            self.set_bits(num::MCSR, mcsr::MAV);
        }
        self.set_bits(num::MCSR, cause);
    }

    /// Reference: MPC5744PRM Rev. 6, 15.9; MPC5748GRM Rev. 7.1, 59.5
    fn known_dcr(&self, n: u16) -> bool {
        self.model != Model::Mpc57xx || matches!(n, 368..=383 | 408..=415 | 496..=511)
    }
    /// Reference: EREF 2.0 Rev. 0, 3.15
    fn known_pmr(n: u16) -> bool {
        matches!(n, 0..=3 | 16..=19 | 128..=131 | 144..=147 | 256..=259 | 272..=275 | 384 | 400)
    }
}

fn tlb_result(r: Result<(), TlbFault>) -> Result<(), Exception> {
    r.map_err(|e| match e {
        TlbFault::Miss => unsupported("TLB miss outside a translation".into()),
        TlbFault::Undefined(what) => unsupported(what.into()),
    })
}

/// Reference: Req: INT-002, CPU-016, CPU-017, CPU-018, CPU-019, plans/20261230_215228_e200-sim-parallel-build.md
impl ExecEnv for Env<'_> {
    fn load(&mut self, cpu: &CpuState, ea: u32, width: Width) -> Result<u64, Exception> {
        self.data(cpu, ea, width, None, false)
    }
    fn store(&mut self, cpu: &CpuState, ea: u32, width: Width, v: u64) -> Result<(), Exception> {
        self.data(cpu, ea, width, Some(v), false).map(|_| ())
    }
    fn load_reserve(&mut self, cpu: &CpuState, ea: u32, width: Width) -> Result<u64, Exception> {
        let v = self.data(cpu, ea, width, None, true)?;
        self.sys.reserved = true;
        Ok(v)
    }

    /// Constraints: The core compares no address with the one of the reservation. External
    /// logic behind `write_conditional` can refuse the store.
    /// Reference: e200z4RM Rev. 0, 3.6
    fn store_conditional(
        &mut self,
        cpu: &CpuState,
        ea: u32,
        width: Width,
        value: u64,
    ) -> Result<bool, Exception> {
        if !self.sys.reserved {
            return Ok(false);
        }
        if !ea.is_multiple_of(width.bytes()) {
            return Err(Exception::Alignment { ea, store: true });
        }
        self.dac |= self.sys.compare(cpu.msr).data(ea, true);
        if self.debugger.watches(ea, width.bytes(), true) {
            self.watch = Some(ea);
        }
        let page = self
            .sys
            .translate(cpu, ea, width.bytes(), Permission::Write)?;
        let value = match page.little_endian {
            true => value.swap_bytes() >> (64 - 8 * width.bytes()),
            false => value,
        };
        let attrs = self.attrs(cpu, &page, true);
        match self.bus.write_conditional(page.real, width, value, attrs) {
            Ok(done) => {
                self.sys.reserved = false;
                Ok(done)
            }
            Err(e) => self
                .data_error(cpu, e, ea, &page, true, true)
                .map(|()| false),
        }
    }

    fn read_spr(&mut self, cpu: &mut CpuState, n: u16) -> Result<u32, Exception> {
        self.work.slow_spr = slow_spr(n);
        self.sys.read_spr(cpu, n)
    }
    fn write_spr(&mut self, cpu: &mut CpuState, n: u16, v: u32) -> Result<(), Exception> {
        self.work.slow_spr = slow_spr(n);
        self.sys.write_spr(cpu, n, v)
    }
    fn read_dcr(&mut self, cpu: &mut CpuState, n: u16) -> Result<u32, Exception> {
        Err(Self::other_space(cpu, "DCR", n, self.sys.known_dcr(n)))
    }
    fn write_dcr(&mut self, cpu: &mut CpuState, n: u16, _: u32) -> Result<(), Exception> {
        Err(Self::other_space(cpu, "DCR", n, self.sys.known_dcr(n)))
    }
    fn read_pmr(&mut self, cpu: &mut CpuState, n: u16) -> Result<u32, Exception> {
        Err(Self::other_space(cpu, "PMR", n, System::known_pmr(n)))
    }
    fn write_pmr(&mut self, cpu: &mut CpuState, n: u16, _: u32) -> Result<(), Exception> {
        Err(Self::other_space(cpu, "PMR", n, System::known_pmr(n)))
    }

    /// Purpose: Apply the checks of the cache instructions.
    /// Assumptions: Memory is always coherent, so moving lines between a cache and memory has no
    /// visible effect. A program that depends on stale cache data is not reproduced.
    /// Reference: e200z0CORERM Rev. 0, 3.7; e200z6RM Rev. 0, table 4-5; e200z4RM Rev. 0, 9.10;
    /// MPC5744PRM Rev. 6, 15.7
    fn cache(&mut self, cpu: &CpuState, op: CacheOp, ea: u32) -> Result<(), Exception> {
        let want = match op {
            CacheOp::DataZero => return self.zero_line(cpu, ea),
            CacheOp::DataLockSet { .. } => return self.lock(cpu, ea, false, true),
            CacheOp::DataLockClear { .. } => return self.lock(cpu, ea, false, false),
            CacheOp::InsnLockSet { .. } => return self.lock(cpu, ea, true, true),
            CacheOp::InsnLockClear { .. } => return self.lock(cpu, ea, true, false),
            CacheOp::DataTouch | CacheOp::InsnTouch => return Ok(()),
            CacheOp::DataInvalidate => {
                Self::supervisor(cpu)?;
                Permission::Write
            }
            CacheOp::DataFlush | CacheOp::DataStore | CacheOp::InsnInvalidate => Permission::Read,
        };
        let present = |f| self.sys.profile.has(f);
        if present(Feature::Icache) || present(Feature::Dcache) {
            self.sys.translate(cpu, ea, 1, want)?;
        }
        Ok(())
    }

    fn tlb(&mut self, cpu: &mut CpuState, op: TlbOp) -> Result<(), Exception> {
        let mut mas = self.sys.mas.clone();
        match op {
            TlbOp::Read => tlb_result(self.tlb_unit(cpu)?.read(&mut mas))?,
            TlbOp::Write => tlb_result(self.tlb_unit(cpu)?.write(&mas))?,
            TlbOp::Search { ea } => tlb_result(self.tlb_unit(cpu)?.search(&mut mas, ea))?,
            TlbOp::Invalidate { ea } => tlb_result(self.tlb_unit(cpu)?.invalidate(ea))?,
            TlbOp::Sync => {
                self.tlb_unit(cpu)?;
            }
            TlbOp::MpuRead => self
                .mpu_unit(cpu)?
                .read(&mut mas)
                .map_err(|what| unsupported(what.into()))?,
            TlbOp::MpuWrite => self
                .mpu_unit(cpu)?
                .write(&mas)
                .map_err(|what| unsupported(what.into()))?,
            TlbOp::MpuSync => {
                self.mpu_unit(cpu)?;
            }
        }
        self.sys.mas = mas;
        Ok(())
    }

    /// Accesses are done in program order, so ordering needs no action.
    fn sync(&mut self, _cpu: &CpuState, op: SyncOp) -> Result<(), Exception> {
        match op {
            SyncOp::Context => self.work.refetch = true,
            // e200z4RM Rev. 0, 3.6: other values are illegal. Older cores ignore the field.
            SyncOp::MemoryBarrier { mo } if mo > 2 && self.sys.model.has_mcsrr() => {
                return Err(Exception::Illegal);
            }
            _ => {}
        }
        Ok(())
    }
}
