# Reviewed dependencies

Portable crates may use only the crates below. A new entry needs a reason and a check for `unsafe` code (IMPL-003). Safe project code does not prove that a dependency is safe.

| Crate | Used for | Contains `unsafe` |
|---|---|---|
| `serde` | State, protocol and definition encoding | To be recorded |
| `postcard` | Compact snapshot encoding | To be recorded |
| `toml` | Definition files | To be recorded |
| `proptest` | Property tests, development only | To be recorded |
| `serde_json` | JSON results, evidence and JSON Lines | Yes, also in its `itoa`, `zmij` and `memchr` |
| `serde-saphyr` | Scenario files in YAML | No (`forbid(unsafe_code)`). See below for what it depends on |

## YAML parser

`serde-saphyr` 3.2.0 was read on 2026-12-30. It is pure Rust, under active development and fuzz-tested. It deserializes through serde without an intermediate tree, reports line and column, refuses duplicate keys and limits alias expansion. Only its `deserialize` feature is on.

| Dependency of `serde-saphyr` | Contains `unsafe` |
|---|---|
| `granit-parser` (the parser itself), `annotate-snippets`, `unicode-width`, `encoding_rs_io` | No |
| `smallvec`, `encoding_rs`, `simdutf8`, `core_detect`, `scopeguard` | Yes |
| `num-traits`, `anstyle` | Yes, one place each |

`encoding_rs` and its dependencies serve input from a reader. The scenario crate passes a `&str`, so it does not call them.

Not chosen: `serde_yaml` is archived, and its forks `serde_yaml_ng` and `serde_norway` use `unsafe-libyaml`, a C library translated to unsafe Rust. `serde_yml` is deprecated by its author.
