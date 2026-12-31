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

`tools/firmware/build-mpc5748g.sh` builds examples of `firmware/DEVKIT-MPC5748G-Examples` and joins the programs of the three cores into one ELF under `target/firmware/mpc5748g`. `crates/sim-board/tests/mpc5748g.rs` runs some of them and derives the expected pins. The other programs have a scenario.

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
| lockstep-reaction (our own) | `lockstep-fault-reaction` | 8 of 8 | Checker core, NCF11, functional reset, safe state after it, and a second device without a fault |
| pwm-adc-loop (our own) | `pwm-adc-trigger` | 10 of 10 | Trigger and conversion time, duty cycle for five voltages |
| pwm-adc-loop (our own) | `pwm_adc_loop.py` | 6 of 6 | Sampling point, closed loop with a plant |
| hello (MPC5748G) | `mpc5748g-hello` | 7 of 7 | One LED for each core, clock output, two watchdog resets |
| hello_pll (MPC5748G) | `mpc5748g-hello-pll` | 5 of 5 | The same LEDs, 160 MHz from the PLL, no reset |
| sema4 (MPC5748G) | `mpc5748g-sema4` | 8 of 8 | Two cores that share a gate, no reset |
| flexcan_transmit (MPC5748G) | `mpc5748g-flexcan-transmit` | 4 of 4 | Frame 0x555 "Hello" at 500 kbit/s, back to back, and DS4 |
| flexcan_receive (MPC5748G) | `mpc5748g-flexcan-receive` | 3 of 3 | Refuses 0x554, takes 0x555 and lights DS5 |
| adc (MPC5748G) | `mpc5748g-adc` | 17 of 17 | Potentiometer in two positions on eight LEDs |
| bctu_pit_adc (MPC5748G) | `mpc5748g-bctu-pit-adc` | 14 of 14 | The same LEDs, one conversion each second from PIT and BCTU |
| hello_pll_interrupt (MPC5748G) | `mpc5748g-hello-pll-interrupt` | 5 of 5 | No LED blinks: see Findings |
| emios (MPC5748G) | `mpc5748g-emios` | 5 of 5 | Two PWM signals. Rust test: the measured period and pulse |
| linflexd_uart (MPC5748G) | `mpc5748g-linflexd-uart` | 3 of 3 | Greeting and echo at 57 600 baud |
| spi (MPC5748G) | `mpc5748g-spi` | 5 of 5 | 1 MHz clock and chip select. Rust test: both received words |
| edma (MPC5748G) | `mpc5748g-edma` | 4 of 4 | DS4 written by the eDMA. Rust test: the copied text |
| smpu (MPC5748G) | Rust test | passes | A refused write: see Findings |
| reg_protection (MPC5748G) | Rust test | passes | Value and lock of SIUL2_IFER0 at the end |
| i2c (MPC5748G) | `mpc5748g-i2c` | 4 of 4 | A byte without acknowledge on external pull-ups |
| flexcan_dma_receive (MPC5748G) | Rust test | passes | Frame 0x555 in the RAM, once |
| spi_dma (MPC5748G) | `mpc5748g-spi-dma` | 6 of 6 | 256 frames at 20 MHz. Rust test: the 256 received bytes |
| flash_rw (MPC5748G) | Rust test | passes | A page programmed, then the 32 KB block erased |
| linflexd_lin (MPC5748G) | `mpc5748g-linflexd-lin` | 2 of 2 | LIN frame 0x35 at 5208 baud: see Findings. Rust test: all 124 bits |

`hello` is reset every 20 ms. It neither services nor disables SWT_0, which runs after reset with that time-out (MPC5748G RM Rev. 7.1, 52.1.1). The programs were built from DEVKIT-MPC5748G-Examples 31437b2e.

SWT_0 resets none of the other programs with a row above. They switch to 160 MHz with ME_DRUN_MC = 0x00130072, which stops the SIRC, the clock of SWT_0. `lp_stop` starts the SIRC again and is reset (see below).

The Rust tests are in `crates/sim-board/tests/mpc5748g.rs`. They read results that have no effect on a pin. The expectations of all of these were committed before the first run. Those of `hello_pll_interrupt`, `edma` and `smpu` were corrected after it, for the reasons in the files.

`mpc5748g-i2c` needs the external pull-ups of 10 kOhm that its README asks for. The program turns on the weak pull-downs of the pads (PUS = 0). A resistor outside the chip wins against them, see [scenarios.md](scenarios.md).

### Other examples of the MPC5748G

Not modeled among the blocks that the examples use: the RTC, and the MDIO pins of the ENET with the PHY behind them.

| Program | Blocks | State |
|---|---|---|
| lp_stop | MC_ME, WKPU, RTC | Core 0 stops when the program enters RUN3, and SWT_0 resets the chip about 21 ms after each start. ME_CCTL1 is 0x0018 after reset (RM Rev. 7.1, 38.3.90), so core 0 runs only in DRUN and RUN0, and the program does not change that. The text of 38.3.90 also speaks of a value from the device configuration, so only hardware can tell. After that it would need the RTC |
| enet_rmii_udp | ENET_0, PHY of the board | Stops at the pad PF14: the MDIO output has no model |

The repository names `freertos_*` and `devkit_*` in `make/cores.txt` but does not contain them.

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
| lockstep-reaction | 87de1eb3510806619661ab0ec790bd1193f9c2e7b0bfddf85ad2f120630f388a |
| pwm-adc-loop | ef8ed6ecf880c8570124a0afb12738547a80402bfe62cea39ed652dbf62b06b8 |

The programs of the MPC5748G come from DEVKIT-MPC5748G-Examples 31437b2e775b and the same compiler. This is the SHA-256 that `build-mpc5748g.sh` prints for the joined ELF.

| Program | SHA-256 |
| --- | --- |
| flexcan_transmit | 126cd27ce8b49bb031e386bb4d5d6a611d58fca8e8a13967071f2d8ad0f10022 |
| flexcan_receive | 3ed31ae80e2bff395692e97c3bf0a34358267fdccbd79cb68401c4ce3541f4e6 |
| adc | 4b27da7f07c23003f93976a0ab12023512f65497fe42d75fcdb1bf28c78a863c |
| bctu_pit_adc | 95b3024a358bdcd9d9a77acfdb0ff341c9719a13a892e973b2509919244bd2c1 |
| hello_pll_interrupt | 2cdff27965d50b1bf202a41730807d43f0d119b59bc083781251a88b65c122fc |
| emios | cd9ed1b917cd7f9b36b598a721ba829a578c317b19dbf0ef019a11467258ff6c |
| linflexd_uart | 6b4cddc5c99a3d7e780c1c7deb3f3b0885516f0bdd66f38a9ef51da73f5653be |
| spi | 678aee99cdf33ac0c7619afaec62b324f9cd961138db1fb26237a1e5e9031491 |
| edma | 4e052c07cc552433ce2ceca844bc698fe8a88b4499d54bde75f8beaa1b8e504d |
| smpu | 5d897fa833e9004b57472656dc944f0641b6bf67111ef814f57035e6dc178633 |
| reg_protection | 2ac14adfc10f3ec372c5b3b297bdbe4ca28dddd08ff167f1bd5b05cb189bc2cb |
| i2c | 55f14e5d60604dd3607145f5081e47a74d15dbe3b0a9ea2fd083f84441b28181 |
| flexcan_dma_receive | 0626493029184221ee6879761043efcf76858a297167af99e7a2bad73d01e542 |
| spi_dma | 8a9e2c038d2bd95ae66fa81a9b55256e746fe524165a15036f4e3f986613f2e1 |
| flash_rw | 05c76d98bdbb86b38d0ef3217c8e6a3c5ea68c7b528d0bc309cbab2cf5852916 |
| linflexd_lin | 6f01267a68f864292158b1f57d256db21ce061487545b2ce0fb68b7923e8b6ae |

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

**Interrupts for the wrong cores (hello_pll_interrupt, MPC5748G).** `MPC5748G.h` declares PRC_SELN0 to PRC_SELN2 as fields of one bit, as in the manual (INTC_PSRn). `pit.c` assigns 0x8, 0x4 and 0x2 to them, so the bit becomes 0. PIT0 selects no core, and PIT1 and PIT2 stay with core 0, which has only an endless loop for them. No LED blinks. Cores 1 and 2 also set up the PIT without waiting for its clock. Only the time that they need to clear their RAM saves them, so functional timing cannot run the program and the scenario uses `instruction-timed`.

**A write into the RAM of another core (smpu, MPC5748G).** The example writes 0x400BF000, protects it and writes again. The address belongs to core 2, whose start-up clears it. At the first write that has not happened, so the ECC is not valid and the write ends in a machine check. Later core 2 clears the word, and the program never reads the 0xAAAAAAAA that it expects.

**Machine check handler (smpu and reg_protection, MPC5748G).** `IVOR1_Handler` adds the length of the instruction to MCSRR0. For a failed store the machine check is asynchronous (e200z4 core manual, 5.7.2), and MCSRR0 is already at the next instruction, so the handler skips one instruction too many. It also makes its stack frame upward (`e_stwu r1, 0x10 (r1)`) and never removes it, so it writes over the frame of the caller, and r1 is 16 higher after every machine check.

**A race in the loop (edma, MPC5748G).** The program starts transfers until CITER reads 1, and reads it without waiting for the last start. With functional timing channel 0 copies 12 bytes of 13, with instruction timing all 13. The missing byte is a 0 on a 0.

**Transmit buffer written while active (flexcan_transmit, MPC5748G).** The loop never waits for the end of a frame, against RM Rev. 7.1, 43.5.1. The content is always the same, so nothing shows.

**No acknowledge (i2c, MPC5748G).** The line that turns on the output of PE8 (SDA of the slave) is commented out, so the slave cannot acknowledge. The program checks RXAK before the address is sent and does not notice.

**Half the bit rate (linflexd_lin, MPC5748G).** The source wants 10417 baud and divides an assumed 80 MHz by 16 * 480. The baud clock of LINFlexD_0 is F40, 40 MHz (RM Rev. 7.1, table 9-6), so the program sends 5208 baud. LINFlexD_1 to 17 have the 80 MHz. The test and the scenario expect what the program does. The comment at IMCR200 names PC6, but the value 2 selects PB3.

**Interrupt that never comes (flexcan_dma_receive, MPC5748G).** `main` leaves out the call that turns interrupts on, so `DMA_0_ISR` does not run and DMA_INT keeps its flag. The frame is in `RxDATA` anyway. The program also sets RXMGMASK, but the filter table of the Rx FIFO uses RXFGMASK, which is undefined after reset (RM Rev. 7.1, 43.4.17). On a chip it may accept other identifiers than 0x555, so the test sends only that one.

**Transmit table (spi_dma, MPC5748G).** Three of the 256 values are not the number of their place: 120 at 129, 154 at 164 and 201 at 202. The receive buffer shows the same.

**Comments (adc, bctu_pit_adc, emios, spi; MPC5748G).** The LEDs light for a 1, not for a 0. A = 19 is the low part of the PWM signal, not the duty cycle. The names of the two receive variables in `spi.c` are swapped.

**No boot header (RGB_LED_Blink).** The example has no `flashrchw.c`, so the boot ROM would not start it. Its scenario starts at the ELF entry point.

## Requirements

| ID | State |
| --- | --- |
| ACC-001 | Evidence from Hello_World_PLL_Interrupt, and from RGB_LED_Blink with direct entry |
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
