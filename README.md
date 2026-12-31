# e200-rs

A simulator for NXP e200 microcontrollers, written in Rust. It runs the ELF file that you would flash, on a model of the chip and its board. You can press buttons, set voltages, send CAN frames, inject faults and check what the firmware does.

| Board | Chip |
|---|---|
| DEVKIT-MPC5744P Rev E1 | MPC5744P, LQFP144 |
| DEVKIT-MPC5748G Rev B and Rev D | MPC5748G, LQFP176 |

It runs on the command line, from Python, with a debugger and in the browser. It does not use QEMU.

**[Website](https://dapperfu.github.io/e200-emu-rs/)**: [why a rewrite](https://dapperfu.github.io/e200-emu-rs/why.html), [emulate a program](https://dapperfu.github.io/e200-emu-rs/emulate.html), [test firmware](https://dapperfu.github.io/e200-emu-rs/sil.html), [speed](https://dapperfu.github.io/e200-emu-rs/speed.html), [documentation](https://dapperfu.github.io/e200-emu-rs/documentation.html). Or [try it in the browser](https://dapperfu.github.io/DEVKIT-MPC5744P-SIL/sil/).

## How it works

The simulator executes the instructions of the ELF file. Register accesses reach models of the peripherals, their signals go through the pads that the firmware configured, and nets connect the pads to the LEDs, buttons, potentiometer and connectors of the board. Everything shares one virtual time, so the same run gives the same result again.

The test harness is built in. It presses buttons, sets voltages, sends CAN frames, injects faults and checks the answers on that same virtual time, and the firmware needs no special build. Describe a test in a YAML file, a [scenario](https://dapperfu.github.io/e200-emu-rs/scenarios.html), or control the run from a program over the [SIL protocol](https://dapperfu.github.io/e200-emu-rs/protocol.html).

## Why not QEMU

Before e200-rs, this firmware ran on a fork of QEMU with a test bridge added to it. That worked, but testing embedded firmware is mostly about pins, time and faults, and in QEMU those had to be added from outside. So the simulator was written again from the reference manuals.

- **Hooks in the design.** Driving a pin, cutting a wire, breaking a memory cell and flipping a bit in a core are operations of the simulator. They share one interface and one clock with the firmware, so a run can be repeated exactly. With the bridge, pins, reset and CAN each had a channel of their own, and CAN took its timing from the host.
- **The browser.** The engine does no input or output of its own, so the same code compiles to WebAssembly. It runs in a web page without a server, and the firmware stays on your computer. CI checks that the native and the WebAssembly build give equal records.
- **Speed where tests spend it.** Tests stop often to look at a pin, and firmware mostly waits. e200-rs is faster at both.

| Measured with Hello_World_FreeRTOS | e200-rs | QEMU fork | Faster |
|---|---|---|---|
| Step one instruction and read an LED | 52,000 steps/s | 24,000 steps/s | e200-rs, 2.2 times |
| The same over the GDB protocol | 81,000 steps/s | 25,000 steps/s | e200-rs, 3.2 times |
| Run 10 simulated seconds | 0.18 s | 0.92 to 1.83 s | e200-rs, 5 to 10 times |
| Execute busy code, nothing skipped | 24 million/s | 680 million/s | **QEMU, 28 times** |

e200-rs wins the third row because it skips idle loops, which changes no result. It interprets each instruction, while QEMU translates the program to machine code. For firmware that computes all the time, or for another processor, QEMU is the better tool.

"Clean room" is a rule of the project: the source of QEMU is not opened. QEMU only runs beside e200-rs as a closed program, to compare single instructions. This is an engineering rule and not a legal statement. [Why a rewrite](https://dapperfu.github.io/e200-emu-rs/why.html) has the full reasons and the costs, and [Speed](https://dapperfu.github.io/e200-emu-rs/speed.html) the measurements.

## The two projects

| Project | Role |
|---|---|
| **e200-rs** (this one) | Simulator of chip and board, with the test harness |
| [DEVKIT-MPC5744P-SIL](https://github.com/dapperfu/DEVKIT-MPC5744P-SIL) | A window on top of e200-rs: the DEVKIT-MPC5744P with its LEDs, buttons, potentiometer and CAN bus. Also as [a web page](https://dapperfu.github.io/DEVKIT-MPC5744P-SIL/sil/) |

e200-rs works without the window. [The two projects](https://dapperfu.github.io/e200-emu-rs/ecosystem.html) shows how the two fit together and which one to use for what.

## What a result means

- **Nothing has been compared with hardware.** The models follow the manuals in [Reference documents](https://dapperfu.github.io/e200-emu-rs/references.html).
- **Timing is not qualified.** Times are repeatable, but they are not the times of the chip. Do not use them to prove a deadline.
- It can show errors in logic: wrong pins, wrong register values, missing frames, a fault that is not handled, an unexpected reset.
- It cannot show electrical problems, real execution times or the behavior of parts that have no model.
- An access to something without a model stops the run and names it. `e200-sim capabilities --device MPC5744P` lists the gaps.

A passed test does not replace a test on the board.

## Install

Download from the [latest release](https://github.com/dapperfu/e200-emu-rs/releases/latest), or see [all releases](https://github.com/dapperfu/e200-emu-rs/releases). The last two are kept.

| System | File |
|---|---|
| Windows 10 and 11, x86-64 | The `.exe`. It adds `e200-sim` to the `PATH`. It is not signed, so Windows shows a warning |
| Ubuntu 24.04 and 26.04, x86-64 | The `.deb`: `sudo apt install ./<file>` |

Then open a new terminal and run `e200-sim --version`. The commands below use `target/release/e200-sim`, the program of your own build. With an installed one, write `e200-sim`.

## Build

You need Rust 1.98.1, the version in the [CI workflow](.github/workflows/ci.yml). Other versions are [untested](https://dapperfu.github.io/e200-emu-rs/tested-environments.html). In the root of the clone:

```sh
cargo build --release --locked -p e200-cli
target/release/e200-sim --version
```

```text
e200-sim 0.1.0
```

`Cargo.lock` fixes the version of every dependency, and `--locked` keeps it. The first build downloads them. [Reviewed dependencies](https://dapperfu.github.io/e200-emu-rs/dependencies.html) lists them with their licenses.

The browser page also needs the target `wasm32-unknown-unknown` and two tools, see [Browser laboratory](https://dapperfu.github.io/e200-emu-rs/browser-lab.html#build-and-open).

## First run

The example programs for the MPC5744P are in a submodule and contain ELF files:

```sh
git submodule update --init firmware/DEVKIT-MPC5744P-Examples
target/release/e200-sim run firmware/DEVKIT-MPC5744P-Examples/examples/basics/Blink5/Blink5.elf --board DEVKIT-MPC5744P --time 100ms
target/release/e200-sim test scenarios/blink5.yaml
```

```text
completed: the requested time was reached
time 100000000000 ps
dut.0 e200z4251n3, 15199638 instructions, pc 0x01003fb2 <prvIdleTask+0x1a>
blink5_leds: pass
```

`run` executes a program. `test` runs a scenario, which says what to do with the board and what must happen. The exit status is 0 for a pass, 1 for a failed check, 2 for a wrong input, 3 for a run that stopped early, for example at something without a model, and 4 when a check could not be decided.

Then test your own ELF: [Examples](https://dapperfu.github.io/e200-emu-rs/examples.html#2-test-your-own-program) shows it from the first line of the scenario.

## Where to go next

| Task | Document |
|---|---|
| How this and DEVKIT-MPC5744P-SIL fit together | [The two projects](https://dapperfu.github.io/e200-emu-rs/ecosystem.html) |
| Worked examples | [Examples](https://dapperfu.github.io/e200-emu-rs/examples.html) |
| All commands and options | [Command line](https://dapperfu.github.io/e200-emu-rs/cli.html) |
| Write scenarios | [Scenarios](https://dapperfu.github.io/e200-emu-rs/scenarios.html) |
| Debug | [Debugging firmware](https://dapperfu.github.io/e200-emu-rs/debugging.html) |
| Control a run from a program | [SIL protocol](https://dapperfu.github.io/e200-emu-rs/protocol.html), [Python client](clients/python/README.md) |
| Use the browser page | [Browser laboratory](https://dapperfu.github.io/e200-emu-rs/browser-lab.html) |
| Firmware that was run, and how to build it | [Acceptance of real firmware](https://dapperfu.github.io/e200-emu-rs/acceptance.html) |
| Add a core, board or device | [Adding a core, a board or a device](https://dapperfu.github.io/e200-emu-rs/extending.html), [Device, package and board definitions](https://dapperfu.github.io/e200-emu-rs/definitions.html) |
| Update to a new version | [Versions and migration](https://dapperfu.github.io/e200-emu-rs/migration.html) |
| Access times: what is stated, what is modeled | [Access times](https://dapperfu.github.io/e200-emu-rs/timing.html) |
| Speed, and how it was measured | [Performance](https://dapperfu.github.io/e200-emu-rs/performance.html) |
| What is not done or not tested | [Open requirements](https://dapperfu.github.io/e200-emu-rs/open-requirements.html), [Tested environments](https://dapperfu.github.io/e200-emu-rs/tested-environments.html) |
| Work on the simulator | [Internal interfaces](https://dapperfu.github.io/e200-emu-rs/interfaces.html), [Verification tools](https://dapperfu.github.io/e200-emu-rs/verification.html) |

## Tests

```sh
cargo test --workspace --locked
```

Tests that need firmware report "not run" or "ignored" when it is missing. `E200_FIRMWARE` can name a folder with the firmware submodules. [Verification tools](https://dapperfu.github.io/e200-emu-rs/verification.html) describes the other checks.

## License

See [LICENSE](LICENSE).
