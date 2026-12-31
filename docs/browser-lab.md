# Browser laboratory

A page that runs the simulator in the browser. The engine is the same Rust code as in the native build, compiled to WebAssembly. There is no server part.

**State of this build:** the page works with the scripted demo only. The device model, the ELF and DWARF reader and the scenario engine are not connected yet. The page says so when you try to use them, and lists them under Model scope.

## Build and open

You need the `wasm32-unknown-unknown` target, `wasm-pack` and `wasm-bindgen` 0.2.129.

```sh
wasm-pack build crates/sim-wasm --mode no-install --target web --out-dir ../../web/pkg
python3 -m http.server 8080 --bind 127.0.0.1 --directory web
```

Then open `http://127.0.0.1:8080/`. A file URL does not work, because browsers do not start module workers from files.

`wasm-pack` itself looks online for a newer version of itself. It is not needed at run time.

## Use

1. Select a board or a bare package, the fidelity and strict mode, then **Create**.
2. **Load ELF**, or drop the file on the page. Loading creates the simulation if there is none.
3. **Run**, **Pause**, **Step**, **Reset**, or **Run for duration** with a time such as `1.5 us`.

| View | Content |
|---|---|
| Core | Registers, disassembly or source, breakpoints and watchpoints. Select a register to change it. |
| Board | Lamps, switches, potentiometers and every connector and package pin with its state. Select a pin to drive or record it. |
| Wiring | Connections between endpoints, and faults |
| CAN | Frames of one network, filter by identifier, send a frame |
| Memory | Hexadecimal view and write |
| Scenario | Text with checking while you type, run and results |
| Export | VCD, results as JSON, snapshots |
| Model scope | What the model covers, jumpers, gaps in the references |
| Logic analyzer | Recorded channels, two cursors, measurements |

Pin states are `0 low`, `1 high`, `Z open`, `X unknown`, a voltage, or `CONFLICT` when drivers disagree. Endpoint names omit the device prefix `dut.` where that is clear.

**Pace** limits a run to real time or a fraction of it. It changes only how long you wait, not the result.

Source text is not in an ELF file. The source view names the file and asks you to add it.

### Evidence

The Evidence field says whether a run can count. A register or memory write by the debugger makes it not qualifying, so the page asks before each one. In strict mode the page refuses such writes. The scripted demo never qualifies.

### When the simulation stops with "unsupported behavior"

The firmware used something that is not modeled. The simulator stops rather than guess. The message names it.

## Privacy

Firmware, traces and scenarios stay in the browser. The page has no upload function and loads nothing from another host. Its content policy allows connections only to the server it came from. That policy does not cover the worker, which takes its policy from server headers, so tests check that no script uses a network interface.

## Structure

| File | Role |
|---|---|
| `crates/sim-wasm/src/lab.rs` | The session: all operations in plain Rust, tested natively |
| `crates/sim-wasm/src/bind.rs` | The JavaScript interface |
| `crates/sim-wasm/src/backend.rs` | Everything that other crates provide |
| `crates/sim-wasm/src/demo.rs` | The scripted demo |
| `web/js/worker.js` | Runs the session in parts of about 8 ms, so that it can answer between them |
| `web/js/client.js` | Calls into the worker |
| `web/js/wave.js`, `format.js` | Waveform data and text formats, without a page |
| `web/js/*.js` | The views |

The worker takes `{id, method, args}` and answers `{id, result}` or `{id, error}`. The methods are those of `Lab` in `bind.rs`.

- Times and counts are decimal strings. Edge batches are `BigUint64Array` and `BigInt64Array`.
- An error is an object with `kind` and `message`. The kinds follow `ControlError`.
- After a panic the engine is unusable. The page reports the message and starts a new worker for the next simulation.

### Connecting the missing parts

Change only `backend.rs`, then remove the matching line from `gaps`:

| Function | To be provided by |
|---|---|
| `build` | the simulation of `sim-board` |
| `load_elf`, `Program` | `e200-debug` |
| `check_scenario`, `run_scenario` | `sim-scenario` |
| `vcd` | `sim-trace`, in place of the small writer here |

## Tests

```sh
cargo test -p sim-wasm
node --test web/test/*.mjs
```

The first runs the session natively and checks that the page has no outside address, no network call and no reference to a missing element. The second tests the time formats, the measurements and the WebAssembly package. It needs Node.js 22 or later.
