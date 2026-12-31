# Simulation speed

Prompt: Start on performance upgrades. Profile slow parts of the code and emulation. Lean into SIMD and other acceleration tools.

## What was measured

Release build of a041322 on an 8-core x86-64 host with AVX2. Samples of the program counter every millisecond, six scenarios at a time. User time of `e200-sim test`:

| Scenario | User time | Where it goes |
|---|---|---|
| flash-ecc-double, turn-signal, mpc5748g-bctu-pit-adc | over 55 s, stopped | A loop polls one status register |
| hello-world-pll-interrupt | 39.9 s | A loop counts in RAM |
| fault-manager, flash-ecc-single | 35.4 s, 34.0 s | Polling |
| xbic-dma | 24.3 s | Interpreter, crossbar check |
| turn-signal-bus | 14.5 s | Two devices, polling |
| mpc5748g-hello-pll-interrupt | 14.3 s | 53 % in the loop of the board, 43 % in the search for the next event |

- Idle loops are skipped only when they read nothing but memory. In 400 ms, turn-signal reads UARTSR of LINFLEXD_1 5.2 million times.
- With several running cores, a run lasts about one instruction, so the search for an idle loop never begins, and the next event of the board is worked out again each time.
- Each step compares strings (`rfdi`, `multiple`, the latency key) and copies an instruction of some 60 bytes.
- `TickClock::edge` divides 128-bit numbers.

## Rules

- Results stay the same to the byte: every scenario report is compared with that of a041322, and with `--no-idle-skip`.
- No `unsafe` in the project (IMPL-002), no JIT (IMPL-010), and a cache only with exact invalidation (IMPL-011).
- A change that does not show a gain in a measurement is not kept.

## TODO

- [x] Save this plan
- [ ] Work out the facts of an instruction once, when it is decoded. Tried and dropped: blink5 3.95 to 3.92 s, mpc5748g-emios 4.85 to 4.88 s
- [ ] Find clock edges without a 128-bit division where the period is a whole number of picoseconds. Tried and dropped with the above
- [ ] Run the cores of one device in turn without going back to the board. Not done: the skipping of loops of several cores covers most of it, and programs that stay busy on three cores still pay for it
- [x] Skip loops that poll a register whose value cannot change before the next event (ff17679)
- [x] Skip loops of several cores together (37c8c55)
- [x] Skip loops that count in memory, by computing the effect of many rounds
- [x] Shorten the way of a fetch and a load through the memories, with a cache of flash words
- [x] Measure SIMD and builds: x86-64-v3, WebAssembly simd128, profile-guided optimization
- [x] Compare all reports, run all tests, write the numbers down

## Questions, with the answer assumed until the user says otherwise

1. May results change for speed? No, not by a byte.
2. Is `unsafe` allowed for SIMD intrinsics? No. IMPL-002 forbids it, so SIMD comes from the compiler or from safe library types.
3. Is a nightly compiler acceptable for `std::simd`? No, the build stays on stable.
4. Is a new dependency for SIMD acceptable? Only with a measured gain, and it would be listed in docs/dependencies.md.
5. May a released binary need AVX2? No. The default build runs on every x86-64, and a faster build is an option.
6. May the browser package need WebAssembly simd128? Only if it gains. All current browsers have it.
7. Which matters more, one long run or many scenarios? One long run. Scenarios already run side by side in `e200-verify`.
8. May devices run on several host threads? Not in this plan. The order of events between devices must stay fixed.
9. Which timing mode comes first? Both. Functional has the longest scenarios.
10. May snapshots change their format? Only if nothing else works. No step here needs it.
11. Do traces and coverage have to stay exact while loops are skipped? Yes, including the number of reads of each register.
12. What happens when a debugger or a register trace is active? Loops that poll registers are then executed in full.
