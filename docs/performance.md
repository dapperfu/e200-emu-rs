# Performance

Measured on 2026-12-31. These are results of one host, not a promise. Reference: Req: RES-003, RES-004, HW-003.

[qemu-benchmark.md](../qemu-benchmark.md) compares the speed with `qemu-system-e200`, at full speed and in steps.

## Host and method

- **Host.** Intel Core Ultra 7 355 with 8 processors, of which 4 are fast, and 54 GiB of memory. Linux 7.0, Rust 1.98.1, Node.js 24.24.
- **Build.** `cargo build --release`, unless a table says something else. The first state is commit a041322.
- **Firmware.** The programs that the scenarios name, with the hashes in the scenario files or built by `tools/firmware`.
- **Settings.** Functional timing, unless the scenario says something else. Each scenario captures the signals that it checks.
- **Time.** User time of the process. For the scenario table, six scenarios ran at the same time. For the other tables, one program ran alone on a fast processor, and the lowest of two or three runs counts. Repeated runs differ by up to 5 %.
- **Same results.** All 39 scenario reports, and those of the PGO build, are equal to the byte with the reports of a041322.

## Scenarios

Seconds of user time. The first column stopped at a limit of 55 s.

| Scenario | a041322 | Now | With PGO |
|---|---|---|---|
| turn-signal | over 55 | 5.3 | 4.9 |
| mpc5748g-bctu-pit-adc | over 55 | 5.2 | 3.9 |
| flash-ecc-double | over 55 | 0.06 | 0.05 |
| hello-world-pll-interrupt | 39.9 | 0.06 | 0.06 |
| fault-manager | 35.4 | 2.3 | 1.8 |
| xbic-dma | 24.3 | 0.12 | 0.11 |
| fccu-fault-reaction | 13.8 | 8.0 | 6.7 |
| mpc5748g-emios | 6.3 | 4.3 | 3.4 |
| blink5 | 5.8 | 1.9 | 1.4 |

`e200-sim test scenarios/*.yaml` runs all 39 in 10 s on 8 processors.

## Instructions per second

Millions of guest instructions per second, summed over all cores.

| Program | a041322, every round | Now, every round | PGO, every round | Now, loops skipped |
|---|---|---|---|---|
| Blink5, one core, 1 s | 19 | 25 | 34 | 312 |
| hello_pll, three cores, 0.2 s | 7 | 10 | 12 | 16 |

"Every round" is `--no-idle-skip`. With it, Blink5 needs 6.4 s for one simulated second, and without it 0.5 s.

## Lockstep

Seconds of elapsed time, the lowest of three runs, each with one program at a time. `--lockstep on` has the default delay of 2 cycles.

| Program | Simulated | Off | On | Factor |
|---|---|---|---|---|
| Hello_World_FreeRTOS, functional | 1 s | 0.06 | 0.10 | 1.7 |
| Hello_World_FreeRTOS, instruction-timed | 1 s | 0.06 | 0.09 | 1.4 |
| HeartBeatCAN, functional | 1 s | 0.54 | 1.13 | 2.1 |
| HeartBeatCAN, instruction-timed | 1 s | 0.40 | 0.75 | 1.9 |
| Hello_World_FreeRTOS, `--no-idle-skip` (two runs) | 0.15 s | 1.0 | 2.7 | 2.6 |

With lockstep off, the reports of the 39 scenarios are equal to the byte with those before the checker was added.

Idle loops are skipped while both cores are equal. A hidden fault makes them differ, so from then on every round is executed. The last row shows what that costs: a program that sleeps in a loop then runs slower than real time.

## WebAssembly

`node tools/speed/wasm.mjs PKG SCENARIO...` runs a scenario in the engine of the web page. PKG is an output folder of wasm-pack. The memory is that of the engine, or the largest of the native process.

| Scenario | Native | WebAssembly |
|---|---|---|
| blink5 | 1.7 s, 18 MiB | 2.8 s, 8 MiB |
| mpc5748g-emios | 3.6 s, 19 MiB | 7.3 s, 12 MiB |
| fccu-fault-reaction | 7.1 s, 18 MiB | 11.0 s, 14 MiB |
| ecm1 | 0.24 s, 18 MiB | 0.42 s, 13 MiB |

## Where the gain comes from

- **Loops that poll a register** are skipped up to the next event when the model says that the read has no effect and the value cannot change.
- **Loops of several cores** are skipped together.
- **Loops that count in memory** never repeat a state. The effect of many rounds is computed from their instructions.
- **Flash words** are cached. A step took 1270 host instructions and now takes 900.
- **Scenarios** run on all processors. `--jobs` limits them.
- **Profile-guided optimization** saves 8 to 25 % of the time in the scenarios that take more than a second. `tools/build-pgo.sh` makes that build with the stable toolchain, which the tables show. It needs `rustup component add llvm-tools`. The nightly toolchain of that day was up to 24 % faster in the scenarios and equal in instructions per second.

## What gained nothing

- **SIMD.** AVX2 (`-C target-cpu=x86-64-v3`) made three of four scenarios 2 to 5 % slower and one 1 % faster. `simd128` in WebAssembly changed the time by 2 % at most. The simulator has no loop over long arrays: it executes one instruction, and each depends on the one before.
- **Facts of an instruction worked out at decode**, **clock edges without 128-bit division**, and **lending the decoded instruction** instead of copying it. Each changed the time by less than the noise and was dropped.

## What limits it now

A program that stays busy on three cores returns to the board after each instruction, because the cores can affect each other. What keeps fccu-fault-reaction busy has not been looked into.
