# The two projects

Two projects run the ELF file that you would flash, without the board:

| Project | What it is | Use it to |
|---|---|---|
| **e200-rs** (this one) | The simulator of chip and board, with a test harness built in | Test firmware from the command line, in CI, from Python or with a debugger |
| [DEVKIT-MPC5744P-SIL](https://github.com/dapperfu/DEVKIT-MPC5744P-SIL) | A window that shows the DEVKIT-MPC5744P and runs e200-rs inside | Watch the LEDs, turn the potentiometer, press the buttons and exchange CAN frames by hand |

e200-rs works alone. DEVKIT-MPC5744P-SIL needs e200-rs and contains no chip model of its own. Neither uses QEMU.

```text
                    firmware.elf
                         |
  +----------------------v-----------------------+
  | e200-rs                                      |
  |   core - peripherals - pads - nets - board   |
  |                      |                       |
  |                 SimControl                   |
  |      drive - run - observe - fault - CAN     |
  +-----+------------+-------------+-------------+
        |            |             |
   scenarios    SIL protocol    in process
   (YAML, CI)   (Python, ...)      |
                     |             |
                     |   +---------v-----------+
                     +---> DEVKIT-MPC5744P-SIL |
                  attach | window or web page  |
                         +---------------------+
```

## How e200-rs works

1. It loads the ELF file into the flash and SRAM of the model and starts it as the boot ROM would.
2. The core executes the instructions. Accesses to registers reach models of the peripherals, such as timers, ADC and FlexCAN.
3. A peripheral reaches the outside only through the pad that the firmware configured, as on the chip. So a wrong pin setting shows up as a wrong pin.
4. Nets connect the pads to the connectors, LEDs, buttons and potentiometer of the board, and to any wires that a test adds.
5. Everything shares one virtual time in picoseconds. The same run gives the same result again, however fast the computer is.

The parts and their contracts are in [interfaces.md](interfaces.md). [The README](../README.md#what-a-result-means) says what a result can and cannot show.

## The built-in harness

On a bench, a test needs equipment around the board: supplies, switches, a logic analyzer, a CAN adapter, and a script that keeps them in step. In e200-rs this equipment is part of the simulator and runs on the same virtual time as the firmware. The firmware needs no test code and no special build.

| On the bench | In e200-rs |
|---|---|
| Press a button, turn the potentiometer | `press`, `turn` |
| Signal generator, voltage source | `drive`, `periodic`, `waveform` |
| CAN adapter | `can`, and `can_frames` to check what the firmware sent |
| Logic analyzer | `capture`, written as a VCD file |
| Cut a wire, short two pins | `fault` |
| Read the result and decide | `assertions`, with the verdict pass, fail, inconclusive or error |

There are three ways to use it. All of them go through the same interface, `SimControl`:

- **A scenario** is one YAML file with the wiring, the actions and what must happen. `e200-sim test` runs it. The exit status and a JUnit file give the result to a CI job. See [scenarios.md](scenarios.md).
- **The SIL protocol** lets a program decide the next step from what it has seen. `e200-sim serve` offers it over a socket, and there is a [Python client](../clients/python/README.md). See [protocol.md](protocol.md).
- **In process**, a Rust program calls the simulator directly. DEVKIT-MPC5744P-SIL does this.

This runs two of the scenarios in the repository, after the [build and the submodule](../README.md#first-run):

```sh
target/release/e200-sim test scenarios/blink5.yaml scenarios/fault-manager.yaml --junit results.xml
```

```text
blink5_leds: pass
fault_manager: pass
```

## What DEVKIT-MPC5744P-SIL adds

It puts a photograph of the board in a window and connects it to the simulator. The LEDs light up on the photograph as the firmware drives their pins. The buttons and the potentiometer drive the same board parts that `press` and `turn` do.

- **Desktop program**: speed control, joining the CAN bus to SocketCAN or vcan-rs, a GDB server, plots, recordings as MDF4 and HDF5, screenshots and videos.
- **Web page**: board, CAN bus, example programs and an XCP client in [one HTML file](https://dapperfu.github.io/DEVKIT-MPC5744P-SIL/sil/) that needs no server.

It shows only the DEVKIT-MPC5744P. The MPC5748G boards run in e200-rs without this window. e200-rs also has a page of its own, the [browser laboratory](browser-lab.md), which shows pins and registers of every board instead of a photograph.

The window can also show a simulation that `e200-sim serve` runs, with `[sim] attach`. The server takes one client at a time, so a test program and the window cannot share it.

## Which one to use

| Task | Use |
|---|---|
| See what a program does, or show it to someone | DEVKIT-MPC5744P-SIL |
| Try inputs by hand, or use CAN and XCP tools of the host | DEVKIT-MPC5744P-SIL |
| Check the same behavior after every change | A scenario in e200-rs |
| Inject a fault at an exact time | A scenario in e200-rs |
| Co-simulate with a plant model | The SIL protocol of e200-rs |

A common way is to find the behavior in the window, and then write it down as a scenario. The ELF file is the same for both.
