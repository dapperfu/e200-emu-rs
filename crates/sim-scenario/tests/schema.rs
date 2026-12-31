//! Keeps the JSON Schema and the parser in step.
//!
//! Purpose: Fail when a field is added, removed or made optional on one side only.
//! Reference: Req: FILE-002, FILE-003, plans/20261230_215228_e200-sim-parallel-build.md
use serde::de::{self, Deserialize, Deserializer, Visitor};
use serde_json::{Value as Json, json};
use sim_scenario::*;
use std::collections::BTreeSet;

const ALL_FIELDS: &str = include_str!("data/all-fields.yaml");

/// Reports the field or variant names that a type asks for, as its error.
struct Names;
impl<'de> Deserializer<'de> for Names {
    type Error = de::value::Error;
    fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Self::Error> {
        Err(de::Error::custom("not a struct or an enum"))
    }
    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        fields: &'static [&'static str],
        _: V,
    ) -> Result<V::Value, Self::Error> {
        Err(de::Error::custom(fields.join(" ")))
    }
    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _: &'static str,
        variants: &'static [&'static str],
        _: V,
    ) -> Result<V::Value, Self::Error> {
        Err(de::Error::custom(variants.join(" ")))
    }
    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 u8 u16 u32 u64 f32 f64 char str string bytes byte_buf option unit
        unit_struct newtype_struct seq tuple tuple_struct map identifier ignored_any
    }
}

fn schema() -> Json {
    serde_json::from_str(JSON_SCHEMA).unwrap()
}

macro_rules! names {
    ($($t:ident),* $(,)?) => {
        vec![$((stringify!($t), $t::deserialize(Names).err().unwrap().to_string())),*]
    };
}

#[test]
fn every_type_has_the_same_fields_in_the_schema() {
    type EdgeKind = sim_trace::EdgeKind;
    let types = names!(
        Scenario,
        Device,
        Firmware,
        Limits,
        AddressRange,
        Net,
        Component,
        Switch,
        Potentiometer,
        Pull,
        Source,
        Digital,
        Timing,
        Boot,
        Stimulus,
        Fault,
        Assertion,
        DriveStrength,
        DriveTo,
        Release,
        Periodic,
        Waveform,
        WavePoint,
        Repeat,
        Press,
        Open,
        Turn,
        MemoryCell,
        CoreFault,
        CanStimulus,
        LevelAt,
        LevelThroughout,
        EdgeKind,
        EdgeCount,
        Resets,
        CoreFaultCheck,
        EdgeOf,
        EdgeOrder,
        NoEdge,
        PulseWidth,
        Period,
        FrequencyCheck,
        Duty,
        Response,
        After,
        TriggerEdge,
        NeverTogether,
        CanFrames,
        UartFormat,
        UartText,
    );
    let schema = schema();
    let defs = schema["$defs"].as_object().unwrap();
    let mut left: BTreeSet<_> = defs
        .iter()
        .filter(|(_, d)| d.get("properties").is_some() || d.get("enum").is_some())
        .map(|(n, _)| n.as_str())
        .collect();
    // These two are private parts of `Interval` and `Count`. The mutation test covers them.
    assert!(left.remove("IntervalMap") && left.remove("CountRange"));
    for (name, names) in &types {
        let def = &defs[*name];
        let in_schema: BTreeSet<_> = match &def["enum"] {
            Json::Array(values) => values.iter().map(|v| v.as_str().unwrap()).collect(),
            _ => def["properties"]
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect(),
        };
        assert_eq!(
            names.split(' ').collect::<BTreeSet<_>>(),
            in_schema,
            "{name}"
        );
        left.remove(name);
    }
    assert!(left.is_empty(), "not compared: {left:?}");
}

/// Enough of JSON Schema for this schema. An unknown keyword fails the test.
fn valid(root: &Json, schema: &Json, value: &Json) -> bool {
    schema.as_object().unwrap().iter().all(|(keyword, arg)| {
        let list = || arg.as_array().unwrap();
        let number = || arg.as_u64().unwrap() as usize;
        let len = value.as_array().map(Vec::len);
        let members = value.as_object();
        let has = |key: &Json| members.is_none_or(|m| m.contains_key(key.as_str().unwrap()));
        match keyword.as_str() {
            "$schema" | "$defs" | "title" | "description" | "pattern" => true,
            "$ref" => {
                let name = arg.as_str().unwrap().strip_prefix("#/$defs/").unwrap();
                valid(root, &root["$defs"][name], value)
            }
            "type" => match arg.as_str().unwrap() {
                "object" => value.is_object(),
                "array" => value.is_array(),
                "boolean" => value.is_boolean(),
                "integer" => value.is_u64() || value.is_i64(),
                // A plain YAML scalar such as `5` is also accepted where any text is.
                "string" if schema.get("format").is_none() => {
                    value.is_string() || value.is_number() || value.is_boolean()
                }
                "string" => value.is_string(),
                other => panic!("type {other}"),
            },
            "format" => {
                let Some(text) = value.as_str() else {
                    return false;
                };
                match arg.as_str().unwrap() {
                    "e200-time" => text.parse::<Time>().is_ok(),
                    "e200-volts" => text.parse::<Volts>().is_ok(),
                    "e200-frequency" => text.parse::<Frequency>().is_ok(),
                    "e200-percent" => text.parse::<Percent>().is_ok(),
                    "e200-bytes" => text.parse::<HexBytes>().is_ok(),
                    "e200-sha256" => text.parse::<HexBytes>().is_ok_and(|b| b.0.len() == 32),
                    other => panic!("format {other}"),
                }
            }
            "const" => value == arg,
            "enum" => list().contains(value),
            "anyOf" => list().iter().any(|s| valid(root, s, value)),
            "oneOf" => list().iter().filter(|s| valid(root, s, value)).count() == 1,
            "minimum" => value.as_i64().is_none_or(|v| v >= arg.as_i64().unwrap()),
            "maximum" => value.as_u64().is_none_or(|v| v <= arg.as_u64().unwrap()),
            "minItems" => len.is_none_or(|n| n >= number()),
            "maxItems" => len.is_none_or(|n| n <= number()),
            "uniqueItems" => value
                .as_array()
                .is_none_or(|items| (1..items.len()).all(|i| !items[..i].contains(&items[i]))),
            "items" => value
                .as_array()
                .is_none_or(|i| i.iter().all(|v| valid(root, arg, v))),
            "minProperties" => members.is_none_or(|m| m.len() >= number()),
            "maxProperties" => members.is_none_or(|m| m.len() <= number()),
            "required" => list().iter().all(has),
            "properties" => members.is_none_or(|m| {
                m.iter()
                    .all(|(k, v)| arg.get(k).is_none_or(|s| valid(root, s, v)))
            }),
            "additionalProperties" => members.is_none_or(|m| {
                let known = |k: &String| schema.get("properties").and_then(|p| p.get(k)).is_some();
                let rest = m.iter().filter(|(k, _)| !known(k));
                match arg {
                    Json::Bool(false) => rest.count() == 0,
                    s => rest.map(|(_, v)| v).all(|v| valid(root, s, v)),
                }
            }),
            "dependentRequired" => arg.as_object().unwrap().iter().all(|(k, needs)| {
                !members.is_some_and(|m| m.contains_key(k))
                    || needs.as_array().unwrap().iter().all(has)
            }),
            other => panic!("keyword {other}"),
        }
    })
}

/// Every document that differs from `value` by one removed, added or replaced entry.
fn mutations(value: &Json) -> Vec<(String, Json)> {
    let mut out = vec![];
    match value {
        Json::Object(map) => {
            let mut more = map.clone();
            more.insert("zz".into(), json!(1));
            out.push(("+zz".into(), Json::Object(more)));
            for (key, child) in map {
                let mut less = map.clone();
                less.remove(key);
                out.push((format!("-{key}"), Json::Object(less)));
                for (path, new) in mutations(child) {
                    let mut changed = map.clone();
                    changed.insert(key.clone(), new);
                    out.push((format!("{key}.{path}"), Json::Object(changed)));
                }
            }
        }
        Json::Array(items) => {
            for (i, child) in items.iter().enumerate() {
                let mut less = items.clone();
                less.remove(i);
                out.push((format!("-[{i}]"), Json::Array(less)));
                for (path, new) in mutations(child) {
                    let mut changed = items.clone();
                    changed[i] = new;
                    out.push((format!("[{i}].{path}"), Json::Array(changed)));
                }
            }
        }
        _ => {}
    }
    let others = [
        json!(5),
        json!(-1),
        json!("zz"),
        json!("5ms"),
        json!(true),
        json!([]),
        json!({}),
    ];
    out.extend(others.into_iter().map(|new| (format!("={new}"), new)));
    out
}

fn yaml(text: &str) -> Json {
    serde_saphyr::from_str(text).unwrap()
}

#[test]
fn the_schema_and_the_parser_agree_on_changed_documents() {
    let root = schema();
    let document = yaml(ALL_FIELDS);
    assert!(valid(&root, &root, &document));
    if let Err(errors) = Scenario::parse(ALL_FIELDS).unwrap().plan() {
        panic!("{errors:?}");
    }
    let mut refused = 0;
    let all = mutations(&document);
    for (path, changed) in &all {
        let in_schema = valid(&root, &root, changed);
        let parsed = Scenario::parse(&changed.to_string());
        let structure = parsed.as_ref().map(|_| ()).map_err(ToString::to_string);
        assert!(
            structure.is_ok() || !in_schema,
            "{path}: the schema accepts it and the parser says {structure:?}"
        );
        let refuses = || parsed.map_or(true, |s| s.plan().is_err());
        assert!(in_schema || refuses(), "{path}: only the schema refuses it");
        refused += usize::from(!in_schema);
    }
    assert!(
        refused > 1000 && refused < all.len(),
        "{refused} of {}",
        all.len()
    );
}

/// A field that this document does not use would escape the test above.
#[test]
fn the_document_uses_every_field() {
    fn keys(value: &Json, out: &mut BTreeSet<String>) {
        match value {
            Json::Object(m) => m.iter().for_each(|(k, v)| {
                out.insert(k.clone());
                keys(v, out);
            }),
            Json::Array(a) => a.iter().for_each(|v| keys(v, out)),
            _ => {}
        }
    }
    let mut used = BTreeSet::new();
    keys(&yaml(ALL_FIELDS), &mut used);
    for (name, def) in schema()["$defs"].as_object().unwrap() {
        for field in def["properties"]
            .as_object()
            .into_iter()
            .flat_map(|p| p.keys())
        {
            assert!(used.contains(field), "{name}.{field} is not used");
        }
    }
}
