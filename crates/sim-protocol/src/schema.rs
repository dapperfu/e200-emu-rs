//! Generates `docs/protocol.schema.json` from the wire types and compares it with the file.
//!
//! Purpose: Keep the published schema equal to what the code accepts.
//! Reference: Req: SIL-018, SIL-022, plans/20261230_215228_e200-sim-parallel-build.md

use crate::error::Failure;
use crate::wire::{Base64, Dec, Hex, SDec};
use crate::{VERSION, ops};
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde_json::{Map, Value, json};
use std::borrow::Cow;

macro_rules! text_schema {
    ($($t:ty, $name:literal, $pattern:literal, $what:literal;)*) => {$(
        impl JsonSchema for $t {
            fn schema_name() -> Cow<'static, str> { $name.into() }
            fn json_schema(_: &mut SchemaGenerator) -> Schema {
                json_schema!({"type": "string", "pattern": $pattern, "description": $what})
            }
        }
    )*};
}
text_schema! {
    Dec, "Dec", "^(0|[1-9][0-9]{0,19})$", "Unsigned 64-bit integer in decimal";
    SDec, "SDec", "^(0|-?[1-9][0-9]{0,18})$", "Signed 64-bit integer in decimal";
    Base64, "Base64", "^[A-Za-z0-9+/]*={0,2}$", "Bytes in standard base64 with padding";
    Hex, "Hex", "^([0-9A-Fa-f]{2})*$", "Bytes as pairs of hexadecimal digits";
}

fn document() -> Value {
    let mut g = SchemaGenerator::default();
    let mut requests = vec![];
    let mut results = Map::new();
    for (name, params, result) in ops::schemas(&mut g) {
        let id = json!({"type": "string", "minLength": 1, "maxLength": 128});
        let key = params
            .as_value()
            .get("$ref")
            .and_then(|r| r.as_str()?.rsplit('/').next())
            .unwrap();
        let needs_params = g.definitions()[key].get("required").is_some();
        let mut required = vec!["v", "id", "op"];
        if needs_params {
            required.push("params");
        }
        requests.push(json!({
            "type": "object",
            "title": name,
            "properties": {
                "v": {"const": VERSION}, "id": id, "op": {"const": name}, "params": params,
            },
            "required": required,
            "additionalProperties": false,
        }));
        results.insert(name.into(), result.to_value());
    }
    let error = g.subschema_for::<Failure>();
    let id = json!({"type": ["string", "null"]});
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "e200-sim SIL protocol, version 1",
        "description": "One line is a request or a reply. 'results' gives the type of 'result' for each operation.",
        "anyOf": [{"$ref": "#/$defs/Request"}, {"$ref": "#/$defs/Reply"}],
        "results": results,
        "$defs": g.take_definitions(true).into_iter().chain([
            ("Request".to_owned(), json!({"oneOf": requests})),
            ("Reply".to_owned(), json!({"oneOf": [
                {
                    "type": "object",
                    "properties": {
                        "v": {"const": VERSION}, "id": id, "ok": {"const": true},
                        "result": {"type": "object"},
                    },
                    "required": ["v", "id", "ok", "result"],
                    "additionalProperties": false,
                },
                {
                    "type": "object",
                    "properties": {
                        "v": {"const": VERSION}, "id": id, "ok": {"const": false},
                        "error": error,
                    },
                    "required": ["v", "id", "ok", "error"],
                    "additionalProperties": false,
                },
            ]})),
        ]).collect::<Map<_, _>>(),
    })
}

#[test]
fn the_published_schema_is_current() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/protocol.schema.json"
    );
    let new = serde_json::to_string_pretty(&document()).unwrap() + "\n";
    if std::env::var_os("E200_WRITE_SCHEMA").is_some() {
        std::fs::write(path, &new).unwrap();
    }
    let old = std::fs::read_to_string(path).unwrap_or_default();
    assert!(
        old == new,
        "docs/protocol.schema.json is out of date, run this test with E200_WRITE_SCHEMA=1"
    );
}
