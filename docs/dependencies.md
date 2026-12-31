# Reviewed dependencies

Portable crates may use only the crates below. A new entry needs a reason and a check for `unsafe` code (IMPL-003). Safe project code does not prove that a dependency is safe.

| Crate | Used for | Contains `unsafe` |
|---|---|---|
| `serde` | State, protocol and definition encoding | To be recorded |
| `postcard` | Compact snapshot encoding | To be recorded |
| `toml` | Definition files | To be recorded |
| `proptest` | Property tests, development only | To be recorded |
| `serde_json` 1.0 | JSON Lines of `sim-protocol`, scenario results and evidence, structured values for JavaScript | Yes, 13 places: string views and raw values. Also in its helpers `itoa`, `memchr` and `zmij` |
| `base64` 0.22 | Firmware and snapshot bytes in JSON (`sim-protocol`) | No, `forbid(unsafe_code)` |
| `schemars` 1.2 | Generates the protocol schema, tests only | No. Its helpers `dyn-clone` and `ref-cast` have a few places |
| `serde-saphyr` | Scenario files in YAML | No (`forbid(unsafe_code)`). See below for what it depends on |
| `wasm-bindgen` | JavaScript interface of `sim-wasm` only | Yes |
| `addr2line` 0.27 | Source lines and inlined functions by address (`e200-debug`). It saves writing a function and line index over DWARF | No in the parts built here. Only the `loader` feature, which is off, has it |
| `gimli` 0.34 | DWARF parser under `addr2line` | Yes. `read/util.rs` has a fixed-capacity array type used for abbreviations and evaluation stacks. The `endian-reader` feature, which has more, is off |
| `sha2` 0.10 | Firmware identity (`e200-debug`) | Yes. It casts a slice of blocks to arrays. `force-soft` leaves out the processor-specific code. Its helpers `block-buffer`, `generic-array` and `cpufeatures` also contain `unsafe` |

`e200-debug` reads ELF files with its own parser of a few hundred lines without `unsafe`. The `object` crate was not taken, because only one class, byte order and machine are needed.

`sim-native` is not portable. It may also use the crates below.

| Crate | Used for | Contains `unsafe` |
|---|---|---|
| `tungstenite` 0.30 | WebSocket handshake and frames, without TLS and without an async runtime. It saves writing SHA-1 and a frame parser | Yes, 5 places. More in `bytes`, `http`, `httparse`, `rand`, `sha1`, `data-encoding` and `log` |
| `socketcan` 4.0 | Raw CAN sockets, Linux only. Default features, which add netlink and log parsing, are off | Yes, 66 places around system calls. More in `nix`, `socket2`, `smallvec`, `embedded-can` and `libc` |

`rustix` was considered for SocketCAN. Version 1.1 has no safe CAN socket address, so binding would need `unsafe` in this project.

## YAML parser

`serde-saphyr` 3.2.0 was read on 2026-12-30. It is pure Rust, under active development and fuzz-tested. It deserializes through serde without an intermediate tree, reports line and column, refuses duplicate keys and limits alias expansion. Only its `deserialize` feature is on.

| Dependency of `serde-saphyr` | Contains `unsafe` |
|---|---|
| `granit-parser` (the parser itself), `annotate-snippets`, `unicode-width`, `encoding_rs_io` | No |
| `smallvec`, `encoding_rs`, `simdutf8`, `core_detect`, `scopeguard` | Yes |
| `num-traits`, `anstyle` | Yes, one place each |

`encoding_rs` and its dependencies serve input from a reader. The scenario crate passes a `&str`, so it does not call them.

Not chosen: `serde_yaml` is archived, and its forks `serde_yaml_ng` and `serde_norway` use `unsafe-libyaml`, a C library translated to unsafe Rust. `serde_yml` is deprecated by its author.

## `wasm-bindgen`

`sim-wasm` keeps `forbid(unsafe_code)`. The macros generate `unsafe` code for the calls between JavaScript and WebAssembly, and the compiler does not apply the project's lint to code from an external macro. The memory safety of that layer therefore rests on `wasm-bindgen`.

The version is pinned to 0.2.129, because the `wasm-bindgen` program on the build machine must have the same version as the crate. Change both together.
