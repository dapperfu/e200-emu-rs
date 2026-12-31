//! Runs the workloads natively and as WebAssembly and compares the records byte for byte.
//!
//! Purpose: Show that both builds give the same final state and the same ordered events.
//! Rationale: No WebAssembly runtime has to be installed, because `wasmi` interprets the module.
//! Reference: Req: QPV-002, QUAL-004, VFY-009, plans/20261230_215228_e200-sim-parallel-build.md

use crate::{Result, bench, repo, workload};
use std::path::{Path, PathBuf};
use wasmi::{Engine, Instance, Linker, Module, Store, TypedFunc};

pub const GUEST: &str = "tools/wasm-guest";

/// Builds the guest in release mode and returns the module.
pub fn build(root: &Path) -> Result<PathBuf> {
    let target = root.join("target/wasm-guest");
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let manifest = root.join(GUEST).join("Cargo.toml");
    let args = [
        "build",
        "--quiet",
        "--release",
        "--locked",
        "--target=wasm32-unknown-unknown",
        "--manifest-path",
        &manifest.display().to_string(),
        "--target-dir",
        &target.display().to_string(),
    ];
    repo::output(root, &cargo, &args)?;
    Ok(target.join("wasm32-unknown-unknown/release/wasm_guest.wasm"))
}

/// A loaded guest module.
pub struct Guest {
    store: Store<()>,
    instance: Instance,
    run: TypedFunc<(u32, u32, u32), u64>,
}

impl Guest {
    pub fn new(wasm: &[u8]) -> Result<Guest> {
        let engine = Engine::default();
        let module = Module::new(&engine, wasm)?;
        let mut store = Store::new(&engine, ());
        // The guest imports nothing, so it cannot reach the host.
        let instance = Linker::new(&engine).instantiate_and_start(&mut store, &module)?;
        let run = instance.get_typed_func(&store, "run")?;
        Ok(Guest {
            store,
            instance,
            run,
        })
    }

    pub fn run(&mut self, case: u32, seed: u32, steps: u32) -> Result<Vec<u8>> {
        let packed = self.run.call(&mut self.store, (case, seed, steps))?;
        self.record(packed)
    }

    /// Runs a firmware file on the simulated board, as `bench::run` does.
    pub fn bench(&mut self, elf: &[u8], micros: u32) -> Result<Vec<u8>> {
        let alloc = self
            .instance
            .get_typed_func::<u32, u32>(&self.store, "alloc")?;
        let at = alloc.call(&mut self.store, elf.len() as u32)?;
        let memory = self.instance.get_memory(&self.store, "memory");
        memory
            .ok_or("the guest has no memory")?
            .write(&mut self.store, at as usize, elf)?;
        let bench = self
            .instance
            .get_typed_func::<u32, u64>(&self.store, "bench")?;
        let packed = bench.call(&mut self.store, micros)?;
        self.record(packed)
    }

    fn record(&self, packed: u64) -> Result<Vec<u8>> {
        let memory = self.instance.get_memory(&self.store, "memory");
        let data = memory.ok_or("the guest has no memory")?.data(&self.store);
        let start = (packed >> 32) as usize;
        let bytes = data.get(start..start + (packed as u32 as usize));
        Ok(bytes.ok_or("record outside the memory")?.to_vec())
    }
}

/// The first differing line of two records, with its number.
pub fn first_difference(native: &str, wasm: &str) -> Option<String> {
    if native == wasm {
        return None;
    }
    let (mut a, mut b) = (native.lines(), wasm.lines());
    for n in 1.. {
        let (x, y) = (a.next(), b.next());
        if x != y || x.is_none() {
            return Some(format!("line {n}: native {x:?}, wasm {y:?}"));
        }
    }
    None
}

/// Compares a run of a firmware file. Returns the native record and the first difference.
pub fn compare_bench(
    guest: &mut Guest,
    elf: &[u8],
    micros: u32,
) -> Result<(String, Option<String>)> {
    let native = bench::run(elf, micros)?;
    let wasm = guest.bench(elf, micros)?;
    let found = first_difference(&native, &String::from_utf8_lossy(&wasm));
    Ok((native, found))
}

/// The Blink5 file below E200_FIRMWARE or the submodule, if it is there.
pub fn blink5(root: &Path) -> Option<Vec<u8>> {
    let dir = std::env::var_os("E200_FIRMWARE").map_or(root.join("firmware"), PathBuf::from);
    std::fs::read(dir.join(bench::BLINK5)).ok()
}

/// Compares every case. Returns the number of compared bytes and the differences.
pub fn compare(guest: &mut Guest, seed: u32, steps: u32) -> Result<(usize, Vec<String>)> {
    let (mut bytes, mut wrong) = (0, vec![]);
    for case in 0..workload::cases() {
        let native = workload::run(case, seed, steps)?;
        let wasm = guest.run(case, seed, steps)?;
        bytes += native.len();
        if native.as_bytes() != wasm {
            let text = String::from_utf8_lossy(&wasm);
            let first = first_difference(&native, &text).unwrap_or_default();
            wrong.push(format!("case {case} seed {seed}: {first}"));
        }
    }
    Ok((bytes, wrong))
}
