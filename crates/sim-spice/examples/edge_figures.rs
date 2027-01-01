//! Writes the waveform images of `docs/spice.html` and prints the values of its table.
//!
//! Usage, in the root: cargo run --manifest-path crates/sim-spice/Cargo.toml --example edge_figures
//! Reference: Req: BOARD-016, plans/20261231_200943_spice-writeup.md
#![forbid(unsafe_code)]

use sim_spice::{EDGE_NETLIST, Edge, Waves};
use std::fmt::Write;

const FOLDER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/spice");
/// Seconds at which the pads start to change in the netlist.
const FALL: f64 = 20e-9;
const RISE: f64 = 320e-9;
/// What an image shows before and after that moment, in nanoseconds.
const SPAN: (f64, f64) = (-20.0, 160.0);

// The colors of docs/style.css.
const INK: &str = "#16263a";
const MUTED: &str = "#4d5f74";
const RULE: &str = "#d3deea";
const BLUE: &str = "#1f63b0";
const ORANGE: &str = "#d2691e";

const WIDTH: f64 = 640.0;
const LEFT: f64 = 56.0;
const RIGHT: f64 = 620.0;

struct Line<'a> {
    values: &'a [f64],
    color: &'a str,
    label: &'a str,
    /// Where the label stands: nanoseconds, and the unit of the panel.
    at: (f64, f64),
}

struct Panel<'a> {
    title: &'a str,
    top: f64,
    height: f64,
    low: f64,
    high: f64,
    step: f64,
    lines: Vec<Line<'a>>,
}

fn x(nanoseconds: f64) -> f64 {
    LEFT + (nanoseconds - SPAN.0) / (SPAN.1 - SPAN.0) * (RIGHT - LEFT)
}

fn panel(out: &mut String, p: &Panel, times: &[f64], start: f64) {
    let y = |v: f64| p.top + (p.high - v) / (p.high - p.low) * p.height;
    let bottom = p.top + p.height;
    let _ = writeln!(
        out,
        "<text x=\"{LEFT}\" y=\"{:.0}\" font-weight=\"600\" fill=\"{INK}\">{}</text>",
        p.top - 14.0,
        p.title
    );
    let mut tick = p.low;
    while tick <= p.high + 1e-9 {
        let (at, color) = (y(tick), if tick == 0.0 { MUTED } else { RULE });
        let _ = writeln!(
            out,
            "<path d=\"M{LEFT} {at:.1}H{RIGHT}\" stroke=\"{color}\"/>\
             <text x=\"{}\" y=\"{:.1}\" text-anchor=\"end\" fill=\"{MUTED}\">{tick}</text>",
            LEFT - 8.0,
            at + 5.0
        );
        tick += p.step;
    }
    let _ = writeln!(
        out,
        "<path d=\"M{:.1} {}V{bottom}\" stroke=\"{MUTED}\" stroke-dasharray=\"6 4\"/>",
        x(0.0),
        p.top
    );
    for l in &p.lines {
        let mut path = String::new();
        for (t, v) in times.iter().zip(l.values) {
            let ns = (t - start) * 1e9;
            if (SPAN.0..=SPAN.1).contains(&ns) {
                let pen = if path.is_empty() { 'M' } else { 'L' };
                let _ = write!(path, "{pen}{:.1} {:.1}", x(ns), y(*v));
            }
        }
        let (at_x, at_y) = (x(l.at.0), y(l.at.1));
        let _ = writeln!(
            out,
            "<path d=\"{path}\" fill=\"none\" stroke=\"{}\" stroke-width=\"2\" \
             stroke-linejoin=\"round\" stroke-linecap=\"round\"/>\n\
             <path d=\"M{:.1} {:.1}h14\" stroke=\"{}\" stroke-width=\"3\"/>\
             <text x=\"{:.1}\" y=\"{:.1}\" fill=\"{INK}\" stroke=\"#ffffff\" stroke-width=\"5\" paint-order=\"stroke\">{}</text>",
            l.color,
            at_x,
            at_y - 5.0,
            l.color,
            at_x + 20.0,
            at_y,
            l.label
        );
    }
}

/// Where the four labels have room: cathode, pad, wire and junction.
type Places = [(f64, f64); 4];

fn figure(
    name: &str,
    title: &str,
    pad: &str,
    edge: &Edge,
    start: f64,
    places: Places,
) -> std::io::Result<()> {
    let milli = |v: &[f64]| v.iter().map(|a| a * 1e3).collect::<Vec<_>>();
    let (wire, junction) = (milli(&edge.wire), milli(&edge.junction));
    let panels = [
        Panel {
            title: "Voltage, V",
            top: 42.0,
            height: 150.0,
            low: 0.0,
            high: 4.0,
            step: 1.0,
            lines: vec![
                Line {
                    values: &edge.cathode,
                    color: ORANGE,
                    label: "LED cathode",
                    at: places[0],
                },
                Line {
                    values: &edge.pad,
                    color: BLUE,
                    label: pad,
                    at: places[1],
                },
            ],
        },
        Panel {
            title: "Current, mA",
            top: 244.0,
            height: 180.0,
            low: -2.0,
            high: 6.0,
            step: 2.0,
            lines: vec![
                Line {
                    values: &wire,
                    color: BLUE,
                    label: "In the wire, with the charge of the LED",
                    at: places[2],
                },
                Line {
                    values: &junction,
                    color: ORANGE,
                    label: "Through the junction, which gives the light",
                    at: places[3],
                },
            ],
        },
    ];
    let mut out = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {WIDTH} 480\" role=\"img\" \
         font-family=\"Segoe UI, system-ui, Helvetica Neue, Arial, sans-serif\" font-size=\"14\">\n\
         <title>{title}</title>\n<rect width=\"100%\" height=\"100%\" fill=\"#ffffff\"/>\n"
    );
    for p in &panels {
        panel(&mut out, p, &edge.times, start);
    }
    for ns in (0..=8).map(|i| f64::from(i) * 20.0) {
        let _ = writeln!(
            out,
            "<text x=\"{:.1}\" y=\"446\" text-anchor=\"middle\" fill=\"{MUTED}\">{ns}</text>",
            x(ns)
        );
    }
    let _ = writeln!(
        out,
        "<text x=\"{:.1}\" y=\"468\" text-anchor=\"middle\" fill=\"{MUTED}\">\
         Time after the pad starts to change, ns</text>\n</svg>",
        x(70.0)
    );
    std::fs::write(format!("{FOLDER}/{name}.svg"), out)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let waves = Waves::solve(EDGE_NETLIST)?;
    println!("ns after the start of the edge    10 %   50 %   90 %   99 %   peak of the wire");
    for (led, pad) in [("LED_RED", "PC11"), ("LED_GREEN", "PC12")] {
        let edge = Edge::of(&waves, led, pad)?;
        let last = edge.times.partition_point(|t| *t < RISE) - 1;
        let settled = edge.junction[last];
        for (way, start, up) in [("on", FALL, true), ("off", RISE, false)] {
            print!("{led:<10} {way:<4} {:>6.3} mA      ", settled * 1e3);
            for part in [0.1, 0.5, 0.9, 0.99] {
                let share = if up { part } else { 1.0 - part };
                let at = edge.crosses(start, settled * share);
                print!("{:>6.1} ", at.map_or(f64::NAN, |t| (t - start) * 1e9));
            }
            let here = edge.times.iter().zip(&edge.wire);
            let here = here.filter(|(t, _)| **t >= start && **t < start + 250e-9);
            let here = here.map(|(_, a)| a * 1e3);
            let peak = if up {
                here.fold(f64::MIN, f64::max)
            } else {
                here.fold(f64::MAX, f64::min)
            };
            println!("{peak:>6.2} mA");
        }
        if led == "LED_RED" {
            let on = [(70.0, 1.8), (70.0, 0.55), (64.0, 3.3), (64.0, 2.5)];
            let off = [(70.0, 2.5), (70.0, 1.9), (40.0, 3.6), (40.0, 2.8)];
            figure(
                "red-on",
                "The red LED turns on",
                "Pad PC11",
                &edge,
                FALL,
                on,
            )?;
            figure(
                "red-off",
                "The red LED turns off",
                "Pad PC11",
                &edge,
                RISE,
                off,
            )?;
        } else {
            let on = [(70.0, 2.2), (2.0, 0.45), (54.0, 5.3), (4.0, -1.2)];
            figure(
                "green-on",
                "The green LED turns on",
                "Pad PC12",
                &edge,
                FALL,
                on,
            )?;
        }
    }
    Ok(())
}
