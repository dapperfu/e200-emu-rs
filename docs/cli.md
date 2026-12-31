# Command line

`e200-sim` is the native program of the simulator. Build it with `cargo build --release -p e200-cli`. The program is `target/release/e200-sim`.

`e200-sim --help` lists the commands, and `e200-sim COMMAND --help` describes the options of one.

| Command | Purpose |
|---|---|
| `run FILE` | Run firmware on a device or board |
| `core FILE` | Run a program on one core with plain memory |
| `gdb FILE` | Load firmware and wait for GDB or LLDB |
| `test SCENARIO...` | Run or check scenario files |
| `serve [FILE]` | Serve the SIL protocol |
| `inspect FILE` | Identity, segments, symbols and profile check of an ELF file |
| `disasm FILE` | Disassembly with symbols and source lines |
| `devices`, `boards [NAME]` | List the definitions |
| `capabilities` | Show what is modeled and what is not |

Every result comes from the firmware that was named. There is no demonstration mode.

## Exit status

| Status | Meaning |
|---|---|
| 0 | Success. For `run` and `core`: the end that was asked for was reached. For `test`: every scenario passed |
| 1 | An assertion failed |
| 2 | Error in the command line, a file or the configuration. Nothing was simulated |
| 3 | Simulation error, or a stop before the requested end |
| 4 | Inconclusive: the observations do not decide an assertion |
| 5 | Not available in this build, such as CAN on a host without SocketCAN |

With several scenarios, the status is the first that applies of 2, 5, 3, 1, 4 and 0. A signal such as Ctrl-C ends the program at once, without a report.

Results go to standard output. Everything else goes to standard error: errors, the addresses of listeners and lost CAN frames.

## Running firmware

```text
e200-sim run blink.elf --board DEVKIT-MPC5744P --time 100ms --json
```

- **Target.** `--board` implies the device and the package. Without a board, use `--package` or `--device`. A board is named `DEVKIT-MPC5744P-rev-E1`. The revision can be left out when only one is defined.
- **End.** `--time`, `--instructions` or both. The first one reached ends the run with status 0. Without `--time`, the run stops with status 3 after one second of virtual time, so that a sleeping core cannot run forever.
- **Start.** `--boot header` finds the start as the boot ROM does and is the default. `--boot entry` uses the ELF entry point.
- **Watchdog.** SWT_0 runs after a reset, as on a chip without a DCF record for it. `--watchdog off` stands for a chip whose record turns it off. What happens to a program that neither services nor disables it depends on the device. The MPC5748G is reset at every time-out. On the MPC5744P a time-out only sets the fault NCF14 of the FCCU, which resets the device only if the program has configured that reaction (Reference Manual Rev. 6, 7.9.2). The report names the setting, and lists every reset with its cause under `resets`.
- **Crystals and voltages.** `--crystal XOSC=20MHz` replaces the crystal of the board, or adds one where there is no board. `--environment adc_reference=5V` does the same for a voltage around the device. [Scenarios](scenarios.md) lists the names and ranges. The report shows both under `configuration`.
- **Idle loops.** When a round of a loop leaves the core, memory and devices as they were, `run`, `test` and `serve` skip the rounds up to the next event. Results, counts and times are the same as without. `--no-idle-skip` executes every round.
- **Strict mode** is on unless `--no-strict` is given. It refuses debugger writes and stops on everything that is not modeled. `--allow-unmodeled FIRST-LAST` lets registers without a model read as zero and needs `--no-strict`. `LAST` belongs to the range.
- **Timing** is `functional` or `instruction-timed`. Cycle-accurate timing does not exist. [timing.md](timing.md) lists the access times of `instruction-timed`.

Numbers are decimal or start with `0x`, and may contain `_`. Times have a unit, as in `1.5ms`.

### Without a device

```text
e200-sim core test.elf --profile e200z4251n3 --memory 0x40000000:0x60000 --instructions 10000
```

The core starts at the ELF entry point. Memory exists in 4 KiB steps around the segments of the file and where `--memory BASE:SIZE` adds it. All of it is writable, reads as zero at first and has no wait states. An access elsewhere, a reset request or a checkstop ends the run with status 3. There are no peripherals and no external interrupts. Virtual time comes from `--clock`, 100 MHz by default. The last instruction may end just after `--time`.

## Debugging

`--gdb ADDR` accepts one debugger during a run. With `--halt-on-reset`, the program waits for it before the first instruction. When the debugger detaches, the run goes on to its end. When it kills the target, the run ends with status 3. With `--halt-on-reset` and neither `--time` nor `--instructions`, the program ends with status 0 when the debugger leaves.

`e200-sim gdb FILE` is the same as `run` with `--gdb 127.0.0.1:3333 --halt-on-reset` and no end. To debug a program without a device:

```text
e200-sim core test.elf --profile e200z4251n3 --gdb 127.0.0.1:3333 --halt-on-reset
```

[debugging.md](debugging.md) describes the debuggers. Writing registers or memory needs `--no-strict` and makes the run no evidence. With `core` on a profile with an MMU, the debugger cannot write memory.

## Scenarios

```text
e200-sim test scenarios/blink5.yaml --capture blink.vcd --junit blink.xml
```

[scenarios.md](scenarios.md) describes the files. Firmware paths are relative to the current directory. `--check` reads the files, prints nothing when they are correct, and does not look for the firmware. `--junit` covers all scenarios. `--capture` (VCD), `--report` and `--json` work with one. Several scenarios run at the same time, one for each processor. `--jobs N` sets another number, for example to use less memory. The output is the same and keeps the order of the files. No VCD file is written for a scenario that did not start.

## Serving test programs

```text
e200-sim serve blink.elf --board DEVKIT-MPC5744P --tcp 127.0.0.1:5000
```

[protocol.md](protocol.md) describes the protocol. `--tcp`, `--unix` and `--websocket` can be combined. Without any of them, the server picks a free TCP port on 127.0.0.1 and prints it. Without a target, the client configures the simulation. With one, it cannot replace it. `--once` ends the program after the first client.

## Network and CAN

Nothing outside the program is reachable unless an option names it.

- **No listener has a login or encryption.** Addresses other than loopback need `--expose-to-network`. Everyone who reaches the port then controls the simulation and can read the firmware.
- `--can NETWORK=IFACE`, as in `--can dut.CAN0=vcan0`, joins a simulated CAN network to a Linux interface that exists. The program never creates or configures one. An interface other than `vcan` or `vxcan` needs `--allow-physical-can`, because frames then reach real hardware.
- A run with a live interface cannot be repeated, and its report says so. `--can-record FILE` stores the frames that came in, and `--can-replay FILE` repeats them without the interface.

## JSON output

Every JSON document has `format` and `schema`. Schema 1 is described here. Times, counts and clock rates are decimal strings, because JavaScript numbers are exact only up to 2^53. Addresses are numbers.

The report of `run`, `gdb` and `core` has the format `e200-sim-run`:

| Field | Meaning |
|---|---|
| `outcome` | `completed`, `stopped` or `debugged` |
| `stop`, `message` | Why it ended, for programs and for people. `stop.reason` is as in the SIL protocol, or `debugger` |
| `state` | State of the simulation at the end |
| `time_ps`, `cores` | Virtual time, and for each core its retired instructions, program counter and symbol |
| `firmware` | Path, SHA-256, entry point and boot mode |
| `memory_cell_faults` | Memory cells that a test made faulty. Absent without such a fault. `run` has no option for one, a [scenario](scenarios.md) has |
| `configuration`, `defaults` | The effective configuration, and the settings that were not given |
| `machine` | Memory and clock of a bare core, otherwise null |
| `qualifying` | False when a debugger or a client changed the state, or the program used something without a model. `limitations` names the reason |
| `reproducible` | Whether the same command gives the same result again. False with a live interface or after a debugger write. A run with `--allow-unmodeled` can be repeated although it is no evidence |
| `debugger`, `live_interfaces` | What took part from outside |
| `limitations` | What the result does not show |
| `capabilities` | What the device model covers, with the status `modeled`, `partial`, `unsupported` or `not-applicable`. Empty on a bare core |
| `coverage` | Executed instruction forms and accessed registers. Null when nothing was recorded, as on a bare core |

The report contains no date and no host data, so equal runs give equal reports. `test --json` prints the report of `sim-scenario`.

## Capabilities

`capabilities` gives each feature a state. `--device NAME` lists the blocks of a device and `--profile NAME` the instruction groups of a core.

| State | Meaning |
|---|---|
| `supported` | Verified against a reference in a qualification run. No feature has this state yet |
| `unverified` | Modeled from the manuals, without such evidence |
| `partial` | Modeled in part, as the note says. Also without evidence |
| `unsupported` | Not modeled. Using it stops the simulation |
| `not applicable` | Has no meaning in a simulation |

## Tests

The tests that run Blink5 need the firmware submodule, or `E200_FIRMWARE` with the path of another checkout of it. Without the file, `cargo test` lists them as ignored.
