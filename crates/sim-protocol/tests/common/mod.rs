//! A client over `FakeSim` that checks every line against the published schema.
#![allow(dead_code)]

use serde_json::{Value, json};
use sim_mcu::control::*;
use sim_mcu::fake::FakeSim;
use sim_protocol::{Fixed, Options, Session};
use std::rc::Rc;

pub struct Client {
    pub sim: FakeSim,
    pub session: Session,
    pub schema: Value,
    next: u32,
}

pub fn schema() -> Value {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/protocol.schema.json"
    );
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

pub fn fake(strict: bool) -> FakeSim {
    FakeSim::new(FakeSim::config(strict), &["dut.PA0", "dut.PA1", "dut.PB0"])
}

pub fn image() -> Image {
    Image {
        entry: 0x1000,
        segments: vec![],
        sha256: [0; 32],
    }
}

impl Client {
    /// No HELLO sent, nothing loaded.
    pub fn raw(sim: FakeSim, options: Options) -> Self {
        Client {
            sim,
            session: Session::new(Rc::new(options), None),
            schema: schema(),
            next: 0,
        }
    }
    /// HELLO done and firmware loaded.
    pub fn with(options: Options) -> Self {
        let mut sim = fake(false);
        sim.load("dut", &image(), BootMode::Entry).unwrap();
        let mut c = Client::raw(sim, options);
        c.ok("HELLO", json!({"versions": [1]}));
        c
    }
    pub fn new() -> Self {
        Self::with(Options::default())
    }
    /// Sends one line and returns the replies, each checked against the schema.
    pub fn line(&mut self, line: &str) -> Vec<Value> {
        let replies = self.session.request(&mut Fixed(&mut self.sim), line);
        replies.iter().map(|r| self.reply(r)).collect()
    }
    pub fn reply(&self, text: &str) -> Value {
        assert!(!text.contains('\n'));
        let v = serde_json::from_str(text).unwrap();
        valid(&self.schema, &json!({"$ref": "#/$defs/Reply"}), &v).unwrap();
        v
    }
    pub fn call(&mut self, op: &str, params: Value) -> Value {
        self.next += 1;
        let id = format!("r{}", self.next);
        let line = json!({"v": 1, "id": id, "op": op, "params": params});
        let mut replies = self.line(&line.to_string());
        assert_eq!(replies.len(), 1);
        let r = replies.remove(0);
        assert_eq!(r["id"], id.as_str());
        r
    }
    /// A request that is valid under the schema and succeeds. Returns its result.
    pub fn ok(&mut self, op: &str, params: Value) -> Value {
        let line = json!({"v": 1, "id": "x", "op": op, "params": params});
        valid(&self.schema, &json!({"$ref": "#/$defs/Request"}), &line).unwrap();
        let r = self.call(op, params);
        assert_eq!(r["ok"], true, "{op}: {r}");
        valid(&self.schema, &self.schema["results"][op], &r["result"]).unwrap();
        r["result"].clone()
    }
    /// A request that fails and leaves the simulation as it was. Returns the error.
    pub fn fails(&mut self, op: &str, params: Value, code: &str) -> Value {
        let before = self.sim.snapshot().unwrap();
        let r = self.call(op, params);
        assert_eq!(r["ok"], false, "{op}: {r}");
        assert_eq!(r["error"]["code"], code, "{op}: {r}");
        assert!(
            before == self.sim.snapshot().unwrap(),
            "{op} changed the simulation"
        );
        r["error"].clone()
    }
}

/// The part of JSON Schema that the published file uses, apart from `pattern`.
pub fn valid(root: &Value, schema: &Value, v: &Value) -> Result<(), String> {
    let fail = |what: &str| Err(format!("{what}: {v} against {schema}"));
    let Some(s) = schema.as_object() else {
        return if schema == &json!(false) {
            fail("false")
        } else {
            Ok(())
        };
    };
    for (key, k) in s {
        let list = || k.as_array().unwrap().iter();
        match key.as_str() {
            "$ref" => valid(root, root.pointer(&k.as_str().unwrap()[1..]).unwrap(), v)?,
            "const" if k != v => return fail("const"),
            "enum" if !list().any(|e| e == v) => return fail("enum"),
            "anyOf" if !list().any(|e| valid(root, e, v).is_ok()) => return fail("anyOf"),
            "oneOf" if list().filter(|e| valid(root, e, v).is_ok()).count() != 1 => {
                return fail("oneOf");
            }
            "type" => {
                let is = |t: &Value| match t.as_str().unwrap() {
                    "object" => v.is_object(),
                    "array" => v.is_array(),
                    "string" => v.is_string(),
                    "boolean" => v.is_boolean(),
                    "integer" => v.is_u64() || v.is_i64(),
                    "null" => v.is_null(),
                    other => panic!("type {other}"),
                };
                if !k.as_array().map_or_else(|| is(k), |a| a.iter().any(is)) {
                    return fail("type");
                }
            }
            "required" => {
                for name in list() {
                    if v.get(name.as_str().unwrap()).is_none() {
                        return fail("required");
                    }
                }
            }
            "properties" => {
                for (name, p) in k.as_object().unwrap() {
                    if let Some(x) = v.get(name) {
                        valid(root, p, x)?;
                    }
                }
            }
            "additionalProperties" if k == &json!(false) => {
                let known = s.get("properties").and_then(Value::as_object);
                for name in v.as_object().into_iter().flatten().map(|(n, _)| n) {
                    if !known.is_some_and(|p| p.contains_key(name)) {
                        return fail("additionalProperties");
                    }
                }
            }
            "items" => {
                for x in v.as_array().into_iter().flatten() {
                    valid(root, k, x)?;
                }
            }
            "minimum" if v.as_i64() < k.as_i64() => return fail("minimum"),
            "maximum" if v.as_i64() > k.as_i64() => return fail("maximum"),
            "const"
            | "enum"
            | "anyOf"
            | "oneOf"
            | "minimum"
            | "maximum"
            | "pattern"
            | "minLength"
            | "maxLength"
            | "title"
            | "description"
            | "default"
            | "format"
            | "additionalProperties" => {}
            other => panic!("schema keyword {other}"),
        }
    }
    Ok(())
}
