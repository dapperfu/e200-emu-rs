# SIL protocol

Version 1. The protocol controls one simulation. `crates/sim-protocol` implements it without I/O, `crates/sim-native` carries it over sockets. [protocol.schema.json](protocol.schema.json) is the exact definition of every message and is generated from the code. This page describes what the schema cannot.

## Messages

A message is one JSON object in UTF-8. On TCP and Unix sockets each message is one line that ends with LF or CR LF. On WebSocket each text message is one object without a line end.

```
{"v":1,"id":"1","op":"HELLO","params":{"versions":[1]}}
{"v":1,"id":"1","ok":true,"result":{"version":1, ...}}
{"v":1,"id":"2","op":"RUN_UNTIL","params":{"until":"9007199254740993"}}
{"v":1,"id":"2","ok":true,"result":{"time":"9007199254740993","state":"paused","stop":{"reason":"time_reached"},"instructions":[{"device":"dut","core":0,"retired":"120345"}]}}
{"v":1,"id":"3","op":"OBSERVE","params":{"endpoints":["dut.PZ9"]}}
{"v":1,"id":"3","ok":false,"error":{"code":"unknown_name","message":"unknown name 'dut.PZ9'"}}
```

- `v` is the protocol version. `id` is a string of 1 to 128 bytes chosen by the client. The reply repeats it, or has `null` when the request had no readable id.
- `params` may be left out when the operation needs none.
- Unknown members, duplicate members and unknown operations are errors.
- **Times, counts, sequence numbers, cursors and microvolts are decimal strings.** A JSON number in their place is an error, because JavaScript numbers are exact only up to 2^53. Times are picoseconds of virtual time.
- Addresses, core numbers and CAN identifiers are JSON numbers, since they fit in 32 bits.

HELLO comes first. The client lists the versions it speaks, and the reply holds the version, the operations and the limits.

## Operations

| Operation | Effect |
|---|---|
| `HELLO` | Agrees on a version. Reports limits, live interfaces and how the previous connection ended |
| `CONFIGURE` | Builds a new simulation. `unavailable` on servers with a fixed one |
| `LOAD` | Loads firmware, as segments (`image`) or as a file (`file`) if HELLO says `load_file`. Possible before the first run after power-on or `RESET` |
| `LIMITS` | Limits of the server and of the simulation |
| `DESCRIBE` | Configuration, cores, endpoints, nets, CAN networks, capabilities, operations |
| `READY` | State, time, last stop reason, instruction counts |
| `RESET` | Power-on reset of one device or all. Virtual time goes on |
| `CONNECT`, `DISCONNECT` | Joins endpoints to a net, or removes one |
| `DRIVE`, `RELEASE` | Sets or removes the contribution of a named `source` at an endpoint, now or `at` a time |
| `WAVE` | Schedules many drives on one or more endpoints |
| `FAULT` | Applies a named fault, or removes it with `{"kind":"clear"}`. `memory_cell` makes one or two bits of an SRAM or flash doubleword wrong. That is a faulty cell and not a write. `clear` does not repair it, and `READY` lists it under `memory_cell_faults`. `core` makes bits wrong inside core 0 (`main`) or its `checker`, see below |
| `STEP` | Retires `count` instructions on one core, one by default. Everything else runs along in virtual time |
| `RUN_UNTIL` | Advances to the time `until`, or by `for`. Events at exactly that time are included |
| `PAUSE` | Ends a run, see below |
| `OBSERVE` | States of endpoints. Time does not advance |
| `CAPTURE`, `EDGE_BATCH` | Starts recording endpoints, and reads the recorded edges |
| `CAN_SEND`, `CAN_RECEIVE` | Queues a frame, and reads completed frames from a cursor |
| `SNAPSHOT`, `RESTORE` | Returns the state, or keeps it in the server under a name until the client leaves. Restores either |
| `COVERAGE` | Execution counts of the chosen categories |
| `TRACE_SELECT`, `TRACE` | Chooses what is traced, and reads events from a cursor |

The protocol cannot write guest memory or registers. That is left to the debugger, which strict mode restricts.

**Signals.** An observed state is `low`, `high`, `high_z` or `unknown`. Contention is a separate flag. An endpoint that names an LED of the board also has `led`: `on`, `off` or `unknown`. A drive is `released`, `low`, `high`, `unknown` or `analog` with `microvolts`. Its `strength` is `strong` unless another one is given: `resistor` is a pull outside the chip, and `weak` is one as inside a pad. The stronger one decides.

`resistor` was added within version 1. A client that does not know it still reads every message, because the server only reports the drive of a pad, which is `strong` or `weak`. A server from before that change answers `invalid_params`.

**Unmodeled registers.** `allow_unmodeled` lists address ranges as `start` and `end`. Both addresses are part of the range.

**Lockstep.** A device in `CONFIGURE` can have `lockstep`: `off` (default), `on` or `disabled`, and `lockstep_delay` in core clock cycles. A `core` fault has `device`, `core`, `target`, `mask`, `mode` (`flip`, `stuck_high` or `stuck_low`) and `after_instructions`. `target` is `r0` to `r31`, `pc`, `lr`, `ctr`, `cr`, `xer`, `msr`, `acc`, `spefscr` or `sprN`, or `address`, `write_data` or `read_data` of the next access that has the bits. `READY` lists the faults under `core_faults`, each with its `outcome`: `waiting`, `not_compared`, `no_effect`, `hidden` or `detected`. It lists the state of each checker that is not off under `lockstep`. Both fields are absent when empty. They were added within version 1, and an older server answers `invalid_params`.

**CAN frames and trace events.** `lost` in the answers of `CAN_RECEIVE` and `TRACE` counts records that were dropped before they were read, as for edges.

**Edges.** `seq` counts every captured edge of the simulation. `EDGE_BATCH` reads from `cursor` and returns `next`, the cursor for the next call. `more` says that further edges are ready. `lost` counts edges that the capture buffer dropped before they were read, so nothing is lost silently. `from` and `to` limit the times. After `RESTORE` the edges of the restored state are valid, so start again from an old cursor or 0.

**CAN.** `data` is hexadecimal. A remote frame has as many zero bytes as its length code says.

## Errors

| Code | Meaning |
|---|---|
| `malformed` | Not UTF-8 or not JSON |
| `invalid_request` | Not a request object |
| `too_large` | The request or its reply exceeds the size limit |
| `unsupported_version`, `hello_required` | Version handling |
| `unknown_operation`, `invalid_params`, `unknown_name` | The request is wrong |
| `invalid_state` | Not possible now, such as a run before `LOAD` |
| `time_in_past` | The time is before the current virtual time |
| `limit_exceeded` | A count exceeds a limit |
| `strict` | Strict mode forbids it |
| `unavailable` | This server or simulator does not provide it |
| `snapshot_rejected` | Damaged, or from another configuration |
| `busy` | Another client is connected |
| `internal` | A fault in the simulator |

A request that fails changes nothing, with two exceptions that the error reports. A run that fails after it advanced gives the `time` it reached. A `WAVE` is checked completely before its first point is scheduled. If the simulation still refuses a point, `committed` is the number of points already scheduled.

A run that ends early is not an error. Check `stop.reason`: only `time_reached` for `RUN_UNTIL` and `step_done` for `STEP` mean that the request was carried out in full. `resource_limit` names the limit in its `message`. With the state `completed`, the time or the instructions of the configuration are used up, and no further run is possible.

## Order and long runs

- One client controls the simulation at a time, over any listener of the server. Others get `busy` and are disconnected. On WebSocket they get HTTP status 503.
- Requests run one at a time in the order received. A client may send several without waiting.
- `PAUSE` is the exception. It overtakes waiting requests and ends the active run, or the next one if none has started. The run's reply comes first, then the reply to `PAUSE`. Where the run stops depends on the host, so use it interactively and not in tests.
- A long run is cut into slices of virtual time. Between slices the server looks for `PAUSE` and for a lost connection. Slices end at fixed times that do not depend on the host.

## Connections

- The simulation keeps its state when a client leaves. The next client finds in `previous` which run was interrupted, which requests were discarded and whether captured edges were left unread.
- The end of the input counts as a disconnect. Keep the connection open until the last reply has arrived.
- A run that is interrupted by a disconnect stops at the end of its slice and stays `paused` there.

## Limits

These are the defaults. `HELLO` and `LIMITS` report the actual values.

| Limit | Value | Beyond it |
|---|---|---|
| Request | 16 MiB | `too_large`, and the connection goes on. WebSocket closes with code 1009 |
| Reply | 16 MiB | `too_large`. Ask for fewer edges, or keep the snapshot in the server |
| Waiting requests | 64 | The server stops reading, so the client's writes block. A disconnect is noticed later |
| Edges, frames or events in one reply | 16384 | `limit_exceeded` |
| Points in one `WAVE` | 65536 | `limit_exceeded` |
| Kept snapshots | 16 | `limit_exceeded` |
| Time for the client to take a reply | 30 s | Counts as a disconnect |

## Security

**No listener authenticates its clients or encrypts.** Whoever can connect controls the simulation.

- TCP and WebSocket bind to loopback addresses unless the caller passes `Exposure::AnyAddress`. Every user of the computer can connect to a loopback port. For access from elsewhere, use an SSH tunnel.
- The Unix socket file gets mode 0600 right after it is created. Put it in a directory that only you can enter.
- Any web page can try to open a WebSocket to your computer. The server therefore refuses a connection with an `Origin` header unless that origin was listed.
- The protocol gives no access to host files. Firmware and snapshots travel inside the messages.

## Host CAN bridge

`sim_native::can` can join a simulated CAN network to a Linux SocketCAN interface, and with `sim_native::broker` to an interface of the vcan-gui broker, which also runs on Windows. It is off unless a program creates it, and it never creates or configures an interface.

- Only `vcan` and `vxcan` interfaces, and interfaces that the broker calls virtual, are accepted by default. A physical interface needs `HostCan::PhysicalAllowed`, because frames then reach real hardware. A `vcan` interface can itself be routed to hardware by `cangw` or another program, which the bridge cannot see.
- A frame from the host enters the simulation 1 ns of virtual time after the slice in which it was read. This depends on the host, so **a run with a live bridge is not repeatable**. The program that attaches a bridge lists it in `Options::live_interfaces`, and `READY` then reports `reproducible: false`.
- Admitted frames can be recorded, one JSON object per line. `replay` schedules a recording at the same virtual times, which makes the run repeatable without the interface. Do not restore snapshots while recording.
- Frames that come from outside, also those from `CAN_SEND`, are not forwarded to the host.
- The bridge counts frames that either side refused. The kernel can drop frames when its receive buffer is full, and the bridge cannot see that.
- The flags `brs` (bit rate switch) and `esi` (error state indicator) of CAN FD frames are kept in both directions. The broker clears `esi` of frames that it sends.

On systems other than Linux `SocketCan::open` fails with `Unsupported`.

## Clients

`clients/python` has a client for Python. In Rust, use `SimControl` in the same process or any JSON library over a socket.

To test a client, run `cargo run -p sim-native --example sil_fake -- --tcp 127.0.0.1:0`. It speaks the full protocol over a scripted stand-in that executes no firmware.
