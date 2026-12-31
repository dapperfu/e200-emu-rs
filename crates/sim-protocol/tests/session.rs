//! Framing, envelopes, ordering, slicing, limits and lost connections.
//!
//! Reference: Req: SIL-018, SIL-021, SIL-022, SIL-023, SIL-025, SIL-026, SIL-027, COMM-003, COMM-004, COMM-005, plans/20261230_215228_e200-sim-parallel-build.md

mod common;
use common::*;
use serde_json::{Value, json};
use sim_kernel::SimTime;
use sim_mcu::control::*;
use sim_nets::Drive;
use sim_protocol::{Fixed, Framer, Line, Options, QueueFull};

fn text(s: &str) -> Line {
    Line::Text(s.as_bytes().to_vec())
}

fn request(id: &str, op: &str, params: Value) -> Line {
    text(&json!({"v": 1, "id": id, "op": op, "params": params}).to_string())
}

#[test]
fn lines_are_framed() {
    let mut f = Framer::new(4);
    f.feed(b"ab\r\n\n  \ncd");
    assert_eq!(f.next_line(), Some(text("ab")));
    assert_eq!(f.next_line(), None);
    assert!(f.partial());
    f.feed(b"ef\nabcd\r\nabcde\nx\n");
    assert_eq!(f.next_line(), Some(text("cdef")));
    assert_eq!(f.next_line(), Some(text("abcd")));
    assert_eq!(f.next_line(), Some(Line::TooLong));
    assert_eq!(f.next_line(), Some(text("x")));
    assert!(!f.partial());
}

#[test]
fn framing_does_not_depend_on_how_bytes_arrive() {
    let input = b"one\r\ntoolongline\ntwo\n\nthree\nrest";
    let expect = [text("one"), Line::TooLong, text("two"), text("three")];
    for n in 1..=input.len() {
        let mut f = Framer::new(5);
        let mut out = vec![];
        for part in input.chunks(n) {
            f.feed(part);
            out.extend(std::iter::from_fn(|| f.next_line()));
        }
        assert_eq!(out, expect, "parts of {n} bytes");
        assert!(f.partial());
    }
}

#[test]
fn bad_envelopes_have_codes() {
    let mut c = Client::new();
    let before = c.sim.snapshot().unwrap();
    let long = "i".repeat(129);
    for (line, code, id) in [
        ("{", "malformed", Value::Null),
        ("nonsense", "malformed", Value::Null),
        (
            r#"{"v":1,"id":"a","op":"READY"} x"#,
            "malformed",
            Value::Null,
        ),
        ("[]", "invalid_request", Value::Null),
        (r#"[1,"a","READY",{}]"#, "invalid_request", Value::Null),
        // A HELLO of the older protocol of qemu-eabivle-sil.
        (
            r#"{"v":2,"type":"HELLO","seq":1}"#,
            "invalid_request",
            Value::Null,
        ),
        ("7", "invalid_request", Value::Null),
        (r#"{"id":"a","op":"READY"}"#, "invalid_request", json!("a")),
        (
            r#"{"v":1,"id":7,"op":"READY"}"#,
            "invalid_request",
            Value::Null,
        ),
        (
            r#"{"v":1,"id":"","op":"READY"}"#,
            "invalid_request",
            Value::Null,
        ),
        (
            r#"{"v":1,"id":"a","op":"READY","x":1}"#,
            "invalid_request",
            json!("a"),
        ),
        (
            r#"{"v":1,"v":1,"id":"a","op":"READY"}"#,
            "invalid_request",
            json!("a"),
        ),
        (
            r#"{"v":2,"id":"a","op":"READY"}"#,
            "unsupported_version",
            json!("a"),
        ),
        (
            r#"{"v":1,"id":"a","op":"ready"}"#,
            "unknown_operation",
            json!("a"),
        ),
        (
            r#"{"v":1,"id":"a","op":"READY","params":{"x":1}}"#,
            "invalid_params",
            json!("a"),
        ),
        (
            r#"{"v":1,"id":"a","op":"READY","params":[]}"#,
            "invalid_params",
            json!("a"),
        ),
        (
            r#"{"v":1,"id":"a","op":"RUN_UNTIL","params":{"for":"1","for":"2"}}"#,
            "invalid_params",
            json!("a"),
        ),
        (
            &format!(r#"{{"v":1,"id":"{long}","op":"READY"}}"#),
            "invalid_request",
            Value::Null,
        ),
    ] {
        let r = c.line(line);
        assert_eq!(r[0]["error"]["code"], code, "{line}: {r:?}");
        assert_eq!(r[0]["id"], id, "{line}");
    }
    assert!(before == c.sim.snapshot().unwrap());
    // Parameters may be left out when none are required.
    assert_eq!(c.line(r#"{"v":1,"id":"a","op":"READY"}"#)[0]["ok"], true);
    // The id comes back unchanged.
    let r = c.line(r#"{"v":1,"id":"é\"\u0000","op":"READY"}"#);
    assert_eq!(r[0]["id"], "é\"\0");
    c.session.push(Line::Text(vec![b'"', 0xFF, b'"'])).unwrap();
    let r = c.session.poll(&mut Fixed(&mut c.sim)).unwrap();
    assert_eq!(c.reply(&r)["error"]["code"], "malformed");
}

/// Verifies SEC-001.
#[test]
fn deep_nesting_is_refused() {
    let mut c = Client::new();
    let line = "[".repeat(100_000);
    assert_eq!(c.line(&line)[0]["error"]["code"], "malformed");
}

#[test]
fn hello_comes_first() {
    let mut c = Client::raw(fake(false), Options::default());
    c.fails("READY", json!({}), "hello_required");
    c.fails("PAUSE", json!({}), "hello_required");
    c.ok("HELLO", json!({"versions": [1]}));
    c.ok("READY", json!({}));
}

/// Verifies API-005.
#[test]
fn wide_integers_are_exact_strings() {
    let mut c = Client::new();
    for bad in [
        json!(5),
        json!(5.0),
        json!("05"),
        json!("+5"),
        json!("-5"),
        json!(" 5"),
        json!("5e3"),
        json!(""),
        json!("18446744073709551616"),
        json!(true),
    ] {
        c.fails("RUN_UNTIL", json!({"until": bad}), "invalid_params");
    }
    for t in [
        9007199254740993u64,
        9007199254740995,
        u64::MAX - 1,
        u64::MAX,
    ] {
        let mut c = Client::with(Options {
            slice_time: u64::MAX,
            ..Options::default()
        });
        let r = c.ok("RUN_UNTIL", json!({"until": t.to_string()}));
        assert_eq!(r["time"], t.to_string());
        assert_eq!(c.sim.now(), SimTime(t));
    }
}

#[test]
fn long_lines_and_replies_are_refused() {
    let mut c = Client::with(Options {
        max_line: 200,
        max_reply: 650,
        ..Options::default()
    });
    let pad = " ".repeat(200);
    let r = c.line(&format!("{pad}{{}}"));
    assert_eq!(
        (&r[0]["id"], &r[0]["error"]["code"]),
        (&Value::Null, &json!("too_large"))
    );
    let r = c.call("DESCRIBE", json!({}));
    assert_eq!(r["error"]["code"], "too_large");
    c.ok("OBSERVE", json!({"endpoints": ["dut.PA0"]}));
}

/// A session that ran nothing yet, with these requests queued.
fn queued(options: Options, lines: Vec<Line>) -> Client {
    let mut c = Client::with(options);
    for l in lines {
        c.session.push(l).unwrap();
    }
    c
}

fn drain(c: &mut Client) -> Vec<Value> {
    let mut out = vec![];
    while c.session.busy() {
        if let Some(r) = c.session.poll(&mut Fixed(&mut c.sim)) {
            out.push(c.reply(&r));
        }
    }
    out
}

#[test]
fn pipelined_requests_run_in_order() {
    let drive = |s: &str| json!({"source": "a", "endpoint": "dut.PA0", "drive": {"state": s}});
    let look = json!({"endpoints": ["dut.PA0"]});
    let mut c = queued(
        Options::default(),
        vec![
            request("1", "DRIVE", drive("high")),
            request("2", "OBSERVE", look.clone()),
            request("3", "RUN_UNTIL", json!({"for": "3000000000"})),
            request("4", "DRIVE", drive("low")),
            request("5", "OBSERVE", look),
        ],
    );
    let r = drain(&mut c);
    let ids: Vec<_> = r.iter().map(|r| r["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["1", "2", "3", "4", "5"]);
    assert_eq!(r[1]["result"]["observations"][0]["state"], "high");
    assert_eq!(r[4]["result"]["observations"][0]["state"], "low");
    assert_eq!(r[4]["result"]["time"], "3000000000");
}

#[test]
fn the_queue_is_bounded() {
    let mut c = queued(
        Options {
            max_queue: 2,
            ..Options::default()
        },
        vec![
            request("1", "READY", json!({})),
            request("2", "READY", json!({})),
        ],
    );
    assert!(!c.session.accepts_input());
    assert_eq!(
        c.session.push(request("3", "READY", json!({}))),
        Err(QueueFull)
    );
    assert_eq!(drain(&mut c).len(), 2);
    assert!(c.session.accepts_input());
}

#[test]
fn slices_do_not_change_results() {
    let run = |slice_time, slice_instructions| {
        let mut c = Client::with(Options {
            slice_time,
            slice_instructions,
            ..Options::default()
        });
        c.ok("CAPTURE", json!({"endpoints": ["dut.PA0"]}));
        for i in 0..50 {
            let at = SimTime(i * 777);
            c.sim
                .script_output(at, "dut.PA0", Drive::strong(i % 2 == 0))
                .unwrap();
        }
        let r = [
            c.ok("RUN_UNTIL", json!({"until": "20001"})),
            c.ok("STEP", json!({"device": "dut", "core": 0, "count": "30"})),
            c.ok("EDGE_BATCH", json!({"cursor": "0"})),
        ];
        (r, c.sim.snapshot().unwrap())
    };
    let whole = run(u64::MAX, u64::MAX);
    assert!(whole == run(1000, 1));
    assert!(whole == run(12_345, 7));
}

#[test]
fn pause_ends_a_run_and_overtakes_the_queue() {
    let forever = json!({"until": u64::MAX.to_string()});
    let mut c = queued(
        Options::default(),
        vec![
            request("run", "RUN_UNTIL", forever),
            request("next", "READY", json!({})),
        ],
    );
    for _ in 0..4 {
        assert_eq!(c.session.poll(&mut Fixed(&mut c.sim)), None);
    }
    assert!(c.session.running());
    // A PAUSE with bad parameters does not pause.
    c.session
        .push(request("bad", "PAUSE", json!({"x": 1})))
        .unwrap();
    assert_eq!(c.session.poll(&mut Fixed(&mut c.sim)), None);
    c.session
        .push(request("pause", "PAUSE", json!({})))
        .unwrap();
    let r = drain(&mut c);
    let ids: Vec<_> = r.iter().map(|r| r["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["run", "pause", "next", "bad"]);
    assert_eq!(r[0]["result"]["stop"]["reason"], "pause_requested");
    // One poll started the run and four ran a slice of 1 ms.
    assert_eq!(r[0]["result"]["time"], "4000000000");
    assert_eq!(
        r[1]["result"],
        json!({"time": "4000000000", "interrupted": true})
    );
    assert_eq!(r[3]["error"]["code"], "invalid_params");
    assert_eq!(c.ok("PAUSE", json!({}))["interrupted"], false);
}

#[test]
fn a_lost_connection_is_reported() {
    let mut c = queued(
        Options::default(),
        vec![
            request("run", "RUN_UNTIL", json!({"until": u64::MAX.to_string()})),
            request("next", "READY", json!({})),
        ],
    );
    c.sim.capture(&["dut.PA0".into()]).unwrap();
    c.sim
        .drive("a", "dut.PA0", Drive::strong(true), None)
        .unwrap();
    for _ in 0..3 {
        c.session.poll(&mut Fixed(&mut c.sim));
    }
    let schema = c.schema.clone();
    let d = c.session.disconnect(&mut Fixed(&mut c.sim), true);
    let v = serde_json::to_value(&d).unwrap();
    valid(&schema, &json!({"$ref": "#/$defs/DisconnectInfo"}), &v).unwrap();
    assert_eq!(
        v,
        json!({
            "time": "2000000000",
            "interrupted": {"id": "run", "op": "RUN_UNTIL"},
            "discarded": [{"id": "next", "op": "READY"}],
            "partial_line": true,
            "edges_unread": true,
            "edge_cursor": "0",
        })
    );
    // The simulation can go on, and the next client is told.
    assert_eq!(c.sim.state(), SimState::Paused);
    let mut s = sim_protocol::Session::new(std::rc::Rc::new(Options::default()), Some(d));
    let hello = r#"{"v":1,"id":"h","op":"HELLO","params":{"versions":[1]}}"#;
    let r: Value = serde_json::from_str(&s.request(&mut Fixed(&mut c.sim), hello)[0]).unwrap();
    assert_eq!(r["result"]["previous"], v);
}

/// Verifies SEC-001.
#[test]
fn random_bytes_never_panic_or_change_the_simulation() {
    let mut c = Client::new();
    let before = c.sim.snapshot().unwrap();
    let base = br#"{"v":1,"id":"a","op":"OBSERVE","params":{"endpoints":["dut.PA0"]}}"#;
    let mut x = 1u32;
    for _ in 0..5000 {
        let mut line = base.to_vec();
        for _ in 0..3 {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let at = (x >> 8) as usize % line.len();
            line[at] = (x >> 24) as u8;
        }
        c.session.push(Line::Text(line)).unwrap();
        let r = c.session.poll(&mut Fixed(&mut c.sim)).unwrap();
        c.reply(&r);
    }
    assert!(before == c.sim.snapshot().unwrap());
}
