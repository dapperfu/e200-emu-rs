# Software Requirements Specification (SRS): e200-sim

**Document ID:** E200-SIM-SRS-001  
**Revision:** 0.1 (proposed requirements baseline)  
**CSCI:** e200-sim  
**Format:** MIL-STD-498, DI-IPSC-81433 (5 December 1994), tailored for a single Markdown file  
**Scope of delivery:** Complete proposed product baseline, with staged release qualification

## 1. Scope

### 1.1 Identification

| Item | Identification |
|---|---|
| System | e200-sim, pin-centric e200 microcontroller SIL simulator |
| CSCI | Portable Rust emulator, simulation kernel, device and board models, harness, tools and adapters |
| Baseline | Proposed; approval and release allocation pending |

### 1.2 System overview

The following stakeholder objectives are local traceability anchors derived from the architecture proposal, not identifiers from an independently approved system specification.

| Parent | Stakeholder objective |
|---|---|
| P1 | Complete, memory-safe Rust implementations of applicable e200 instructions |
| P2 | Portable native and WebAssembly execution |
| P3 | Deterministic virtual time, capture, restoration and replay |
| P4 | First-class pin-level stimulus and observation for SIL |
| P5 | Reference-based behavior, explicit limitations and verifiable implementation |
| P6 | Multiple virtual MCUs and connected electrical systems |
| P7 | Execution of production firmware and correlation with physical hardware |

### 1.3 Document overview

Section 3 contains normative requirements. Each requirement has a unique identifier, qualification method(s), trace parent(s) and applicable state/mode. Sections 4 and 5 define qualification and traceability. Section 6 defines terminology and baseline limitations. No source code, design examples, mockups or explanatory diagrams are included. Interface identification is textual to meet the requested requirements-only format. This is a tailored SRS, not a declaration of formal MIL-STD-498 compliance or safety certification.

## 2. Referenced documents

| ID | Document | Revision / source |
|---|---|---|
| REF-001 | MIL-STD-498, Software Development and Documentation | 5 December 1994 |
| REF-002 | DI-IPSC-81433, Software Requirements Specification | 5 December 1994; [SRS DID transcription](https://github.com/bradfa/MIL-STD-498/blob/master/SRS.html.md) |
| REF-003 | e200-sim Architecture Proposal | Prior 19-section project proposal, 30 December 2026 |
| REF-004 | NXP AN4802, MPC57xx e200zx Core Differences | [NXP application note](https://www.nxp.com/docs/en/application-note/AN4802.pdf); exact revision to baseline |
| REF-005 | NXP e200 Core Family / E200CORELCNWP | [NXP white paper](https://www.nxp.com/docs/en/white-paper/E200CORELCNWP.pdf); exact revision to baseline |
| REF-006 | Power ISA / Book E architecture specifications | Applicable edition per core profile, to baseline |
| REF-007 | VLE programming reference manual | Applicable revision, to baseline |
| REF-008 | SPE, SPE2, EFPU/EFPU2 and LSP architecture manuals | Applicable documents and revisions, to baseline |
| REF-009 | Individual e200 core reference manuals | Exact core and revision, to baseline |
| REF-010 | MPC5744P reference manual, data sheet and errata | Device revision-specific editions, to baseline |
| REF-011 | MPC5748G reference manual, data sheet and errata | Device revision-specific editions, to baseline |
| REF-012 | DEVKIT-MPC5744P and DEVKIT-MPC5748G schematics and user guides | Board revision-specific editions, to baseline |
| REF-013 | ELF, DWARF, GDB remote serial protocol, SocketCAN, VCD and WebAssembly specifications | Supported versions to baseline |
| REF-014 | Existing qemu-eabivle-sil protocol and LLVM PowerPC e200 EABI instruction inventory | Specific repository revisions to baseline; comparison inputs, not architectural authorities |

## 3. Requirements

**Notation:** `T` = Test; `I` = Inspection; `A` = Analysis; `D` = Demonstration. Each requirement is mandatory for its applicable final baseline unless expressly conditional on a profile, fidelity or configured capability. Mode labels: `All` applies across applicable lifecycle states; `Execution` applies during execution or execution-related qualification; `Debug` applies in debugging mode, subject to strict policy. A condition stated within a requirement further restricts applicability. Original ARCH identifiers are preserved. New IDs are assigned by capability, not by implementation file.

### 3.1 Required states and modes

**Applicability:** All. **Trace parents:** ARCH-003,ARCH-009. **Qualification:** T.

- **MODE-001** : The CSCI shall provide Unconfigured, Ready, Running, Paused, Halted, Completed and Error states with documented transition guards.
- **MODE-002** : The CSCI shall reject execution before device configuration and firmware initialization succeed.
- **MODE-003** : The CSCI shall permit reset from Ready, Paused, Halted, Completed and Error states; return a documented reset state.
- **MODE-004** : The CSCI shall permit pause at a deterministic event boundary and resume without losing pending events.
- **MODE-005** : The CSCI shall report the reason for every halt, completion or error.
- **MODE-006** : The CSCI shall provide independent Functional and Instruction-timed timing modes.
- **MODE-007** : The CSCI shall in Functional mode, use documented deterministic nominal instruction costs.
- **MODE-008** : The CSCI shall in Instruction-timed mode, use profile-specific instruction latency and modeled bus latency.
- **MODE-009** : The CSCI shall identify Cycle-accurate mode as unavailable until qualified for the selected core and device.
- **MODE-010** : The CSCI shall when Cycle-accurate mode is qualified, account for applicable pipelines, issue width, cache and bus contention.
- **MODE-011** : The CSCI shall reject a test when its declared timing fidelity exceeds the selected model's qualified fidelity.
- **MODE-012** : The CSCI shall provide Strict SIL mode that rejects unsupported behavior and prohibits direct guest-state mutation through test interfaces.
- **MODE-013** : The CSCI shall provide a distinct interactive debugging mode; identify any run involving debugger mutation as non-qualifying SIL evidence.

### 3.2 CSCI capability requirements

#### 3.2.1 Architectural requirements

- **ARCH-001** : All e200 instruction semantics shall be implemented in safe Rust. [Qualification: I,T; Parent: P1; Mode: All]
- **ARCH-002** : The simulation kernel shall compile to native and WebAssembly targets. [Qualification: I,T; Parent: P2; Mode: All]
- **ARCH-003** : Simulation shall be independent of host wall-clock time. [Qualification: T,A; Parent: P3; Mode: All]
- **ARCH-004** : Identical initial conditions and stimuli shall produce identical results within the declared deterministic environment. [Qualification: T,A; Parent: P3; Mode: All]
- **ARCH-005** : Every supported MCU package pad shall be individually addressable by the SIL harness, including identification of non-drivable pads. [Qualification: I,T; Parent: P4; Mode: All]
- **ARCH-006** : External stimuli shall propagate through the simulated pad, multiplexing and peripheral architecture. [Qualification: T; Parent: P4; Mode: All]
- **ARCH-007** : Strict SIL tests shall not modify guest registers or memory directly through test interfaces. [Qualification: I,T; Parent: P4; Mode: All]
- **ARCH-008** : Every instruction implementation shall be traceable to an architectural requirement and reference manual. [Qualification: I; Parent: P5; Mode: All]
- **ARCH-009** : Unsupported hardware behavior shall be explicitly reported. [Qualification: T; Parent: P5; Mode: All]
- **ARCH-010** : Simulation state shall support serialization, restoration and deterministic replay. [Qualification: T; Parent: P3; Mode: All]
- **ARCH-011** : Multiple virtual MCUs shall be capable of sharing a simulation environment. [Qualification: T; Parent: P6; Mode: All]
- **ARCH-012** : Firmware shall not require SIL-specific modifications for supported device behavior. [Qualification: T; Parent: P7; Mode: All]

#### 3.2.2 Instruction inventory and core profiles

**Applicability:** All. **Trace parents:** ARCH-001,ARCH-008,ARCH-009. **Qualification:** I,T.

- **ISA-001** : The CSCI shall maintain a machine-readable inventory of every documented architectural instruction encoding for each supported core revision.
- **ISA-002** : The CSCI shall assign a stable instruction identifier to each distinct architectural instruction form, including aliases and encoding variants.
- **ISA-003** : The CSCI shall record instruction width, encoding mask, fixed bits, operand fields, reserved bits, constraints, required extensions, privilege and applicable profiles for every instruction form.
- **ISA-004** : The CSCI shall record reference document identifier, revision, section and requirement identifier for each instruction form.
- **ISA-005** : The CSCI shall generate decoder definitions and instruction documentation from the approved inventory.
- **ISA-006** : The CSCI shall generate an instruction coverage report against the approved inventory for each core profile.
- **ISA-007** : The CSCI shall detect ambiguous or overlapping decoder entries at build or validation time unless the inventory specifies unambiguous precedence.
- **ISA-008** : The CSCI shall distinguish implemented, verified, unsupported and not-applicable instruction forms in the inventory.
- **ISA-009** : The CSCI shall implement all applicable documented instructions in the final supported profile baseline; do not declare a profile complete until its full inventory is qualified.
- **ISA-010** : The CSCI shall support explicit e200z0 and z0h profiles with their documented instruction subsets.
- **ISA-011** : The CSCI shall support explicit e200z1 profiles with their documented instruction subsets.
- **ISA-012** : The CSCI shall support explicit e200z2 profiles with their documented instruction subsets.
- **ISA-013** : The CSCI shall support explicit e200z3 profiles with their documented instruction subsets.
- **ISA-014** : The CSCI shall support explicit e200z4 profiles with their documented instruction subsets.
- **ISA-015** : The CSCI shall support explicit e200z6 profiles with their documented instruction subsets.
- **ISA-016** : The CSCI shall support explicit e200z7 profiles with their documented instruction subsets.
- **ISA-017** : The CSCI shall distinguish revisions within a core family whenever architectural facilities or behavior differ.
- **ISA-018** : The CSCI shall record GPR width, Book E, VLE, SPE, SPE2, EFPU and LSP availability, memory protection, exceptions and SPR facilities in each profile.
- **ISA-019** : The CSCI shall require an explicit core profile for standalone core execution.
- **ISA-020** : The CSCI shall resolve a device alias only when the device revision and selected core determine an unambiguous profile.
- **ISA-021** : The CSCI shall validate instruction encodings and core feature assignments against architecture documentation independently of compiler tables.
- **ISA-022** : The CSCI shall support applicable Book E encodings on profiles implementing them.
- **ISA-023** : The CSCI shall support applicable 16-bit VLE instruction encodings on profiles implementing them.
- **ISA-024** : The CSCI shall support applicable 32-bit VLE instruction encodings on profiles implementing them.
- **ISA-025** : The CSCI shall support applicable SPE instruction forms on profiles implementing them.
- **ISA-026** : The CSCI shall support applicable SPE2 instruction forms on profiles implementing them.
- **ISA-027** : The CSCI shall support applicable EFPU instruction forms on profiles implementing them.
- **ISA-028** : The CSCI shall support applicable LSP instruction forms on profiles implementing them.
- **ISA-029** : The CSCI shall distinguish architectural illegal encodings from legal instructions whose implementation is incomplete.

#### 3.2.3 CPU execution and architectural state

**Applicability:** Execution. **Trace parents:** ARCH-001,ARCH-008,ARCH-009,ARCH-012. **Qualification:** T.

- **CPU-001** : The CSCI shall represent all programmer-visible state required by the selected core profile, including GPRs, PC, LR, CTR, CR, XER, MSR and implemented SPRs.
- **CPU-002** : The CSCI shall represent profile-specific DSP, floating-point, accumulator and status state where architecturally applicable.
- **CPU-003** : The CSCI shall initialize architectural state according to the selected reset type and profile reset specification.
- **CPU-004** : The CSCI shall fetch instructions through the guest memory transaction interface.
- **CPU-005** : The CSCI shall apply instruction encoding mode according to the selected profile and applicable memory attributes.
- **CPU-006** : The CSCI shall decode mixed-width VLE streams without assuming fixed 32-bit instruction alignment.
- **CPU-007** : The CSCI shall decode operands with the documented field extraction, sign extension and register mappings.
- **CPU-008** : The CSCI shall check instruction legality and privilege before performing architecturally prohibited effects.
- **CPU-009** : The CSCI shall execute each instruction with the documented arithmetic, logical, register, memory and control-flow effects.
- **CPU-010** : The CSCI shall apply documented carry, overflow, condition-register and sticky status behavior.
- **CPU-011** : The CSCI shall apply documented signed and unsigned integer widths, truncation, extension and saturation rules.
- **CPU-012** : The CSCI shall apply documented floating-point rounding, exceptional values, exception flags and denormal behavior when applicable.
- **CPU-013** : The CSCI shall apply documented DSP lane, accumulator, saturation and status effects when applicable.
- **CPU-014** : The CSCI shall implement branch targets, link register updates and conditional branch semantics.
- **CPU-015** : The CSCI shall implement load/store addressing, update forms, byte ordering and architectural alignment rules.
- **CPU-016** : The CSCI shall implement documented reservation and conditional-store behavior when supported.
- **CPU-017** : The CSCI shall implement documented synchronization and ordering instructions according to the selected fidelity level.
- **CPU-018** : The CSCI shall implement documented cache and translation-control instruction effects within the supported fidelity model.
- **CPU-019** : The CSCI shall implement documented system register access and supervisor/user privilege effects.
- **CPU-020** : The CSCI shall advance the PC using the decoded instruction width unless architectural control flow or exception semantics prescribe another value.
- **CPU-021** : The CSCI shall preserve architectural state not modified by an instruction.
- **CPU-022** : The CSCI shall apply partial completion and exception side effects according to the applicable instruction specification, rather than assuming all instructions are atomic.
- **CPU-023** : The CSCI shall distinguish guest architectural exceptions from emulator implementation errors.
- **CPU-024** : The CSCI shall evaluate interrupt delivery at the architecturally permitted boundaries.
- **CPU-025** : The CSCI shall apply documented exception vectors, saved state, priorities, masking, entry and return behavior.
- **CPU-026** : The CSCI shall implement reset, wait and low-power instructions to the extent defined by the selected core and device profile.
- **CPU-027** : The CSCI shall permit peripherals and other cores to progress while a core is waiting or halted where the selected halt policy allows.
- **CPU-028** : The CSCI shall retire instructions exactly once and expose retired instruction counts per core.
- **CPU-029** : The CSCI shall provide a bounded execution operation by retired instruction count.
- **CPU-030** : The CSCI shall provide a standalone core configuration without MCU-specific peripherals.

#### 3.2.4 Memory and bus

**Applicability:** Execution. **Trace parents:** ARCH-001,ARCH-009,ARCH-012. **Qualification:** T.

- **MEM-001** : The CSCI shall represent guest memory addresses independently of host pointers.
- **MEM-002** : The CSCI shall support flash, SRAM, MMIO and unmapped address regions according to the selected device definition.
- **MEM-003** : The CSCI shall validate address ranges and transaction sizes without host arithmetic overflow.
- **MEM-004** : The CSCI shall implement guest byte ordering explicitly for instruction fetches and data transactions.
- **MEM-005** : The CSCI shall implement profile-specific address translation and permission checks.
- **MEM-006** : The CSCI shall implement applicable memory protection and region attributes.
- **MEM-007** : The CSCI shall apply documented alignment, access width and privilege constraints.
- **MEM-008** : The CSCI shall route MMIO reads and writes to the addressed peripheral model.
- **MEM-009** : The CSCI shall preserve documented transaction order and side effects across byte, halfword and word accesses.
- **MEM-010** : The CSCI shall apply flash and SRAM reset and retention behavior for each modeled reset type.
- **MEM-011** : The CSCI shall model flash programming and erase behavior when included in the declared device capability set.
- **MEM-012** : The CSCI shall model applicable ECC and memory fault behavior when included in the declared device capability set.
- **MEM-013** : The CSCI shall reject or raise the specified guest fault on unmapped, prohibited or invalid transactions; do not fabricate successful reads or writes.
- **MEM-014** : The CSCI shall expose unsupported MMIO behavior with device, address, access direction, width and simulation timestamp.
- **MEM-015** : The CSCI shall allow shared memory and bus transactions among modeled cores and DMA masters.
- **MEM-016** : The CSCI shall model configured bus latency and contention for the selected timing fidelity.

#### 3.2.5 Simulation kernel and clock domains

**Applicability:** Execution. **Trace parents:** ARCH-003,ARCH-004,ARCH-010,ARCH-011. **Qualification:** T,A.

- **TIME-001** : The CSCI shall use a shared monotonic virtual timebase for the entire simulated system.
- **TIME-002** : The CSCI shall represent externally visible simulation timestamps in integer picoseconds.
- **TIME-003** : The CSCI shall represent internal clock phases with sufficient exact or rational precision to avoid cumulative rounding drift.
- **TIME-004** : The CSCI shall schedule CPU execution, peripheral activity, external stimuli, clock transitions, pad resolution, input sampling and interrupts on virtual time.
- **TIME-005** : The CSCI shall order simultaneous events according to documented causal phases and stable deterministic tie-breaking.
- **TIME-006** : The CSCI shall resolve zero-delay signal propagation before exposing a settled observation at a time boundary.
- **TIME-007** : The CSCI shall detect non-converging zero-time event cycles and terminate with an explicit diagnostic.
- **TIME-008** : The CSCI shall reject events scheduled before the current virtual time.
- **TIME-009** : The CSCI shall advance to a requested virtual-time boundary without executing effects scheduled beyond that boundary.
- **TIME-010** : The CSCI shall define the inclusion policy for events exactly at a requested boundary.
- **TIME-011** : The CSCI shall retain partially elapsed instruction or device activity when an advance ends before its completion.
- **TIME-012** : The CSCI shall support deterministic reset and cancellation of pending events associated with reset components.
- **TIME-013** : The CSCI shall model multiple independent clock domains with configured frequencies, prescalers and gating.
- **TIME-014** : The CSCI shall apply clock configuration changes and oscillator/PLL transitions according to documented modeled behavior.
- **TIME-015** : The CSCI shall advance timers according to their input clock rather than host wall-clock time.
- **TIME-016** : The CSCI shall keep peripheral time independent of CPU instruction retirement where hardware clocks remain enabled.
- **TIME-017** : The CSCI shall avoid using host sleeps or host timestamps to determine guest event timing.
- **TIME-018** : The CSCI shall permit multiple virtual MCUs to execute under one scheduler.
- **TIME-019** : The CSCI shall define deterministic arbitration for simultaneous bus accesses and inter-core events.
- **TIME-020** : The CSCI shall preserve event ordering across native and WebAssembly execution.
- **TIME-021** : The CSCI shall expose virtual time, per-core instruction count and pending-event status to the harness.
- **TIME-022** : The CSCI shall support explicit termination limits on simulated time, instructions and queued events.
- **TIME-023** : The CSCI shall keep virtual time from getting ahead of the wall clock in the wall-clock run mode, without changing guest results, and shall report the time by which a run fell behind.
- **TIME-024** : The CSCI shall give the same results with and without skipped idle loops while the lockstep comparison is on.

#### 3.2.6 Pad cells, pin multiplexing and electrical nets

**Applicability:** Execution. **Trace parents:** ARCH-005,ARCH-006,ARCH-007,ARCH-009. **Qualification:** T.

- **PAD-001** : The CSCI shall represent silicon pads, GPIO channels, package pins, board connectors and external nets as distinct entities.
- **PAD-002** : The CSCI shall assign a unique stable identifier to every pad of each supported device definition.
- **PAD-003** : The CSCI shall expose each bonded package pad through the harness; identify unbonded, reserved and non-drivable pads explicitly.
- **PAD-004** : The CSCI shall resolve package pin and board connector aliases to the correct electrical endpoints.
- **PAD-005** : The CSCI shall apply documented pad reset configuration, input enable, output enable and mux selection.
- **PAD-006** : The CSCI shall route GPIO and peripheral output signals through the configured output mux and pad driver.
- **PAD-007** : The CSCI shall route resolved input signals through the input buffer and input mux to the selected peripheral or GPIO input.
- **PAD-008** : The CSCI shall preserve documented behavior when input and output buffers are enabled simultaneously.
- **PAD-009** : The CSCI shall support push-pull, open-drain and high-impedance driver modes when applicable to the modeled pad.
- **PAD-010** : The CSCI shall represent digital Low, High, High-Z and Unknown states explicitly.
- **PAD-011** : The CSCI shall represent weak and strong drive contributions independently of resolved net state.
- **PAD-012** : The CSCI shall represent pull-up and pull-down behavior according to pad and external component configuration.
- **PAD-013** : The CSCI shall resolve a net with multiple drivers using documented strength and contention rules.
- **PAD-014** : The CSCI shall resolve opposing equal-strength active drivers as contention with Unknown digital state.
- **PAD-015** : The CSCI shall resolve undriven nets without a pull as High-Z.
- **PAD-016** : The CSCI shall apply a configured pull to an otherwise undriven net.
- **PAD-017** : The CSCI shall do not substitute a known digital level for an unresolved net without a documented input-buffer policy.
- **PAD-018** : The CSCI shall allow an external stimulus to drive and release its own contribution without overwriting the MCU driver.
- **PAD-019** : The CSCI shall allow arbitrary supported endpoints to connect to a shared net.
- **PAD-020** : The CSCI shall propagate net changes to all connected receivers.
- **PAD-021** : The CSCI shall notify the harness of pad and resolved-net transitions with virtual timestamps.
- **PAD-022** : The CSCI shall expose pad configuration, drive state and resolved state separately for diagnostics.
- **PAD-023** : The CSCI shall allow non-invasive observation without altering firmware execution or electrical state.
- **PAD-024** : The CSCI shall represent analog stimulus voltages in integer microvolts or another explicitly documented equivalent precision.
- **PAD-025** : The CSCI shall apply modeled voltage thresholds, hysteresis and input filters when supported by the selected pad.
- **PAD-026** : The CSCI shall apply configured propagation delay to relevant transitions in the instruction-timed or higher fidelity modes.
- **PAD-027** : The CSCI shall model broken wires by disconnecting the relevant endpoint or net segment.
- **PAD-028** : The CSCI shall model shorts by connecting nets or applying a documented fault driver, rather than altering guest registers.
- **PAD-029** : The CSCI shall model stuck-high and stuck-low electrical faults at the selected endpoint.
- **PAD-030** : The CSCI shall report contention and unresolved input conditions with timestamp and affected endpoints.
- **PAD-031** : The CSCI shall reject illegal attempts to drive supply, ground, reserved or non-drivable pads unless a specifically supported fault model permits them.
- **PAD-032** : The CSCI shall define the limits of the discrete electrical model; do not represent it as a continuous SPICE-equivalent simulator.

#### 3.2.7 MCU, reset, interrupt and peripheral composition

**Applicability:** All. **Trace parents:** ARCH-006,ARCH-009,ARCH-012. **Qualification:** I,T.

- **MCU-001** : The CSCI shall compose each supported MCU from an explicit device revision, core instances, memories, buses, clock domains, reset domains and peripheral models.
- **MCU-002** : The CSCI shall provide machine-readable device definitions containing register ranges, reset values, interrupt routes, DMA routes, clock connections and pad routing as applicable.
- **MCU-003** : The CSCI shall validate device definitions for address collisions, dangling references, invalid routes and inconsistent profile selections.
- **MCU-004** : The CSCI shall provide an MPC5744P Rev 2 device configuration using the verified e200z4251n3 application core assignment.
- **MCU-005** : The CSCI shall represent the MPC5744P checker as a non-independently programmable lockstep facility; disclose any unmodeled checker behavior.
- **MCU-006** : The CSCI shall provide an MPC5748G device configuration with its documented two e200z4204n3 and one e200z210n3 application cores, subject to reference validation.
- **MCU-007** : The CSCI shall support device-specific reset sequencing and boot behavior.
- **MCU-008** : The CSCI shall model peripheral register reset values, read-only fields, reserved bits, write-one-to-clear fields and documented side effects.
- **MCU-009** : The CSCI shall model peripheral shadow registers, synchronization and update events when applicable.
- **MCU-010** : The CSCI shall model interrupt assertion, deassertion, flag clearing and routing according to the device specification.
- **MCU-011** : The CSCI shall model SIUL and SIUL2 GPIO input/output, pad configuration and pin multiplexing for applicable devices.
- **MCU-012** : The CSCI shall model INTC priority, masking, acknowledgement, end-of-interrupt and core routing for applicable devices.
- **MCU-013** : The CSCI shall model MC_ME and MC_CGM mode transitions, clock selection, divider configuration and peripheral clock gating for applicable devices.
- **MCU-014** : The CSCI shall model PIT counter reload, expiration, interrupt flags and timer chaining where applicable.
- **MCU-015** : The CSCI shall model SWT timeout, service sequence, status and reset or interrupt effects where applicable.
- **MCU-016** : The CSCI shall model STM counter and compare-channel behavior where applicable.
- **MCU-017** : The CSCI shall model FlexPWM counters, compare events, duty cycle, polarity and buffered updates where applicable.
- **MCU-018** : The CSCI shall model FlexPWM complementary outputs, dead time, synchronization and output enable where applicable.
- **MCU-019** : The CSCI shall model FlexPWM fault input, filtering, override and recovery behavior where applicable.
- **MCU-020** : The CSCI shall allow hardware PWM fault shutdown independently of CPU interrupt execution where specified by the peripheral.
- **MCU-021** : The CSCI shall model ADC channel selection, conversion triggering, sample and conversion timing, quantization and completion flags where applicable.
- **MCU-022** : The CSCI shall derive ADC inputs from the connected analog pad or documented internal source, not arbitrary guest-register injection.
- **MCU-023** : The CSCI shall model eTimer capture, compare, counter modes, external input edges and output generation where applicable.
- **MCU-024** : The CSCI shall model FlexCAN transmit and receive message buffers, identifiers, filters, flags, interrupts and controller state where applicable.
- **MCU-025** : The CSCI shall model LINFlexD UART transmit/receive, configured framing, baud timing and status flags where applicable.
- **MCU-026** : The CSCI shall model LINFlexD LIN behavior for declared supported LIN configurations.
- **MCU-027** : The CSCI shall model DSPI clock, frame formatting, data, chip-select and transfer status through its routed signals where applicable.
- **MCU-028** : The CSCI shall model I2C open-drain clock/data, addressing, acknowledgements and arbitration where applicable.
- **MCU-029** : The CSCI shall model eDMA configured transfers, channel requests, completion status and bus transactions where applicable.
- **MCU-030** : The CSCI shall model Ethernet MAC and declared PHY/interface behavior where applicable.
- **MCU-031** : The CSCI shall model FCCU fault collection, status, clearing and documented configured reactions where applicable.
- **MCU-032** : The CSCI shall identify every unimplemented peripheral, register field and behavior in the capability manifest.
- **MCU-033** : The CSCI shall do not report successful execution of unsupported peripheral operations in Strict SIL mode.
- **MCU-034** : The CSCI shall run the MPC5744P checker core a configurable number of core clock cycles behind core 0 on the recorded inputs of core 0, and compare every bus access, acknowledged interrupt and run state that leaves the two cores.
- **MCU-035** : The CSCI shall report a mismatch between the two cores to the FCCU as NCF[11] or NCF[12] and a disabled checker as NCF[45], and shall show the state of the checker in RCCU_STAT and SSCM_UOPS.

#### 3.2.8 Board and distributed system simulation

**Applicability:** All. **Trace parents:** ARCH-005,ARCH-006,ARCH-011,ARCH-012. **Qualification:** T,I.

- **BOARD-001** : The CSCI shall represent package pinout separately from device silicon definition.
- **BOARD-002** : The CSCI shall represent board connectors, routing and components separately from the package definition.
- **BOARD-003** : The CSCI shall provide a verified DEVKIT-MPC5744P board profile with revision-specific connector aliases, RGB LED, switches, potentiometer and CAN transceivers.
- **BOARD-004** : The CSCI shall provide a verified DEVKIT-MPC5748G board profile with its revision-specific connector aliases and modeled components.
- **BOARD-005** : The CSCI shall allow LED state to derive from actual net level and board polarity.
- **BOARD-006** : The CSCI shall allow switch actuation and potentiometer movement to affect their connected electrical nets.
- **BOARD-007** : The CSCI shall allow multiple boards or bare MCUs to share external electrical nets and modeled communication networks.
- **BOARD-008** : The CSCI shall allow each MCU to load its own firmware and reset independently where the modeled topology permits.
- **BOARD-009** : The CSCI shall support configurable virtual logic analyzers attached to board pins or electrical nets.
- **BOARD-010** : The CSCI shall support configurable plant models that exchange timestamped electrical stimuli and observations with virtual ECUs.
- **BOARD-011** : The CSCI shall provide a frame-level CAN network mode for declared application-level communication tests.
- **BOARD-012** : The CSCI shall provide a bit-level CAN transceiver and bus mode for qualified arbitration, error and physical-signal timing tests.
- **BOARD-013** : The CSCI shall route bit-level CAN through controller TX/RX pads and modeled transceiver connections.
- **BOARD-014** : The CSCI shall identify frame-level CAN observations as incapable of demonstrating pin-level timing or physical-layer behavior.
- **BOARD-015** : The CSCI shall allow multiple simulated CAN nodes on a shared bus with deterministic arbitration appropriate to the selected fidelity.
- **BOARD-016** : The CSCI shall offer a SPICE circuit of the board LEDs and potentiometer that takes the pad drives of a running simulation, reports the LED currents and returns the wiper voltage to the ADC pad, separate from the discrete electrical model.
- **BOARD-017** : The CSCI shall state for every value of a board circuit its source document, or mark it as an estimate with its derivation.
- **BOARD-018** : The CSCI shall keep the SPICE circuit optional: every other crate and program shall build, test and run without the circuit and without its solver.

#### 3.2.9 Firmware loading, execution and debugging

**Applicability:** All. **Trace parents:** ARCH-007,ARCH-009,ARCH-012. **Qualification:** T.

- **FW-001** : The CSCI shall load supported PowerPC e200 firmware ELF files without requiring firmware recompilation or SIL-specific instrumentation.
- **FW-002** : The CSCI shall validate ELF class, endianness, architecture, segment ranges and applicable target metadata before loading.
- **FW-003** : The CSCI shall load file-backed segments and initialize memory-backed segment tails according to the selected loader and boot contract.
- **FW-004** : The CSCI shall support a device reset boot path using the documented device boot configuration, not merely the ELF entry point.
- **FW-005** : The CSCI shall support a separate explicitly selected direct-entry mode for isolated ISA testing.
- **FW-006** : The CSCI shall reject overlapping or out-of-range load segments unless the selected loader contract explicitly permits them.
- **FW-007** : The CSCI shall preserve ELF symbols and supported DWARF information for source-level debugging.
- **FW-008** : The CSCI shall provide disassembly for implemented instruction encodings.
- **FW-009** : The CSCI shall expose non-mutating inspection of core registers and memory in debug mode.
- **FW-010** : The CSCI shall provide breakpoints, single-step, continue, halt and reset operations for debugging.
- **FW-011** : The CSCI shall provide explicit control of selected core in multicore debugging.
- **FW-012** : The CSCI shall distinguish read-only inspection from side-effecting peripheral register access.
- **FW-013** : The CSCI shall mark debug writes, instruction skipping and other artificial guest-state changes as invalidating strict-run qualification evidence.
- **FW-014** : The CSCI shall support GDB remote debugging for the selected core profile with documented register mapping and breakpoint behavior.
- **FW-015** : The CSCI shall provide a documented interoperability path for LLDB-based clients including Periscope.

#### 3.2.10 Scenario execution, waveform capture and assertions

**Applicability:** All. **Trace parents:** ARCH-004,ARCH-005,ARCH-006,ARCH-007,ARCH-010. **Qualification:** T.

- **SCN-001** : The CSCI shall execute declarative SIL scenarios without requiring an external scripting process.
- **SCN-002** : The CSCI shall accept scenario name, device revision, board, firmware identity, duration, fidelity and strict-mode configuration.
- **SCN-003** : The CSCI shall accept named nets, endpoint connections and external component definitions.
- **SCN-004** : The CSCI shall accept timestamped digital drive, release, analog stimulus and fault actions.
- **SCN-005** : The CSCI shall accept scheduled periodic and arbitrary piecewise waveforms.
- **SCN-006** : The CSCI shall validate scenario references, times, units, ranges and requested capabilities before execution.
- **SCN-007** : The CSCI shall allow capture of timestamped digital transitions, analog samples and contention events.
- **SCN-008** : The CSCI shall allow assertion of a signal state at a defined time or throughout an interval.
- **SCN-009** : The CSCI shall allow assertion of edge count, edge order, pulse width, period, frequency and duty cycle with explicit tolerance.
- **SCN-010** : The CSCI shall allow assertion of response deadlines relative to stimulus or observed events.
- **SCN-011** : The CSCI shall allow assertion that a prohibited transition or pulse does not occur during a defined interval.
- **SCN-012** : The CSCI shall allow multi-channel assertions relating observed events on different nets.
- **SCN-013** : The CSCI shall define interval endpoint semantics, tolerance units and behavior when observations are missing or Unknown.
- **SCN-014** : The CSCI shall report a failed or inconclusive assertion rather than passing when required samples or fidelity are unavailable.
- **SCN-015** : The CSCI shall support the PWM fault scenario with an external active-low fault, 1 kHz and 40 percent nominal duty cycle, and shutdown within the scenario's 100 microsecond deadline.
- **SCN-016** : The CSCI shall treat scenario-specific numerical tolerances as test inputs rather than universal MCU timing guarantees.
- **SCN-017** : The CSCI shall produce machine-readable pass, fail, error and inconclusive outcomes with assertion identifiers and evidence.
- **SCN-018** : The CSCI shall produce VCD traces for supported digital signal states, including X and Z.
- **SCN-019** : The CSCI shall provide instruction and peripheral event tracing with virtual timestamps and source identifiers.
- **SCN-020** : The CSCI shall provide JUnit-compatible scenario results for continuous integration.
- **SCN-021** : The CSCI shall expose instruction and peripheral coverage independently of trace enablement.
- **SCN-022** : The CSCI shall ensure optional trace collection does not change simulation outcomes.
- **SCN-023** : The CSCI shall accept core faults as scenario stimuli and check their outcome and detection latency in assertions.

#### 3.2.11 Snapshot, restoration and deterministic replay

**Applicability:** All. **Trace parents:** ARCH-004,ARCH-010,ARCH-011. **Qualification:** T.

- **SNAP-001** : The CSCI shall serialize the complete deterministic state needed to resume a simulation at a supported event boundary.
- **SNAP-002** : The CSCI shall include all core state, mutable memory, peripheral state, clock phases, pending events, pad/net state, component state and arbitration state in a snapshot.
- **SNAP-003** : The CSCI shall include pending external stimuli and the state of any deterministic random generators in a snapshot.
- **SNAP-004** : The CSCI shall include schema version, device/profile identity, firmware identity and fidelity configuration in snapshot metadata.
- **SNAP-005** : The CSCI shall validate snapshot compatibility and integrity before restoration.
- **SNAP-006** : The CSCI shall reject incompatible or malformed snapshots without partially replacing the active simulation state.
- **SNAP-007** : The CSCI shall restore a compatible snapshot to equivalent observable state and pending-event order.
- **SNAP-008** : The CSCI shall record externally introduced stimulus and configuration changes required to reproduce a run.
- **SNAP-009** : The CSCI shall replay recorded stimuli on the same initial configuration without depending on original wall-clock arrival times.
- **SNAP-010** : The CSCI shall produce equivalent traces and architectural results for repeated runs with identical inputs and declared deterministic components.
- **SNAP-011** : The CSCI shall identify unrecorded live host I/O as a limitation to reproducible replay.

#### 3.2.12 Browser laboratory and virtual instrumentation

**Applicability:** All. **Trace parents:** ARCH-002,ARCH-005,ARCH-006,ARCH-012. **Qualification:** D,T.

- **WEB-001** : The CSCI shall provide a browser laboratory executing the same simulation engine through WebAssembly.
- **WEB-002** : The CSCI shall run firmware simulation locally in the browser without requiring a remote simulation service.
- **WEB-003** : The CSCI shall allow firmware ELF upload and device/board selection.
- **WEB-004** : The CSCI shall expose run, pause, step and reset controls.
- **WEB-005** : The CSCI shall display simulated time and selected execution/fidelity state.
- **WEB-006** : The CSCI shall display architectural registers and disassembly for the selected core.
- **WEB-007** : The CSCI shall display source-level debugging information when supported DWARF is available.
- **WEB-008** : The CSCI shall provide a visual MCU or board pin view showing endpoint identity and resolved state.
- **WEB-009** : The CSCI shall provide virtual wiring controls to connect and disconnect supported endpoints.
- **WEB-010** : The CSCI shall provide virtual LEDs, switches and potentiometer controls for applicable board models.
- **WEB-011** : The CSCI shall provide a digital logic analyzer with timestamped channels and navigation of recorded waveforms.
- **WEB-012** : The CSCI shall provide CAN monitoring for the selected network model.
- **WEB-013** : The CSCI shall provide memory inspection and scenario editing with validation.
- **WEB-014** : The CSCI shall allow export of traces, scenario outcomes and supported snapshots.
- **WEB-015** : The CSCI shall execute the simulation in a Web Worker or equivalent isolated worker so the browser UI remains responsive.

### 3.3 CSCI external interface requirements

#### 3.3.1 Interface identification and diagrams

**Applicability:** All. **Trace parents:** ARCH-002,ARCH-005,ARCH-007,ARCH-012. **Qualification:** I.

- **IFID-001** : The CSCI shall identify and document the firmware ELF, SIL protocol, Rust API, native CLI, debug, SocketCAN, scenario, trace and WebAssembly interfaces with stable interface identifiers.
- **IFID-002** : The CSCI shall document which interfaces follow an external standard and which are defined by this CSCI.
- **IFID-003** : The CSCI shall maintain an interface boundary description for each external interface, including its producers, consumers, direction and data contracts.

#### 3.3.2 IF-SIL: External SIL protocol

**Applicability:** All. **Trace parents:** ARCH-003,ARCH-004,ARCH-005,ARCH-006,ARCH-007,ARCH-010. **Qualification:** T,I.

- **SIL-001** : The CSCI shall provide a versioned SIL protocol operating on the simulation kernel without a QMP dependency.
- **SIL-002** : The CSCI shall support DESCRIBE to enumerate devices, cores, pads, nets, capabilities and supported operations.
- **SIL-003** : The CSCI shall support READY to report successful initialization and current state.
- **SIL-004** : The CSCI shall support RESET to request the documented reset operation.
- **SIL-005** : The CSCI shall support CONNECT to establish a validated electrical connection.
- **SIL-006** : The CSCI shall support DRIVE to schedule or apply a named external drive contribution.
- **SIL-007** : The CSCI shall support RELEASE to release a named external drive contribution.
- **SIL-008** : The CSCI shall support STEP to execute one instruction of the selected core, subject to documented other-core and peripheral scheduling semantics.
- **SIL-009** : The CSCI shall support RUN_UNTIL to advance to the requested virtual-time boundary.
- **SIL-010** : The CSCI shall support OBSERVE to return selected pad or net states without advancing time.
- **SIL-011** : The CSCI shall support EDGE_BATCH to return ordered timestamped transitions for a specified capture window or cursor.
- **SIL-012** : The CSCI shall support WAVE to schedule timestamped waveform stimulus.
- **SIL-013** : The CSCI shall support FAULT to schedule a supported fault at a declared endpoint or component.
- **SIL-014** : The CSCI shall support SNAPSHOT to return or identify serialized deterministic state.
- **SIL-015** : The CSCI shall support RESTORE to restore compatible serialized deterministic state.
- **SIL-016** : The CSCI shall support COVERAGE to report the selected coverage categories.
- **SIL-017** : The CSCI shall support TRACE to retrieve selected recorded events.
- **SIL-018** : The CSCI shall provide explicit request identifiers, protocol version, result status and machine-readable error codes.
- **SIL-019** : The CSCI shall return virtual time and applicable instruction counts with execution responses.
- **SIL-020** : The CSCI shall encode edge events with stable endpoint identifiers, integer-picosecond timestamps and explicit signal states.
- **SIL-021** : The CSCI shall preserve timestamp precision across JSON and JavaScript boundaries, including values exceeding the exact JSON-number range of JavaScript.
- **SIL-022** : The CSCI shall define framing, encoding, message-size limits, flow control and connection lifecycle.
- **SIL-023** : The CSCI shall use UTF-8 JSON Lines on supported stream transports or a documented equivalent framing adapter.
- **SIL-024** : The CSCI shall define lossless edge retrieval with cursor or sequence tracking and explicit overflow indication.
- **SIL-025** : The CSCI shall reject malformed requests, unknown operations, invalid states and unavailable capabilities with structured errors.
- **SIL-026** : The CSCI shall ensure invalid requests do not partially mutate simulation state unless the protocol explicitly reports committed actions.
- **SIL-027** : The CSCI shall serialize concurrent mutating requests in a documented deterministic order.
- **SIL-028** : The CSCI shall document compatibility and migration behavior for the existing qemu-eabivle-sil lockstep, OBSERVE, EDGE_BATCH and WAVE workflow.
- **SIL-029** : The CSCI shall support core faults through FAULT, and report the lockstep state and the outcome of each core fault through READY.

#### 3.3.3 IF-API: Rust and WebAssembly bindings

**Applicability:** All. **Trace parents:** ARCH-002,ARCH-004,ARCH-005,ARCH-007. **Qualification:** T,I.

- **API-001** : The CSCI shall provide an in-process Rust API for configuration, execution, pad access, observation, scenarios and snapshots.
- **API-002** : The CSCI shall provide WebAssembly bindings for equivalent supported kernel operations.
- **API-003** : The CSCI shall use equivalent virtual-time, signal-state and error semantics in native and WebAssembly bindings.
- **API-004** : The CSCI shall expose explicit session ownership and lifecycle management without host pointer exposure to guest firmware.
- **API-005** : The CSCI shall provide JavaScript-safe representations for wide integer timestamps and counts.
- **API-006** : The CSCI shall provide documented bindings or protocol access suitable for Python, Rust and Simulink SIL clients.

#### 3.3.4 IF-CLI: Command-line interface

**Applicability:** All. **Trace parents:** ARCH-002,ARCH-009,ARCH-012. **Qualification:** D,T.

- **CLI-001** : The CSCI shall provide a standalone executable named e200-sim.
- **CLI-002** : The CSCI shall provide a run command selecting device, revision, optional board, ELF and strict mode.
- **CLI-003** : The CSCI shall provide a core command selecting explicit CPU profile, ELF and instruction limit.
- **CLI-004** : The CSCI shall provide a test command accepting a scenario and optional capture and JUnit output locations.
- **CLI-005** : The CSCI shall provide a GDB listener option and halt-on-reset option.
- **CLI-006** : The CSCI shall provide a CAN bridge option associating a simulated controller with a host CAN interface.
- **CLI-007** : The CSCI shall return distinguishable exit status for successful execution, failed assertions, configuration errors and simulation errors.
- **CLI-008** : The CSCI shall provide command help, version and capability discovery.
- **CLI-009** : The CSCI shall provide three run modes: paced to the wall clock, as fast as possible, and stepped by a debugger that is attached before the first instruction.
- **CLI-010** : The CSCI shall provide one option that connects every CAN network of every simulated device to a host CAN interface named by the user, and shall refuse a list that leaves out a network.

#### 3.3.5 IF-DEBUG: GDB remote protocol

**Applicability:** Debug. **Trace parents:** ARCH-007,ARCH-012. **Qualification:** T.

- **DBG-001** : The CSCI shall implement the documented subset of GDB remote serial protocol required for register inspection, memory inspection, breakpoints, continue and stepping.
- **DBG-002** : The CSCI shall expose target architecture and register descriptions appropriate to the selected profile.
- **DBG-003** : The CSCI shall report stop reason and selected thread/core identifiers accurately.
- **DBG-004** : The CSCI shall reject unsupported debugger operations explicitly.
- **DBG-005** : The CSCI shall restrict state-changing debugger operations according to Strict SIL policy.
- **DBG-006** : The CSCI shall offer core fault injection and the lockstep state through GDB monitor commands.

#### 3.3.6 IF-NET: Native communications

**Applicability:** All. **Trace parents:** ARCH-002,ARCH-004,ARCH-011. **Qualification:** T.

- **NET-001** : The CSCI shall provide native Unix-domain socket transport on supporting platforms.
- **NET-002** : The CSCI shall provide TCP transport for SIL clients.
- **NET-003** : The CSCI shall provide WebSocket transport where configured for browser or remote SIL clients.
- **NET-004** : The CSCI shall provide Linux SocketCAN bridging to a configured can or vcan interface.
- **NET-005** : The CSCI shall preserve supported CAN identifier formats, payload, frame type and direction across the bridge.
- **NET-006** : The CSCI shall timestamp incoming live host messages using a documented virtual-time admission policy.
- **NET-007** : The CSCI shall provide capture and replay of admitted external CAN messages for reproducible testing.
- **NET-008** : The CSCI shall report dropped frames, disconnected interfaces and backpressure without silently losing evidence.
- **NET-009** : The CSCI shall keep host communications outside the platform-independent simulation engine.
- **NET-010** : The CSCI shall connect simulated CAN networks to the interfaces of the vcan-rs broker of the vcan-gui project on Windows.
- **NET-011** : The CSCI shall check every configured host CAN interface before a run and report each unusable one with the command that makes it usable, where one exists.
- **NET-012** : The CSCI shall exchange frames with connected host CAN interfaces while a debugger lets the simulation run.

#### 3.3.7 IF-FILE: Firmware, configuration and evidence files

**Applicability:** All. **Trace parents:** ARCH-008,ARCH-010,ARCH-012. **Qualification:** I,T.

- **FILE-001** : The CSCI shall document supported ELF, DWARF, scenario, device-definition, trace, coverage, snapshot and results file formats.
- **FILE-002** : The CSCI shall provide a versioned machine-readable schema for project-defined configuration and scenario files.
- **FILE-003** : The CSCI shall include units and allowable values for each timing, voltage and signal field.
- **FILE-004** : The CSCI shall reject unsupported schema versions with a diagnostic identifying the mismatch.
- **FILE-005** : The CSCI shall provide evidence files that identify the firmware, device revision, simulator version, fidelity and scenario used.

### 3.4 CSCI internal interface requirements

**Applicability:** All. **Trace parents:** ARCH-001,ARCH-002,ARCH-006,ARCH-011. **Qualification:** I,T.

- **INT-001** : The CSCI shall separate ISA decoding and instruction semantics from device-specific MCU composition.
- **INT-002** : The CSCI shall provide an execution interface separating core architectural state from memory and bus transactions.
- **INT-003** : The CSCI shall provide a common peripheral interface for register access, reset, event handling, clock changes and signal connectivity.
- **INT-004** : The CSCI shall keep peripheral models independent of the identity of the CPU executing firmware.
- **INT-005** : The CSCI shall provide an explicit signal interface between peripheral functions, pad multiplexers, pad cells and external nets.
- **INT-006** : The CSCI shall route every pin-level stimulus and observation through the shared pad/net system, except explicitly labeled lower-fidelity interfaces.
- **INT-007** : The CSCI shall provide a scheduler interface for device events and cancellation without host-clock dependencies.
- **INT-008** : The CSCI shall provide trace and coverage interfaces that observe execution without altering guest-visible behavior.
- **INT-009** : The CSCI shall provide independent scenario, protocol, CLI and browser adapters to the same simulation operations.
- **INT-010** : The CSCI shall provide a common device/board composition interface for single and multiple MCUs.

### 3.5 CSCI internal data requirements

**Applicability:** All. **Trace parents:** ARCH-001,ARCH-004,ARCH-005,ARCH-008,ARCH-010. **Qualification:** I,T.

- **DATA-001** : The CSCI shall maintain separate machine-readable ISA, core, device, package and board definitions.
- **DATA-002** : The CSCI shall maintain stable identifiers for instructions, cores, peripherals, pads, endpoints, nets, clocks and events.
- **DATA-003** : The CSCI shall use typed architectural register and address representations that cannot be confused with host pointers.
- **DATA-004** : The CSCI shall represent all mutable simulation state explicitly, including scheduled event payloads and sequence identifiers.
- **DATA-005** : The CSCI shall store virtual-time values in a representation capable of detecting overflow without silent wraparound.
- **DATA-006** : The CSCI shall document reset values and references for device register definitions.
- **DATA-007** : The CSCI shall maintain explicit capability records for modeled, partial, unsupported and not-applicable features.
- **DATA-008** : The CSCI shall maintain versioned state and trace schemas independent of Rust memory layout.
- **DATA-009** : The CSCI shall use deterministic iteration and serialization order where ordering affects outputs or replay.
- **DATA-010** : The CSCI shall preserve enough provenance to correlate every captured edge with the corresponding endpoint and virtual-time basis.

### 3.6 Adaptation requirements

**Applicability:** All. **Trace parents:** ARCH-002,ARCH-005,ARCH-009,ARCH-011. **Qualification:** T,I.

- **CFG-001** : The CSCI shall allow selection of core profile, device revision, package and board revision through configuration.
- **CFG-002** : The CSCI shall allow configuration of oscillator inputs, clock parameters and declared environmental variables within modeled limits.
- **CFG-003** : The CSCI shall allow configuration of external network wiring, component parameters and fault schedules.
- **CFG-004** : The CSCI shall allow per-scenario selection of timing fidelity, strict policy, capture channels and assertion tolerances.
- **CFG-005** : The CSCI shall allow configuration of simulation termination limits, resource limits and trace retention.
- **CFG-006** : The CSCI shall allow configuration of native transport addresses, debugger listeners and SocketCAN mappings.
- **CFG-007** : The CSCI shall validate all configuration values and cross-references before applying them.
- **CFG-008** : The CSCI shall report the effective configuration and all explicitly applied defaults with run evidence.
- **CFG-009** : The CSCI shall do not silently infer ambiguous core, device or board revisions.

### 3.7 Safety requirements

**Applicability:** All. **Trace parents:** ARCH-006,ARCH-007,ARCH-009. **Qualification:** T,I.

- **SAFE-001** : The CSCI shall prevent direct guest-memory or register mutation through strict SIL stimulus interfaces.
- **SAFE-002** : The CSCI shall distinguish physically modeled faults from artificial debugger state modifications.
- **SAFE-003** : The CSCI shall fail a strict test on unimplemented behavior that affects the required observation or execution path.
- **SAFE-004** : The CSCI shall report electrical contention, unknown input levels and disconnected required endpoints as explicit conditions.
- **SAFE-005** : The CSCI shall prevent tests requiring a higher fidelity from being reported as qualified at a lower fidelity.
- **SAFE-006** : The CSCI shall disable connection to real hardware outputs and networks by default.
- **SAFE-007** : The CSCI shall require explicit configuration before transmitting to a physical host CAN interface.
- **SAFE-008** : The CSCI shall label runs with live external hardware connections and identify their reproducibility limitations.
- **SAFE-009** : The CSCI shall prevent a failed, interrupted, resource-limited or incomplete test from being reported as passed.
- **SAFE-010** : The CSCI shall identify qualified scope and limitations of all safety-related simulation evidence.
- **SAFE-011** : The CSCI shall do not claim ISO 26262 tool qualification, ASIL compliance or equivalence to HIL without separate supporting evidence.
- **SAFE-012** : The CSCI shall inject faults into the registers and bus signals of the main or the checker core on request, keep them apart from debugger writes, and list each with its outcome in the evidence of a run.

### 3.8 Security and privacy requirements

**Applicability:** All. **Trace parents:** ARCH-001,ARCH-002,ARCH-009. **Qualification:** T,I.

- **SEC-001** : The CSCI shall treat guest firmware, configuration, snapshots and protocol messages as untrusted input.
- **SEC-002** : The CSCI shall reject malformed or oversized input within configured resource limits.
- **SEC-003** : The CSCI shall prevent guest firmware from obtaining direct access to host files, processes, memory or network APIs.
- **SEC-004** : The CSCI shall restrict host access to explicitly enabled adapters and resources.
- **SEC-005** : The CSCI shall bind native debugger and SIL listeners to loopback by default.
- **SEC-006** : The CSCI shall require explicit configuration for non-loopback network exposure and document applicable authentication and transport protection limitations.
- **SEC-007** : The CSCI shall prevent browser-local firmware and traces from being uploaded by the simulator without explicit user action.
- **SEC-008** : The CSCI shall do not execute host shell commands embedded in firmware, configuration or scenario data.
- **SEC-009** : The CSCI shall report security-relevant rejected operations without disclosing unrelated host secrets.

### 3.9 CSCI environment requirements

**Applicability:** All. **Trace parents:** ARCH-002. **Qualification:** T,D.

- **ENV-001** : The CSCI shall support native execution on Linux, Windows and macOS for documented supported host architectures.
- **ENV-002** : The CSCI shall support a WebAssembly browser target using the same portable simulation crates.
- **ENV-003** : The CSCI shall support offline standalone execution after required local software and files are installed.
- **ENV-004** : The CSCI shall require no GPU, hardware virtualization extension or proprietary simulation service for core emulation.
- **ENV-005** : The CSCI shall expose Linux-specific facilities only on supporting host platforms and report unavailable adapters on other targets.
- **ENV-006** : The CSCI shall document tested operating-system, browser and Rust toolchain versions for each release.

### 3.10 Computer resource requirements

#### 3.10.1 Computer hardware requirements

**Applicability:** All. **Trace parents:** ARCH-002. **Qualification:** I,D.

- **HW-001** : The CSCI shall execute the portable simulation engine on a conventional general-purpose host CPU without a physical e200 target.
- **HW-002** : The CSCI shall require a physical e200 DEVKIT only for hardware-correlation activities, not for normal SIL execution.
- **HW-003** : The CSCI shall document the reference host hardware used for resource and performance characterization.

#### 3.10.2 Computer hardware resource utilization requirements

**Applicability:** All. **Trace parents:** ARCH-002,ARCH-009. **Qualification:** T,A.

- **RES-001** : The CSCI shall provide configurable limits for allocated guest memory, queued events, trace retention and execution duration or instruction count.
- **RES-002** : The CSCI shall terminate or pause with a diagnostic when a configured resource limit is reached.
- **RES-003** : The CSCI shall report measured instruction throughput, simulated-time throughput and peak host memory for representative workloads.
- **RES-004** : The CSCI shall measure native and WebAssembly performance using documented firmware, fidelity, host configuration and capture settings.
- **RES-005** : The CSCI shall allow trace collection to be disabled or restricted to selected channels to reduce resource use.
- **RES-006** : The CSCI shall do not claim a minimum real-time factor or maximum host resource budget until a numerical acceptance baseline has been approved.

#### 3.10.3 Computer software requirements

**Applicability:** All. **Trace parents:** ARCH-001,ARCH-002,ARCH-012. **Qualification:** I,T.

- **SW-001** : The CSCI shall build with a documented Rust toolchain and Cargo workspace.
- **SW-002** : The CSCI shall produce a portable Rust simulation library and a WebAssembly build using a documented target and binding toolchain.
- **SW-003** : The CSCI shall provide reproducible dependency resolution through a committed lockfile for distributed applications.
- **SW-004** : The CSCI shall require no QEMU installation, TCG runtime, QOM hierarchy or QMP service for simulator execution.
- **SW-005** : The CSCI shall accept production e200 ELF artifacts generated by supported toolchains, including the LLVM PowerPC e200 EABI toolchain.
- **SW-006** : The CSCI shall support firmware using FreeRTOS without requiring an emulator-specific RTOS port where the declared hardware behavior is supported.

#### 3.10.4 Computer communications requirements

**Applicability:** All. **Trace parents:** ARCH-002,ARCH-004,ARCH-011. **Qualification:** T.

- **COMM-001** : The CSCI shall operate without network connectivity when configured for local in-process simulation.
- **COMM-002** : The CSCI shall support timestamped lockstep communication over the documented SIL transports.
- **COMM-003** : The CSCI shall detect transport disconnects and report outstanding request or capture status.
- **COMM-004** : The CSCI shall prevent host transport timing from changing deterministic scenario results unless admitted as recorded external stimulus.
- **COMM-005** : The CSCI shall document transport capacity limits and behavior when those limits are exceeded.

### 3.11 Software quality factors

**Applicability:** All. **Trace parents:** ARCH-001,ARCH-002,ARCH-004,ARCH-008,ARCH-009,ARCH-010. **Qualification:** I,T,A.

- **QUAL-001** : The CSCI shall implement the simulation engine and all instruction semantics in safe Rust.
- **QUAL-002** : The CSCI shall prevent guest arithmetic overflow, invalid shifts, malformed instructions and invalid memory accesses from causing unchecked host memory access or uncontrolled host panics.
- **QUAL-003** : The CSCI shall use explicit arithmetic semantics matching architectural wrapping, saturation and overflow behavior.
- **QUAL-004** : The CSCI shall provide equivalent architectural state and externally visible event traces across native and WebAssembly targets for deterministic reference scenarios.
- **QUAL-005** : The CSCI shall maintain independently testable ISA, core, memory, scheduler, pad, net and peripheral components.
- **QUAL-006** : The CSCI shall provide reusable core and ISA libraries independent of a particular MCU, board, CLI or browser frontend.
- **QUAL-007** : The CSCI shall ensure adding a device or board does not require modifying unrelated instruction semantics.
- **QUAL-008** : The CSCI shall provide deterministic diagnostic messages containing relevant instruction, address, device, time and source context.
- **QUAL-009** : The CSCI shall provide requirements-linked automated tests for every declared implemented instruction form and modeled behavior.
- **QUAL-010** : The CSCI shall provide boundary-value and negative tests for applicable encodings, privilege, exceptions, registers, arithmetic and memory effects.
- **QUAL-011** : The CSCI shall provide property-based tests for relevant arithmetic, decoder and state invariants.
- **QUAL-012** : The CSCI shall fuzz instruction decoding, firmware parsing, configuration parsing and protocol parsing for invalid-input robustness.
- **QUAL-013** : The CSCI shall provide differential tests against QEMU only for behavior for which the comparison implementation is applicable.
- **QUAL-014** : The CSCI shall provide hardware-correlation tests against physical supported DEVKITs for declared architectural and pin-level behavior.
- **QUAL-015** : The CSCI shall compare hardware and simulated waveforms using documented time alignment, measurement uncertainty and tolerances.
- **QUAL-016** : The CSCI shall report coverage by instruction form, profile, peripheral behavior and qualification result.
- **QUAL-017** : The CSCI shall preserve unsupported or unverified feature status in published coverage rather than treating it as passed.
- **QUAL-018** : The CSCI shall validate that tracing, debugger observation and capture settings do not change execution outcomes under the declared non-invasive policies.
- **QUAL-019** : The CSCI shall provide automated regression execution in continuous integration for native and WebAssembly builds.

### 3.12 Design and implementation constraints

**Applicability:** All. **Trace parents:** ARCH-001,ARCH-002,ARCH-006,ARCH-008,ARCH-009. **Qualification:** I,T.

- **IMPL-001** : The CSCI shall implement a clean-sheet e200 interpreter rather than embedding QEMU or its translation engine.
- **IMPL-002** : The CSCI shall forbid unsafe Rust code in project-owned portable simulation and instruction crates using enforceable compiler lint policy.
- **IMPL-003** : The CSCI shall identify and review any transitive dependency containing unsafe code; do not represent safe project code as proof of dependency safety.
- **IMPL-004** : The CSCI shall keep operating-system-specific I/O, sockets and platform adapters out of the portable simulation crates.
- **IMPL-005** : The CSCI shall implement each distinct architectural instruction form with a traceable handler or explicit dispatch to a semantically equivalent shared implementation.
- **IMPL-006** : The CSCI shall reuse arithmetic and bit-operation primitives only where architectural behavior is equivalent.
- **IMPL-007** : The CSCI shall separate fetching, decoding, legality validation, execution, retirement, timing and interrupt evaluation responsibilities.
- **IMPL-008** : The CSCI shall use a deterministic discrete-event simulation model rather than a host-driven per-device timing loop.
- **IMPL-009** : The CSCI shall use safe checked memory abstractions instead of direct guest-address-to-host-pointer conversion.
- **IMPL-010** : The CSCI shall use a direct interpreter for the initial implementation; do not require a JIT or native executable-code generation.
- **IMPL-011** : The CSCI shall permit decoded instruction or basic-block caching only if invalidation and event-boundary behavior preserve architectural and temporal equivalence.
- **IMPL-012** : The CSCI shall keep decode metadata and instruction semantics separately auditable.
- **IMPL-013** : The CSCI shall provide separate logical modules or crates for ISA, core, memory, debug, kernel, clocks, pads, nets, peripherals, MCU, board, trace, scenario, protocol, native adapters, WASM and CLI.
- **IMPL-014** : The CSCI shall maintain a Cargo workspace containing the simulator's independently testable software components.
- **IMPL-015** : The CSCI shall maintain requirements, reference identifiers, test assets, firmware examples, scenarios and browser frontend source under configuration control.
- **IMPL-016** : The CSCI shall keep the ISA scope limited to e200 and its applicable extensions; exclude unrelated desktop/server processor architectures.
- **IMPL-017** : The CSCI shall keep non-MCU devices outside the baseline unless needed for a declared external model.
- **IMPL-018** : The CSCI shall require reference-based behavior for every claimed hardware feature; prohibit undocumented success stubs in strict qualification runs.

### 3.13 Personnel-related requirements

**Applicability:** All. **Trace parents:** ARCH-005,ARCH-009. **Qualification:** D,I.

- **USER-001** : The CSCI shall provide developer-facing diagnostics and documentation suitable for embedded firmware and SIL test engineers.
- **USER-002** : The CSCI shall identify pad endpoints, units, timing fidelity and strict-mode status clearly in user interfaces.
- **USER-003** : The CSCI shall display failed, unsupported and inconclusive results with textual status rather than relying solely on color.
- **USER-004** : The CSCI shall require explicit confirmation or mode selection for state-altering debugger actions that invalidate strict evidence.

### 3.14 Training-related requirements

**Applicability:** All. **Trace parents:** ARCH-005,ARCH-012. **Qualification:** D,I.

- **TRAIN-001** : The CSCI shall provide a documented standalone ISA execution example.
- **TRAIN-002** : The CSCI shall provide a documented virtual GPIO input/output wiring example.
- **TRAIN-003** : The CSCI shall provide a documented PWM fault-injection scenario and trace interpretation example.
- **TRAIN-004** : The CSCI shall provide a documented FreeRTOS and CAN/XCP simulation workflow for supported firmware.
- **TRAIN-005** : The CSCI shall provide a browser laboratory example that demonstrates firmware upload, pin stimulus and waveform capture.

### 3.15 Logistics-related requirements

**Applicability:** All. **Trace parents:** ARCH-002,ARCH-008,ARCH-010. **Qualification:** I.

- **LOG-001** : The CSCI shall maintain versioned software releases with release notes and a capability manifest.
- **LOG-002** : The CSCI shall maintain a reference-document register identifying exact revisions used for verified behavior.
- **LOG-003** : The CSCI shall maintain instructions for building, testing and adding core, device and board definitions.
- **LOG-004** : The CSCI shall maintain requirements and test identifiers across releases; retire identifiers rather than reusing them for different requirements.
- **LOG-005** : The CSCI shall document migration of protocol, configuration and snapshot schema versions.
- **LOG-006** : The CSCI shall publish known limitations, unsupported hardware behavior and unresolved verification discrepancies with each release.

### 3.16 Other requirements

#### 3.16.1 Acceptance firmware and regression workloads

**Applicability:** Execution. **Trace parents:** ARCH-006,ARCH-007,ARCH-012. **Qualification:** T.

- **ACC-001** : The CSCI shall execute an unmodified supported bare-metal Blink ELF and observe expected GPIO transitions at board pins.
- **ACC-002** : The CSCI shall execute an unmodified supported Blink5 ELF and observe independent output transitions.
- **ACC-003** : The CSCI shall execute a supported Hello World FreeRTOS ELF and verify startup, context switching and task scheduling.
- **ACC-004** : The CSCI shall execute a supported HeartBeatCAN ELF and verify expected timer-driven CAN traffic through the selected network interface.
- **ACC-005** : The CSCI shall execute a supported Turn Signal ELF and verify state-dependent output behavior driven by external input pads.
- **ACC-006** : The CSCI shall execute a supported LED Blink XCP ELF and verify measurement and calibration through the firmware's XCP interface.
- **ACC-007** : The CSCI shall execute a supported FreeRTOS XCP ELF and verify concurrent task operation and communication.
- **ACC-008** : The CSCI shall execute a supported Fault Manager ELF and verify declared fault reactions to modeled stimuli.
- **ACC-009** : The CSCI shall execute a supported Simulink-generated controller ELF and verify its declared input/output behavior without modifying application algorithms for SIL.
- **ACC-010** : The CSCI shall execute a supported FlexPWM and ADC loopback workload using externally connected modeled signals and verify declared closed-loop behavior.
- **ACC-011** : The CSCI shall use the identical firmware artifact for the corresponding SIL and HIL comparison where supported by both platforms.
- **ACC-012** : The CSCI shall record artifact hash, reference board revision, scenario, fidelity and expected observation tolerances for each acceptance workload.

#### 3.16.2 Qualification evidence and development controls

**Applicability:** All. **Trace parents:** ARCH-004,ARCH-008,ARCH-009,ARCH-012. **Qualification:** I,T,A.

- **VFY-001** : The CSCI shall maintain bidirectional traceability between requirements, applicable architectural references, implementation units and verification cases.
- **VFY-002** : The CSCI shall provide independent requirements-derived test expectations rather than deriving expected outputs solely from the implementation.
- **VFY-003** : The CSCI shall record qualification status and evidence for every requirement allocated to a declared release.
- **VFY-004** : The CSCI shall record actual-versus-expected outcomes for every verification case, including failures and inconclusive results.
- **VFY-005** : The CSCI shall record the exact firmware, configuration, simulator build and reference-manual revisions associated with qualification evidence.
- **VFY-006** : The CSCI shall separate requirements, verification and implementation responsibilities through independent review and change control, including when one contributor performs multiple roles.
- **VFY-007** : The CSCI shall prevent implementation changes from silently modifying approved requirements or expected test results.
- **VFY-008** : The CSCI shall require a documented resolution or explicit disposition of each hardware-correlation discrepancy before claiming qualification of affected behavior.
- **VFY-009** : The CSCI shall provide native/WASM build and deterministic equivalence tests from the first executable ISA milestone.

### 3.17 Packaging requirements

**Applicability:** All. **Trace parents:** ARCH-002,ARCH-008,ARCH-012. **Qualification:** I,D.

- **PKG-001** : The CSCI shall deliver the simulator as a versioned source distribution with Cargo metadata, applicable licenses and reproducible build instructions.
- **PKG-002** : The CSCI shall deliver independently reusable e200-isa and e200-core library crates.
- **PKG-003** : The CSCI shall deliver the native e200-sim executable or documented build artifact for supported platforms.
- **PKG-004** : The CSCI shall deliver the browser laboratory with its WebAssembly module and local hosting or launch instructions.
- **PKG-005** : The CSCI shall include device, package and board definitions needed by the declared release.
- **PKG-006** : The CSCI shall include example scenarios, regression assets, reference-document identifiers and capability documentation.
- **PKG-007** : The CSCI shall include qualification evidence and traceability artifacts for the declared release scope.
- **PKG-008** : The CSCI shall identify source and binary artifacts with release version and integrity information.
- **PKG-009** : The CSCI shall deliver the e200-spice program with the native e200-sim executable in every release package.
- **PKG-010** : The CSCI shall include in every release package the license and copyright texts of all third-party code that is linked into its programs, and the location of the source of code under a copyleft license.

### 3.18 Precedence and criticality of requirements

**Applicability:** All. **Trace parents:** ARCH-001,ARCH-004,ARCH-007,ARCH-008,ARCH-009. **Qualification:** I.

- **PREC-001** : The CSCI shall resolve architectural behavior conflicts using the approved core/device revision reference baseline rather than compiler or emulator behavior alone.
- **PREC-002** : The CSCI shall treat safe execution, deterministic timing, pin-boundary integrity, explicit unsupported behavior and qualification integrity as critical acceptance conditions.
- **PREC-003** : The CSCI shall do not waive critical acceptance conditions to improve performance or expand device support.
- **PREC-004** : The CSCI shall identify the implemented and qualified requirement subset for each staged release.
- **PREC-005** : The CSCI shall do not claim full-baseline completion until all applicable mandatory requirements are qualified or formally dispositioned.

## 4. Qualification provisions

### 4.1 Qualification methods

| Method | Acceptance evidence |
|---|---|
| T (Test) | Recorded execution with controlled inputs, expected outcomes and actual observations; instrumented where needed |
| I (Inspection) | Review of source, schemas, reference trace, configuration, documentation or artifact contents against the requirement |
| A (Analysis) | Evaluation of timing, determinism, resource measurements, waveform correlation or other collected evidence against approved criteria |
| D (Demonstration) | Observable operation of the required interface or capability |

The qualification annotation in Section 3 applies to every requirement within its group unless a per-requirement annotation supersedes it. Where multiple methods are listed, the qualification record shall account for each applicable method. A release shall not report a requirement as qualified solely because a test exists. Qualification status shall distinguish Passed, Failed, Not Run, Inconclusive and Not Applicable with documented justification.

### 4.2 Special qualification provisions

- **QPV-001:** Instruction qualification shall use reference-derived cases, including applicable nominal, boundary, illegal encoding, privilege, exception, memory and architectural state preservation cases.
- **QPV-002:** Native/WASM equivalence qualification shall compare canonical final architectural state and ordered externally observable event records for the same artifacts and inputs.
- **QPV-003:** Hardware-correlation qualification shall use matching firmware artifacts, equivalent electrical stimuli, documented measurement uncertainty and approved observation tolerances.
- **QPV-004:** Safety-related pin-level qualification shall use electrical endpoint observations and shall reject artificial guest-state mutation as evidence of normal firmware behavior.
- **QPV-005:** Qualification shall identify the exact release, core/device/board revision, model fidelity and relevant reference revision.
- **QPV-006:** Instruction and peripheral timing acceptance limits shall be obtained from approved reference data or measured hardware correlation; they shall not be inferred solely from nominal clock frequency.
- **QPV-007:** Qualification shall verify that unsupported behavior, incomplete results and missing observations cannot be reported as successful strict SIL evidence.

## 5. Requirements traceability

### 5.1 Forward traceability

The requirement group annotations in Section 3 establish child-to-parent traceability. The following reverse index accounts for all architectural parent requirements. Ranges are inclusive and refer to the identifiers in Section 3.

| Architectural parent | Stakeholder objective | Derived requirement groups |
|---|---|---|
| ARCH-001 | P1 | ISA-001 to ISA-029, CPU-001 to CPU-030, MEM-001 to MEM-016, INT-001 to INT-010, DATA-001 to DATA-010, SEC-001 to SEC-009, SW-001 to SW-006, QUAL-001 to QUAL-019, IMPL-001 to IMPL-018, PREC-001 to PREC-005 |
| ARCH-002 | P2 | WEB-001 to WEB-015, IFID-001 to IFID-003, API-001 to API-006, CLI-001 to CLI-010, NET-001 to NET-012, INT-001 to INT-010, CFG-001 to CFG-009, SEC-001 to SEC-009, ENV-001 to ENV-006, HW-001 to HW-003, RES-001 to RES-006, SW-001 to SW-006, COMM-001 to COMM-005, QUAL-001 to QUAL-019, IMPL-001 to IMPL-018, LOG-001 to LOG-006, PKG-001 to PKG-010 |
| ARCH-003 | P3 | MODE-001 to MODE-013, TIME-001 to TIME-024, SIL-001 to SIL-029 |
| ARCH-004 | P3 | TIME-001 to TIME-024, SCN-001 to SCN-023, SNAP-001 to SNAP-011, SIL-001 to SIL-029, API-001 to API-006, NET-001 to NET-012, DATA-001 to DATA-010, COMM-001 to COMM-005, QUAL-001 to QUAL-019, VFY-001 to VFY-009, PREC-001 to PREC-005 |
| ARCH-005 | P4 | PAD-001 to PAD-032, BOARD-001 to BOARD-018, SCN-001 to SCN-023, WEB-001 to WEB-015, IFID-001 to IFID-003, SIL-001 to SIL-029, API-001 to API-006, DATA-001 to DATA-010, CFG-001 to CFG-009, USER-001 to USER-004, TRAIN-001 to TRAIN-005 |
| ARCH-006 | P4 | PAD-001 to PAD-032, MCU-001 to MCU-035, BOARD-001 to BOARD-018, SCN-001 to SCN-023, WEB-001 to WEB-015, SIL-001 to SIL-029, INT-001 to INT-010, SAFE-001 to SAFE-012, IMPL-001 to IMPL-018, ACC-001 to ACC-012 |
| ARCH-007 | P4 | PAD-001 to PAD-032, FW-001 to FW-015, SCN-001 to SCN-023, IFID-001 to IFID-003, SIL-001 to SIL-029, API-001 to API-006, DBG-001 to DBG-006, SAFE-001 to SAFE-012, ACC-001 to ACC-012, PREC-001 to PREC-005 |
| ARCH-008 | P5 | ISA-001 to ISA-029, CPU-001 to CPU-030, FILE-001 to FILE-005, DATA-001 to DATA-010, QUAL-001 to QUAL-019, IMPL-001 to IMPL-018, LOG-001 to LOG-006, VFY-001 to VFY-009, PKG-001 to PKG-010, PREC-001 to PREC-005 |
| ARCH-009 | P5 | MODE-001 to MODE-013, ISA-001 to ISA-029, CPU-001 to CPU-030, MEM-001 to MEM-016, PAD-001 to PAD-032, MCU-001 to MCU-035, FW-001 to FW-015, CLI-001 to CLI-010, CFG-001 to CFG-009, SAFE-001 to SAFE-012, SEC-001 to SEC-009, RES-001 to RES-006, QUAL-001 to QUAL-019, IMPL-001 to IMPL-018, USER-001 to USER-004, VFY-001 to VFY-009, PREC-001 to PREC-005 |
| ARCH-010 | P3 | TIME-001 to TIME-024, SCN-001 to SCN-023, SNAP-001 to SNAP-011, SIL-001 to SIL-029, FILE-001 to FILE-005, DATA-001 to DATA-010, QUAL-001 to QUAL-019, LOG-001 to LOG-006 |
| ARCH-011 | P6 | TIME-001 to TIME-024, BOARD-001 to BOARD-018, SNAP-001 to SNAP-011, NET-001 to NET-012, INT-001 to INT-010, CFG-001 to CFG-009, COMM-001 to COMM-005 |
| ARCH-012 | P7 | CPU-001 to CPU-030, MEM-001 to MEM-016, MCU-001 to MCU-035, BOARD-001 to BOARD-018, FW-001 to FW-015, WEB-001 to WEB-015, IFID-001 to IFID-003, CLI-001 to CLI-010, DBG-001 to DBG-006, FILE-001 to FILE-005, SW-001 to SW-006, TRAIN-001 to TRAIN-005, ACC-001 to ACC-012, VFY-001 to VFY-009, PKG-001 to PKG-010 |

### 5.2 Reverse stakeholder traceability

| Stakeholder objective | Architectural requirements |
|---|---|
| P1 | ARCH-001 |
| P2 | ARCH-002 |
| P3 | ARCH-003, ARCH-004, ARCH-010 |
| P4 | ARCH-005, ARCH-006, ARCH-007 |
| P5 | ARCH-008, ARCH-009 |
| P6 | ARCH-011 |
| P7 | ARCH-012 |

### 5.3 Qualification allocation

| Requirement range | Qualification | Applicability |
|---|---|---|
| ARCH-001 to ARCH-012 | Individually annotated in 3.2.1 | All |
| MODE-001 to MODE-013 | T | All |
| ISA-001 to ISA-029 | I,T | All |
| CPU-001 to CPU-030 | T | Execution |
| MEM-001 to MEM-016 | T | Execution |
| TIME-001 to TIME-024 | T,A | Execution |
| PAD-001 to PAD-032 | T | Execution |
| MCU-001 to MCU-035 | I,T | All |
| BOARD-001 to BOARD-018 | T,I | All |
| FW-001 to FW-015 | T | All |
| SCN-001 to SCN-023 | T | All |
| SNAP-001 to SNAP-011 | T | All |
| WEB-001 to WEB-015 | D,T | All |
| IFID-001 to IFID-003 | I | All |
| SIL-001 to SIL-029 | T,I | All |
| API-001 to API-006 | T,I | All |
| CLI-001 to CLI-010 | D,T | All |
| DBG-001 to DBG-006 | T | Debug |
| NET-001 to NET-012 | T | All |
| FILE-001 to FILE-005 | I,T | All |
| INT-001 to INT-010 | I,T | All |
| DATA-001 to DATA-010 | I,T | All |
| CFG-001 to CFG-009 | T,I | All |
| SAFE-001 to SAFE-012 | T,I | All |
| SEC-001 to SEC-009 | T,I | All |
| ENV-001 to ENV-006 | T,D | All |
| HW-001 to HW-003 | I,D | All |
| RES-001 to RES-006 | T,A | All |
| SW-001 to SW-006 | I,T | All |
| COMM-001 to COMM-005 | T | All |
| QUAL-001 to QUAL-019 | I,T,A | All |
| IMPL-001 to IMPL-018 | I,T | All |
| USER-001 to USER-004 | D,I | All |
| TRAIN-001 to TRAIN-005 | D,I | All |
| LOG-001 to LOG-006 | I | All |
| ACC-001 to ACC-012 | T | Execution |
| VFY-001 to VFY-009 | I,T,A | All |
| PKG-001 to PKG-010 | I,D | All |
| PREC-001 to PREC-005 | I | All |

### 5.4 Staged release allocation

The following allocation preserves the architecture proposal's implementation sequence without relaxing the final baseline. Peripheral priorities P0 to P3 are implementation priorities, not safety classifications. The release manifest required by PREC identifies the exact qualified subset.

| Stage | Required capability allocation |
|---|---|
| 0 | ISA and reference inventory, profile identification, requirements and verification baseline |
| 1 | Initial VLE/core interpreter, safe memory, native/WASM equivalence |
| 2 | Deterministic time, event kernel, pads, nets, capture |
| 3 | MPC5744P boot, memory, clocks, reset, INTC and PIT (P0) |
| 4 | SIUL2 GPIO and DEVKIT pin-level acceptance (P0) |
| 5 | FreeRTOS scheduling, timers and exceptions |
| 6 | FlexPWM, ADC, eTimer, FlexCAN, LINFlexD, SWT, STM and CAN/XCP tests (P1) |
| 7 | Browser laboratory and external tooling |
| 8 | MPC5748G multicore, shared memory, inter-core synchronization and distributed ECU operation |
| 9 | Remaining e200 profiles and instruction extensions; applicable DSPI, I2C and eDMA (P2), Ethernet and FCCU (P3); final capability closure |

Cycle-accurate mode is separately conditional on a qualified timing model; the initial release target is instruction-timed SIL. Full instruction coverage is a final-baseline condition, not a prerequisite to the first staged release.

## 6. Notes

### 6.1 Terms and abbreviations

| Term | Definition |
|---|---|
| ADC | Analog-to-digital converter |
| CAN | Controller Area Network |
| CSCI | Computer Software Configuration Item |
| DWARF | Debugging information format |
| ECC | Error-correcting code |
| ECU | Electronic control unit |
| ELF | Executable and Linkable Format |
| FCCU | Fault Collection and Control Unit |
| GPIO | General-purpose input/output |
| GPR | General-purpose register |
| HIL | Hardware-in-the-loop |
| ISA | Instruction set architecture |
| JIT | Just-in-time compilation |
| MCU | Microcontroller unit |
| MMIO | Memory-mapped input/output |
| Net | Electrical connection with one or more driver and receiver endpoints |
| Pad | Silicon I/O cell, distinct from a bonded package pin and board connector |
| PC | Program counter |
| PWM | Pulse-width modulation |
| SIL | Software-in-the-loop |
| SPE | Signal Processing Engine |
| SPR | Special-purpose register |
| SRS | Software Requirements Specification |
| VCD | Value Change Dump |
| VLE | Variable Length Encoding |
| WASM | WebAssembly |
| XCP | Universal Measurement and Calibration Protocol |

### 6.2 Unresolved baseline inputs

| Item | Required baseline input | Impact |
|---|---|---|
| TBD-01 | Complete revision-specific opcode inventory, encoding tables, architectural semantics and applicability | ISA/CPU individual instruction qualification |
| TBD-02 | Core latency, bus and pipeline timing tables or hardware measurements | Instruction-timed and cycle-accurate qualification |
| TBD-03 | Approved device manual revisions, errata, register maps and reset behavior | MCU and peripheral qualification |
| TBD-04 | Approved package/DEVKIT revisions, connector mapping and component parameters | Pad/board and HIL correlation |
| TBD-05 | Approved performance, memory and throughput acceptance limits and reference host | Quantitative resource qualification |
| TBD-06 | Frozen ELF artifacts, firmware configuration, expected behavior and tolerances | Acceptance workload qualification |
| TBD-07 | Exact protocol schema and compatibility baseline; supported external standard revisions | External interface qualification |
| TBD-08 | Approved scope of ECC, analog, low-power and cycle-accurate models | Capability and fidelity claims |

This baseline requires complete opcode coverage by reference and inventory, but does not enumerate individual opcode-specific bit fields or invent timing values. Those are unresolved source-controlled inputs. The new derived requirements, staged allocations and verification methods are proposed for review; the original architecture's twelve ARCH identifiers are retained.
