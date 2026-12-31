# Moving from qemu-eabivle-sil

`qemu-eabivle-sil` talks to a QEMU fork with "e200 SIL JSON Lines version 2". This page maps that workflow to the [SIL protocol](protocol.md) of e200-sim. It is based on the user documentation of `qemu-eabivle-sil` (`README.md` and `docs/`, checked 2026-12-30), not on its source. Details that the documentation leaves open are marked.

**The two protocols are not compatible.** There is no adapter. A version 2 `HELLO` gets the error `invalid_request`.

## What is different

| | Version 2 | e200-sim |
|---|---|---|
| Transport | Unix socket given to QEMU | Unix socket, TCP, WebSocket, or in process |
| Lifecycle | Separate QMP socket | Same connection: `RESET`, `RUN_UNTIL`, `PAUSE`, `READY` |
| Envelope | `v`, `type`, `seq`. Replies carry `ref` | `v`, `id`, `op`, `params`. Replies repeat `id` |
| Direction | The simulator also sends messages on its own | The server only replies. Edges are read, not pushed |
| Time | Nanoseconds in `t` | Picoseconds, as decimal strings. Multiply by 1000 |
| Longest line | 65536 bytes with the line end | 16 MiB by default, see `LIMITS` |
| Free-running mode | Yes | No. Time advances only on request |
| Names | `conns`, `nets`, `parts` and `pads` of `READY` | `endpoints` and `nets` of `DESCRIBE`, such as `dut.PA4` |
| Configuration check | `map_hash` in `HELLO` | Compare `config` of `DESCRIBE` |
| Strict mode | Waits for `HELLO`, and stops when the client leaves | `strict` in the configuration rejects unmodeled behavior. Time never runs without a request |
| Lost client | `on_disconnect`: halt, release or ignore | The run stops and drives stay. The next client is told, and can `RELEASE` or `RESET` |

## Messages

| Version 2 | e200-sim |
|---|---|
| `HELLO`, `READY` | `HELLO` for the version, `DESCRIBE` for the inventory, `READY` for the state |
| `RESET`, `RESET_DONE` | `RESET` and its reply |
| `CONTINUE`, `SYNC` | `RUN_UNTIL` and its reply |
| `DRIVE` | `DRIVE`, with a `source` name. `RELEASE` ends the contribution |
| `SAMPLE`, `SAMPLE_RESULT` | `OBSERVE` |
| `OBSERVE` (pushed) | `CAPTURE` once, then `EDGE_BATCH` |
| `EDGE_BATCH` (pushed) | `EDGE_BATCH` as a request |
| `WAVE` | `WAVE` |
| `FAULT` | `FAULT`, with a name to remove it by |
| `WIRE` | `CONNECT`, `DISCONNECT`. The version 2 documentation lists `WIRE` without describing it, so check its use |
| `ACK`, `ERROR` | `"ok": true`, or `"ok": false` with a code |
| `DIAG` | `stop` in the run reply, for behavior that is not modeled |
| `PWM_CONFIG` | None. QEMU refused it too |

`OBSERVE` changes its meaning. In version 2 it is an event that the simulator sends. Here it is a question about the present state.

## Lockstep

Version 2 advances by `quantum_ns` on each `CONTINUE`. Here each request gives its own end, so the quantum may change from step to step.

```
{"v":1,"id":"7","op":"RUN_UNTIL","params":{"for":"1000000"}}
```

This advances 1000 ns. The reply arrives when that time is reached, and it includes all events at exactly that time. Time then stands still until the next run, so inputs set between two runs take effect at that boundary. A `DRIVE` for an earlier time is an error, as the old harness loop also avoided.

Always check `stop.reason`. Anything but `time_reached` means that the run ended early.

Several controllers can be devices of one simulation. They then share one clock, and signals between them need no quantum. With separate simulations, use the old loop: run all to the boundary, observe, drive, repeat.

## Edges

```
{"v":1,"id":"1","op":"CAPTURE","params":{"endpoints":["dut.PA4","dut.PB0"]}}
{"v":1,"id":"2","op":"RUN_UNTIL","params":{"for":"100000000"}}
{"v":1,"id":"3","op":"EDGE_BATCH","params":{"cursor":"0"}}
```

Each edge has its own time, endpoint and state, so there is nothing to expand. Send `next` as the next `cursor`. A growing `lost` replaces the check for gaps in the sequence numbers.

| Version 2 capture | e200-sim edge |
|---|---|
| `simulation_time_ns` | `time`, in picoseconds |
| `pin`, `id` | `endpoint` |
| `value` 0, 1 | `state`: `low`, `high`, `high_z`, `unknown` |
| `uv` | `microvolts`, as a string |
| `contention` | `contention` |

## Waveforms

The old client chose between timed `DRIVE`s and a compact `WAVE`, because the bridge queued at most 4096 deferred drives. Here `WAVE` is a list of points, each with a time and a drive. One request takes 65536 points on any number of endpoints by default, and the simulation's `queued_events` limit applies as well. There are no built-in shapes. Compute sine, ramp or PWM points in the client. The version 2 documentation does not describe the fields of its `WAVE`, so this mapping covers the purpose and not each field.

Points of one endpoint must increase in time and must not lie in the past. If one point is wrong, none is scheduled.

## CAN

QEMU connected CAN to a host interface, whose timing came from the host. Here CAN networks are part of the simulation. `CAN_SEND` and `CAN_RECEIVE` use virtual time. The [host CAN bridge](protocol.md#host-can-bridge) replaces the `vcan` connection where other tools need it.

The old `can-encoder`, which drove CAN waveforms on the pads, has no counterpart in the protocol.

## Python

`qemu_sil.ServeClient` sent `drive`, `get`, `capture`, `release`, `time` and `run` to a separate `serve` process. `e200_sil.Client` connects to the simulator itself.

| `serve` operation | `e200_sil.Client` |
|---|---|
| `drive`, `release` | `drive()`, `release()` |
| `get` | `observe()` |
| `capture` | `capture()`, then `edges()` |
| `time` | `ready()["time"]` |
| `run` | `run_for()`, `run_until()` |
