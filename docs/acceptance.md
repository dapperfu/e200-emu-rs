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

The control loop needs a plant that reacts to the firmware. A scenario file has only stimuli that are fixed before the run, so a program drives the simulator over the SIL protocol instead:

```
python3 tools/firmware/pwm_adc_loop.py target/release/e200-sim target/firmware/elf/pwm-adc-loop.elf
```

## Results

| Program | Scenario | Checks passed | What they cover |
| --- | --- | --- | --- |
| Hello_World | `hello-world` | 3 of 3 | Red LED, clock output |
| RGB_LED_Blink | `rgb-led-blink` | 11 of 11 | Three PIT rates on three LEDs |
| Hello_World_PLL_Interrupt | `hello-world-pll-interrupt` | 9 of 9 | Three PIT interrupts, software interrupt |
| Hello_World_FreeRTOS | `hello-world-freertos` | 12 of 12 | Three tasks with their own delays |
| HeartBeatCAN | `heartbeat-can` | 26 of 26 | Four CAN counters, breathing LED |
| Blink5 | `blink5` | 13 of 13 | Independent LED rates |
| Buttons_Pot_CAN | `buttons-pot-can` | 15 of 15 | Buttons, dimmed LED, CAN |
| Buttons_Pot_CAN | `buttons-pot-can-xcp` | 8 of 8 | XCP polling, a DAQ list that follows a button |
| Turn_Signal | `turn-signal` | 18 of 18 | Lane change, held signal, hazard lights |
| Turn_Signal | `turn-signal-bus` | 12 of 12 | Status message, UART text, reaction time, a button pressed over XCP |
| Fault_Manager | `fault-manager` | 38 of 38 | UART text, pending, limp home, healing, stored, cleared, low fault |
| FreeRTOS_XCP | `freertos-xcp` | 21 of 21 | UART text, counter and ADC tasks, XCP |
| LED_Blink_XCP | `led-blink-xcp` | 29 of 29 | Rates, calibration, write protection, DAQ list |
| ECM1 | `ecm1` | 23 of 23 | Sine on LED and DAQ, calibration |
| ECM2 | `ecm2` | 26 of 26 | Square wave on LED and DAQ, calibration |
| FLASH_ECC_Error_Injection, key 2 | `flash-ecc-single` | 4 of 4 | UART text, one wrong flash bit through MEMU, FCCU and alarm interrupt |
| FLASH_ECC_Error_Injection, key 1 | `flash-ecc-double` | 4 of 4 | UART text, uncorrectable flash error, machine check. See [Findings](#findings) |
| FCCU | `fccu-fault-reaction` | 5 of 5 | Fake fault, alarm, FAULT after the time-out, software SAFE mode, clearing |
| SIUL_RegisterProtection | `register-protection` | 4 of 4 | UART text up to the write that is refused, machine check. See [Findings](#findings) |
| XBIC_DMA | `xbic-dma` | 6 of 6 | UART text, injected crossbar error of a DMA transfer: syndrome, master, slave, address. See [Findings](#findings) |
| pwm-fault (our own) | `pwm-fault-shutdown` | 5 of 5 | 1 kHz, 40 %, off within 100 us |
| pwm-fault (our own) | `pwm-fault-during-pulse` | 3 of 3 | A pulse is cut within 1 us, and the output stays off |
| pwm-fault-clearing (our own) | `pwm-fault-clearing` | 29 of 29 | Fault filter, automatic clearing, manual clearing in safe mode, restart at a full cycle |
| pwm-adc-loop (our own) | `pwm-adc-trigger` | 10 of 10 | Trigger and conversion time, duty cycle for five voltages |
| pwm-adc-loop (our own) | `pwm_adc_loop.py` | 6 of 6 | Sampling point, closed loop with a plant |
| hello (MPC5748G) | `mpc5748g-hello` | 7 of 7 | One LED for each core, clock output, two watchdog resets |
| hello_pll (MPC5748G) | `mpc5748g-hello-pll` | 5 of 5 | The same LEDs, 160 MHz from the PLL, no reset |
| sema4 (MPC5748G) | `mpc5748g-sema4` | 8 of 8 | Two cores that share a gate, no reset |

`hello` is reset every 20 ms. It neither services nor disables SWT_0, which runs after reset with that time-out (MPC5748G RM Rev. 7.1, 52.1.1). The programs were built from DEVKIT-MPC5748G-Examples 31437b2e.

Without the fault stimulus, `pwm-fault-shutdown` fails its two shutdown checks, as it should. `pwm-fault-clearing` fails when the program leaves out automatic clearing, the filter or the full-cycle restart.

`turn-signal` allows 9 to 25 ms for a reaction. The source gives 9 to 20 ms: ten samples of 1 ms, then at most one period of 10 ms. `turn-signal-bus` checks 9 to 21 ms, with 1 ms for the tasks.

## Closed loop

FlexPWM_0 drives a filter of 2 ms, CTU_0 triggers ADC_0 25 us after the start of each PWM cycle, and the CPU sets the next duty cycle in proportion to the error. The script holds the plant and, apart from it, a model of the whole loop that follows from the manual and the source: sampling 422 counts after the PWM edge, the code, and the new duty in the next cycle.

- All 240 cycles have the on time of that model within 3 counts of 62.5 ns. The largest difference seen is 1. The run starts from a discharged filter, and the gain of the plant drops to 0.6 in cycle 120.
- The steady state is at code 2048 before the drop and 1723 after it. Without feedback it would be about 1229.
- A step of the input 20 counts after the trigger is sampled, and one 24 counts after it is not. The loop itself is not sensitive enough to show such a small shift.

The manual does not give the clocks that the CTU needs from the reload to the trigger. The scenario allows up to 4.

## Time of the ADC calibration

Several programs wait for the calibration of ADC_1 before anything else, so checks at an absolute time after reset depend on it. The manual supports the 12 steps of the ADC model, but does not state them for the calibration itself:

- Calibration and self-test run the same set of test conversions (36.5.10), and the capacitive self-test has 12 steps (36.5.10.2).
- 12 steps of 512 samples with 22 + 56 clocks are 479232 clocks, 11.98 ms at 40 MHz. The manual gives about 12 ms for these settings (36.5.10.1). At the 16 MHz of the examples it is 30 ms.

The windows of HeartBeatCAN, LED_Blink_XCP, FreeRTOS_XCP, ECM1 and ECM2 allow a start of the scheduler from 30 to 50 ms. The header of each scenario lists the checks that depend on it. Fault_Manager, Turn_Signal, Buttons_Pot_CAN and pwm-adc-loop only need the calibration to end in time. Periods, pulse widths, response times and the content of messages do not depend on it. The real time has not been measured.

## Artifacts

Built from DEVKIT-MPC5744P-Examples 725f8251e4e4 and e200_ewl2 0a553b3082f6 with clang 24.0.0git (e757016a91a7). The last three are built from this repository with the same compiler.

| Program | `image_sha256` |
| --- | --- |
| Hello_World | a9b2de2b7f2682ca0e7bd819b3b13e6bfd858cf029a4271db1900a7fdaae3da8 |
| Hello_World_PLL_Interrupt | 8e4791a6ff23e7cc1b1d46fab0cc4a74a291c87fd989e3c767a475224d8417dc |
| Hello_World_FreeRTOS | 7ec4a184ea45c0990a578fc9c50fb74b7b6e8331f511b3ab4bb387673958a743 |
| HeartBeatCAN | b32c54d702dec84ef6271c6be7e72e78667d9bca0a8ad06fb1a2e4b1fa3e4fb6 |
| RGB_LED_Blink | 184d865063ff2ce0f88d0709a60398c4c6c48cab8b7c634564fc0ced379d5a7f |
| FLASH_ECC_Error_Injection_MPC5744P | ba4f96da4368169e56d6056b861c9236f0d1aa46016a201dfd4ab2f78473e193 |
| FCCU_MPC5744P | aaca2335a2a734fa308007dca67885827fe501657e85ac06b06754e28cca5e58 |
| SIUL_RegisterProtection_MPC5744P | 6d745f8be16545f08c61e539b375ff99edccd6612f31886b57a7fc16ffb4e205 |
| XBIC_DMA_MPC5744P | dad7217b489efa45198507dadb6e02ea71ab2513fee38d56d21aa19217a602e3 |
| pwm-fault | 89f7b5158bee0a9f44bffeb2a0a839b2ad2d981cb1ab95b91911ea60c3b02356 |
| pwm-fault-clearing | e8a20a00d00c0c8e1c40930ab2a4d26b3fdf0e02a10bfd04ad331ff708d83993 |
| pwm-adc-loop | ef8ed6ecf880c8570124a0afb12738547a80402bfe62cea39ed652dbf62b06b8 |

The tracked ELFs are used unchanged. Their scenarios pin the SHA-256 of the file.

## Repeatability

All scenarios except `turn-signal`, which takes minutes, were run twice, and so was `pwm_adc_loop.py`. The JSON reports, the VCD files and the output of the script were equal byte for byte.

## Findings

**Tick jump (firmware of ECM1).** `vPortSuppressTicksAndSleep()` in `port.c` checks TFLG and then restarts the PIT with `prvPitRestart()`. If the tick expires in between, the restart does not clear TFLG. The stale flag raises the tick interrupt, its handler sets `ulTicklessExpired`, and the code credits the whole idle time although it has not passed. It does not matter whether the interrupt comes before `wait` or ends it.

- Seen in the debugger at tick 1253: the PIT had 8 counts left when CVAL was read, and `ulTicklessExpired` was 1 when the core reached `wait`. The code credited 47 ticks, and the signal task ran 41 ms early.
- This happened with XCP commands at other times than in `ecm1.yaml`. That file lists the checks that the jump can fail.
- ECM2 has a byte-identical `port.c`: same code, not observed.
- The source belongs to the examples repository and was not changed.

**DAQ entries (firmware).** The XCP server of the ECMs refuses a DAQ entry of 4 bytes, because the time stamp leaves 3. The scenarios check the refusal and read each float as 3 bytes and 1.

**Machine check without a prologue (FLASH_ECC_Error_Injection, firmware).** `Vector.c` branches from IVOR1 to the C function `Machine_check_handler()`. A comment in `custom_handlers.S` says that it has to be `IVOR1_Handler`, which saves the registers and returns with `se_rfmci`. Seen in the debugger, the function returns with `se_blr` to `main()` with a stack pointer that is 32 bytes too low. The last message is read from the wrong address, and the UART sends `8X`. External interrupts stay off, so the FCCU interrupt never runs. What the program does after the handler depends on the compiler.

**A locked register stops the program (SIUL_RegisterProtection, firmware).** The write to the locked SIUL2_IFER0 ends with a transfer error (71.7.3), and IVOR1 of the program is an endless loop. The messages about the hard lock never come. The comments in `src/main.c` expect the machine check from cut 2 of the chip on.

**A late alarm interrupt (FCCU, firmware).** SW2 interrupts `Alarm_ISR()`. When that function goes on, the chip is no longer in SAFE mode, so it turns the red LED on once more, for 88 ns, until `main()` turns it off.

**The first round of XBIC_DMA is too early (firmware and timing model).** The program starts the DMA and reads the error registers at once. In functional timing a register access takes one clock, so ESR and EAR are read before the DMA has made its first access, and the first round prints syndrome 0, M0 and S0. The second round prints the error of the first: 0x0F, M2, S2 and the write address 0x40001000. A board has bus delays that the manual does not give, so its first round may already show the error.

**No boot header (RGB_LED_Blink).** The example has no `flashrchw.c`, so the boot ROM would not start it. Its scenario starts at the ELF entry point.

## Requirements

| ID | State |
| --- | --- |
| ACC-001 | Evidence from Hello_World_PLL_Interrupt, from Hello_World, and from RGB_LED_Blink with direct entry |
| ACC-002 | Evidence from Blink5 |
| ACC-003 | Evidence from Hello_World_FreeRTOS |
| ACC-004 | Evidence from HeartBeatCAN on the simulated network |
| ACC-005 | Evidence from Turn_Signal |
| ACC-006 | Evidence from LED_Blink_XCP |
| ACC-007 | Evidence from FreeRTOS_XCP. ECM1 and ECM2, also FreeRTOS with XCP, add to it |
| ACC-008 | Evidence from Fault_Manager |
| ACC-009 | **Open.** No Simulink-generated ELF is available |
| ACC-010 | Evidence from our own program pwm-adc-loop, with the plant in the Python client |
| ACC-011 | **Open.** Nothing was compared with hardware |
| ACC-012 | Evidence from the reports, which hold the hash, device and board revision, scenario, fidelity and tolerances |
| FW-001 | Evidence from the tracked ELFs, which run unmodified |
| FW-004, FW-005 | Both start modes are used. Their own requirements were not tested further here |

## Not checked

- FLASH_ECC_Error_Injection: that check bits count for MCR[PEG] is an assumption, and the program does not read PEG. The erase time is a typical value of the MPC5748G.
- All programs: times on real hardware, electrical levels, CAN errors and arbitration with other nodes, and behavior after the end of the scenario.
- HeartBeatCAN: the LED with the potentiometer away from 0.
- Buttons_Pot_CAN: calibration over XCP.
- Turn_Signal: calibration of the flash times, and DAQ lists.
- Fault_Manager: its XCP server.
- FreeRTOS_XCP: DAQ lists.
- ECM1 and ECM2: calibration of the frequency.
- pwm-fault and pwm-fault-clearing: manual clearing without safe mode, glitch stretching, fault inputs 2 and 3, and the B and X outputs.
- pwm-adc-loop: more than one trigger or command in a cycle, both ADCs at once, and errors of the CTU.
