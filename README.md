# e200-rs

A simulator for NXP e200 microcontrollers, written in Rust. It runs the ELF file that you would flash, on a model of the chip and its board. You can press buttons, set voltages, send CAN frames, inject faults and check what the firmware does.

| Board | Chip |
|---|---|
| DEVKIT-MPC5744P Rev E1 | MPC5744P, LQFP144 |
| DEVKIT-MPC5748G Rev B and Rev D | MPC5748G, LQFP176 |

It runs on the command line, from Python, with a debugger and in the browser. It does not use QEMU.

## How it works

The simulator executes the instructions of the ELF file. Register accesses reach models of the peripherals, their signals go through the pads that the firmware configured, and nets connect the pads to the LEDs, buttons, potentiometer and connectors of the board. Everything shares one virtual time, so the same run gives the same result again.

The test harness is built in. It presses buttons, sets voltages, sends CAN frames, injects faults and checks the answers on that same virtual time, and the firmware needs no special build. Describe a test in a YAML file, a [scenario](docs/scenarios.md), or control the run from a program over the [SIL protocol](docs/protocol.md).

## The two projects

| Project | Role |
|---|---|
| **e200-rs** (this one) | Simulator of chip and board, with the test harness |
| [DEVKIT-MPC5744P-SIL](https://github.com/dapperfu/DEVKIT-MPC5744P-SIL) | A window on top of e200-rs: the DEVKIT-MPC5744P with its LEDs, buttons, potentiometer and CAN bus. Also as [a web page](https://dapperfu.github.io/DEVKIT-MPC5744P-SIL/sil/) |

e200-rs works without the window. [docs/ecosystem.md](docs/ecosystem.md) shows how the two fit together and which one to use for what.

## What a result means

- **Nothing has been compared with hardware.** The models follow the manuals in [docs/references.md](docs/references.md).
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

You need Rust 1.98.1, the version in the [CI workflow](.github/workflows/ci.yml). Other versions are [untested](docs/tested-environments.md). In the root of the clone:

```sh
cargo build --release --locked -p e200-cli
target/release/e200-sim --version
```

```text
e200-sim 0.1.0
```

`Cargo.lock` fixes the version of every dependency, and `--locked` keeps it. The first build downloads them. [docs/dependencies.md](docs/dependencies.md) lists them with their licenses.

The browser page also needs the target `wasm32-unknown-unknown` and two tools, see [docs/browser-lab.md](docs/browser-lab.md#build-and-open).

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

Then test your own ELF: [docs/examples.md](docs/examples.md#2-test-your-own-program) shows it from the first line of the scenario.

## Where to go next

| Task | Document |
|---|---|
| How this and DEVKIT-MPC5744P-SIL fit together | [ecosystem.md](docs/ecosystem.md) |
| Worked examples | [examples.md](docs/examples.md) |
| All commands and options | [cli.md](docs/cli.md) |
| Write scenarios | [scenarios.md](docs/scenarios.md) |
| Debug | [debugging.md](docs/debugging.md) |
| Control a run from a program | [protocol.md](docs/protocol.md), [Python client](clients/python/README.md) |
| Use the browser page | [browser-lab.md](docs/browser-lab.md) |
| Firmware that was run, and how to build it | [acceptance.md](docs/acceptance.md) |
| Add a core, board or device | [extending.md](docs/extending.md), [definitions.md](docs/definitions.md) |
| Update to a new version | [migration.md](docs/migration.md) |
| Access times: what is stated, what is modeled | [timing.md](docs/timing.md) |
| Speed, and how it was measured | [performance.md](docs/performance.md) |
| What is not done or not tested | [open-requirements.md](docs/open-requirements.md), [tested-environments.md](docs/tested-environments.md) |
| Work on the simulator | [interfaces.md](docs/interfaces.md), [verification.md](docs/verification.md) |

## Tests

```sh
cargo test --workspace --locked
```

Tests that need firmware report "not run" or "ignored" when it is missing. `E200_FIRMWARE` can name a folder with the firmware submodules. [docs/verification.md](docs/verification.md) describes the other checks.

## License

See [LICENSE](LICENSE).
