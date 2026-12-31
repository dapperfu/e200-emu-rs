/*
 * Purpose: Compare the speed of e200-sim and qemu-system-e200 on Hello_World_FreeRTOS.
 * Rationale: One client with one transport drives both, so the difference is the simulator.
 * Assumptions: The program never sleeps, so QEMU with -icount executes one instruction each
 * 2^shift ns.
 * Constraints: Standard library only, so that rustc alone builds it. Linux, because of /proc.
 * Reference: Req: RES-003, HW-003, plans/20261231_144608_qemu-benchmark.md
 */
use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

const USAGE: &str = "usage: qemu_bench run|step|light|gdb ROUNDS
Prints CSV. Environment: E200_SIM, QEMU, ELF, MAP_HASH (netlist hash of the QEMU board)";
const SECOND: u64 = 1_000_000_000;
const WARM_UP: u64 = SECOND / 10;
const GDB_STEPS: u32 = 20_000;
/// SIUL2_GPDO43, the output register of PC11, which drives the red LED. A LED is on at 0.
const GPDO_RED: &str = "fffc132b";
/// Colour, and time between two changes, from main.c.
const LEDS: [(&str, u64); 3] = [("red", 2 * SECOND), ("green", SECOND), ("blue", 4 * SECOND)];

fn setting(name: &str, default: &str) -> String {
    env::var(name).unwrap_or_else(|_| default.into())
}

/// The value of a member of a JSON text, without quotes. Enough for the flat replies used here.
fn member<'a>(json: &'a str, name: &str) -> Option<&'a str> {
    let at = json.find(&format!("\"{name}\":"))? + name.len() + 3;
    let value = json[at..].trim_start();
    match value.strip_prefix('"') {
        Some(text) => text.split('"').next(),
        None => value.split([',', '}', ']']).next(),
    }
}

fn count(json: &str, name: &str) -> u64 {
    member(json, name)
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(|| panic!("no {name} in {json}"))
}

#[derive(Clone, Copy, PartialEq)]
enum Engine {
    /// Whether loops that wait are skipped.
    E200 { skip: bool },
    /// Virtual time of one instruction is 2^shift ns.
    Qemu { shift: u32 },
}

impl Engine {
    fn name(self) -> String {
        match self {
            Engine::E200 { skip: true } => "e200-sim".into(),
            Engine::E200 { skip: false } => "e200-sim --no-idle-skip".into(),
            Engine::Qemu { shift } => format!("qemu shift={shift}"),
        }
    }
}

#[derive(Clone, Copy)]
enum Step {
    Instruction,
    Nanos(u64),
}

struct Process(Child);

impl Process {
    /// Processor time in seconds, with the 10 ms resolution of the kernel.
    fn cpu(&self) -> f64 {
        let stat = fs::read_to_string(format!("/proc/{}/stat", self.0.id())).unwrap();
        let after_name = &stat[stat.rfind(')').unwrap() + 2..];
        let ticks = |n: usize| {
            after_name
                .split(' ')
                .nth(n)
                .unwrap()
                .parse::<u64>()
                .unwrap()
        };
        (ticks(11) + ticks(12)) as f64 / 100.0
    }
    fn peak_mib(&self) -> u64 {
        let status = fs::read_to_string(format!("/proc/{}/status", self.0.id())).unwrap();
        let line = status.lines().find(|l| l.starts_with("VmHWM")).unwrap();
        line.split_whitespace()
            .nth(1)
            .unwrap()
            .parse::<u64>()
            .unwrap()
            / 1024
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start(engine: Engine, debugger: bool) -> (Process, TcpStream) {
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let address = format!("127.0.0.1:{port}");
    let elf = setting("ELF", "target/firmware/elf/Hello_World_FreeRTOS.elf");
    let mut command;
    match engine {
        Engine::E200 { skip } => {
            command = Command::new(setting("E200_SIM", "target/release/e200-sim"));
            if debugger {
                command.args([
                    "run",
                    "--pace",
                    "fast",
                    "--halt-on-reset",
                    "--gdb",
                    &address,
                ]);
            } else {
                command.args(["serve", "--tcp", &address]);
            }
            command.args(["--board", "DEVKIT-MPC5744P", &elf]);
            if !skip {
                command.arg("--no-idle-skip");
            }
        }
        Engine::Qemu { shift } => {
            command = Command::new(setting("QEMU", "/opt/e200-toolchain/bin/qemu-system-e200"));
            command.args(["-display", "none", "-monitor", "none", "-serial", "null"]);
            command.args([
                "-icount",
                &format!("shift={shift},sleep=off"),
                "-kernel",
                &elf,
            ]);
            if debugger {
                command.args([
                    "-M",
                    "devkit-mpc5744p",
                    "-S",
                    "-gdb",
                    &format!("tcp:{address}"),
                ]);
            } else {
                command.args([
                    "-M",
                    &format!("devkit-mpc5744p,sil=tcp:{address},sil-strict=on"),
                ]);
            }
        }
    }
    let quiet = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let process = Process(quiet.spawn().expect("the simulator does not start"));
    for _ in 0..5000 {
        if let Ok(stream) = TcpStream::connect(&address) {
            stream.set_nodelay(true).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(60)))
                .unwrap();
            return (process, stream);
        }
        sleep(Duration::from_millis(1));
    }
    panic!("{} does not listen", engine.name());
}

/// A session over the SIL protocol of the simulator.
struct Sil {
    engine: Engine,
    process: Process,
    out: TcpStream,
    lines: BufReader<TcpStream>,
    /// Seconds from the start of the process to the first answer.
    start_up: f64,
    sent: u64,
    /// Sequence number of the last SYNC of QEMU.
    sync: u64,
    now: u64,
    instructions: u64,
    /// Time, colour and whether the LED is on.
    edges: Vec<(u64, String, bool)>,
}

impl Sil {
    fn open(engine: Engine) -> Sil {
        let begin = Instant::now();
        let (process, out) = start(engine, false);
        let lines = BufReader::new(out.try_clone().unwrap());
        let mut sil = Sil {
            engine,
            process,
            out,
            lines,
            start_up: 0.0,
            sent: 0,
            sync: 0,
            now: 0,
            instructions: 0,
            edges: vec![],
        };
        match engine {
            Engine::E200 { .. } => {
                sil.ask("HELLO", r#"{"versions":[1]}"#);
            }
            Engine::Qemu { .. } => {
                let hash = setting("MAP_HASH", "");
                sil.send(&format!(
                    r#""type":"HELLO","version":2,"mode":"lockstep","map_hash":"{hash}""#
                ));
                sil.wait("SYNC");
            }
        }
        sil.start_up = begin.elapsed().as_secs_f64();
        sil
    }

    fn line(&mut self) -> String {
        let mut line = String::new();
        assert!(
            self.lines.read_line(&mut line).unwrap() > 0,
            "the simulator closed the connection"
        );
        line
    }

    /// One request to e200-sim.
    fn ask(&mut self, op: &str, params: &str) -> String {
        self.sent += 1;
        let text = format!(
            "{{\"v\":1,\"id\":\"{}\",\"op\":\"{op}\",\"params\":{params}}}\n",
            self.sent
        );
        self.out.write_all(text.as_bytes()).unwrap();
        let reply = self.line();
        assert!(reply.contains("\"ok\":true"), "{reply}");
        reply
    }

    /// One message to QEMU.
    fn send(&mut self, members: &str) {
        let text = format!("{{\"v\":2,\"seq\":{},{members}}}\n", self.sent);
        self.sent += 1;
        self.out.write_all(text.as_bytes()).unwrap();
    }

    /// Reads messages of QEMU up to one of this type, and keeps the edges of LEDs.
    fn wait(&mut self, kind: &str) -> String {
        loop {
            let line = self.line();
            let found = member(&line, "type").unwrap();
            assert!(found != "ERROR", "{line}");
            if found == "SYNC" {
                self.sync = count(&line, "seq");
                self.now = count(&line, "t");
            }
            if found == kind {
                return line;
            }
            if let Some(led) = member(&line, "id").and_then(|id| id.strip_prefix("led:D7-")) {
                let on = member(&line, "value") == Some("on");
                self.edges.push((count(&line, "t"), led.into(), on));
            }
        }
    }

    fn capture(&mut self) {
        if let Engine::E200 { .. } = self.engine {
            self.ask(
                "CAPTURE",
                r#"{"endpoints":["dut.LED_RED","dut.LED_GREEN","dut.LED_BLUE"]}"#,
            );
        }
    }

    fn fetch_edges(&mut self) {
        if let Engine::E200 { .. } = self.engine {
            let reply = self.ask("EDGE_BATCH", r#"{"cursor":"0"}"#);
            for edge in reply.split('{').filter(|e| e.contains("dut.LED_")) {
                let led = member(edge, "endpoint").unwrap()["dut.LED_".len()..].to_lowercase();
                let on = member(edge, "state") == Some("low");
                self.edges.push((count(edge, "time") / 1000, led, on));
            }
        }
    }

    fn advance(&mut self, step: Step) {
        match self.engine {
            Engine::E200 { .. } => {
                let (reply, reason) = match step {
                    Step::Instruction => (
                        self.ask("STEP", r#"{"device":"dut","core":0}"#),
                        "step_done",
                    ),
                    Step::Nanos(n) => {
                        let time = format!("{{\"for\":\"{}\"}}", n * 1000);
                        (self.ask("RUN_UNTIL", &time), "time_reached")
                    }
                };
                assert_eq!(member(&reply, "reason"), Some(reason), "{reply}");
                self.now = count(&reply, "time") / 1000;
                self.instructions = count(&reply, "retired");
            }
            Engine::Qemu { shift } => {
                let until = self.now
                    + match step {
                        Step::Instruction => 1 << shift,
                        Step::Nanos(n) => n,
                    };
                self.send(&format!(
                    r#""type":"CONTINUE","ref":{},"until":{until}"#,
                    self.sync
                ));
                self.wait("SYNC");
                self.instructions = self.now >> shift;
            }
        }
    }

    fn red_is_on(&mut self) -> bool {
        let reply = match self.engine {
            Engine::E200 { .. } => self.ask("OBSERVE", r#"{"endpoints":["dut.LED_RED"]}"#),
            Engine::Qemu { .. } => {
                self.send(r#""type":"SAMPLE","id":"led:D7-red""#);
                self.wait("SAMPLE_RESULT")
            }
        };
        member(&reply, "led") == Some("on")
    }
}

/// Panics unless each LED changed as main.c says. Returns the number of changes.
fn check_edges(sil: &Sil) -> usize {
    let mut total = 0;
    for (led, period) in LEDS {
        let mut times: Vec<(u64, bool)> = sil
            .edges
            .iter()
            .filter(|e| e.1 == led)
            .map(|e| (e.0, e.2))
            .collect();
        // The pin goes high when it becomes an output, before the task runs.
        times.drain(..times.iter().position(|e| e.1).expect("a LED stayed dark"));
        let expected = (sil.now - times[0].0) / period + 1;
        assert_eq!(times.len() as u64, expected, "{led}: {times:?}");
        for (n, pair) in times.windows(2).enumerate() {
            let error = (pair[1].0 - pair[0].0).abs_diff(period);
            assert!(
                error < 100_000 && pair[1].1 == (n % 2 == 1),
                "{led}: {times:?}"
            );
        }
        total += times.len();
    }
    total
}

/// A session over the GDB remote protocol.
struct Gdb {
    _process: Process,
    out: TcpStream,
    bytes: BufReader<TcpStream>,
}

impl Gdb {
    fn open(engine: Engine) -> Gdb {
        let (process, out) = start(engine, true);
        let bytes = BufReader::new(out.try_clone().unwrap());
        let mut gdb = Gdb {
            _process: process,
            out,
            bytes,
        };
        gdb.ask("?");
        if let Engine::Qemu { .. } = engine {
            // Otherwise QEMU holds interrupts and timers back while it steps.
            assert_eq!(gdb.ask("Qqemu.sstep:1"), "OK");
        }
        gdb
    }

    /// The plus acknowledges the reply before. QEMU cannot turn acknowledgment off.
    fn ask(&mut self, body: &str) -> String {
        let sum = body.bytes().fold(0u8, |s, b| s.wrapping_add(b));
        self.out
            .write_all(format!("+${body}#{sum:02x}").as_bytes())
            .unwrap();
        let mut reply = vec![];
        self.bytes.read_until(b'$', &mut reply).unwrap();
        reply.clear();
        self.bytes.read_until(b'#', &mut reply).unwrap();
        assert_eq!(
            reply.pop(),
            Some(b'#'),
            "the simulator closed the connection"
        );
        self.bytes.read_exact(&mut [0; 2]).unwrap();
        String::from_utf8(reply).unwrap()
    }

    fn step(&mut self) {
        let reply = self.ask("s");
        assert!(
            reply.starts_with("T05") || reply.starts_with("S05"),
            "{reply}"
        );
    }

    fn read_red_pin(&mut self) {
        let level = self.ask(&format!("m{GPDO_RED},1"));
        assert!(level == "00" || level == "01", "GPDO43: {level}");
    }
}

const SKIP: Engine = Engine::E200 { skip: true };
const EVERY: Engine = Engine::E200 { skip: false };
const Q3: Engine = Engine::Qemu { shift: 3 };
const Q4: Engine = Engine::Qemu { shift: 4 };

fn full_speed() {
    for (engine, seconds) in [(SKIP, 10), (Q3, 10), (Q4, 10), (EVERY, 1)] {
        let mut sil = Sil::open(engine);
        sil.capture();
        let cpu = sil.process.cpu();
        let begin = Instant::now();
        sil.advance(Step::Nanos(seconds * SECOND));
        let wall = begin.elapsed().as_secs_f64();
        let cpu = sil.process.cpu() - cpu;
        sil.fetch_edges();
        println!(
            "run,{},{seconds},{},{wall:.6},{cpu:.2},{:.6},{},{}",
            engine.name(),
            sil.instructions,
            sil.start_up,
            sil.process.peak_mib(),
            check_edges(&sil)
        );
    }
}

fn stepping() {
    let sizes = [
        ("1 instruction", Step::Instruction, 20_000),
        ("1 us", Step::Nanos(1_000), 20_000),
        ("10 us", Step::Nanos(10_000), 10_000),
        ("100 us", Step::Nanos(100_000), 5_000),
        ("1 ms", Step::Nanos(1_000_000), 1_000),
        ("10 ms", Step::Nanos(10_000_000), 100),
    ];
    for (label, step, steps) in sizes {
        for engine in [SKIP, Q3, Q4] {
            for read in [true, false] {
                let mut sil = Sil::open(engine);
                sil.advance(Step::Nanos(WARM_UP));
                assert!(sil.red_is_on());
                let first = sil.instructions;
                let begin = Instant::now();
                for _ in 0..steps {
                    sil.advance(step);
                    assert!(!read || sil.red_is_on());
                }
                let wall = begin.elapsed().as_secs_f64();
                let done = sil.instructions - first;
                println!(
                    "step,{},{label},{read},{steps},{done},{wall:.6}",
                    engine.name()
                );
            }
        }
    }
}

fn to_the_light() {
    for (label, step) in [
        ("1 instruction", Step::Instruction),
        ("1 us", Step::Nanos(1_000)),
        ("100 us", Step::Nanos(100_000)),
    ] {
        for engine in [SKIP, Q3, Q4] {
            let mut sil = Sil::open(engine);
            let begin = Instant::now();
            let mut steps = 0;
            loop {
                sil.advance(step);
                steps += 1;
                if sil.red_is_on() {
                    break;
                }
            }
            let wall = begin.elapsed().as_secs_f64();
            println!(
                "light,{},{label},{steps},{},{},{wall:.6}",
                engine.name(),
                sil.instructions,
                sil.now
            );
        }
    }
}

fn debugger() {
    for engine in [SKIP, Q3, Q4] {
        for read in [true, false] {
            let mut gdb = Gdb::open(engine);
            let begin = Instant::now();
            for _ in 0..GDB_STEPS {
                gdb.step();
                if read {
                    gdb.read_red_pin();
                }
            }
            let wall = begin.elapsed().as_secs_f64();
            println!("gdb,{},{read},{GDB_STEPS},{wall:.6}", engine.name());
        }
    }
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let (header, test): (&str, fn()) = match args.first().map(String::as_str) {
        Some("run") => (
            "test,simulator,virtual_s,instructions,wall_s,cpu_s,start_s,peak_mib,led_changes",
            full_speed,
        ),
        Some("step") => (
            "test,simulator,step,led_read,steps,instructions,wall_s",
            stepping,
        ),
        Some("light") => (
            "test,simulator,step,steps,instructions,virtual_ns,wall_s",
            to_the_light,
        ),
        Some("gdb") => ("test,simulator,led_read,steps,wall_s", debugger),
        _ => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    };
    let rounds = args.get(1).map_or(Ok(1), |n| n.parse()).expect(USAGE);
    println!("{header}");
    (0..rounds).for_each(|_: u32| test());
}
