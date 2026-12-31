//! Each validation rule rejects a package or board that breaks it, and names the entry.
//!
//! Purpose: Show that a faulty package or board definition cannot reach the board builder.
//! Reference: Req: MCU-003, PAD-003, plans/20261230_215228_e200-sim-parallel-build.md

use sim_board::definition::{Board, Package};
use sim_mcu::definition::{DefinitionError, Text, mpc5744p, mpc5748g};

const PACKAGE: &str = include_str!("../../../definitions/packages/mpc5744p-lqfp144.toml");
const BOARD: &str = include_str!("../../../definitions/boards/devkit-mpc5744p-rev-e1.toml");

fn swap(text: &str, old: &str, new: &str) -> String {
    assert!(
        text.contains(old),
        "the definition no longer contains `{old}`"
    );
    text.replacen(old, new, 1)
}

fn load(board: &str, package: &str) -> Vec<DefinitionError> {
    let device = mpc5744p().expect("device");
    let board = Text {
        file: "board.toml",
        text: board,
    };
    let package = Text {
        file: "package.toml",
        text: package,
    };
    Board::load(board, package, device)
        .err()
        .unwrap_or_default()
}

fn expect(errors: &[DefinitionError], file: &str, entry: &str, message: &str) {
    assert!(
        errors
            .iter()
            .any(|e| e.file == file && e.entry.contains(entry) && e.message.contains(message)),
        "expected {file}: {entry}: {message}\ngot {errors:#?}"
    );
}

fn package(old: &str, new: &str, entry: &str, message: &str) {
    expect(
        &load(BOARD, &swap(PACKAGE, old, new)),
        "package.toml",
        entry,
        message,
    );
}

fn board(old: &str, new: &str, entry: &str, message: &str) {
    expect(
        &load(&swap(BOARD, old, new), PACKAGE),
        "board.toml",
        entry,
        message,
    );
}

#[test]
fn unchanged_definitions_are_accepted() {
    assert_eq!(load(BOARD, PACKAGE), []);
}

#[test]
fn package_rules() {
    package(
        "pad = \"PA0\"",
        "pad = \"PZ0\"",
        "pin 73",
        "unknown pad `PZ0`",
    );
    package(
        "pad = \"PA0\"",
        "pad = \"PZ0\"",
        "pad PA0",
        "neither on a pin nor listed",
    );
    package(
        "pad = \"PA0\"",
        "pad = \"PA1\"",
        "pin",
        "pad `PA1` is already on pin",
    );
    package(
        "\n73 = { pad = \"PA0\" }",
        "",
        "pins",
        "143 pins listed, 144 expected",
    );
    package(
        "dedicated = \"XTAL\"",
        "dedicated = \"QTAL\"",
        "pin 29",
        "signal `QTAL`",
    );
    package(
        "unbonded = [\n",
        "unbonded = [\n  \"PA0\",\n",
        "unbonded",
        "pad `PA0` has a pin",
    );
    package(
        "unbonded = [\n",
        "unbonded = [\n  \"PZ9\",\n",
        "unbonded",
        "unknown pad `PZ9`",
    );
    package("schema = 1", "schema = 9", "schema", "version 9");
    package(
        "schema = 1",
        "schema = 1\ncolor = 1",
        "line",
        "unknown field `color`",
    );
    package("73 = { pad", "72 = { pad", "line", "duplicate key");
}

#[test]
fn package_of_another_device() {
    let device = mpc5748g().expect("device");
    let text = Text {
        file: "package.toml",
        text: PACKAGE,
    };
    let errors = Package::load(text, &device).err().unwrap_or_default();
    expect(
        &errors,
        "package.toml",
        "device",
        "made for `MPC5744P`, given `MPC5748G`",
    );
}

#[test]
fn board_reference_rules() {
    board(
        "package = \"MPC5744P-LQFP144\"",
        "package = \"X\"",
        "package",
        "board uses `X`",
    );
    board(
        "1 = { pad = \"PA11\" }",
        "1 = { pad = \"PZ1\" }",
        "connector J1-1",
        "unknown pad `PZ1`",
    );
    // PH4 exists in silicon and is not bonded in the LQFP144.
    board(
        "1 = { pad = \"PA11\" }",
        "1 = { pad = \"PH4\" }",
        "connector J1-1",
        "no pin in this package",
    );
    board(
        "dedicated = \"RESET_B\"",
        "dedicated = \"RST\"",
        "connector J3-5",
        "signal `RST`",
    );
    board(
        "1 = \"J178\"",
        "1 = \"J999\"",
        "connector J2-1",
        "unknown jumper `J999`",
    );
    board(
        "1 = \"J178\"",
        "77 = \"J178\"",
        "connector J2-77",
        "no such pin",
    );
    board(
        "component = \"",
        "components = \"",
        "source",
        "no citation for section `component`",
    );
    board("name = \"SW2\"", "name = \"SW1\"", "name SW1", "unique");
    board("name = \"SW2\"", "name = \"PA7\"", "name PA7", "not a pad");
}

#[test]
fn board_component_rules() {
    board(
        "pad = \"PC11\"",
        "pad = \"PZ1\"",
        "led LED_RED",
        "unknown pad `PZ1`",
    );
    board(
        "pad = \"PF12\"",
        "pad = \"PH4\"",
        "switch SW1",
        "no pin in this package",
    );
    board(
        "channel = 6",
        "channel = 7",
        "potentiometer RV1",
        "not channel 7 of ADC_1",
    );
    board(
        "high_mv = 3300",
        "high_mv = 0",
        "potentiometer RV1",
        "empty voltage range",
    );
    board(
        "pull_ohms = 10000",
        "pull_ohms = 1000000",
        "switch SW1",
        "cannot represent a pull of 1000000 Ohm",
    );
    board(
        "clock = \"XOSC\"",
        "clock = \"YOSC\"",
        "crystal Y1",
        "unknown clock source `YOSC`",
    );
    board(
        "tx = \"PB0\"",
        "tx = \"PA0\"",
        "link CAN0",
        "pad `PA0` has no output of CAN_0",
    );
    board(
        "rx = \"PB1\"",
        "rx = \"PA0\"",
        "link CAN0",
        "pad `PA0` has no input to CAN_0",
    );
    board(
        "connector = \"P111\"",
        "connector = \"P7\"",
        "link CAN0",
        "unknown connector `P7`",
    );
    board(
        "CS = \"PC4\"",
        "CS = \"PB0\"",
        "part SBC",
        "pad `PB0` has no function of DSPI_0",
    );
    board(
        "module = \"DSPI_0\"",
        "module = \"DSPI_9\"",
        "part SBC",
        "unknown peripheral `DSPI_9`",
    );
}
