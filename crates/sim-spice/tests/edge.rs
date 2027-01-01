//! The netlist of an LED edge against the board netlist, the settled currents and ngspice.
use sim_spice::{Circuit, EDGE_NETLIST, Edge, PadState, Waves};
use std::io::Write;
use std::process::Command;

const LEDS: [(&str, &str); 2] = [("LED_RED", "PC11"), ("LED_GREEN", "PC12")];

fn board() -> Circuit {
    Circuit::devkit_mpc5744p(3.3).unwrap()
}

fn at(times: &[f64], values: &[f64], time: f64) -> f64 {
    let i = times
        .partition_point(|t| *t < time)
        .clamp(1, times.len() - 1);
    let share = (time - times[i - 1]) / (times[i] - times[i - 1]);
    values[i - 1] + share * (values[i] - values[i - 1])
}

/// The parts that both netlists have are equal.
/// Verifies BOARD-017.
#[test]
fn the_parts_are_those_of_the_board() {
    let text = board().netlist().text();
    for name in ["V3V3", "V_LED", "D_LED", "R68", "R69", "RPC11", "RPC12"] {
        let mut lines = EDGE_NETLIST
            .lines()
            .filter(|l| l.starts_with(name))
            .peekable();
        assert!(lines.peek().is_some(), "{name}");
        for l in lines {
            assert!(text.lines().any(|b| b == l), "{l}");
        }
    }
    for l in EDGE_NETLIST.lines().filter(|l| l.starts_with(".MODEL")) {
        let (same, _) = l.split_once(" CJO=").unwrap();
        assert!(text.contains(&format!("{same})")), "{l}");
    }
}

/// Before, between and after the edges the currents are the settled ones that `e200-spice` uses.
/// Verifies BOARD-016.
#[test]
fn an_edge_ends_at_the_settled_current() {
    let waves = Waves::solve(EDGE_NETLIST).unwrap();
    let pads = LEDS.map(|(_, pad)| {
        let (high, full) = (false, false);
        (pad.to_owned(), PadState::Driven { high, full })
    });
    let settled = board().currents(&pads).unwrap();
    for ((led, pad), on) in LEDS.into_iter().zip(settled) {
        let edge = Edge::of(&waves, led, pad).unwrap();
        for values in [&edge.wire, &edge.junction] {
            assert!(at(&edge.times, values, 15e-9).abs() < 1e-6);
            assert!((at(&edge.times, values, 300e-9) - on).abs() < 1e-5);
        }
        // `e200-spice` takes an LED as settled. Its light is, 0.15 us after each edge.
        let light = |time| at(&edge.times, &edge.junction, time);
        assert!((light(170e-9) - on).abs() < 0.02 * on);
        assert!(light(470e-9).abs() < 1e-3 * on);
        // The capacitance of a dark LED still gives its charge to the wire for a while.
        assert!(at(&edge.times, &edge.wire, 590e-9).abs() < 0.02 * on);
    }
}

/// Verifies BOARD-016.
#[test]
fn ngspice_gives_the_same_edge() {
    let waves = Waves::solve(EDGE_NETLIST).unwrap();
    let base = std::env::temp_dir().join(format!("e200-edge-{}", std::process::id()));
    let (deck, data) = (base.with_extension("cir"), base.with_extension("txt"));
    let print = "v(pc11) v_led_red#branch v(pc12) v_led_green#branch";
    let control = format!(
        ".control\nrun\nwrdata {} {print}\n.endc\n.END",
        data.display()
    );
    std::fs::write(&deck, EDGE_NETLIST.replace(".END", &control)).unwrap();
    let out = Command::new("ngspice").arg("-b").arg(&deck).output();
    let table = std::fs::read_to_string(&data);
    let _ = (std::fs::remove_file(&deck), std::fs::remove_file(&data));
    if out.is_err() {
        let _ = writeln!(std::io::stderr(), "\nNOT RUN: ngspice is not installed");
        return;
    }
    let rows: Vec<Vec<f64>> = (table.unwrap().lines())
        .map(|l| l.split_whitespace().map(|w| w.parse().unwrap()).collect())
        .collect();
    assert!(rows.len() > 1000);
    for (i, name) in print.split(' ').enumerate() {
        let ours = waves.values(name).unwrap();
        // Volts, or amperes.
        let limit = if name.starts_with("v(") { 20e-3 } else { 60e-6 };
        for r in &rows {
            let (time, theirs) = (r[2 * i], r[2 * i + 1]);
            let mine = at(&waves.times, &ours, time);
            assert!(
                (mine - theirs).abs() < limit,
                "{name} at {time}: {mine} {theirs}"
            );
        }
    }
}
