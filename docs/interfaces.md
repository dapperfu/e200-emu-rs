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
