//! The files in `scenarios/`: they are valid, and an ideal firmware satisfies them.
//!
//! No device model runs here. Each script plays what the C sources of the example say, so these
//! tests show that the assertions fit together, not that the simulator passes them.
mod common;

use common::{FIRMWARE, Fake, at};
use sim_kernel::SimTime;
use sim_mcu::control::{CanFrame, SimControl};
use sim_mcu::fake::FakeSim;
use sim_nets::Drive;
use sim_scenario::{Plan, Report, Scenario, Verdict, run};
use sim_trace::{hex, sha256};
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(name: &str) -> String {
    std::fs::read_to_string(root().join("scenarios").join(name)).unwrap()
}

fn plan(text: &str) -> Plan {
    let scenario = Scenario::parse(text).unwrap_or_else(|e| panic!("{e}"));
    scenario.plan().unwrap_or_else(|errors| {
        let lines: Vec<_> = errors.iter().map(ToString::to_string).collect();
        panic!("{}", lines.join("\n"))
    })
}

/// Reference: Req: SCN-006, ACC-012, plans/20261230_215228_e200-sim-parallel-build.md
#[test]
fn every_example_is_valid_and_names_the_tracked_firmware() {
    let folder = std::env::var_os("E200_FIRMWARE").map(PathBuf::from);
    let mut count = 0;
    for entry in std::fs::read_dir(root().join("scenarios")).unwrap() {
        let path = entry.unwrap().path();
        let text = std::fs::read_to_string(&path).unwrap();
        let plan = plan(&text);
        assert!(!plan.assertions.is_empty() && plan.config.strict);
        count += 1;
        for (_, file, _) in &plan.firmware {
            let Some(wanted) = &file.sha256 else { continue };
            let local = folder
                .as_ref()
                .map(|f| f.join(file.path.strip_prefix("firmware/").unwrap()));
            match local.and_then(|p| std::fs::read(p).ok()) {
                Some(bytes) => assert_eq!(hex(&sha256(&bytes)), *wanted, "{}", file.path),
                None => println!("not run: hash of {} (set E200_FIRMWARE)", file.path),
            }
        }
    }
    assert!(count >= 4, "only {count} scenario files were found");
}

#[test]
fn the_example_in_the_documentation_is_valid() {
    let doc = std::fs::read_to_string(root().join("docs/scenarios.html")).unwrap();
    let start = "<code class=\"language-yaml\">";
    let block = doc.split(start).nth(1).unwrap();
    let text = block
        .split("</code>")
        .next()
        .unwrap()
        .replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&");
    assert_eq!(plan(&text).assertions.len(), 2);
}

/// Runs an example against a script. The hash is removed, since no real firmware runs.
fn ideal(
    name: &str,
    endpoints: &'static [&'static str],
    script: impl FnMut(&mut FakeSim),
) -> Report {
    let text: String = read(name)
        .lines()
        .filter(|l| !l.trim_start().starts_with("sha256:"))
        .map(|l| format!("{l}\n"))
        .collect();
    let mut files = |_: &str| Ok(FIRMWARE.to_vec());
    run(name, &text, &mut files, &mut Fake { endpoints, script })
}

#[track_caller]
fn passes(r: &Report) {
    for a in &r.assertions {
        assert_eq!(
            a.verdict,
            Verdict::Pass,
            "{}: {} but {}",
            a.id,
            a.expected,
            a.observed
        );
    }
    assert_eq!(r.verdict, Verdict::Pass, "{}", r.completion.reason);
}

fn set(sim: &mut FakeSim, us: u64, pin: &str, high: bool) {
    sim.script_output(SimTime(us * 1_000_000), pin, Drive::strong(high))
        .unwrap();
}

/// Queues a frame in the order of time, as the example firmware would send it.
fn send(sim: &mut FakeSim, us: u64, id: u32, data: &[u8]) {
    let frame = CanFrame {
        time: SimTime(us * 1_000_000),
        id,
        extended: false,
        remote: false,
        fd: false,
        brs: false,
        esi: false,
        data: data.to_vec(),
        source: "dut.CAN_0".into(),
    };
    sim.can_send("dut.CAN0", frame).unwrap();
}

#[test]
fn blink5_with_ideal_firmware() {
    const PINS: &[&str] = &[
        "dut.PA4",
        "dut.PA5",
        "dut.PA6",
        "dut.PA7",
        "dut.PA8",
        "dut.PB6",
        "dut.LED_RED",
        "dut.LED_BLUE",
        "dut.RV1",
    ];
    // Tasks start at 2 ms.
    let r = ideal("blink5.yaml", PINS, |s| {
        for (pin, half) in PINS
            .iter()
            .zip([15_625u64, 31_250, 62_500, 125_000, 250_000])
        {
            for i in 0..=2_300_000 / half {
                set(s, 2_000 + i * half, pin, i % 2 == 1);
            }
        }
        set(s, 1_000, "dut.PB6", false);
        for second in 0..3 {
            for (ms, off) in [(0, false), (70, true), (250, false), (320, true)] {
                set(
                    s,
                    2_000 + second * 1_000_000 + ms * 1000,
                    "dut.LED_RED",
                    off,
                );
            }
        }
        for i in 0..230 {
            set(s, 2_000 + i * 10_000, "dut.LED_BLUE", false);
            set(s, 7_000 + i * 10_000, "dut.LED_BLUE", true);
        }
    });
    passes(&r);
}

#[test]
fn turn_signal_with_ideal_firmware() {
    const PINS: &[&str] = &[
        "dut.LED_RED",
        "dut.LED_GREEN",
        "dut.LED_BLUE",
        "dut.SW1",
        "dut.SW2",
        "dut.RV1",
    ];
    let (red, green, blue) = (PINS[0], PINS[1], PINS[2]);
    let r = ideal("turn-signal.yaml", PINS, |s| {
        for pin in [red, green, blue] {
            set(s, 1_000, pin, true);
        }
        // app_task runs at 2 ms, 12 ms, 22 ms and so on, and reacts 12 or 22 ms after a button.
        set(s, 2_000, green, false);
        let flash = |s: &mut FakeSim, start: u64, length: u64, count: u64, pins: &[&str]| {
            for i in 0..count {
                for (k, pin) in pins.iter().enumerate() {
                    set(s, (start + i * length) * 1000 + k as u64, pin, false);
                    set(
                        s,
                        (start + i * length + length / 2) * 1000 + k as u64,
                        pin,
                        true,
                    );
                }
            }
        };
        flash(s, 512, 1000, 3, &[red]);
        set(s, 512_000, green, true);
        set(s, 512_000 + 2_990_000, green, false);
        flash(s, 5_012, 1000, 3, &[blue]);
        set(s, 5_012_000, green, true);
        set(s, 7_712_000, green, false);
        flash(s, 9_512, 500, 5, &[red, blue]);
        set(s, 9_512_000, green, true);
        for i in 0..120 {
            let us = 2_500 + i * 100_000;
            let idle = us < 500_000;
            send(s, us, 0x140, &[if idle { 0x08 } else { 0 }, 0, 0]);
            let hazard = us > 9_512_000;
            let status = if hazard {
                [3, 0, 1, 0xF4, 9]
            } else {
                [0, 0, 3, 0xE8, 0]
            };
            send(s, us + 200, 0x141, &status);
        }
    });
    passes(&r);
}

#[test]
fn buttons_pot_can_with_ideal_firmware() {
    const PINS: &[&str] = &[
        "dut.LED_RED",
        "dut.LED_GREEN",
        "dut.LED_BLUE",
        "dut.SW1",
        "dut.SW2",
        "dut.RV1",
    ];
    let (red, green, blue) = (PINS[0], PINS[1], PINS[2]);
    let r = ideal("buttons-pot-can.yaml", PINS, |s| {
        for pin in [red, green, blue] {
            set(s, 1_000, pin, true);
        }
        let mut was = 0u8;
        // 1569 * 255 / 40 MHz is 10 002.375 us.
        for i in 0..140u64 {
            let us = 2_000 + i * 10_002_375 / 1000;
            // Two samples in a row: the button changed at least one loop ago.
            let seen = us.saturating_sub(10_002);
            let within = |from: u64, to: u64| seen >= from * 1000 && seen < to * 1000;
            let mut bits = u8::from(within(300, 400) || within(600, 700));
            bits |= u8::from(within(800, 900)) << 1;
            bits |= u8::from(within(300, 600)) << 2 | u8::from(seen >= 800_000) << 3;
            let raw: u16 = match us {
                0..1_000_000 => 2048,
                1_000_000..1_200_000 => 4095,
                _ => 0,
            };
            let duty = (raw >> 4) as u8;
            if (was ^ bits) & 4 != 0 {
                set(s, us + 5, blue, bits & 4 == 0);
            }
            if (was ^ bits) & 8 != 0 {
                set(s, us + 5, red, bits & 8 == 0);
            }
            was = bits;
            set(s, us, green, duty == 0);
            if duty < 255 && duty > 0 {
                set(s, us + u64::from(duty) * 1569 / 40, green, true);
            }
            send(
                s,
                us + 150,
                0x120,
                &[bits, (raw >> 8) as u8, raw as u8, duty],
            );
        }
    });
    passes(&r);
}

#[test]
fn pwm_fault_with_ideal_firmware() {
    let script = |s: &mut FakeSim| {
        for ms in 1..50 {
            set(s, ms * 1000, "net:pwm", true);
            set(s, ms * 1000 + 400, "net:pwm", false);
        }
        set(s, 50_000, "net:pwm", true);
        set(s, 50_002, "net:pwm", false);
    };
    const PINS: &[&str] = &["dut.J1-1", "dut.J6-17", "net:pwm", "net:fault"];
    passes(&ideal("pwm-fault-shutdown.yaml", PINS, script));
    let r = ideal("pwm-fault-shutdown.yaml", PINS, |s| {
        script(s);
        s.script_output(at("60ms"), "net:pwm", Drive::strong(true))
            .unwrap();
    });
    let id = |v: Verdict| -> Vec<_> {
        let of = r.assertions.iter().filter(|a| a.verdict == v);
        of.map(|a| a.id.as_str()).collect()
    };
    assert_eq!(id(Verdict::Fail), ["shutdown", "no-restart"]);
}
