//! The netlist against Kirchhoff's laws, the RC formula and ngspice.
use sim_spice::{Circuit, Netlist, PadState};
use std::io::Write;
use std::process::Command;

fn pads(red: PadState, green: PadState, blue: PadState) -> Vec<(String, PadState)> {
    let names = ["PC11", "PC12", "PC13"].map(String::from);
    names.into_iter().zip([red, green, blue]).collect()
}
const ON: PadState = PadState::Driven {
    high: false,
    full: false,
};
const OFF: PadState = PadState::Driven {
    high: true,
    full: false,
};

/// Verifies BOARD-016.
#[test]
fn a_low_pad_lights_its_led_only() {
    let mut c = Circuit::devkit_mpc5744p(3.3).unwrap();
    assert_eq!(c.leds(), ["LED_RED", "LED_GREEN", "LED_BLUE"]);
    let amps = c.currents(&pads(ON, OFF, OFF)).unwrap();
    assert!((4e-3..6e-3).contains(&amps[0]), "{amps:?}");
    assert!(amps[1].abs() < 1e-8 && amps[2].abs() < 1e-8, "{amps:?}");
    // Red has the lower forward voltage, so more is left for its resistor.
    let all = c.currents(&pads(ON, ON, ON)).unwrap();
    assert!(all[0] > 2.0 * all[1] && all[1] > 1e-3, "{all:?}");
    // They share only the supply, which is ideal.
    assert!((all[0] - amps[0]).abs() < 1e-8);
}

/// The voltages around the loop add up to the supply, with the diode equation of the netlist.
/// Verifies BOARD-016.
#[test]
fn the_loop_of_the_red_led_closes() {
    let mut c = Circuit::devkit_mpc5744p(3.3).unwrap();
    for (full, ohms) in [(false, 68.0), (true, 27.0)] {
        let on = PadState::Driven { high: false, full };
        let i = c.currents(&pads(on, OFF, OFF)).unwrap()[0];
        // k T / q at 27 C.
        let junction = 2.0 * 0.025_865 * (i / 2.28e-17).ln();
        let sum = junction + i * (11.0 + 270.0 + ohms);
        assert!((sum - 3.3).abs() < 1e-3, "{sum} V at {i} A");
    }
}

/// The diodes pass the points of the data sheet: volt, ampere.
/// Reference: Cree CLV1A-FKB data sheet CLD-CT874.012, pages 2 and 5
/// Verifies BOARD-017.
#[test]
fn the_diodes_follow_the_printed_curve() {
    let curves = [
        ("LED_RED", [(1.82, 9e-3), (2.0, 20e-3), (2.6, 72e-3)]),
        ("LED_GREEN", [(2.9, 9e-3), (3.2, 20e-3), (4.0, 50e-3)]),
        ("LED_BLUE", [(2.9, 9e-3), (3.2, 20e-3), (4.0, 50e-3)]),
    ];
    let c = Circuit::devkit_mpc5744p(3.3).unwrap();
    let text = c.netlist().text();
    for (led, points) in curves {
        let start = format!(".MODEL {led} ");
        let model = text.lines().find(|l| l.starts_with(&start)).unwrap();
        for (volts, amps) in points {
            let deck = format!("diode\nI1 0 A DC {amps}\nD1 A 0 {led}\n{model}\n.OP\n.END\n");
            let got = Netlist::new(&deck).unwrap().operating_point().unwrap()["v(a)"];
            assert!((got - volts).abs() < 0.05, "{led} at {amps} A: {got} V");
        }
    }
}

/// A pull or a released pad leaves the LED dark.
/// Verifies BOARD-016.
#[test]
fn a_pull_carries_microamperes() {
    let mut c = Circuit::devkit_mpc5744p(3.3).unwrap();
    let down = PadState::Pulled { high: false };
    let amps = c.currents(&pads(down, PadState::Released, OFF)).unwrap();
    assert!((1e-6..80e-6).contains(&amps[0]), "{amps:?}");
    assert!(amps[1].abs() < 1e-8);
}

/// Verifies BOARD-016.
#[test]
fn the_wiper_follows_the_rc_formula() {
    let mut c = Circuit::devkit_mpc5744p(3.3).unwrap();
    for (from, to) in [(0.5, 0.25), (0.25, 0.9), (0.9, 0.1)] {
        c.turn(from).unwrap();
        let start = c.pin().unwrap();
        c.turn(to).unwrap();
        let end = c.pin().unwrap();
        assert!((end - 3.3 * to).abs() < 1e-4, "{end}");
        // The two parts in parallel, and 0.1 uF.
        let tau = 5000.0 * to * (1.0 - to) * 0.1e-6;
        for (t, volts) in c.settle(start, to).unwrap() {
            let formula = end + (start - end) * (-t / tau).exp();
            assert!((volts - formula).abs() < 2e-3, "{volts} {formula} at {t}");
        }
    }
    assert!(c.turn(1.1).is_err());
}

/// Verifies BOARD-016.
#[test]
fn the_ends_and_the_jumper() {
    for reference in [3.3, 5.0] {
        let mut c = Circuit::devkit_mpc5744p(reference).unwrap();
        let count = reference / 4096.0;
        c.turn(0.0).unwrap();
        assert!(c.pin().unwrap() < count);
        c.turn(1.0).unwrap();
        assert!(c.pin().unwrap() > reference - count);
    }
}

/// The shortest sample time is 250 ns. C57 fills the empty sampling capacitor in that time.
/// Reference: MPC5744P Data Sheet Rev. 6.1, Table 27
/// Verifies BOARD-016.
#[test]
fn a_sample_takes_less_than_half_a_count() {
    let c = Circuit::devkit_mpc5744p(3.3).unwrap();
    let pin = c.pin().unwrap();
    let start = [("WIPER", pin), ("PE12", pin), ("MUX", 0.0), ("SAMPLE", 0.0)];
    let wave = c.netlist().transient(&start, 1e-9, 250e-9, "SAMPLE");
    let (_, volts) = *wave.unwrap().last().unwrap();
    assert!((volts - pin).abs() < 0.5 * 3.3 / 4096.0, "{volts} of {pin}");
}

#[test]
fn a_wrong_name_is_an_error() {
    let mut c = Circuit::devkit_mpc5744p(3.3).unwrap().netlist().clone();
    assert!(c.set("R999", 1.0).is_err());
    assert!(c.transient(&[], 1e-6, 1e-5, "NOWHERE").is_err());
    assert!(Netlist::new("title\n.END\n").is_err());
}

/// Every value has its source in the comments: a tag of the list, or the word Estimate.
/// Verifies BOARD-017.
#[test]
fn every_block_names_its_source() {
    let text = Circuit::devkit_mpc5744p(3.3).unwrap().netlist().text();
    for block in text.split("\n\n").skip(1).filter(|b| b.starts_with('*')) {
        let named = ["[SCH]", "[DS", "[LED", "Estimate"]
            .iter()
            .any(|t| block.contains(t));
        assert!(named, "{block}");
    }
}

/// ngspice gives the same currents and voltages for the same netlist.
/// Verifies BOARD-016.
#[test]
fn ngspice_agrees() {
    let mut c = Circuit::devkit_mpc5744p(3.3).unwrap();
    c.turn(0.3).unwrap();
    c.currents(&pads(ON, ON, PadState::Pulled { high: false }))
        .unwrap();
    let ours = c.netlist().operating_point().unwrap();
    let path = std::env::temp_dir().join(format!("e200-spice-{}.cir", std::process::id()));
    let print = "print v_led_red#branch v_led_green#branch v_led_blue#branch v(pe12)";
    let control = format!(".control\nset numdgt=9\nop\n{print}\n.endc\n.END");
    std::fs::write(&path, c.netlist().text().replace(".END", &control)).unwrap();
    let out = Command::new("ngspice").arg("-b").arg(&path).output();
    let _ = std::fs::remove_file(&path);
    let Ok(out) = out else {
        let _ = writeln!(std::io::stderr(), "\nNOT RUN: ngspice is not installed");
        return;
    };
    let text = String::from_utf8_lossy(&out.stdout);
    for name in [
        "v_led_red#branch",
        "v_led_green#branch",
        "v_led_blue#branch",
        "v(pe12)",
    ] {
        let line = text
            .lines()
            .find_map(|l| l.trim().strip_prefix(name)?.trim().strip_prefix('='));
        let theirs: f64 = line.expect(&text).trim().parse().unwrap();
        let mine = ours[name];
        assert!(
            (theirs - mine).abs() < 1e-3 * mine.abs(),
            "{name}: {theirs} {mine}"
        );
    }
}
