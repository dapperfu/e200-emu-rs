# e200-RS: A native Rust, pin-centric e200 emulator

I would approach this as a **clean-sheet, deterministic microcontroller simulation engine**, rather than a general-purpose machine emulator like QEMU.

The e200 instruction set is only one component of the system. The actual product is a virtual microcontroller with externally accessible pins that can serve as a drop-in replacement for physical hardware in a Software-in-the-Loop (SIL) test environment.

The architecture should have four equally important components:

- **ISA emulator:** Pure Rust implementations of every supported e200 instruction.
- **MCU simulator:** Memory maps, interrupt controllers, timers, clock trees and peripherals.
- **Virtual electrical interface:** Pads, pin multiplexing, input/output buffers and external electrical nets.
- **Deterministic simulation engine:** Virtual time, event scheduling, stimulus injection, capture and replay.

Neither the instruction emulator nor the simulation engine should have dependencies on the host operating system. Native Linux, Windows, macOS and WebAssembly should all execute the same simulation engine.

## 1. High-level architecture

{{architecture}}

The fundamental distinction from QEMU is that the pad harness is **part of the simulated machine's hardware architecture**, not an external API bolted onto the GPIO subsystem.

A firmware write to a GPIO register, a FlexPWM compare event, or a change in pin multiplexing all propagate through the same pad model.

## 2. Design requirements

I would establish these as architectural requirements before writing the first instruction implementation.

| ID | Requirement |
|---|---|
| ARCH-001 | All e200 instruction semantics shall be implemented in safe Rust. |
| ARCH-002 | The simulation kernel shall compile to native and WebAssembly targets. |
| ARCH-003 | Simulation shall be independent of host wall-clock time. |
| ARCH-004 | Identical initial conditions and stimuli shall produce identical results. |
| ARCH-005 | Every supported MCU package pad shall be individually addressable by the SIL harness. |
| ARCH-006 | External stimuli shall propagate through the simulated pad, multiplexing and peripheral architecture. |
| ARCH-007 | SIL tests shall not modify guest registers or memory directly. |
| ARCH-008 | Every instruction implementation shall be traceable to an architectural requirement and reference manual. |
| ARCH-009 | Unsupported hardware behavior shall be explicitly reported. |
| ARCH-010 | Simulation state shall support serialization, restoration and deterministic replay. |
| ARCH-011 | Multiple virtual MCUs shall be capable of sharing a simulation environment. |
| ARCH-012 | Firmware shall not require SIL-specific modifications. |

That last requirement is especially important. The same production ELF flashed onto a DEVKIT should be executable inside the emulator.

## 3. Rust workspace structure

I would use a Cargo workspace with relatively strict dependency boundaries.

```text
e200-rs/
├── Cargo.toml
├── crates/
│   ├── e200-isa/
│   │   ├── src/
│   │   │   ├── decode/
│   │   │   ├── instructions/
│   │   │   │   ├── booke/
│   │   │   │   ├── vle16/
│   │   │   │   ├── vle32/
│   │   │   │   ├── spe/
│   │   │   │   ├── spe2/
│   │   │   │   ├── efpu/
│   │   │   │   └── lsp/
│   │   │   └── profiles/
│   │   └── tests/
│   ├── e200-core/
│   ├── e200-memory/
│   ├── e200-debug/
│   ├── sim-kernel/
│   ├── sim-clock/
│   ├── sim-pads/
│   ├── sim-nets/
│   ├── sim-peripherals/
│   ├── sim-mcu/
│   ├── sim-board/
│   ├── sim-trace/
│   ├── sim-scenario/
│   ├── sim-protocol/
│   ├── sim-native/
│   ├── sim-wasm/
│   └── e200-cli/
├── definitions/
│   ├── isa/
│   ├── cores/
│   ├── devices/
│   ├── packages/
│   └── boards/
├── requirements/
├── references/
├── tests/
│   ├── isa/
│   ├── peripherals/
│   ├── differential/
│   ├── integration/
│   └── hardware/
├── firmware/
├── scenarios/
└── web/
```

| Crate | Responsibility |
|---|---|
| `e200-isa` | Instruction decoding and execution semantics |
| `e200-core` | CPU state, exceptions, SPRs, privilege and execution |
| `e200-memory` | Address translation, protection and memory transactions |
| `sim-kernel` | Deterministic discrete-event simulation |
| `sim-clock` | Clock domains, prescalers and clock gating |
| `sim-pads` | Silicon I/O pad behavior |
| `sim-nets` | External wiring and electrical signal resolution |
| `sim-peripherals` | Reusable peripheral IP models |
| `sim-mcu` | Device-specific MCU composition |
| `sim-board` | DEVKITs, connectors, LEDs, buttons and external components |
| `sim-trace` | VCD capture, instruction traces and event recording |
| `sim-scenario` | Test execution and assertions |
| `sim-protocol` | External SIL communications contract |
| `sim-native` | SocketCAN, Unix sockets, TCP and native adapters |
| `sim-wasm` | Browser and WebAssembly bindings |

The instruction emulator should have no knowledge of the MCU being simulated. Likewise, FlexPWM should have no knowledge of which e200 core is executing the firmware.

## 4. Implementing the e200 ISA

### 4.1 One implementation per architectural instruction

I would avoid duplicating instruction semantics between cores. Instead, implement each architectural instruction once and define which core profiles support it.

```text
instructions/
├── integer/
│   ├── add.rs
│   ├── addc.rs
│   ├── adde.rs
│   ├── subf.rs
│   └── mullw.rs
├── branch/
├── load_store/
├── condition/
├── system/
├── synchronization/
├── cache/
├── vle16/
├── vle32/
├── spe/
├── spe2/
├── efpu/
└── lsp/
```

Different instruction encodings can share execution primitives where their architectural semantics are identical.

For example:

{{arithmetic}}

Each instruction handler remains responsible for its particular register decoding, flags and side effects.

### 4.2 Instruction definitions

Maintain machine-readable instruction definitions from which the decoder, documentation and coverage reports are generated.

```toml
# Illustrative instruction metadata

[instruction.se_add]
encoding = "vle16"
width_bits = 16
category = "integer"
handler = "execute_se_add"
privileged = false
requires = ["vle"]
requirement = "ISA-VLE16-SE-ADD"
reference = "VLEPEM"
```

The complete entries would additionally contain encoding masks, operand fields, reserved bits, register constraints and applicable core profiles.

Your existing LLVM PowerPC e200 EABI work could supply a starting inventory of instructions, encodings and core feature relationships. However, the emulator should independently validate those definitions against the architecture manuals rather than treating LLVM as the specification.

### 4.3 Safe Rust instruction implementation

An illustrative implementation of the core arithmetic operation behind `se_add`:

```rust
#![forbid(unsafe_code)]

pub fn execute_se_add(
    cpu: &mut CpuState,
    rx: Gpr,
    ry: Gpr,
) -> Result<(), Exception> {
    let a = cpu.read_gpr32(rx);
    let b = cpu.read_gpr32(ry);

    cpu.write_gpr32(rx, a.wrapping_add(b));

    Ok(())
}
```

Instruction fetching, PC advancement, interrupt handling and virtual-time accounting belong to the execution engine, not each individual arithmetic function.

Explicit wrapping arithmetic, checked memory accesses and controlled bit operations are essential. Guest integer overflow should never accidentally become a Rust panic.

### 4.4 Core profiles

Do not model all e200 variants as interchangeable PowerPC processors. Even variants within the z4 family differ in available extensions, GPR widths, memory protection and other capabilities.

NXP's AN4802 specifically documents these differences, including the predominantly VLE-only MPC57xx implementations. [AN4802](https://www.nxp.com/docs/en/application-note/AN4802.pdf)

| Core family | Target implementation |
|---|---|
| e200z0 / z0h | Compact VLE instruction subset |
| e200z1 | Applicable Book E and VLE support |
| e200z2 | Core-specific VLE and system facilities |
| e200z3 | Applicable Book E, VLE and SPE facilities |
| e200z4 | Revision-specific VLE, SPE, LSP and EFPU facilities |
| e200z6 | Applicable Book E, VLE and SPE facilities |
| e200z7 | Revision-specific VLE, Book E and DSP extensions |

I would define explicit core profiles down to the actual instantiated variant.

```rust
pub struct CoreProfile {
    pub name: &'static str,
    pub gpr_width: GprWidth,
    pub booke: bool,
    pub vle: bool,
    pub spe: bool,
    pub spe2: bool,
    pub lsp: bool,
    pub efpu: bool,
    pub memory_protection: ProtectionModel,
    pub exception_model: ExceptionModel,
}
```

For your existing hardware, the initial targets should be:

| MCU | Core |
|---|---|
| MPC5744P Rev 2 | e200z4251n3 |
| MPC5744P checker | e200z424 |
| MPC5748G | 2 × e200z4204n3 |
| MPC5748G | 1 × e200z210n3 |

These specific instantiations are documented in AN4802. The MPC5744P checker is not an independently programmable application core. [AN4802](https://www.nxp.com/docs/en/application-note/AN4802.pdf)

### 4.5 Instruction execution pipeline

{{pipeline}}

VLE decoding must account for both 16-bit and 32-bit instruction formats. On cores supporting both VLE and traditional Book E encoding, the applicable memory attributes also determine the instruction encoding mode.

## 5. First-class pad harness

This is where I would make the largest architectural departure from QEMU.

A GPIO channel, a silicon pad, a package pin and a DEVKIT connector pin are four distinct objects. They should never be treated as synonyms.

{{pad}}

Consider an MCU pad that can be configured for GPIO, FlexPWM or another peripheral.

The test harness does not care which functionality firmware selects. It observes the resulting electrical signal at the pad.

If firmware configures the wrong pin multiplexer, the test fails, just as it would on actual hardware.

### 5.1 Electrical pad state

```rust
pub enum Logic {
    Low,
    High,
    HighImpedance,
    Unknown,
}

pub enum DriveStrength {
    Weak,
    Strong,
}

pub enum DriverMode {
    PushPull,
    OpenDrain,
    HighImpedance,
}

pub struct PadState {
    pub input_enabled: bool,
    pub output_enabled: bool,
    pub output_mux: SignalId,
    pub driver_mode: DriverMode,
    pub pull: PullConfiguration,
    pub resolved_level: Logic,
    pub voltage_uv: Option<i32>,
}
```

The pad model should eventually support:

| Feature | SIL purpose |
|---|---|
| Digital input/output | GPIO testing |
| High impedance | Tri-state verification |
| Pull-up and pull-down | Unconnected inputs |
| Open drain | Shared signal and bus testing |
| Multiple drivers | Contention detection |
| Analog voltage | ADC stimulus |
| Input filtering | Glitch rejection |
| Hysteresis | Input threshold behavior |
| Output propagation delay | Timing-sensitive tests |
| Disconnection | Broken-wire fault injection |
| Short circuit | Electrical fault scenarios |
| Stuck-high / stuck-low | Diagnostic verification |

Initially, this should be a discrete electrical model, not a SPICE replacement.

### 5.2 External net resolution

Rather than directly assigning a value to a pad, each external component contributes a drive state to a net.

{{resolution}}

This is a simplified four-state digital resolution model. It illustrates how the harness can detect electrical conditions that a conventional GPIO injection interface would miss.

## 6. Deterministic simulation engine

The entire simulation should operate as a discrete-event system.

```rust
pub struct SimTime(pub u128); // Picoseconds

pub struct ScheduledEvent {
    pub time: SimTime,
    pub phase: EventPhase,
    pub sequence: u64,
    pub event: Event,
}

pub enum Event {
    CoreStep(CoreId),
    ClockEdge(ClockId),
    TimerCompare(TimerId),
    PadDrive(PadId, DriveState),
    NetResolve(NetId),
    InputSample(PadId),
    InterruptAssert(IrqId),
    AdcComplete(AdcId),
    ExternalStimulus(StimulusId),
}
```

The scheduler orders events using virtual time, a deterministic event phase and an explicit sequence number. Clock domains should retain fractional timing using rational accumulators rather than repeatedly rounding their periods.

### Simulation time versus wall time

The emulator should not use `std::thread::sleep()` to implement a 1 ms FreeRTOS tick.

The timer should expire when 1 ms of **simulated time** has elapsed, regardless of whether the host takes 100 microseconds or 100 milliseconds to perform the simulation.

{{clock}}

### Timing fidelity levels

I would expose three execution modes rather than making cycle accuracy a prerequisite for the entire project.

| Mode | Timing model | Purpose |
|---|---|---|
| Functional | Deterministic nominal instruction timing | Application logic and regression testing |
| Instruction-timed | Instruction-specific execution latency and modeled bus timing | Interrupts, PWM, communication and scheduling |
| Cycle-accurate | Pipeline, cache, contention and microarchitectural behavior | Detailed hardware timing analysis |

The initial release should target **instruction-timed SIL**.

Cycle accuracy, particularly for dual-issue cores, is a substantially more difficult undertaking and should not block useful functional SIL capabilities. Timing-sensitive tests should declare their required fidelity level.

## 7. Virtual microcontroller composition

A microcontroller should be a declarative composition of reusable IP blocks.

```toml
[device]
name = "MPC5744P"
revision = "2.0"

[[cores]]
id = 0
profile = "e200z4251n3"

[[peripherals]]
name = "SIUL2"
model = "nxp.siul2"

[[peripherals]]
name = "FlexCAN0"
model = "nxp.flexcan"

[[peripherals]]
name = "FlexPWM0"
model = "nxp.flexpwm"

[[peripherals]]
name = "INTC"
model = "nxp.intc"
```

The actual definitions would include register addresses, reset values, interrupt connections, DMA requests, clock domains and pad routing.

### Reusable peripheral models

| Peripheral | Priority | External interfaces |
|---|---|---|
| SIUL / SIUL2 | P0 | Digital and analog pads |
| INTC | P0 | Internal interrupts |
| MC_ME / MC_CGM | P0 | Reset and clock domains |
| PIT | P0 | Internal timer events |
| Flash / SRAM | P0 | Memory bus |
| FlexCAN | P1 | CAN TX/RX |
| FlexPWM | P1 | PWM and fault inputs |
| ADC | P1 | Analog inputs |
| eTimer | P1 | Capture, compare and counter pins |
| LINFlexD | P1 | UART / LIN TX/RX |
| SWT | P1 | Watchdog reset |
| STM | P1 | System timer |
| DSPI | P2 | Clock, data and chip select |
| I²C | P2 | Open-drain clock/data |
| eDMA | P2 | Internal bus transactions |
| Ethernet | P3 | PHY or modeled MAC interface |
| FCCU | P3 | Fault reporting and safety reactions |

Priorities here are implementation priorities, not safety classifications.

A peripheral model should implement the actual documented register behavior, including read-only fields, write-one-to-clear bits, interrupt flags, shadow registers and synchronization behavior.

Simply storing values written to an MMIO address is insufficient.

## 8. Board and system simulation

The same MCU can be instantiated on different boards. The board definition maps the silicon pads through the package to connectors and external components.

For example:

```text
MPC5744P
    └── Package
         └── DEVKIT-MPC5744P
              ├── J1
              ├── J2
              ├── J3
              ├── J4
              ├── RGB LED
              ├── User switches
              ├── Potentiometer
              └── CAN transceivers
```

### Multiple virtual ECUs

{{multi_ecu}}

This creates an opportunity beyond single-ECU emulation. An entire distributed embedded control system could run inside one process, including the plant, multiple firmware applications and their communication networks.

CAN could have two supported fidelity levels: a frame-level bus model for fast application testing and a bit-level transceiver model for arbitration, error injection and physical signal timing tests.

## 9. SIL test scenario language

I would make scenario execution a native feature rather than requiring an external Python process for every test.

```yaml
name: pwm_fault_shutdown
device: MPC5744P
board: DEVKIT-MPC5744P
firmware: controller.elf

duration: 100ms
timing: instruction-timed
strict: true

nets:
  pwm:
    connect: [dut.PWM_OUT, analyzer.CH0]

  fault:
    connect: [dut.FAULT_IN, stimulus.CH0]

stimuli:
  - at: 0ms
    drive: fault
    value: high

  - at: 50ms
    drive: fault
    value: low

assertions:
  - signal: pwm
    between: [10ms, 49ms]
    frequency_hz: 1000
    tolerance_percent: 1

  - signal: pwm
    between: [10ms, 49ms]
    duty_percent: 40
    tolerance_percent: 1

  - after: 50ms
    within: 100us
    signal: pwm
    equals: low

  - signal: pwm
    between: [50.1ms, 100ms]
    equals: low
```

The pad aliases in this example are hypothetical and would be resolved through the actual device and board definitions.

### Expected test capture

{{capture}}

The test would exercise the actual path:

```text
External fault stimulus
    → Silicon pad
    → Input multiplexer
    → FlexPWM fault circuitry
    → PWM output override
    → Output multiplexer
    → Silicon output pad
    → Virtual logic analyzer
    → Test assertion
```

This can verify a hardware-driven safety reaction even when the CPU itself has not executed an interrupt handler.

## 10. External SIL protocol

I would retain the useful aspects of your existing `qemu-eabivle-sil` protocol, including lockstep execution, edge batching and waveform injection.

The difference is that these become direct operations on the simulation kernel rather than requests that must be reconciled with QEMU's internal execution machinery.

| Operation | Purpose |
|---|---|
| `DESCRIBE` | Enumerate cores, devices, pads and capabilities |
| `READY` | Confirm initialization |
| `RESET` | Reset the simulated device |
| `CONNECT` | Connect endpoints to a net |
| `DRIVE` | Apply an external stimulus |
| `RELEASE` | Release an external driver |
| `STEP` | Advance one instruction on a selected core |
| `RUN_UNTIL` | Advance to a specified simulation time |
| `OBSERVE` | Read electrical signal state |
| `EDGE_BATCH` | Return timestamped signal transitions |
| `WAVE` | Schedule a waveform |
| `FAULT` | Inject an electrical or hardware fault |
| `SNAPSHOT` | Serialize simulation state |
| `RESTORE` | Restore simulation state |
| `COVERAGE` | Retrieve execution coverage |
| `TRACE` | Retrieve recorded events |

Example request:

```json
{
  "op": "RUN_UNTIL",
  "time_ps": 1000000000
}
```

Example response:

```json
{
  "status": "ok",
  "time_ps": 1000000000,
  "instructions_retired": 124502,
  "edges": [
    {
      "pad": "dut.PWM_OUT",
      "time_ps": 500000000,
      "value": 1
    },
    {
      "pad": "dut.PWM_OUT",
      "time_ps": 900000000,
      "value": 0
    }
  ]
}
```

The same protocol should work over Unix sockets, TCP, WebSockets or in-process Rust and WASM function calls.

## 11. WebAssembly frontend

The WASM frontend could be a complete embedded systems laboratory that runs locally inside the browser without a simulation server.

{{studio}}

Potential features would include ELF upload, DWARF source debugging, register inspection, disassembly, virtual wiring, a logic analyzer, CAN monitoring, ADC controls, memory inspection and scenario editing.

The simulation should run inside a Web Worker so that firmware execution does not block the browser UI.

Native platform interfaces such as SocketCAN would remain outside the WASM-compatible simulation crates.

## 12. Command-line interface

The standalone application could replace many of the current QEMU invocations.

**Execute firmware:**

```bash
e200-sim run \
    --device MPC5744P \
    --revision 2 \
    --board DEVKIT-MPC5744P \
    --elf firmware.elf \
    --strict
```

**Execute an isolated core for compiler validation:**

```bash
e200-sim core \
    --cpu e200z4251n3 \
    --elf instruction_test.elf \
    --max-instructions 100000
```

**Run an automated SIL test:**

```bash
e200-sim test \
    --scenario tests/pwm_fault.yaml \
    --capture results/trace.vcd \
    --junit results/report.xml
```

**Attach a GDB-compatible debugger:**

```bash
e200-sim run \
    --device MPC5744P \
    --revision 2 \
    --elf firmware.elf \
    --gdb :3333 \
    --halt-on-reset
```

**Bridge simulated CAN to Linux SocketCAN:**

```bash
e200-sim run \
    --device MPC5744P \
    --revision 2 \
    --elf firmware.elf \
    --can FlexCAN0:vcan0
```

A GDB remote serial protocol server would also provide a path toward integrating your Periscope LLDB-based debugging environment.

## 13. Verification and validation

This project presents a particularly good opportunity to use your three-role V-model development methodology.

{{vmodel}}

### Instruction-level verification

Every instruction should have an independent set of tests for applicable behavior:

| Test category | Example |
|---|---|
| Nominal operation | Correct arithmetic result |
| Boundary values | Zero, minimum and maximum integers |
| Overflow | Carry and overflow flags |
| Register effects | Unmodified registers remain unchanged |
| Invalid encoding | Correct illegal-instruction exception |
| Privilege | Supervisor-only instruction access |
| Core availability | Unsupported extension traps |
| Memory | Alignment and protection violations |
| Floating point | NaN, infinity, rounding and status flags |
| Timing | Modeled instruction latency |

I would use four independent sources of verification:

1. Specification-derived Rust unit tests.
2. Property-based testing and decoder fuzzing.
3. Differential tests against QEMU where its implementation is applicable.
4. Hardware-generated results from the DEVKIT-MPC5744P and DEVKIT-MPC5748G.

QEMU is useful as a comparison implementation, but neither QEMU nor LLVM should be treated as the ultimate correctness oracle.

### Hardware correlation

{{correlation}}

A particularly useful outcome would be a unified test suite that can execute against either the emulator or physical hardware through interchangeable harness backends.

That would allow the emulator itself to undergo continuous hardware correlation as its fidelity improves.

Rust memory safety helps eliminate certain classes of implementation defects. It does not establish instruction correctness, hardware fidelity or ISO 26262 tool qualification by itself.

## 14. What to eliminate from QEMU

| QEMU-related infrastructure | Replacement |
|---|---|
| TCG dynamic translation | Safe Rust interpreter |
| General-purpose machine architecture | MCU composition |
| Multiple unrelated CPU architectures | e200 exclusively |
| QOM object hierarchy | Rust structs, enums and traits |
| Host-dependent device event loops | Deterministic event scheduler |
| QMP dependency | Native SIL protocol |
| Generic GPIO connections | Electrical pads and nets |
| `icount` synchronization | Shared simulation clock |
| Broad desktop and server device support | MCU peripheral models |
| Host machine acceleration | Native Rust and optional decoded-block caching |
| External pad harness patching | Built-in simulation interface |

I would not begin with a JIT compiler. A direct interpreter with cached decoded instructions is considerably easier to verify and portable to WASM.

If performance eventually becomes limiting, implement decoded basic-block execution with invalidation for executable-memory modifications and exit points for scheduled events.

## 15. Implementation roadmap

{{roadmap}}

I would require a minimal WASM build and native/WASM deterministic equivalence test from Phase 1, even though the full browser laboratory comes later.

## 16. Initial acceptance milestones

Your existing MPC5744P firmware examples provide natural integration targets.

| Firmware application | What successful execution demonstrates |
|---|---|
| Bare-metal Blink | Instruction execution and GPIO |
| Blink5 | Independent output pads |
| Hello World FreeRTOS | Startup, exceptions and task scheduling |
| HeartBeatCAN | Timer and FlexCAN operation |
| Turn Signal | External inputs, state machines and GPIO |
| LED Blink XCP | XCP measurement and calibration |
| FreeRTOS XCP | RTOS and communication integration |
| Fault Manager | Fault injection and diagnostic behavior |
| Simulink-generated controller | Production control algorithm execution |
| FlexPWM / ADC loopback | Pin-level closed-loop simulation |

The first release does not need every e200 opcode implemented before becoming useful. It needs sufficient, verified coverage to execute its declared target firmware, while rejecting unsupported instructions rather than silently approximating them.

## 17. Possible project names

| Name | Emphasis |
|---|---|
| **e200-rs** | Clear, searchable CPU emulator |
| **e200-sim** | Complete microcontroller simulation |
| **PadSIL** | Pin-centric SIL testing |
| **PinForge** | Virtual hardware and test environment |
| **SiliconSIL** | MCU-level simulation |
| **VirtualSilicon** | Broader embedded simulation platform |

I would name the overall repository `e200-sim`, with `e200-isa` and `e200-core` published as independently reusable Rust crates.

## 18. Reference documents

These would form the initial architectural specification baseline.

| Reference | Purpose |
|---|---|
| [NXP e200 Core Family](https://www.nxp.com/products/nxp-product-information/ip-block-licensing/e200-core-family-nxp-power-architecture-ip:E200-CORE-FAMILY) | Family overview |
| [AN4802: MPC57xx e200zx Core Differences](https://www.nxp.com/docs/en/application-note/AN4802.pdf) | Core-specific feature inventory |
| [E200CORELCNWP](https://www.nxp.com/docs/en/white-paper/E200CORELCNWP.pdf) | Architecture overview |
| Power ISA / Book E | Base architectural semantics |
| VLEPEM | VLE instruction semantics |
| SPE / SPE2 programming manuals | DSP instruction semantics |
| EFPU2 and LSP documentation | Core extensions |
| Individual e200 core reference manuals | Exceptions, SPRs and core-specific behavior |
| MPC5744P / MPC5748G reference manuals | MCU and peripheral behavior |

The exact opcode inventory, timing tables, device register maps and DEVKIT connector mappings still need to be verified against the corresponding manual revisions. The code and configuration examples above are architectural sketches, not an implemented or validated emulator.

## 19. The larger opportunity

This could ultimately unify several of your existing projects.

{{ecosystem}}

You would have a complete open-source embedded development ecosystem spanning the compiler, RTOS, emulator, debugger, calibration tooling and automated SIL infrastructure.

The most valuable architectural decision is to make **the simulated MCU's electrical boundary the primary test interface**, rather than its processor state.

The CPU executes firmware. The peripherals interact with the environment. The harness observes the pins. The simulation kernel controls time.

Each component can be independently specified, implemented, verified and eventually replaced without compromising the entire system.
