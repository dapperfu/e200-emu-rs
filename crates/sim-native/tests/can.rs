//! The CAN bridge with a scripted port, and with a `vcan` interface when one exists.
//!
//! Reference: Req: SAFE-006, SAFE-007, COMM-004, COMM-005, ENV-005, plans/20261230_215228_e200-sim-parallel-build.md

use sim_kernel::SimTime;
use sim_mcu::control::*;
use sim_mcu::fake::FakeSim;
use sim_native::Adapter;
use sim_native::can::*;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::io;
use std::rc::Rc;

fn fake(queued_events: usize) -> FakeSim {
    let mut config = FakeSim::config(false);
    config.limits.queued_events = queued_events;
    let mut s = FakeSim::new(config, &[]);
    s.load("dut", &Image::default(), BootMode::Entry).unwrap();
    s
}

fn frame(id: u32, time: u64, source: &str) -> CanFrame {
    CanFrame {
        time: SimTime(time),
        id,
        extended: false,
        remote: false,
        fd: false,
        brs: false,
        esi: false,
        data: vec![id as u8, 0xFF],
        source: source.into(),
    }
}

#[derive(Default)]
struct Wire {
    /// Frames from the host that were not read yet.
    waiting: VecDeque<CanFrame>,
    sent: Vec<CanFrame>,
    broken: bool,
}

#[derive(Clone, Default)]
struct Port(Rc<RefCell<Wire>>);

impl CanPort for Port {
    fn receive(&mut self) -> io::Result<Option<CanFrame>> {
        Ok(self.0.borrow_mut().waiting.pop_front())
    }
    fn send(&mut self, frame: &CanFrame) -> io::Result<()> {
        let mut p = self.0.borrow_mut();
        if p.broken {
            return Err(io::Error::other("bus off"));
        }
        p.sent.push(frame.clone());
        Ok(())
    }
}

#[derive(Clone, Default)]
struct Log(Rc<RefCell<Vec<u8>>>);

impl io::Write for Log {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().extend(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn all(sim: &FakeSim) -> Vec<CanFrame> {
    sim.can_frames("dut.CAN0", 0, usize::MAX).unwrap().frames
}

/// Verifies NET-006, NET-007, SNAP-008, SNAP-009.
#[test]
fn live_frames_get_virtual_time_and_a_recording_repeats_them() {
    let (port, log) = (Port::default(), Log::default());
    let mut live = fake(100);
    let mut bridge = CanBridge::new(port.clone(), "dut.CAN0", Some(Box::new(log.clone())));
    // Host frames arrive between slices of different lengths.
    for (i, until) in [5000u64, 5001, 90_000].into_iter().enumerate() {
        port.0
            .borrow_mut()
            .waiting
            .push_back(frame(i as u32, 0, ""));
        bridge.pump(&mut live);
        live.run_until(SimTime(until)).unwrap();
    }
    let seen = all(&live);
    let times: Vec<_> = seen.iter().map(|f| f.time.0).collect();
    // Admitted at 0, 5000 and 5001 ps, each 1000 ps later.
    assert_eq!(times, [1000, 6000, 6001]);
    assert_eq!(bridge.stats().admitted, 3);
    // Frames from the host do not go back to it.
    assert!(port.0.borrow().sent.is_empty());
    bridge.finish().unwrap();

    let recording = log.0.borrow().clone();
    let mut again = fake(100);
    assert_eq!(replay(&mut again, &recording[..]).unwrap(), 3);
    again.run_until(SimTime(90_000)).unwrap();
    assert_eq!(all(&again), seen);
}

/// Verifies NET-008.
#[test]
fn simulated_frames_go_out_once() {
    let port = Port::default();
    let mut sim = fake(100);
    sim.can_send("dut.CAN0", frame(1, 0, "dut.CAN0")).unwrap();
    let mut bridge = CanBridge::new(port.clone(), "dut.CAN0", None);
    // What was there before the bridge stays inside.
    bridge.pump(&mut sim);
    let start = sim.snapshot().unwrap();
    sim.can_send("dut.CAN0", frame(2, 0, "dut.CAN0")).unwrap();
    bridge.pump(&mut sim);
    bridge.pump(&mut sim);
    let ids = |p: &Port| p.0.borrow().sent.iter().map(|f| f.id).collect::<Vec<_>>();
    assert_eq!(ids(&port), [2]);
    // After a restore, old frames are not sent again and new ones are.
    sim.run_until(SimTime(500)).unwrap();
    bridge.pump(&mut sim);
    sim.restore(&start).unwrap();
    bridge.pump(&mut sim);
    sim.can_send("dut.CAN0", frame(3, 0, "dut.CAN0")).unwrap();
    bridge.pump(&mut sim);
    assert_eq!(ids(&port), [2, 3]);
    port.0.borrow_mut().broken = true;
    sim.can_send("dut.CAN0", frame(4, 0, "dut.CAN0")).unwrap();
    bridge.pump(&mut sim);
    let s = bridge.stats();
    assert_eq!((s.sent, s.dropped_out), (2, 1));
    assert_eq!(s.last_error.as_deref(), Some("bus off"));
}

/// Verifies NET-008.
#[test]
fn frames_the_simulation_refuses_are_counted_and_not_recorded() {
    let (port, log) = (Port::default(), Log::default());
    let mut sim = fake(2);
    for i in 0..5 {
        port.0.borrow_mut().waiting.push_back(frame(i, 0, ""));
    }
    let mut bridge = CanBridge::new(port, "dut.CAN0", Some(Box::new(log.clone())));
    bridge.pump(&mut sim);
    let s = bridge.stats();
    assert_eq!((s.admitted, s.dropped_in), (2, 3));
    assert_eq!(log.0.borrow().iter().filter(|b| **b == b'\n').count(), 2);
}

#[test]
fn a_bad_recording_schedules_nothing() {
    let line = |t: u64, net: &str, id: u32| {
        format!(
            r#"{{"network":"{net}","frame":{{"time":"{t}","id":{id},"data":"00","source":"external"}}}}"#
        )
    };
    for bad in [
        format!("{}\n{}", line(5, "dut.CAN0", 1), line(4, "dut.CAN0", 1)),
        format!("{}\n{}", line(5, "dut.CAN0", 1), line(6, "no", 1)),
        format!("{}\n{}", line(5, "dut.CAN0", 1), line(6, "dut.CAN0", 0x800)),
        format!("{}\nx", line(5, "dut.CAN0", 1)),
        [
            line(5, "dut.CAN0", 1),
            line(6, "dut.CAN0", 1),
            line(7, "dut.CAN0", 1),
        ]
        .join("\n"),
    ] {
        let mut sim = fake(2);
        assert!(replay(&mut sim, bad.as_bytes()).is_err(), "{bad}");
        assert_eq!(sim.pending_events(), 0);
    }
}

/// Exchanges a few frames with a second socket on an existing `vcan` interface.
#[cfg(target_os = "linux")]
/// Verifies NET-004, NET-005.
#[test]
fn a_vcan_interface_carries_frames_both_ways() {
    let found = std::fs::read_dir("/sys/class/net").ok().and_then(|d| {
        let mut names: Vec<_> = d
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| n.starts_with("vcan"))
            .collect();
        names.sort();
        names.pop()
    });
    let Some(name) = found else {
        println!("not run: no vcan interface exists");
        return;
    };
    let open = || SocketCan::open(&name, HostCan::VirtualOnly);
    let (Ok(port), Ok(mut peer)) = (open(), open()) else {
        println!("not run: {name} cannot be opened");
        return;
    };
    // Other programs may use the interface, so only these identifiers count.
    let (to_sim, to_host) = (0x1E20_0A01, 0x1E20_0A02);
    let extended = |id, source| CanFrame {
        extended: true,
        ..frame(id, 0, source)
    };
    let mut sim = fake(1000);
    let mut bridge = CanBridge::new(port, "dut.CAN0", None);
    bridge.pump(&mut sim);
    peer.send(&extended(to_sim, "")).unwrap();
    sim.can_send("dut.CAN0", extended(to_host, "dut.CAN0"))
        .unwrap();
    let mut received = None;
    for _ in 0..200 {
        bridge.pump(&mut sim);
        let next = sim.now().after(10_000).unwrap();
        sim.run_until(next).unwrap();
        while let Ok(Some(f)) = peer.receive() {
            if f.id == to_host {
                received = Some(f);
            }
        }
        if received.is_some() && all(&sim).iter().any(|f| f.id == to_sim) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(received, Some(extended(to_host, "")));
    let inside: Vec<_> = all(&sim).into_iter().filter(|f| f.id == to_sim).collect();
    assert_eq!(inside.len(), 1);
    assert_eq!(inside[0].data, [0x01, 0xFF]);
    println!("ran on {name}");
}
