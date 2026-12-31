# Internal interfaces

The types below are shared contracts. Changing one affects several subsystems, so a change is agreed first.

| Contract | Where | Used by |
|---|---|---|
| `SimTime`, `Rate`, `TickClock`, `Scheduler`, `Phase` | `sim-kernel` | everything with time |
| `Logic`, `Drive`, `Level`, `Strength` | `sim-nets/src/signal.rs` | peripherals, pads, nets, boards, traces |
| `Bus`, `Attrs`, `BusError`, `Width` | `e200-memory/src/bus.rs` | cores, DMA, peripherals, devices |
| `InsnDef`, `Op`, `Handler`, `ExecEnv`, `CpuState`, `Exception`, `Flow` | `e200-isa` | instruction semantics, core |
| `Peripheral`, `Ctx`, `Effect` | `sim-peripherals/src/contract.rs` | peripheral models, devices |
| `SimControl` and its types | `sim-mcu/src/control.rs` | debugger, scenarios, protocol, browser, CLI |

`sim-mcu/src/fake.rs` holds `FakeSim`, a scripted `SimControl` that runs no code. The real implementation is in `sim-board`.

## Data flow

A core executes an `Op` through `ExecEnv`, which the core implements over `Bus`. A device implements `Bus`, decodes the address and calls a `Peripheral`. The peripheral returns `Effect`s. The device applies them in order: it schedules events, updates pad outputs, routes interrupts, DMA requests and triggers, and performs bus master transfers.

Peripheral outputs reach a net only through the pad multiplexer and pad cell. Net changes reach a peripheral only through the pad input buffer and input multiplexer.

## Time

- `SimTime` is a 64-bit count of picoseconds. Overflow is an error.
- Clock edges are computed from an epoch with `TickClock`, never by adding a rounded period.
- A model computes counter values from elapsed time when it is read, and schedules only the events it needs.
- An advance to time `t` includes events at exactly `t`.
- `Phase` orders events that share a timestamp.
- `Peripheral::clock_changed` carries a rate and no epoch. A model takes the call time as its epoch, so its edges can differ from the clock tree by less than one period. The offset is deterministic. The device also calls it when a clock is rephased at the same rate.

## Running and observing

These rules hold for every `SimControl`.

- One run and the same run cut into parts give the same state, the same snapshot and the same ordered events.
- [States](#states) says when a run is possible and how it ends.
- `TimeReached` and `InstructionLimit` mean that the caller got what was asked for. `ResourceLimit` means that a limit of the configuration came first, and its message names the limit.
- `observe` gives `led` for an endpoint that names an LED of the board, such as `dut.LED_RED`: `On`, `Off`, or `Unknown` for an unknown or analog level and in contention. An LED without a driver is off.
- `run_instructions` for a core that waits returns `TimeReached` at `until`. `step` gives such a core one second of virtual time.
- A breakpoint stops before the instruction. The next run starts with that instruction and does not stop there again.
- Breakpoints survive a reset, a `load` and a `restore`. They are not part of a snapshot.
- `capture` records changes only. `observe` gives the state at the start.
- `edges`, `can_frames` and `trace` return `lost`, the number of records dropped after the cursor and before the first one returned.
- `allow_unmodeled` holds first and last addresses, both included.
- A program can select an output function that no model drives. A strict run then stops as unsupported. Any other run goes on and no longer qualifies, and the trace names the pad and the function. The function that a pad has from reset, such as the JTAG output TDO, does not count as a choice, so it neither stops a strict run nor disqualifies one. The run report states this rule under `limitations`. `describe` lists every connection without a model.
- ENET exchanges whole frames. Its pins carry no signals, so selecting an ENET output stops a strict run. With `strict` off the run goes on and does not qualify.
- `describe` names every FCCU fault input that never reports, with the fault it stands for.
- `resets` counts the resets after `load`, by device, kind and cause, with the first and last time. The trace notes each one. A pin shows a reset as a glitch only.
- `DeviceConfig::watchdog` is true for a chip without a DCF record for SWT_0. `describe` lists the other DCF records, which have no effect.
- `DeviceConfig::crystals` and `environment` replace the crystals and voltages of the board. The device definition gives the names and ranges. A value outside its range is `Invalid`, and nothing is built.
- A clock output changes at its pin only while something can notice it: a capture, an input buffer, another endpoint or a fault. `observe` after a run gives the right level in every case.
- A CAN frame from outside keeps the `source` it was sent with. Names of outside sources start with `external`.
- CAN networks are named `<device>.<name>`, with the name from the board definition, such as `dut.CAN0`, or that of the controller when the board does not connect it.

### Memory cell faults

`fault` with `FaultSpec::MemoryCell { device, address, wrong_bits }` injects an ECC error. `Bench::fault_cells` does the same.

- It makes one or two bits wrong in the doubleword that holds `address`, at the given time or now. It takes SRAM, core data memory and flash. It refuses any other address or number of bits, and two wrong bits in core data memory.
- The fault is a physical one, like a stuck pin. It changes no memory content or register, and it shows only when a master reads the doubleword. A strict run allows it.
- One wrong bit is corrected and reported. Two wrong bits give the master a bus error. Both reach the MEMU and the FCCU as on the chip.
- A write to the doubleword repairs it, also a write of equal data. An erase of the flash block, a loss of the SRAM contents and a `load` do so too. A new fault replaces the one in the same doubleword.
- The name given to `fault` has no effect here, and `fault` with `None` does not repair the cell.
- `cell_faults()` returns the faults that took place since the last `load`, as `CellFault { time, device, address, wrong_bits }`. They are also in the trace. The reports, `READY` and the browser status list them in a field of their own.

## States

| From | Call or event | To |
|---|---|---|
| any | `load` | `Ready` when every device has firmware, otherwise `Unconfigured` |
| any | `restore` | the state in the snapshot |
| any but `Unconfigured` | `reset` | `Ready` |
| `Ready`, `Paused`, `Halted` | `run_until`, `run_instructions`, `step` | `Running` during the call |
| `Running` | the requested time or count is reached, or a pause | `Paused` |
| `Running` | breakpoint or watchpoint | `Halted` |
| `Running` | `limits.time` or `limits.instructions` is used up and the run asked for more | `Completed` |
| `Running` | unsupported behavior, a fault of the simulator, or an event that finds no place in the queue | `Error` |

Any other call to run or reset is `ControlError::State` and changes nothing. Virtual time and instruction counts go on over a reset and a `load`, so after `Completed` the next run completes at once. An earlier snapshot goes back before the limit.

| Limit | When it is reached |
|---|---|
| `time`, `instructions` | The run ends in `Completed` |
| `queued_events` | An event of the simulation that finds no place ends the run in `Error`, because it is lost. A stimulus that finds no place is refused |
| `captured_edges` | The oldest edges or CAN frames go, and `lost` counts them. The run goes on |
| `guest_memory` | The configuration is refused |

## Errors

| Condition | Result |
|---|---|
| Architecture defines an exception | `Exception` variant, delivered to the guest |
| Hardware defines a bus error | `BusErrorKind::Unmapped`, `Denied` or `DataError`, delivered to the guest |
| Behavior exists on hardware but is not modeled | `Unsupported`, which stops the simulation with a diagnostic |

## Instruction inventory

`definitions/isa/*.toml` holds one `[[insn]]` table per form. `crates/e200-isa/build.rs` generates the decoder from it. A form without a `handler` is legal but unimplemented. `modes` names the encodings the form exists in, so a form that Book E and VLE share is written once.

## Device definitions

`definitions/devices`, `packages` and `boards` are read by `sim-mcu/src/definition` and `sim-board/src/definition`, which validate them. Every value carries the manual section it came from.
