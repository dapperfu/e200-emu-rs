# Lockstep checker core and fault injection

Prompt: What is the feasibility of adding a 'lockstep' mode where a second processor runs N number of cycles behind, and then comparing them. With debugging there should be a way to do fault injection. This way it is safely emulated. Then: Write the plan.

## Goal

- The MPC5744P runs its checker core N cycles behind core 0 and compares what leaves both cores. A mismatch reaches the FCCU, so firmware can be tested against it.
- A test or a debugger can put a fault into either core. The run says whether it was detected, and after how long.
- With lockstep off, which is the default, all results stay the same to the byte.

Not in this plan: lockstep of the DMA (NCF13), NCF69, caches, the self-test of the checker (LBIST), devices other than the MPC5744P, and a tool for campaigns of many faults.

## What the manuals say

P is the MPC5744P Reference Manual Rev. 6, PA its Addendum Rev. 2, M the MPC5777M Reference Manual Rev. 4.3, R the MPC5746R Reference Manual Rev. 6.

| Fact | Source |
|---|---|
| The checker is an e200z424 that executes the same instructions as core 0 | P 7.2 |
| The delay of the DMA checker is 2 cycles, with "the same methodology" as the cores | PA chapter 2 |
| The delay of the core checker is 2 clocks on two related chips. P gives no number for the core | M 6.4.2, R 75.4.2 |
| Outputs of the main core are delayed and then compared. Its inputs are delayed and then given to the checker. The checker has no way to the crossbar | M 6.4.2 |
| Cores that are out of lock need a reset | M 6.4.2 |
| NCF11: core interface. NCF12: data memory interface. NCF45: checker disabled | PA Table 2-22 |
| No fault causes a functional reset by default | PA Table 2-22, note |
| RCCU_STAT at 0xFFC0C004, most significant bit: 1 while the cores are compared | P 11.3 |
| SSCM_UOPS[CCE] from the soc_conf DCF record enables the checker. Default 1 | P Table 7-30 |
| In debug mode the comparison is off, and that does not raise NCF45 | P 11.3, PA Table 2-22, note 8 |

Where M and R stand in for the MPC5744P, the code says so as an assumption.

## What a prototype showed

A changed copy of 977f7b0 outside the repository, functional timing unless stated, `--no-idle-skip`:

- 19 programs, 317 million steps, delay 2: no false mismatch. Also none in runs of 60 ms with the e200z424 profile, and with instruction timing. Two programs also ran with a delay of 0 and 100.
- User time 1.13 to 3.39 s (Hello_World_FreeRTOS) and 2.04 to 3.90 s (XBIC_DMA), median of three.
- 600 flips of one bit in a general register, in three programs: 187 detected, 50 without a difference in the CPU registers at the end, 363 still hidden after 20 ms.

It counted the delay in steps, not cycles. It did not cover skipped idle loops, snapshots, resets during a run, breakpoints, or the way to the FCCU. Those are the risks of this plan.

## Design

### Checker and comparison

- **New module** `crates/sim-mcu/src/lockstep.rs`. `Mcu` holds it as an option. No change to the instruction code of `e200-core`.
- **Record.** The bus of core 0 is wrapped. Each step is queued with its start tick, interrupt inputs, NMI and machine check pulses, idle time, acknowledged vector, and every bus access with its answer.
- **Replay.** The checker takes a step when time reaches its start tick + N. Its bus never reaches the device: it compares each request with the recorded one and gives the recorded answer. So a register with a side effect is read once.
- **Compared:** kind, address, width, data and attributes of each access, their number and order, and the acknowledgement of interrupts. Registers are not compared.
- **Time of a mismatch.** It takes effect at the clock edge where the checker acts, also when core 0 sleeps by then. The run loop therefore treats the next step of the checker as an event.
- **After a mismatch.** The fault input stays high and the comparison stops until a reset. A write that core 0 already made is not undone, as on the chip.
- **Profile.** The checker uses the profile of core 0. The e200z424 profile has no cache registers, so firmware that sets up the cache could cause a false mismatch, although M 6.4.2 lists cache control among the duplicated parts.
- **Breakpoints** exist on core 0 only. A step that a breakpoint stops is not queued.

### Idle loops

Speed above real time depends on skipping them, so this is part of the first version.

1. Before a skip, a copy of the checker runs through the queue.
2. Only if it then has the state of core 0 may the loop be skipped. A hidden difference means that the loop is executed in full.
3. After the skip, the checker takes the state of core 0. Their equality was just shown.
4. A skip ends at least N cycles before the next event, so that the queue is full again and an injected fault meets both cores where it would without a skip.

### Settings

`lockstep` has three values, in the CLI (`--lockstep`), scenario files and CONFIGURE:

| Value | Meaning |
|---|---|
| `off` (default) | The checker is not simulated, and `capabilities` says so. As today |
| `on` | The checker runs. RCCU_STAT reads 0x80000000 |
| `disabled` | A chip whose DCF record turns the checker off. RCCU_STAT reads 0, SSCM_UOPS[CCE] is 0 and NCF45 is raised |

`--lockstep-delay N` counts core clocks, default 2, range 0 to 1000. On a device without a checker, `on` and `disabled` are errors.

### Fault injection

A new kind for the existing FAULT operation and the `fault` stimulus:

| Field | Values |
|---|---|
| `core` | `main` or `checker` |
| `target` | A register (GPR, PC, LR, CTR, CR, XER, MSR, SPR), or `address`, `write_data` or `read_data` of the next bus access |
| `mask` | The bits |
| `mode` | `flip` once, or `stuck_high` or `stuck_low` until cleared |
| when | `at` a time, or `after` a number of instructions of core 0 |

- **GDB:** `monitor inject CORE TARGET MASK [MODE]`, `monitor inject clear`, `monitor lockstep`.
- **Ordinary debugger writes** go to both cores and never cause a mismatch. They make the run no evidence, as today.
- **An injected fault is a modeled fault, not a debugger write** (SAFE-002). Reports list it, as they do for memory cells.
- **Outcome of each fault:** `detected` with cause and latency, `no_effect` when both cores are equal at the end, or `hidden` when they differ without a mismatch.
- Without lockstep, only `main` is accepted and the outcome is `not_compared`.

## Requirements to add

MCU-005 stays. TBD-08, the scope of the checker, is settled by the answers below.

| ID | Text in short |
|---|---|
| MCU-034 | Run the checker with a configurable delay and compare all outputs of the core |
| MCU-035 | Report a mismatch and a disabled checker through FCCU, RCCU_STAT and SSCM_UOPS |
| SAFE-012 | Inject faults into either core, apart from debugger writes, and list them in all evidence |
| SCN-023 | Schedule core faults in scenarios, and check their outcome |
| SIL-029 | Offer the same through FAULT, and the lockstep state through READY |
| DBG-006 | Offer injection and the lockstep state through GDB monitor commands |
| TIME-024 | Give the same results with and without skipped idle loops while lockstep is on |

## TODO

Each edit is its own commit. Requirements come before code.

- [x] Save this plan
- [x] Add the requirements above to `reqs/e200-sim-SRS.md`, and settle TBD-08
- [x] Record and replay with a delay in cycles, in `lockstep.rs`, with unit tests for each kind of mismatch
- [x] Connect it to the run loop in `mcu.rs`: sleep, clock changes, resets, breakpoints and debugger writes
- [x] Store checker and queue in snapshots. Raise the snapshot version from 12 to 13 and update `reqs/snapshot-layout.txt`
- [x] Skip idle loops with lockstep on
- [x] Route mismatches to NCF11, or NCF12 for the data memory at 0x50800000, and the disabled checker to NCF45. Model RCCU_STAT and SSCM_UOPS[CCE]. Correct `missing` in `mpc5744p.toml` and the output of `capabilities`
- [x] Add the settings to CLI, scenarios and protocol, with `docs/protocol.schema.json`
- [x] Add core faults to the control interface, with their outcomes
- [x] Add them to scenarios, SIL, the Python client and the GDB monitor
- [x] Add the scenario `lockstep-fault-reaction.yaml`: a flipped bit leads to NCF11 and to the reaction that the firmware set up. First check whether Fault_Manager enables NCF11. If not, write a small program for it in `tools/firmware`
- [ ] Measure, and update `docs/performance.md`, `scenarios.md`, `debugging.md`, `protocol.md`, `cli.md` and `timing.md`

## Done when

- All 39 scenario reports are equal to the byte with those of 977f7b0 while lockstep is off, and the time differs by no more than the noise.
- The MPC5744P programs of the prototype have no mismatch with lockstep on, in both timing modes, with delays of 0, 2 and 100.
- Reports with lockstep on are equal with and without `--no-idle-skip`, with and without injected faults, and after a snapshot is restored in the middle.
- Hello_World_FreeRTOS runs faster than real time with lockstep on and loops skipped.
- A busy program takes at most 3 times the time that it takes without lockstep. If not, the measured number is documented.
- Each injection target has a test that shows a detected fault, and there is a test for `no_effect` and one for `hidden`.
- Format, clippy, all tests, trace, audit, fuzz, manifest and equivalence pass, as in CI.

## Limits to document

- Both cores run the same code of the simulator. A mistake in the simulator is the same in both and is not found.
- The rate of detected faults says nothing about the diagnostic coverage of the chip.
- Pipeline and caches are not modeled, so the latency in cycles is an estimate.

## Questions, with the answer assumed until the user says otherwise

1. Is lockstep on by default, as on the chip? No. It makes busy programs 2 to 3 times slower, and today's results would change.
2. Which delay is the default? 2 cycles. It is stated for the DMA of this chip and for the cores of two related ones.
3. Does the simulation stop at a mismatch? No. The FCCU and the firmware react, as on the chip. A stop on request could be added.
4. What does the comparison do while GDB is attached? It stays on, because this debugger does not disturb the cores. A setting that turns it off, as on the chip, is not in the first version.
5. Do ordinary register writes in GDB go to both cores? Yes. Otherwise every edit in a debugger would look like a hardware fault.
6. Should registers be compared too, to find hidden faults at once? Not as a fault, since the chip cannot see them. The outcome `hidden` reports them.
7. Is a run with an injected fault still evidence? Yes, with the fault listed, as for memory cells.
8. Can both cores get the same fault, as from a common cause? Yes, with two entries. The delay means that they meet different instructions unless `after` is used.
9. What happens to a fault that sticks when the device is reset? It stays until it is cleared, like broken hardware. A flipped bit is gone.
10. Does the fault input stay high after a mismatch until a reset? Yes. No manual here says how long it lasts, but M 6.4.2 demands a reset to get back in lock.
11. Which profile has the checker? That of core 0, for the reason above.
12. Should the MPC5748G have a checker for experiments? No. Its manual describes none.
13. Is a tool for campaigns of many random faults wanted? Later. The outcome of each fault is made so that a script can count them.
14. Does the browser laboratory get controls for this? Not in this plan.
15. May the snapshot version go up, so that older snapshots are refused? Yes. The checker is a part of the state.
