# Reviewed dependencies

Portable crates may use only the crates below. A new entry needs a reason and a check for `unsafe` code (IMPL-003). Safe project code does not prove that a dependency is safe.

| Crate | Used for | Contains `unsafe` |
|---|---|---|
| `serde` | State, protocol and definition encoding | To be recorded |
| `postcard` | Compact snapshot encoding | To be recorded |
| `toml` | Definition files | To be recorded |
| `proptest` | Property tests, development only | To be recorded |
| `serde_json` 1.0 | JSON Lines of `sim-protocol`, structured values for JavaScript | Yes, 13 places: string views and raw values. Also in its helpers `itoa`, `memchr` and `zmij` |
| `base64` 0.22 | Firmware and snapshot bytes in JSON (`sim-protocol`) | No, `forbid(unsafe_code)` |
| `schemars` 1.2 | Generates the protocol schema, tests only | No. Its helpers `dyn-clone` and `ref-cast` have a few places |
| `wasm-bindgen` | JavaScript interface of `sim-wasm` only | Yes |

`sim-native` is not portable. It may also use the crates below.

| Crate | Used for | Contains `unsafe` |
|---|---|---|
| `tungstenite` 0.30 | WebSocket handshake and frames, without TLS and without an async runtime. It saves writing SHA-1 and a frame parser | Yes, 5 places. More in `bytes`, `http`, `httparse`, `rand`, `sha1`, `data-encoding` and `log` |
| `socketcan` 4.0 | Raw CAN sockets, Linux only. Default features, which add netlink and log parsing, are off | Yes, 66 places around system calls. More in `nix`, `socket2`, `smallvec`, `embedded-can` and `libc` |

`rustix` was considered for SocketCAN. Version 1.1 has no safe CAN socket address, so binding would need `unsafe` in this project.

## `wasm-bindgen`

`sim-wasm` keeps `forbid(unsafe_code)`. The macros generate `unsafe` code for the calls between JavaScript and WebAssembly, and the compiler does not apply the project's lint to code from an external macro. The memory safety of that layer therefore rests on `wasm-bindgen`.

The version is pinned to 0.2.129, because the `wasm-bindgen` program on the build machine must have the same version as the crate. Change both together.
