# Reviewed dependencies

Portable crates may use only the crates below. A new entry needs a reason and a check for `unsafe` code (IMPL-003). Safe project code does not prove that a dependency is safe.

| Crate | Used for | Contains `unsafe` |
|---|---|---|
| `serde` | State, protocol and definition encoding | Yes, 2 places each in `serde` and `serde_core` |
| `postcard` | Compact snapshot encoding | Yes, 11 places. Its helper `cobs` has none |
| `toml` | Definition files | No. Its helpers `toml_parser`, `winnow`, `indexmap` and `hashbrown` do |
| `proptest` | Property tests, development only | Yes, 5 places. More in `unarray` |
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

## All packages

`cargo run -p e200-verify -- audit --write` writes this table from Cargo.lock, and `audit` alone checks it. The count is the number of times the keyword `unsafe` is in the `src` folder, outside comments and strings. It includes code for other processors and systems that this project does not build. A count shows where to look. It does not judge the code: nobody has reviewed the `unsafe` blocks of these packages one by one.

<!-- e200-verify audit: begin -->
| Crate | Version | License | `unsafe` in `src` | Used by |
|---|---|---|---|---|
| `addr2line` | 0.27.1 | Apache-2.0 OR MIT | 8 | e200-cli, e200-debug, e200-verify, sim-wasm |
| `annotate-snippets` | 0.12.18 | MIT OR Apache-2.0 | 0 | e200-cli, e200-verify, sim-scenario, sim-wasm |
| `anstyle` | 1.0.15 | MIT OR Apache-2.0 | 1 | e200-cli, e200-verify, sim-scenario, sim-wasm |
| `autocfg` | 1.5.2 | Apache-2.0 OR MIT | 0 | tests or build of e200-cli, e200-debug, e200-verify, sim-board, sim-clock, sim-kernel, sim-native, sim-nets, sim-pads, sim-scenario, sim-wasm |
| `base64` | 0.22.1 | MIT OR Apache-2.0 | 0 | e200-cli, e200-verify, sim-native, sim-protocol |
| `bitflags` | 2.13.4 | MIT OR Apache-2.0 | 2 | e200-cli, e200-verify, sim-native |
| `block-buffer` | 0.10.4 | MIT OR Apache-2.0 | 4 | e200-cli, e200-debug, e200-verify, sim-wasm |
| `block-buffer` | 0.12.3 | MIT OR Apache-2.0 | 25 | e200-cli, sim-native |
| `bumpalo` | 3.20.4 | MIT OR Apache-2.0 | 186 | e200-verify, sim-wasm |
| `bytes` | 1.12.2 | MIT | 141 | e200-cli, sim-native |
| `cfg-if` | 1.0.5 | MIT OR Apache-2.0 | 0 | e200-cli, e200-debug, e200-verify, sim-native, sim-scenario, sim-wasm |
| `cfg_aliases` | 0.2.2 | MIT | 0 | tests or build of e200-cli, sim-native |
| `chacha20` | 0.10.2 | MIT OR Apache-2.0 | 66 | e200-cli, sim-native |
| `cobs` | 0.3.0 | MIT OR Apache-2.0 | 0 | e200-cli, e200-debug, e200-verify, sim-board, sim-mcu, sim-native, sim-peripherals, sim-protocol, sim-scenario, sim-wasm |
| `const-oid` | 0.10.3 | Apache-2.0 OR MIT | 1 | e200-cli, sim-native |
| `core_detect` | 1.0.0 | MIT/Apache-2.0 | 7 | e200-cli, e200-verify, sim-scenario, sim-wasm |
| `cpufeatures` | 0.2.17 | MIT OR Apache-2.0 | 9 | e200-cli, e200-debug, e200-verify, sim-wasm |
| `cpufeatures` | 0.3.2 | MIT OR Apache-2.0 | 6 | e200-cli, sim-native |
| `crypto-common` | 0.1.7 | MIT OR Apache-2.0 | 0 | e200-cli, e200-debug, e200-verify, sim-wasm |
| `crypto-common` | 0.2.2 | MIT OR Apache-2.0 | 0 | e200-cli, sim-native |
| `data-encoding` | 2.12.0 | MIT | 6 | e200-cli, sim-native |
| `digest` | 0.10.7 | MIT OR Apache-2.0 | 0 | e200-cli, e200-debug, e200-verify, sim-wasm |
| `digest` | 0.11.3 | MIT OR Apache-2.0 | 0 | e200-cli, sim-native |
| `dyn-clone` | 1.0.20 | MIT OR Apache-2.0 | 5 | tests or build of sim-protocol |
| `embedded-can` | 0.4.1 | MIT OR Apache-2.0 | 4 | e200-cli, sim-native |
| `embedded-io` | 0.4.0 | MIT OR Apache-2.0 | 0 | e200-cli, e200-debug, e200-verify, sim-board, sim-mcu, sim-native, sim-peripherals, sim-protocol, sim-scenario, sim-wasm |
| `embedded-io` | 0.6.1 | MIT OR Apache-2.0 | 0 | e200-cli, e200-debug, e200-verify, sim-board, sim-mcu, sim-native, sim-peripherals, sim-protocol, sim-scenario, sim-wasm |
| `encoding_rs` | 0.8.44 | (Apache-2.0 OR MIT) AND BSD-3-Clause | 180 | e200-cli, e200-verify, sim-scenario, sim-wasm |
| `encoding_rs_io` | 0.1.8 | MIT OR Apache-2.0 | 0 | e200-cli, e200-verify, sim-scenario, sim-wasm |
| `equivalent` | 1.0.3 | Apache-2.0 OR MIT | 0 | e200-cli, e200-debug, e200-verify, sim-board, sim-mcu, sim-native, sim-protocol, sim-scenario, sim-wasm |
| `foldhash` | 0.1.5 | Zlib | 3 | e200-verify |
| `generic-array` | 0.14.7 | MIT | 78 | e200-cli, e200-debug, e200-verify, sim-wasm |
| `getrandom` | 0.4.4 | MIT OR Apache-2.0 | 109 | e200-cli, sim-native |
| `gimli` | 0.34.1 | MIT OR Apache-2.0 | 17 | e200-cli, e200-debug, e200-verify, sim-wasm |
| `granit-parser` | 3.1.1 | MIT OR Apache-2.0 | 0 | e200-cli, e200-verify, sim-scenario, sim-wasm |
| `hashbrown` | 0.15.5 | MIT OR Apache-2.0 | 303 | e200-verify |
| `hashbrown` | 0.17.2 | MIT OR Apache-2.0 | 453 | e200-cli, e200-debug, e200-verify, sim-board, sim-mcu, sim-native, sim-protocol, sim-scenario, sim-wasm |
| `hex` | 0.4.3 | MIT OR Apache-2.0 | 0 | e200-cli, sim-native |
| `http` | 1.6.0 | MIT OR Apache-2.0 | 64 | e200-cli, sim-native |
| `httparse` | 1.10.1 | MIT OR Apache-2.0 | 78 | e200-cli, sim-native |
| `hybrid-array` | 0.4.16 | MIT OR Apache-2.0 | 37 | e200-cli, sim-native |
| `indexmap` | 2.15.0 | Apache-2.0 OR MIT | 12 | e200-cli, e200-debug, e200-verify, sim-board, sim-mcu, sim-native, sim-protocol, sim-scenario, sim-wasm |
| `itoa` | 1.0.19 | MIT OR Apache-2.0 | 16 | e200-cli, e200-verify, sim-native, sim-protocol, sim-scenario, sim-trace, sim-wasm |
| `leb128fmt` | 0.1.0 | MIT OR Apache-2.0 | 0 | e200-verify |
| `libc` | 0.2.192 | MIT OR Apache-2.0 | 801 | e200-cli, e200-debug, e200-verify, sim-native, sim-wasm |
| `libm` | 0.2.16 | MIT | 56 | e200-verify |
| `log` | 0.4.35 | MIT OR Apache-2.0 | 6 | e200-cli, sim-native |
| `memchr` | 2.8.4 | Unlicense OR MIT | 333 | e200-cli, e200-verify, sim-native, sim-protocol, sim-scenario, sim-trace, sim-wasm |
| `memoffset` | 0.9.1 | MIT | 6 | e200-cli, sim-native |
| `multiversion_no_op` | 1.0.0 | Apache-2.0 OR MIT | 0 | e200-cli, e200-verify, sim-scenario, sim-wasm |
| `nb` | 1.1.0 | MIT OR Apache-2.0 | 0 | e200-cli, sim-native |
| `nix` | 0.31.4 | MIT | 840 | e200-cli, sim-native |
| `num-traits` | 0.2.19 | MIT OR Apache-2.0 | 1 | e200-cli, e200-verify, sim-scenario, sim-wasm |
| `once_cell` | 1.21.4 | MIT OR Apache-2.0 | 47 | sim-wasm |
| `postcard` | 1.2.0 | MIT OR Apache-2.0 | 11 | e200-cli, e200-debug, e200-verify, sim-board, sim-mcu, sim-native, sim-peripherals, sim-protocol, sim-scenario, sim-wasm |
| `proc-macro2` | 1.0.113 | MIT OR Apache-2.0 | 6 | e200-cli, e200-core, e200-debug, e200-isa, e200-memory, e200-verify, sim-board, sim-clock, sim-kernel, sim-mcu, sim-native, sim-nets, sim-pads, sim-peripherals, sim-protocol, sim-scenario, sim-trace, sim-wasm |
| `proptest` | 1.12.0 | MIT OR Apache-2.0 | 5 | tests or build of e200-debug, sim-clock, sim-kernel, sim-nets, sim-pads |
| `quote` | 1.0.47 | MIT OR Apache-2.0 | 0 | e200-cli, e200-core, e200-debug, e200-isa, e200-memory, e200-verify, sim-board, sim-clock, sim-kernel, sim-mcu, sim-native, sim-nets, sim-pads, sim-peripherals, sim-protocol, sim-scenario, sim-trace, sim-wasm |
| `r-efi` | 7.2.0 | MIT OR Apache-2.0 OR LGPL-2.1-or-later | 343 | e200-cli, sim-native |
| `rand` | 0.10.5 | MIT OR Apache-2.0 | 16 | e200-cli, sim-native |
| `rand_core` | 0.10.1 | MIT OR Apache-2.0 | 0 | e200-cli, sim-native |
| `rand_xorshift` | 0.5.0 | MIT OR Apache-2.0 | 0 | tests or build of e200-debug, sim-clock, sim-kernel, sim-nets, sim-pads |
| `ref-cast` | 1.0.27 | MIT OR Apache-2.0 | 4 | tests or build of sim-protocol |
| `ref-cast-impl` | 1.0.27 | MIT OR Apache-2.0 | 6 | tests or build of sim-protocol |
| `regex-syntax` | 0.8.12 | MIT OR Apache-2.0 | 0 | tests or build of e200-debug, sim-clock, sim-kernel, sim-nets, sim-pads |
| `rustversion` | 1.0.23 | MIT OR Apache-2.0 | 0 | tests or build of e200-cli, e200-verify, sim-board, sim-scenario, sim-wasm |
| `schemars` | 1.2.3 | MIT | 0 | tests or build of sim-protocol |
| `schemars_derive` | 1.2.3 | MIT | 0 | tests or build of sim-protocol |
| `scopeguard` | 1.2.0 | MIT OR Apache-2.0 | 3 | e200-cli, e200-verify, sim-scenario, sim-wasm |
| `serde` | 1.0.230 | MIT OR Apache-2.0 | 2 | e200-cli, e200-core, e200-debug, e200-isa, e200-memory, e200-verify, sim-board, sim-clock, sim-kernel, sim-mcu, sim-native, sim-nets, sim-pads, sim-peripherals, sim-protocol, sim-scenario, sim-trace, sim-wasm |
| `serde-saphyr` | 3.2.0 | MIT OR Apache-2.0 | 0 | e200-cli, e200-verify, sim-scenario, sim-wasm |
| `serde_core` | 1.0.230 | MIT OR Apache-2.0 | 2 | e200-cli, e200-core, e200-debug, e200-isa, e200-memory, e200-verify, sim-board, sim-clock, sim-kernel, sim-mcu, sim-native, sim-nets, sim-pads, sim-peripherals, sim-protocol, sim-scenario, sim-trace, sim-wasm |
| `serde_derive` | 1.0.230 | MIT OR Apache-2.0 | 0 | e200-cli, e200-core, e200-debug, e200-isa, e200-memory, e200-verify, sim-board, sim-clock, sim-kernel, sim-mcu, sim-native, sim-nets, sim-pads, sim-peripherals, sim-protocol, sim-scenario, sim-trace, sim-wasm |
| `serde_derive_internals` | 0.30.0 | MIT OR Apache-2.0 | 0 | tests or build of sim-protocol |
| `serde_json` | 1.0.158 | MIT OR Apache-2.0 | 13 | e200-cli, e200-verify, sim-native, sim-protocol, sim-scenario, sim-trace, sim-wasm |
| `serde_spanned` | 1.1.3 | MIT OR Apache-2.0 | 0 | e200-cli, e200-debug, e200-verify, sim-board, sim-mcu, sim-native, sim-protocol, sim-scenario, sim-wasm |
| `sha1` | 0.11.0 | MIT OR Apache-2.0 | 7 | e200-cli, sim-native |
| `sha2` | 0.10.9 | MIT OR Apache-2.0 | 29 | e200-cli, e200-debug, e200-verify, sim-wasm |
| `simdutf8` | 0.1.5 | MIT OR Apache-2.0 | 135 | e200-cli, e200-verify, sim-scenario, sim-wasm |
| `smallvec` | 1.16.7 | MIT OR Apache-2.0 | 83 | e200-cli, e200-verify, sim-native, sim-scenario, sim-wasm |
| `socket2` | 0.6.7 | MIT OR Apache-2.0 | 239 | e200-cli, sim-native |
| `socketcan` | 4.0.0 | MIT | 66 | e200-cli, sim-native |
| `spin` | 0.9.9 | MIT | 117 | e200-verify |
| `string-interner` | 0.19.0 | MIT/Apache-2.0 | 32 | e200-verify |
| `syn` | 3.0.14 | MIT OR Apache-2.0 | 77 | e200-cli, e200-core, e200-debug, e200-isa, e200-memory, e200-verify, sim-board, sim-clock, sim-kernel, sim-mcu, sim-native, sim-nets, sim-pads, sim-peripherals, sim-protocol, sim-scenario, sim-trace, sim-wasm |
| `thiserror` | 2.0.28 | MIT OR Apache-2.0 | 0 | e200-cli, e200-debug, e200-verify, sim-board, sim-mcu, sim-native, sim-peripherals, sim-protocol, sim-scenario, sim-wasm |
| `thiserror-impl` | 2.0.28 | MIT OR Apache-2.0 | 0 | e200-cli, e200-debug, e200-verify, sim-board, sim-mcu, sim-native, sim-peripherals, sim-protocol, sim-scenario, sim-wasm |
| `toml` | 0.9.12+spec-1.1.0 | MIT OR Apache-2.0 | 0 | e200-cli, e200-debug, e200-verify, sim-board, sim-mcu, sim-native, sim-protocol, sim-scenario, sim-wasm |
| `toml_datetime` | 0.7.5+spec-1.1.0 | MIT OR Apache-2.0 | 0 | e200-cli, e200-debug, e200-verify, sim-board, sim-mcu, sim-native, sim-protocol, sim-scenario, sim-wasm |
| `toml_parser` | 1.1.7+spec-1.1.0 | MIT OR Apache-2.0 | 51 | e200-cli, e200-debug, e200-verify, sim-board, sim-mcu, sim-native, sim-protocol, sim-scenario, sim-wasm |
| `toml_writer` | 1.2.0+spec-1.1.0 | MIT OR Apache-2.0 | 0 | e200-cli, e200-debug, e200-verify, sim-board, sim-mcu, sim-native, sim-protocol, sim-scenario, sim-wasm |
| `tungstenite` | 0.30.0 | MIT OR Apache-2.0 | 5 | e200-cli, sim-native |
| `typenum` | 1.20.1 | MIT OR Apache-2.0 | 0 | e200-cli, e200-debug, e200-verify, sim-native, sim-wasm |
| `unarray` | 0.1.4 | MIT OR Apache-2.0 | 9 | tests or build of e200-debug, sim-clock, sim-kernel, sim-nets, sim-pads |
| `unicode-ident` | 1.0.27 | (MIT OR Apache-2.0) AND Unicode-3.0 | 2 | e200-cli, e200-core, e200-debug, e200-isa, e200-memory, e200-verify, sim-board, sim-clock, sim-kernel, sim-mcu, sim-native, sim-nets, sim-pads, sim-peripherals, sim-protocol, sim-scenario, sim-trace, sim-wasm |
| `unicode-width` | 0.2.3 | MIT OR Apache-2.0 | 0 | e200-cli, e200-verify, sim-scenario, sim-wasm |
| `version_check` | 0.9.5 | MIT/Apache-2.0 | 0 | tests or build of e200-cli, e200-debug, e200-verify, sim-board, sim-native, sim-wasm |
| `wasm-bindgen` | 0.2.129 | MIT OR Apache-2.0 | 110 | sim-wasm |
| `wasm-bindgen-macro` | 0.2.129 | MIT OR Apache-2.0 | 0 | sim-wasm |
| `wasm-bindgen-macro-support` | 0.2.129 | MIT OR Apache-2.0 | 53 | sim-wasm |
| `wasm-bindgen-shared` | 0.2.129 | MIT OR Apache-2.0 | 0 | sim-wasm |
| `wasm-encoder` | 0.264.0 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | 0 | e200-verify |
| `wasmi` | 1.1.0 | MIT/Apache-2.0 | 123 | e200-verify |
| `wasmi_collections` | 1.1.0 | MIT/Apache-2.0 | 5 | e200-verify |
| `wasmi_core` | 1.1.0 | MIT/Apache-2.0 | 11 | e200-verify |
| `wasmi_ir` | 1.1.0 | MIT/Apache-2.0 | 1 | e200-verify |
| `wasmparser` | 0.239.0 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | 1 | e200-verify |
| `wasmparser` | 0.264.0 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | 0 | e200-verify |
| `wast` | 264.0.0 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | 0 | e200-verify |
| `wat` | 1.264.0 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | 0 | e200-verify |
| `windows-link` | 0.2.1 | MIT OR Apache-2.0 | 0 | e200-cli, sim-native |
| `windows-sys` | 0.61.2 | MIT OR Apache-2.0 | 12530 | e200-cli, sim-native |
| `winnow` | 0.7.15 | MIT | 46 | e200-cli, e200-debug, e200-verify, sim-board, sim-mcu, sim-native, sim-protocol, sim-scenario, sim-wasm |
| `winnow` | 1.0.5 | MIT | 44 | e200-cli, e200-debug, e200-verify, sim-board, sim-mcu, sim-native, sim-protocol, sim-scenario, sim-wasm |
| `zmij` | 1.0.23 | MIT | 70 | e200-cli, e200-verify, sim-native, sim-protocol, sim-scenario, sim-trace, sim-wasm |
<!-- e200-verify audit: end -->
