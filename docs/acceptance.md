# Acceptance of real firmware

What the simulated DEVKIT-MPC5744P does with real programs, and how that was checked. A program is accepted only when its outputs match values that follow from its source or from the manual. Running without a stop is not enough.

Each scenario names its sources and derives its values in its header. "The manual" is the MPC5744P Reference Manual, Rev. 6 (06/2016).

## Run it

```
git submodule update --init firmware/DEVKIT-MPC5744P-Examples
export LLVM_DIR=...   # VLE clang with bin/clang, bin/ld.lld and compiler-rt
export EWL_REPO=...   # clone of e200_ewl2
tools/firmware/build.sh
firmware/acceptance/build.sh
cargo build --release -p e200-cli
target/release/e200-sim test scenarios/fault-manager.yaml --capture fault.vcd
```

`tools/firmware/build-mpc5748g.sh` builds examples of `firmware/DEVKIT-MPC5748G-Examples` and joins the programs of the three cores into one ELF under `target/firmware/mpc5748g`. `crates/sim-board/tests/mpc5748g.rs` runs them and derives the expected pins.

The builds of `build.sh` go to `target/firmware/elf`, which git ignores. Each ELF has a JSON record beside it with the source commit, compiler, flags and SHA-256. The ELF contains the build path in its debug information. `image_sha256` covers the binary image only and is the same in every checkout.

Scenarios cannot check UART text. `tools/firmware/uart_text.py` decodes it from the VCD file:

```
python3 tools/firmware/uart_text.py fault.vcd PD9 19200 'sw1=0 sw2=0 .* state=limp .*'
```

## Results

| Program | Scenario | Checks passed | What they cover |
| --- | --- | --- | --- |
| Hello_World | `hello-world` | 1 of 3, **inconclusive** | Red LED. The clock output is not driven, see Findings |
| RGB_LED_Blink | `rgb-led-blink` | 11 of 11 | Three PIT rates on three LEDs |
| Hello_World_PLL_Interrupt | `hello-world-pll-interrupt` | 9 of 9 | Three PIT interrupts, software interrupt |
| Hello_World_FreeRTOS | `hello-world-freertos` | 12 of 12 | Three tasks with their own delays |
| HeartBeatCAN | `heartbeat-can` | 26 of 26 | Four CAN counters, breathing LED |
| Blink5 | `blink5` | 13 of 13 | Independent LED rates |
| Buttons_Pot_CAN | `buttons-pot-can` | 15 of 15 | Buttons, dimmed LED, CAN |
| Buttons_Pot_CAN | `buttons-pot-can-xcp` | 8 of 8 | XCP polling, a DAQ list that follows a button |
| Turn_Signal | `turn-signal` | 18 of 18 | Lane change, held signal, hazard lights |
| Turn_Signal | `turn-signal-bus` | 11 of 11, and UART | Status message, reaction time, a button pressed over XCP |
| Fault_Manager | `fault-manager` | 37 of 37, and UART | Pending, limp home, healing, stored, cleared, low fault |
| FreeRTOS_XCP | `freertos-xcp` | 20 of 20, and UART | Counter and ADC tasks, XCP |
| LED_Blink_XCP | `led-blink-xcp` | 29 of 29 | Rates, calibration, write protection, DAQ list |
| ECM1 | `ecm1` | 23 of 23 | Sine on LED and DAQ, calibration |
| ECM2 | `ecm2` | 26 of 26 | Square wave on LED and DAQ, calibration |
| pwm-fault (our own) | `pwm-fault-shutdown` | 5 of 5 | 1 kHz, 40 %, off within 100 us |
| pwm-fault (our own) | `pwm-fault-during-pulse` | 3 of 3 | A pulse is cut within 1 us, and the output stays off |
| hello (MPC5748G) | `mpc5748g-hello` | 7 of 7 | One LED for each core, clock output, two watchdog resets |
| hello_pll (MPC5748G) | `mpc5748g-hello-pll` | 5 of 5 | The same LEDs, 160 MHz from the PLL, no reset |
| sema4 (MPC5748G) | `mpc5748g-sema4` | 8 of 8 | Two cores that share a gate, no reset |

`hello` is reset every 20 ms. It neither services nor disables SWT_0, which runs after reset with that time-out (MPC5748G RM Rev. 7.1, 52.1.1). The programs were built from DEVKIT-MPC5748G-Examples 31437b2e.

Without the fault stimulus, `pwm-fault-shutdown` fails its two shutdown checks, as it should.

`turn-signal` allows 9 to 25 ms for a reaction. The source gives 9 to 20 ms: ten samples of 1 ms, then at most one period of 10 ms. `turn-signal-bus` checks 9 to 21 ms, with 1 ms for the tasks.

## Artifacts

Built from DEVKIT-MPC5744P-Examples 725f8251e4e4 and e200_ewl2 0a553b3082f6 with clang 24.0.0git (e757016a91a7). `pwm-fault` is built from this repository with the same compiler.

| Program | `image_sha256` |
| --- | --- |
| Hello_World | a9b2de2b7f2682ca0e7bd819b3b13e6bfd858cf029a4271db1900a7fdaae3da8 |
| Hello_World_PLL_Interrupt | 8e4791a6ff23e7cc1b1d46fab0cc4a74a291c87fd989e3c767a475224d8417dc |
| Hello_World_FreeRTOS | 7ec4a184ea45c0990a578fc9c50fb74b7b6e8331f511b3ab4bb387673958a743 |
| HeartBeatCAN | b32c54d702dec84ef6271c6be7e72e78667d9bca0a8ad06fb1a2e4b1fa3e4fb6 |
| RGB_LED_Blink | 184d865063ff2ce0f88d0709a60398c4c6c48cab8b7c634564fc0ced379d5a7f |
| pwm-fault | 89f7b5158bee0a9f44bffeb2a0a839b2ad2d981cb1ab95b91911ea60c3b02356 |

The tracked ELFs are used unchanged. Their scenarios pin the SHA-256 of the file.

## Repeatability

Ten scenarios were run twice: `fault-manager`, `freertos-xcp`, `heartbeat-can`, `ecm1`, `ecm2`, `led-blink-xcp`, `pwm-fault-shutdown`, `pwm-fault-during-pulse`, `buttons-pot-can-xcp` and `hello-world`. The JSON reports and VCD files of both runs were equal byte for byte. The other scenarios were not run twice.

## Findings

**Clock output (simulator).** Hello_World selects CLK_OUT on PB6, and nothing drives the pin. The debugger shows that the firmware wrote the registers correctly. The scenario stays inconclusive until this is fixed.

**Tick jump (firmware of ECM1).** `vPortSuppressTicksAndSleep()` in `port.c` checks TFLG and then restarts the PIT with `prvPitRestart()`. If the tick expires in between, the restart does not clear TFLG. The stale flag raises the tick interrupt, its handler sets `ulTicklessExpired`, and the code credits the whole idle time although it has not passed. It does not matter whether the interrupt comes before `wait` or ends it.

- Seen in the debugger at tick 1253: the PIT had 8 counts left when CVAL was read, and `ulTicklessExpired` was 1 when the core reached `wait`. The code credited 47 ticks, and the signal task ran 41 ms early.
- This happened with XCP commands at other times than in `ecm1.yaml`. That file lists the checks that the jump can fail.
- ECM2 has a byte-identical `port.c`: same code, not observed.
- The source belongs to the examples repository and was not changed.

**DAQ entries (firmware).** The XCP server of the ECMs refuses a DAQ entry of 4 bytes, because the time stamp leaves 3. The scenarios check the refusal and read each float as 3 bytes and 1.

**No boot header (RGB_LED_Blink).** The example has no `flashrchw.c`, so the boot ROM would not start it. Its scenario starts at the ELF entry point.

## Requirements

| ID | State |
| --- | --- |
| ACC-001 | Evidence from Hello_World_PLL_Interrupt, and from RGB_LED_Blink with direct entry. Hello_World is open |
| ACC-002 | Evidence from Blink5 |
| ACC-003 | Evidence from Hello_World_FreeRTOS |
| ACC-004 | Evidence from HeartBeatCAN on the simulated network |
| ACC-005 | Evidence from Turn_Signal |
| ACC-006 | Evidence from LED_Blink_XCP |
| ACC-007 | Evidence from FreeRTOS_XCP. ECM1 and ECM2, also FreeRTOS with XCP, add to it |
| ACC-008 | Evidence from Fault_Manager |
| ACC-009 | **Open.** No Simulink-generated ELF is available |
| ACC-010 | **Open.** No program with a loop from FlexPWM to the ADC was run |
| ACC-011 | **Open.** Nothing was compared with hardware |
| ACC-012 | **Partial.** Reports hold the hash, scenario, fidelity and tolerances, but not the board revision |
| FW-001 | Evidence from the tracked ELFs, which run unmodified |
| FW-004, FW-005 | Both start modes are used. Their own requirements were not tested further here |

## Not checked

- All programs: times on real hardware, electrical levels, CAN errors and arbitration with other nodes, and behavior after the end of the scenario.
- HeartBeatCAN: the LED with the potentiometer away from 0.
- Buttons_Pot_CAN: calibration over XCP.
- Turn_Signal: calibration of the flash times, and DAQ lists.
- Fault_Manager: its XCP server.
- FreeRTOS_XCP: DAQ lists.
- ECM1 and ECM2: calibration of the frequency.
- pwm-fault: the fault filter, automatic clearing, a restart after clearing, and the other outputs.
