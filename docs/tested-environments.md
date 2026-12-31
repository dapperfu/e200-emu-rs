# Tested environments

For version 0.1.0. This page lists only what a document of this repository records or what was run for the [examples](examples.md) on 2026-12-31. Everything that is not listed is untested. Untested does not mean that it fails.

The runs for this page were made on one computer. The repository has no record of a test on Windows or macOS, or on a processor other than x86-64.

| Part | Tested | Untested |
|---|---|---|
| Operating system | Linux Mint 27 on x86-64 | Other Linux distributions, Windows, macOS |
| Rust | 1.98.1 | Every other version. `Cargo.toml` states 1.90 as the lowest, without a record of a build with it |
| WebAssembly build | `wasm-pack` 0.15.1, `wasm-bindgen` 0.2.129 | Other versions |
| WebAssembly engine | `wasmi`, an interpreter, for the comparison with the native build ([verification.md](verification.md)) | |
| Browser | Chrome 156, engine Blink: example 8, by hand | Firefox, Safari and all others |
| Web page tests | | `node --test`. Node was not installed |
| Python client | Python 3.14.4 | 3.10 to 3.13, which should work according to the [client](../clients/python/README.md) |
| MATLAB | | The [client](../clients/python/README.md) describes its use, without a test |
| Debuggers | LLDB 14.0.6, and `tools/firmware/rsp.py` ([debugging.md](debugging.md)) | A GDB with PowerPC support. GDB 17.1 for x86 did the handshake only |
| Firmware compiler | clang 24.0.0git with VLE support ([acceptance.md](acceptance.md)) | Other compilers |

## Automatic checks on the server

`.github/workflows/ci.yml` uses Ubuntu 24.04 and Rust 1.98.1. [verification-status.toml](../reqs/verification-status.toml) records that it has not run on the server. So Ubuntu counts as untested.

## For each release

Run the tests, the examples and the browser example again, then update the version and the table. Name a system here only after a run on it.
