# e200-sim against qemu-system-e200

Measured on 2026-12-31 with Hello_World_FreeRTOS on the DEVKIT-MPC5744P. These are results of one laptop on battery, not a promise. Reference: Req: RES-003, HW-003.

## Result

| Question | e200-sim | qemu-system-e200 | Faster |
|---|---|---|---|
| Run 10 virtual seconds as fast as possible | 0.18 s | 0.92 s (shift=4), 1.83 s (shift=3) | e200-sim, 5 to 10 times |
| Execute every instruction, without skipping idle loops | 24 million/s | 680 million/s | QEMU, 28 times |
| Step one instruction and read the LED, over SIL | 52,000 steps/s | 24,000 steps/s | e200-sim, 2.2 times |
| Step one instruction and read the LED pin, over GDB | 81,000 steps/s | 25,000 steps/s | e200-sim, 3.2 times |
| Single-step from reset until the LED is on | 1.8 s | 5.2 s (shift=4), 6.8 s (shift=3) | e200-sim, 2.9 to 3.7 times |

- **e200-sim wins the full-speed run only because it skips idle loops.** This firmware does almost nothing but wait. Firmware that keeps the core busy gets no such gain, and QEMU then executes far more instructions per second.
- **e200-sim steps faster** at every step size that was measured.

## Full speed

One request runs the program from reset. The median of five rounds, with the range in brackets.

| Simulator | Virtual time | Instructions | Wall time | Times real time | Million instructions/s |
|---|---|---|---|---|---|
| e200-sim | 10 s | 1,599,207,789 | 0.184 s (0.175 to 0.203) | 54 | 8,716, most of them skipped |
| QEMU, shift=4 | 10 s | 625,000,000 | 0.920 s (0.880 to 1.002) | 10.9 | 680 |
| QEMU, shift=3 | 10 s | 1,250,000,000 | 1.833 s (1.751 to 1.882) | 5.5 | 682 |
| e200-sim `--no-idle-skip` | 1 s | 159,216,804 | 6.565 s (6.228 to 9.451) | 0.15 | 24 |

`shift=N` gives each instruction of QEMU 2^N ns of virtual time, which sets the speed of its core: 125 million instructions per second with 3, 62.5 million with 4. e200-sim executes 159 million per virtual second here. So `shift=3` is the closer match in work, and `shift=4` is what the QEMU documents use.

| Simulator | Start of the process to the first answer | Peak memory |
|---|---|---|
| e200-sim | 0.117 s | 16 MiB |
| QEMU, shift=4 | 0.017 s | 30 MiB |
| QEMU, shift=3 | 0.018 s | 30 MiB |

The start is not part of the wall time above.

## Stepping with one LED reading per step

The program first runs for 100 ms. Then each step is one request to advance and one to read the red LED, each with its answer. Microseconds of wall time per step, median of five rounds, everything on one processor core.

| Step | e200-sim | QEMU, shift=3 | QEMU, shift=4 | e200-sim against the faster QEMU |
|---|---|---|---|---|
| 1 instruction | 19.2 | 42.2 | 41.9 | 2.2 times |
| 1 us | 22.1 | 41.6 | 41.9 | 1.9 times |
| 10 us | 21.7 | 43.5 | 41.6 | 1.9 times |
| 100 us | 24.0 | 59.9 | 50.2 | 2.1 times |
| 1 ms | 34.4 | 213 | 132 | 3.8 times |
| 10 ms | 165 | 1,751 | 941 | 5.7 times |

Without the LED reading:

| Step | e200-sim | QEMU, shift=3 | QEMU, shift=4 |
|---|---|---|---|
| 1 instruction | 9.4 | 27.6 | 27.8 |
| 1 us | 12.2 | 27.5 | 27.7 |
| 10 us | 12.4 | 29.0 | 27.9 |
| 100 us | 13.6 | 42.9 | 35.5 |
| 1 ms | 24.2 | 197 | 116 |
| 10 ms | 152 | 1,735 | 927 |

Up to 10 us the time hardly depends on the length of the step, so the exchange of messages dominates. In longer steps e200-sim also gains from skipping the idle loop, which firmware that is busy would not allow. In a loop with 1 ms steps and one reading, e200-sim runs 29 times faster than real time, and QEMU 4.7 or 7.6 times.

## From reset to the first light

The client steps from reset and reads the red LED after each step, until it is on.

| Step | Simulator | Steps | Instructions | Virtual time | Wall time |
|---|---|---|---|---|---|
| 1 instruction | e200-sim | 94,549 | 94,549 | 5.480 ms | 1.823 s |
| 1 instruction | QEMU, shift=3 | 161,694 | 161,694 | 1.294 ms | 6.787 s |
| 1 instruction | QEMU, shift=4 | 123,194 | 123,194 | 1.971 ms | 5.215 s |
| 1 us | e200-sim | 5,480 | 94,600 | 5.480 ms | 0.119 s |
| 1 us | QEMU, shift=3 | 1,294 | 161,750 | 1.294 ms | 0.059 s |
| 1 us | QEMU, shift=4 | 1,956 | 123,228 | 1.972 ms | 0.085 s |
| 100 us | e200-sim | 55 | 97,798 | 5.500 ms | 0.011 s |
| 100 us | QEMU, shift=3 | 13 | 162,500 | 1.300 ms | 0.006 s |
| 100 us | QEMU, shift=4 | 20 | 125,000 | 2.000 ms | 0.005 s |

The start-up of the firmware takes a different virtual time in the two simulators. With steps of a fixed time, QEMU therefore needs fewer steps and arrives first, although each step takes longer. Neither time was compared with a board, and the cause of the difference was not looked into.

## Stepping with the GDB protocol

20,000 single steps from reset. The LED reading is a read of SIUL2_GPDO43, the output register of the red LED. QEMU is set to let interrupts and timers run while it steps, as e200-sim does.

| Test | e200-sim | QEMU, shift=3 | QEMU, shift=4 |
|---|---|---|---|
| Step and read, us per step | 12.3 | 39.4 | 39.7 |
| Step only, us per step | 6.8 | 26.8 | 26.6 |
| Step and read, steps/s | 81,000 | 25,400 | 25,200 |
| Step only, steps/s | 148,000 | 37,400 | 37,700 |

The client is a minimal one. GDB itself reads more after each step and is slower with both.

## How much the processor cores matter

The same tests, with client and simulator free to use the four fast cores. Microseconds per step with an LED reading, median and range.

| Test | Simulator | One core | Four cores |
|---|---|---|---|
| SIL, 1 instruction | e200-sim | 19.2 (18.6 to 24.1) | 18.6 (18.5 to 19.5) |
| SIL, 1 instruction | QEMU, shift=3 | 42.2 (40.6 to 44.7) | 63.9 (38.9 to 65.8) |
| SIL, 1 instruction | QEMU, shift=4 | 41.9 (41.3 to 45.1) | 67.9 (38.7 to 77.8) |
| SIL, 1 us | e200-sim | 22.1 (21.4 to 27.5) | 42.4 (21.0 to 51.1) |
| SIL, 1 us | QEMU, shift=3 | 41.6 (40.0 to 45.7) | 67.1 (39.1 to 72.7) |
| SIL, 1 us | QEMU, shift=4 | 41.9 (41.1 to 46.3) | 64.1 (39.2 to 73.8) |
| GDB, 1 instruction | e200-sim | 12.3 (11.9 to 12.7) | 36.8 (35.2 to 37.1) |
| GDB, 1 instruction | QEMU, shift=3 | 39.4 (38.6 to 40.5) | 67.0 (64.1 to 72.0) |
| GDB, 1 instruction | QEMU, shift=4 | 39.7 (38.8 to 40.2) | 65.9 (63.1 to 69.2) |

On several cores the results of one test differ by up to 2.4 times. On one core they are faster in most cases and steady. To step fast, start the client and the simulator with `taskset -c 1`.

## Method

- **Host.** Intel Core Ultra 7 355, 54 GiB of memory, Linux 7.0.0-48. On battery, governor `powersave`, energy preference `balance_power`. With mains power the times may be shorter. A desktop session was running.
- **Firmware.** `target/firmware/elf/Hello_World_FreeRTOS.elf`, SHA-256 `08b1141eba68...`, built by `tools/firmware/build.sh`. Both simulators load the same file.
- **e200-sim.** 0.1.0, sources of commit 65e363c, `cargo build --release` with Rust 1.98.1, no PGO. Functional timing.
- **QEMU.** 11.2.50, package `powerpc-vle-qemu 11.2.50~git20261228.917dceb0f7`, without TCG debug checks. `-icount shift=N,sleep=off`, lockstep with `sil-strict=on`. Without `-icount`, virtual time follows the wall clock, so that mode was not measured.
- **Client.** `tools/speed/qemu_bench.rs` drives both over TCP on the loopback interface, one request at a time. Its own time is part of every step.
- **Checks.** In each full-speed run the client checks that every LED changes at its period of 1, 2 or 4 s, within 0.1 ms. All runs passed, and the instruction counts were the same in all rounds.
- **Instructions.** e200-sim reports them. For QEMU they are the virtual time divided by 2^N ns, which holds because this firmware never puts the core to sleep.
- **Rounds.** Five of each test, one test at a time. The full-speed tests used the four fast cores.

## Repeat it

You need the ELF, a release build of `e200-sim` and the QEMU package. `MAP_HASH` is the hash of the board's netlist in the QEMU sources, which strict mode asks for.

```sh
rustc --edition 2024 -O -o target/qemu_bench tools/speed/qemu_bench.rs
export MAP_HASH=$(sha256sum ../qemu-powerpc-e200-eabi/plans/devkit-mpc5744p-nets.tsv | cut -c1-16)
taskset -c 0-3 target/qemu_bench run 5
taskset -c 1 target/qemu_bench step 5
taskset -c 1 target/qemu_bench light 5
taskset -c 1 target/qemu_bench gdb 5
```

The output is CSV. `E200_SIM`, `QEMU` and `ELF` name other files. The four commands take about four minutes.
