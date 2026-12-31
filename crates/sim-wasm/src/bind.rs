//! The JavaScript interface. Each function converts its arguments and calls `Lab`.
//!
//! Purpose: Expose the simulation to a browser worker.
//! Constraints: Structured results are JSON text. Errors are JSON text with `kind` and `message`.
//! Times and counts are decimal strings, or BigInt arrays in `Edges`.
//! Reference: Req: API-002, API-003, API-005, plans/20261230_215228_e200-sim-parallel-build.md

use crate::lab::{self, Columns, error_json};
use sim_mcu::control::Control;
use std::sync::Mutex;
use wasm_bindgen::prelude::*;

static PANIC: Mutex<Option<String>> = Mutex::new(None);

type Js<T> = Result<T, String>;

fn js<T>(r: Control<T>) -> Js<T> {
    r.map_err(|e| error_json(&e))
}

/// Purpose: Keep the text of a panic, because the page otherwise sees only `unreachable`.
/// Reference: Req: API-003, plans/20261230_215228_e200-sim-parallel-build.md
#[wasm_bindgen(start)]
pub fn start() {
    std::panic::set_hook(Box::new(|info| {
        if let Ok(mut slot) = PANIC.lock() {
            *slot = Some(info.to_string());
        }
    }));
}

/// The text of the panic that ended the last call, once.
#[wasm_bindgen(js_name = takePanic)]
pub fn take_panic() -> Option<String> {
    PANIC.lock().ok()?.take()
}

#[wasm_bindgen]
pub fn catalog() -> String {
    lab::catalog().to_string()
}

/// A batch of edges as typed arrays.
#[wasm_bindgen]
pub struct Edges(Columns);

#[wasm_bindgen]
impl Edges {
    #[wasm_bindgen(getter)]
    pub fn times(&self) -> Vec<u64> {
        self.0.times.clone()
    }
    #[wasm_bindgen(getter)]
    pub fn channels(&self) -> Vec<u32> {
        self.0.channels.clone()
    }
    #[wasm_bindgen(getter)]
    pub fn states(&self) -> Vec<u8> {
        self.0.states.clone()
    }
    #[wasm_bindgen(getter)]
    pub fn microvolts(&self) -> Vec<i64> {
        self.0.microvolts.clone()
    }
    #[wasm_bindgen(getter)]
    pub fn next(&self) -> String {
        self.0.next.to_string()
    }
    #[wasm_bindgen(getter)]
    pub fn lost(&self) -> String {
        self.0.lost.to_string()
    }
}

#[wasm_bindgen]
pub struct Lab(lab::Lab);

#[wasm_bindgen]
impl Lab {
    pub fn create(setup: &str) -> Js<Lab> {
        js(lab::Lab::create(setup)).map(Lab)
    }
    pub fn demo(strict: bool) -> Js<Lab> {
        js(lab::Lab::demo(strict)).map(Lab)
    }
    pub fn status(&self) -> String {
        self.0.status().to_string()
    }
    pub fn board(&self) -> String {
        self.0.board().to_string()
    }
    pub fn describe(&self) -> String {
        self.0.describe().to_string()
    }
    #[wasm_bindgen(js_name = loadElf)]
    pub fn load_elf(&mut self, bytes: &[u8], from_entry: bool) -> Js<()> {
        js(self.0.load_elf(bytes, from_entry))
    }
    #[wasm_bindgen(js_name = runSlice)]
    pub fn run_slice(&mut self, until: &str, slice_ps: &str) -> Js<bool> {
        js(self.0.run_slice(until, slice_ps))
    }
    pub fn pause(&mut self) {
        self.0.pause();
    }
    pub fn step(&mut self, core: usize) -> Js<()> {
        js(self.0.step(core))
    }
    pub fn reset(&mut self) -> Js<()> {
        js(self.0.reset())
    }
    pub fn registers(&self, core: usize) -> Js<String> {
        js(self.0.registers(core)).map(|v| v.to_string())
    }
    pub fn disassembly(&self, core: usize, address: Option<u32>, count: usize) -> Js<String> {
        js(self.0.disassembly(core, address, count)).map(|v| v.to_string())
    }
    pub fn source(&self, core: usize) -> Js<String> {
        js(self.0.source(core)).map(|v| v.to_string())
    }
    pub fn memory(&self, core: usize, address: u32, len: u32) -> Js<String> {
        js(self.0.memory(core, address, len)).map(|v| v.to_string())
    }
    #[wasm_bindgen(js_name = writeMemory)]
    pub fn write_memory(
        &mut self,
        core: usize,
        address: u32,
        data: &[u8],
        confirmed: bool,
    ) -> Js<()> {
        js(self.0.write_memory(core, address, data, confirmed))
    }
    #[wasm_bindgen(js_name = writeRegister)]
    pub fn write_register(
        &mut self,
        core: usize,
        name: &str,
        value: &str,
        confirmed: bool,
    ) -> Js<()> {
        js(self.0.write_register(core, name, value, confirmed))
    }
    #[wasm_bindgen(js_name = setBreakpoint)]
    pub fn set_breakpoint(&mut self, core: usize, kind: &str, address: u32, len: u32) -> Js<()> {
        js(self.0.set_breakpoint(core, kind, address, len))
    }
    #[wasm_bindgen(js_name = clearBreakpoint)]
    pub fn clear_breakpoint(&mut self, core: usize, kind: &str, address: u32) -> Js<()> {
        js(self.0.clear_breakpoint(core, kind, address))
    }
    pub fn observe(&self, names: Vec<String>) -> Js<String> {
        js(self.0.observe(&names)).map(|v| v.to_string())
    }
    pub fn drive(&mut self, endpoint: &str, level: &str) -> Js<()> {
        js(self.0.drive(endpoint, level))
    }
    pub fn connect(&mut self, net: &str, endpoints: Vec<String>) -> Js<()> {
        js(self.0.connect(net, &endpoints))
    }
    pub fn disconnect(&mut self, endpoint: &str) -> Js<()> {
        js(self.0.disconnect(endpoint))
    }
    pub fn fault(&mut self, kind: &str, endpoint: &str, other: &str, on: bool) -> Js<()> {
        js(self.0.fault(kind, endpoint, other, on))
    }
    #[wasm_bindgen(js_name = faultMemoryCell)]
    pub fn fault_memory_cell(&mut self, address: u32, wrong_bits: u8) -> Js<()> {
        js(self.0.fault_memory_cell(address, wrong_bits))
    }
    pub fn capture(&mut self, endpoints: Vec<String>) -> Js<Vec<u32>> {
        js(self.0.capture(&endpoints))
    }
    pub fn channels(&self) -> Vec<String> {
        self.0.channels()
    }
    pub fn edges(&self, cursor: &str, max: usize) -> Js<Edges> {
        js(lab::wide(cursor)).map(|c| Edges(self.0.edges(c, max)))
    }
    #[wasm_bindgen(js_name = canFrames)]
    pub fn can_frames(&self, network: &str, cursor: &str) -> Js<String> {
        js(self.0.can_frames(network, cursor)).map(|v| v.to_string())
    }
    #[wasm_bindgen(js_name = canSend)]
    pub fn can_send(&mut self, network: &str, id: u32, data: &[u8], flags: Vec<String>) -> Js<()> {
        js(self.0.can_send(network, id, data, &flags))
    }
    pub fn snapshot(&self) -> Js<Vec<u8>> {
        js(self.0.snapshot())
    }
    pub fn restore(&mut self, bytes: &[u8]) -> Js<()> {
        js(self.0.restore(bytes))
    }
    #[wasm_bindgen(js_name = checkScenario)]
    pub fn check_scenario(&self, text: &str) -> Js<String> {
        js(self.0.check_scenario(text)).map(|v| v.to_string())
    }
    #[wasm_bindgen(js_name = runScenario)]
    pub fn run_scenario(&mut self, text: &str) -> Js<String> {
        js(self.0.run_scenario(text)).map(|v| v.to_string())
    }
    pub fn vcd(&self) -> String {
        self.0.vcd()
    }
    pub fn results(&self) -> String {
        self.0.results()
    }
}
