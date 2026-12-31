# Reviewed dependencies

Portable crates may use only the crates below. A new entry needs a reason and a check for `unsafe` code (IMPL-003). Safe project code does not prove that a dependency is safe.

| Crate | Used for | Contains `unsafe` |
|---|---|---|
| `serde` | State, protocol and definition encoding | To be recorded |
| `postcard` | Compact snapshot encoding | To be recorded |
| `toml` | Definition files | To be recorded |
| `proptest` | Property tests, development only | To be recorded |
| `serde_json` | Structured values for JavaScript | Yes |
| `wasm-bindgen` | JavaScript interface of `sim-wasm` only | Yes |

## `wasm-bindgen`

`sim-wasm` keeps `forbid(unsafe_code)`. The macros generate `unsafe` code for the calls between JavaScript and WebAssembly, and the compiler does not apply the project's lint to code from an external macro. The memory safety of that layer therefore rests on `wasm-bindgen`.

The version is pinned to 0.2.129, because the `wasm-bindgen` program on the build machine must have the same version as the crate. Change both together.
