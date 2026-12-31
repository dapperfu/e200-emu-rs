//! Each validation rule rejects a definition that breaks it, and names the file and the entry.
//!
//! Purpose: Show that a faulty definition cannot reach the MCU builder.
//! Reference: Req: MCU-003, plans/20261230_215228_e200-sim-parallel-build.md

use sim_mcu::definition::{DefinitionError, Device, Text};

const DEVICE: &str = include_str!("../../../definitions/devices/mpc5744p.toml");
const PADS: &str = include_str!("../../../definitions/devices/mpc5744p-pads.toml");

fn load(device: &str, pads: &str) -> Vec<DefinitionError> {
    let device = Text {
        file: "device.toml",
        text: device,
    };
    let pads = Text {
        file: "pads.toml",
        text: pads,
    };
    Device::load(device, pads).err().unwrap_or_default()
}

fn swap(text: &str, old: &str, new: &str) -> String {
    assert!(
        text.contains(old),
        "the definition no longer contains `{old}`"
    );
    text.replacen(old, new, 1)
}

/// Change the device file once and expect an error with this entry and message.
fn device(old: &str, new: &str, entry: &str, message: &str) {
    expect(
        &load(&swap(DEVICE, old, new), PADS),
        "device.toml",
        entry,
        message,
    );
}

fn pads(old: &str, new: &str, entry: &str, message: &str) {
    expect(
        &load(DEVICE, &swap(PADS, old, new)),
        "pads.toml",
        entry,
        message,
    );
}

fn expect(errors: &[DefinitionError], file: &str, entry: &str, message: &str) {
    assert!(
        errors
            .iter()
            .any(|e| e.file == file && e.entry.contains(entry) && e.message.contains(message)),
        "expected {file}: {entry}: {message}\ngot {errors:#?}"
    );
}

#[test]
fn unchanged_definition_is_accepted() {
    assert_eq!(load(DEVICE, PADS), []);
}

#[test]
fn address_overlap() {
    // CTU_0 moved into the slot of FLEXPWM_0.
    device(
        "base = 0xFBC10000",
        "base = 0xFBC00100",
        "peripheral CTU_0",
        "overlaps peripheral FLEXPWM_0",
    );
    // SRAM grown over the local data memory.
    device(
        "size = 0x00060000",
        "size = 0x11000000",
        "memory DMEM_0",
        "overlaps memory SRAM",
    );
    device(
        "size = 0x00060000",
        "size = 0",
        "memory SRAM",
        "size is zero",
    );
    device(
        "base = 0xFFFF8000",
        "base = 0xFFFFE000",
        "peripheral SSCM",
        "past the address space",
    );
}

#[test]
fn dangling_core_references() {
    device(
        "e200z4251n3",
        "e200z9",
        "core CORE_0",
        "unknown core profile `e200z9`",
    );
    device(
        "clock = \"SYS_CLK\"",
        "clock = \"NO_CLK\"",
        "core CORE_0",
        "unknown clock `NO_CLK`",
    );
    device(
        "lockstep_of = 0",
        "lockstep_of = 5",
        "core CHECKER_0",
        "partner 5 does not exist",
    );
    device(
        "programmable = false",
        "programmable = true",
        "core CHECKER_0",
        "not programmable",
    );
    device("boot = true\n", "", "core", "exactly one core");
    device("id = 1", "id = 0", "core", "duplicate core id");
}

#[test]
fn boot_header_rules() {
    device(
        "0x00FA0000, 0x00FB0000",
        "0x00FA0000, 0x40000000",
        "boot",
        "0x40000000 is not in flash",
    );
    device(
        "value = 0x005A0000",
        "value = 0x015A0000",
        "boot",
        "outside the mask",
    );
    device(
        "{ core = 0, offset = 4 }",
        "{ core = 7, offset = 4 }",
        "boot",
        "unknown core 7",
    );
}

#[test]
fn memory_rules() {
    device(
        "mirror_of = \"SMALL_FLASH\"",
        "mirror_of = \"SRAM\"",
        "SMALL_FLASH_MIRROR",
        "no region `SRAM`",
    );
    device(
        "module = \"PRAM\"",
        "module = \"XRAM\"",
        "memory SRAM",
        "unknown peripheral `XRAM`",
    );
    device(
        "base = 0x00804000",
        "base = 0x802000",
        "flash_block 0x00802000",
        "overlaps the block before",
    );
    device(
        "base = 0x00810000",
        "base = 0x900000",
        "flash_block 0x00900000",
        "not inside memory",
    );
}

#[test]
fn clock_tree_rules() {
    device(
        "input = \"PLL1_REF\"",
        "input = \"PLL9\"",
        "clock PLL1_PHI",
        "unknown clock `PLL9`",
    );
    device(
        "name = \"ADC_CLK\"",
        "name = \"CLKOUT0\"",
        "clock CLKOUT0",
        "duplicate name",
    );
    device(
        "motor = \"MOTC_CLK\"",
        "motor = \"X\"",
        "peripheral FLEXPWM_0",
        "unknown clock `X`",
    );
    device(
        "fixed = 2",
        "fixed = 0",
        "clock HALFSYS_CLK",
        "fixed divisor above 0",
    );
    device(
        "first_bit = 10, last_bit = 15",
        "first_bit = 10, last_bit = 5",
        "clock PBRIDGE_CLK",
        "bit range",
    );
    // PLL0 fed from its own output.
    device(
        "name = \"PLL0_PHI\"\ninput = \"PLL0_REF\"",
        "name = \"PLL0_PHI\"\ninput = \"PLL0_PHI\"",
        "clock PLL0_PHI",
        "loop",
    );
}

#[test]
fn interrupt_and_dma_rules() {
    device(
        "fault = 667",
        "fault = 32",
        "",
        "vector 32 is already used by",
    );
    device(
        "fault = 667",
        "fault = 1024",
        "peripheral FLEXPWM_0",
        "vector 1024",
    );
    device(
        "vectors = 1024",
        "vektors = 1024",
        "peripheral",
        "no `intc` instance",
    );
    device(
        "slot = 10 }",
        "slot = 11 }",
        "peripheral FLEXPWM_0",
        "slot 11 is already used by",
    );
    device(
        "slot = 10 }",
        "slot = 64 }",
        "peripheral FLEXPWM_0",
        "no slot 64",
    );
    device(
        "mux = \"DMAMUX_0\"",
        "mux = \"SIUL2\"",
        "peripheral FLEXPWM_0",
        "DMAMUX `SIUL2`",
    );
    device(
        "pctl = 251",
        "pctl = 255",
        "peripheral CTU_0",
        "255 is already used by FLEXPWM_0",
    );
}

#[test]
fn peripheral_and_route_rules() {
    device(
        "model = \"sgen\"",
        "model = \"sine\"",
        "peripheral SGEN_0",
        "unknown model `sine`",
    );
    device(
        "name = \"CTU_0\"",
        "name = \"FLEXPWM_0\"",
        "peripheral FLEXPWM_0",
        "duplicate name",
    );
    device(
        "reset = \"power-up\"",
        "reset = \"never\"",
        "peripheral PMC",
        "unknown reset domain",
    );
    device(
        "from = { module = \"FLEXPWM_0\"",
        "from = { module = \"FLEXPWM_7\"",
        "route FLEXPWM_7.",
        "unknown peripheral `FLEXPWM_7`",
    );
    device(
        "interrupt = \"",
        "interrupts = \"",
        "source",
        "no citation for section `interrupt`",
    );
    device(
        "schema = 1",
        "schema = 2",
        "schema",
        "version 2 is not supported",
    );
}

#[test]
fn pad_rules() {
    pads(
        "name = \"PA1\"",
        "name = \"PA0\"",
        "pad PA0",
        "duplicate name",
    );
    pads(
        "mscr = 1\n",
        "mscr = 0\n",
        "pad PA1",
        "MSCR 0 is already used by PA0",
    );
    pads(
        "{ sss = 2, module",
        "{ sss = 1, module",
        "pad PA0",
        "duplicate output SSS value 1",
    );
    pads(
        "{ sss = 1, module",
        "{ sss = 0, module",
        "pad PA0",
        "SSS 0 is GPIO",
    );
    pads(
        "module = \"ETIMER_0\"",
        "module = \"ETIMER_9\"",
        "pad PA0",
        "unknown peripheral `ETIMER_9`",
    );
    pads(
        "device = \"MPC5744P\"",
        "device = \"MPC5748G\"",
        "device",
        "pads of `MPC5748G`",
    );
}

#[test]
fn input_rules() {
    pads(
        ", pad = \"PA4\" }",
        ", pad = \"PZ4\" }",
        "input IMCR",
        "unknown pad `PZ4`",
    );
    pads(
        ", pad = \"PA4\" }",
        " }",
        "input IMCR",
        "must have one source",
    );
    let start = PADS.find("[[input]]").unwrap_or(0);
    let (head, tail) = PADS.split_at(start);
    let tail = swap(tail, "sss = 1,", "sss = 0,");
    expect(
        &load(DEVICE, &format!("{head}{tail}")),
        "pads.toml",
        "input IMCR",
        "duplicate input SSS value 0",
    );
    // The first entry repeated.
    let one = &tail[..tail[1..].find("[[input]]").map_or(tail.len(), |n| n + 1)];
    expect(
        &load(DEVICE, &format!("{PADS}\n{one}")),
        "pads.toml",
        "input IMCR",
        "duplicate IMCR number",
    );
}

#[test]
fn syntax_errors_name_file_and_line() {
    let e = load(&swap(DEVICE, "schema = 1", "schema = 1\nspeed = 3"), PADS);
    expect(&e, "device.toml", "line 3", "unknown field `speed`");
    let e = load(
        &swap(DEVICE, "programmable = true", "programmable = maybe"),
        PADS,
    );
    assert_eq!(e.len(), 1);
    assert!(e[0].entry.starts_with("line "), "{e:?}");
    pads("mscr = 0\n", "", "line", "missing field `mscr`");
    let shown = load(&swap(DEVICE, "\"sgen\"", "\"sine\""), PADS);
    assert_eq!(
        shown[0].to_string(),
        "device.toml: peripheral SGEN_0: unknown model `sine`"
    );
}

/// Verifies MCU-003. A block that lost its clock would stand still without a message.
#[test]
fn a_block_without_its_clock_is_refused() {
    let edma = "clock = { bus = \"HALFSYS_CLK\" }\n";
    let at = DEVICE.find("name = \"DMA_0\"").unwrap();
    let broken = DEVICE[..at].to_owned() + &swap(&DEVICE[at..], edma, "");
    let e = load(&broken, PADS);
    expect(
        &e,
        "device.toml",
        "peripheral DMA_0",
        "the clock input `bus` has no clock and no reason in `no_clock`",
    );
    assert!(e[0].to_string().starts_with("device.toml"), "{}", e[0]);
    // Also one of two inputs, and a block whose model counts no clock.
    device(
        "reference = \"IRCOSC\", crystal = \"XOSC\" }",
        "crystal = \"XOSC\" }",
        "peripheral CMU_0",
        "`reference` has no clock",
    );
    device(
        "clock = { bus = \"PBRIDGE_CLK\" } # Addendum Rev. 2, Figure 2-8\n",
        "",
        "peripheral WKPU",
        "the block has no clock",
    );
    device(
        "no_clock = { rti = \"",
        "no_clock = { rti = \"\", x = \"",
        "peripheral PIT_0",
        "gives no reason for `rti`",
    );
    device(
        "no_clock = { rti = \"",
        "no_clock = { bus = \"twice\", rti = \"",
        "peripheral PIT_0",
        "`bus` is in `clock` and in `no_clock`",
    );
}
