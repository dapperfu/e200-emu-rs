# Examples

Each example shows commands and the output they gave. Run them in the root of the clone, after the build in the [README](../README.md). They were run on 2026-12-31 with version 0.1.0.

| Example | Shows |
|---|---|
| [1. Blink5](#1-run-blink5-and-see-its-leds) | A scenario, its report and a waveform |
| [2. Your own program](#2-test-your-own-program) | A scenario from nothing, wiring of pins, a failure and its cause |
| [3. Buttons and CAN](#3-buttons-potentiometer-and-can) | Button, potentiometer, CAN frames |
| [4. PWM fault](#4-pwm-fault) | Fault injection and how to read the trace |
| [5. FreeRTOS, CAN and XCP](#5-freertos-can-and-xcp) | Several tasks and an XCP master |
| [6. GDB protocol](#6-debug-through-the-gdb-protocol) | Breakpoint, memory, registers |
| [7. Python](#7-drive-a-run-from-python) | A test that reacts to the firmware |
| [8. Browser](#8-the-browser-laboratory) | Upload, press a button, waveform |
| [9. Unmodeled hardware](#9-a-run-that-stops-at-something-unmodeled) | Exit status 3 and what to do |
| [10. Unexpected reset](#10-an-unexpected-reset) | Finding the cause |
| [11. One core](#11-one-core-without-a-device) | Instructions without a device |

Examples 1, 3, 5, 6, 7 and 8 use ELF files that are tracked in a submodule:

```sh
git submodule update --init firmware/DEVKIT-MPC5744P-Examples
```

Examples 2, 4, 9 and 10 compile a program. They need a clang with VLE support for the e200, and `LLVM_DIR` has to name its folder. No MPC5748G program is tracked. [acceptance.md](acceptance.md#run-it) says how to build some.

The examples write to `mine/`. Delete it afterwards.

```sh
mkdir -p mine
```

## 1. Run Blink5 and see its LEDs

`run` executes the program. It checks nothing but that the requested end was reached.

```sh
target/release/e200-sim run firmware/DEVKIT-MPC5744P-Examples/examples/basics/Blink5/Blink5.elf --board DEVKIT-MPC5744P --time 100ms
```

```text
completed: the requested time was reached
time 100000000000 ps
dut.0 e200z4251n3, 15199638 instructions, pc 0x01003fb2 <prvIdleTask+0x1a>
```

`test` runs a scenario, which also says what must happen. [blink5.yaml](../scenarios/blink5.yaml) checks the periods and duty cycles of the LEDs.

```sh
target/release/e200-sim test scenarios/blink5.yaml --capture mine/blink5.vcd
```

```text
blink5_leds: pass
```

`mine/blink5.vcd` opens in any VCD viewer. This prints the first edges of PA4, the fastest LED. It has the code `!` in this file:

```sh
awk '/^#/ {t = substr($0, 2)} /^[01z]!$/ {printf "%.3f ms %s\n", t / 1e9, $0}' mine/blink5.vcd | head -6
```

```text
0.000 ms 0!
62.019 ms 1!
77.655 ms 0!
93.269 ms 1!
108.905 ms 0!
124.530 ms 1!
```

The first line is the level at the start, and `z` would be an open pin. PA4 rises every 31.25 ms, which is 32 Hz.

## 2. Test your own program

A small program stands for yours here. It toggles PA4 with a timer and copies the input PA5 to PA6. Save it as `mine/main.c`. The two `#ifdef` parts belong to examples 9 and 10.

```c
#include <stdint.h>

#define REG32(address) (*(volatile uint32_t *)(address))
#define REG16(address) (*(volatile uint16_t *)(address))
#define REG8(address)  (*(volatile uint8_t *)(address))

#define SWT_0_CR        REG32(0xFC050000u)
#define SWT_0_TO        REG32(0xFC050008u)
#define STM_0_CR        REG32(0xFC068000u)
#define STM_0_CNT       REG32(0xFC068004u)
#define FCCU_CTRL       REG32(0xFBF58000u)
#define FCCU_CTRLK      REG32(0xFBF58004u)
#define FCCU_NCFS_CFG0  REG32(0xFBF5804Cu)
#define FCCU_TRANS_LOCK REG32(0xFBF580F0u)
#define FLEXRAY_MCR     REG16(0xFFE50002u)
#define SIUL2_MSCR(n)   REG32(0xFFFC0240u + 4u * (n))
#define SIUL2_GPDO(n)   REG8(0xFFFC1300u + (n))
#define SIUL2_GPDI(n)   REG8(0xFFFC1500u + (n))

enum { PA4 = 4, PA5 = 5, PA6 = 6, HALF_PERIOD = 8000 };

int main(void)
{
    uint32_t last;

    SIUL2_MSCR(PA4) = 0x02000000u; /* output buffer on */
    SIUL2_MSCR(PA5) = 0x00080000u; /* input buffer on */
    SIUL2_MSCR(PA6) = 0x02000000u;
    STM_0_CR = 1u;                 /* count */

#ifdef USE_WATCHDOG
    /* Fault input 14 of the FCCU is the reset request of SWT_0. Let it reset the chip.
     * NOT A TEMPLATE FOR HARDWARE. This works in the simulator. The chip wants CTRLK and CTRL
     * written with consecutive instructions, which C does not guarantee
     * (MPC5744P Reference Manual Addendum Rev. 2, 3.6.3; Reference Manual Rev. 6, 69.6.2). */
    FCCU_TRANS_LOCK = 0xBCu;       /* unlock the configuration */
    FCCU_CTRLK = 0x913756AFu;
    FCCU_CTRL = 1u;                /* OP1: configuration state */
    while ((FCCU_CTRL & 0xC0u) != 0xC0u) {
    }
    FCCU_NCFS_CFG0 = 2u << 28;     /* long functional reset */
    FCCU_CTRLK = 0x825A132Bu;
    FCCU_CTRL = 2u;                /* OP2: normal state */
    while ((FCCU_CTRL & 0xC0u) != 0xC0u) {
    }
    SWT_0_TO = 160000u;            /* 10 ms at 16 MHz */
    SWT_0_CR = 0xFF000001u;        /* on, and nobody services it */
#endif
#ifdef USE_FLEXRAY
    (void)FLEXRAY_MCR;
#endif

    last = STM_0_CNT;
    for (;;) {
        SIUL2_GPDO(PA6) = SIUL2_GPDI(PA5);
        if (STM_0_CNT - last >= HALF_PERIOD) { /* every 500 us */
            last += HALF_PERIOD;
            SIUL2_GPDO(PA4) ^= 1u;
        }
    }
}
```

**Do not copy the FCCU part to hardware.** It works in the simulator, which does not check the distance between the two writes. The manual requires that FCCU_CTRLK and FCCU_CTRL are written with consecutive instructions (MPC5744P Reference Manual Rev. 6, 69.6.2, and Addendum Rev. 2, 3.6.3). A C compiler may put other instructions between them, and in the build shown here it did so in both pairs. On a chip, write such a pair in assembly and check the disassembly.

The start-up code and the linker script come from the [acceptance programs](../firmware/acceptance). They stop the watchdog, set up the stack and write the boot header. Save this as `mine/build.sh`:

```sh
set -eu
cc="$LLVM_DIR/bin/clang --target=powerpc-unknown-eabi -mcpu=e200z4251n3 -mbig-endian -mvle -mregnames -O1 -g -ffreestanding"
name=$1
shift
$cc -c firmware/acceptance/start.S -o mine/start.o
$cc "$@" -c mine/main.c -o "mine/$name.o"
"$LLVM_DIR/bin/ld.lld" -T firmware/acceptance/acceptance.ld mine/start.o "mine/$name.o" -o "mine/$name.elf"
```

```sh
sh mine/build.sh blink
```

First look at whether the simulator can start the file:

```sh
target/release/e200-sim run mine/blink.elf --board DEVKIT-MPC5744P --time 50ms
```

```text
completed: the requested time was reached
time 50000000000 ps
dut.0 e200z4251n3, 800000 instructions, pc 0x0100007c <main+0x2c>
```

A program without a boot header needs `--boot entry`, or `boot: entry` in a scenario. `e200-sim boards DEVKIT-MPC5744P` lists the names of all pins, parts and jumpers.

Now the scenario, `mine/first.yaml`. It connects PA4 to PA5 with a wire and cuts the wire after 30 ms. PA4, PA5 and PA6 are pins 4, 6 and 8 of the connector J1.

```yaml
schema: 1
name: first
devices:
  dut:
    device: MPC5744P
    revision: "2"
    board: DEVKIT-MPC5744P
    firmware: {path: mine/blink.elf}
duration: 50ms
timing: instruction-timed

nets:
  wire: {connect: [dut.J1-4, dut.J1-6]}

stimuli:
  - {id: cut, at: 30ms, fault: {disconnect: dut.J1-6}}

assertions:
  - {id: blinks, frequency: {signal: dut.J1-4, between: [5ms, 50ms], equals: 1kHz, tolerance: 1%}}
  - {id: copied, frequency: {signal: dut.J1-8, between: [5ms, 30ms], equals: 1kHz, tolerance: 1%}}
```

`--check` finds mistakes in the file without running it. It prints nothing when the file is correct.

```sh
target/release/e200-sim test mine/first.yaml --check
target/release/e200-sim test mine/first.yaml
```

```text
first: fail
  run: the duration was reached
  blinks: fail: expected the frequency of dut.J1-4 in [5 ms, 50 ms) is 1 kHz ± 1 %, observed 499.988 Hz over 22 cycles
  copied: fail: expected the frequency of dut.J1-8 in [5 ms, 30 ms) is 1 kHz ± 1 %, observed 499.98 Hz over 12 cycles
e200-sim: first: fail: 2 of 2 assertions did not pass
```

The exit status is 1. The program is wrong, not the scenario. It assumes that the timer counts at 16 MHz. The STM runs on PBRIDGE_CLK, which is half of the system clock after a reset (MPC5744P Reference Manual Rev. 6, 7.9.1 and 27.3.12). Change `HALF_PERIOD` to 4000, then:

```sh
sh mine/build.sh blink
target/release/e200-sim test mine/first.yaml
```

```text
first: pass
```

Nothing checks PA6 after the cut yet. An input that nothing drives has no defined level, so give it a `pull` component if the test needs one. [scenarios.md](scenarios.md) has all stimuli and assertions.

For another program, change `path`, the pins and the times. For the MPC5748G, use `device: MPC5748G`, `revision: "RM Rev. 7.1"` and `board: DEVKIT-MPC5748G-rev-D` or `-rev-B`, as in [mpc5748g-hello.yaml](../scenarios/mpc5748g-hello.yaml). One ELF file has to hold the programs of all its cores that the test needs.

## 3. Buttons, potentiometer and CAN

Buttons_Pot_CAN toggles the blue LED with SW1 and sends the buttons, LEDs and the potentiometer every 10 ms in frame 0x120. It answers XCP commands on 0x7E0 with 0x7E1. Save this as `mine/bench.yaml`:

```yaml
schema: 1
name: bench
devices:
  dut:
    device: MPC5744P
    revision: "2"
    board: DEVKIT-MPC5744P
    firmware: {path: firmware/DEVKIT-MPC5744P-Examples/examples/applications/Buttons_Pot_CAN_MPC5744P/Buttons_Pot_CAN_MPC5744P.elf}
duration: 400ms
timing: instruction-timed

stimuli:
  - {at: 0ms, turn: {part: dut.RV1, to: 100%}}
  - {id: button, at: 200ms, press: {part: dut.SW1, for: 100ms}}
  - {id: connect, at: 350ms, can: {network: dut.CAN0, id: 0x7E0, data: ff 00}}

assertions:
  # The program samples every 10 ms and wants two equal samples. LEDs are on while low.
  - {id: blue-on, response: {after: {stimulus: button}, within: 21ms, signal: dut.LED_BLUE, edge: falling}}
  # Byte 0: SW1 and blue LED. Bytes 1 and 2: potentiometer. The 4 lowest bits are not compared.
  - id: status
    can_frames: {network: dut.CAN0, id: 0x120, data: 05 0f f0 ff, mask: ff ff f0 ff, between: [230ms, 300ms], count: {min: 6, max: 8}}
  - id: xcp-answer
    can_frames: {network: dut.CAN0, id: 0x7E1, data: ff 05 01 08 00 08 01 01, between: [350ms, 400ms], count: 1}
```

```sh
target/release/e200-sim test mine/bench.yaml --json > mine/bench.json
python3 -c 'import json; [print(a["id"], a["verdict"], "|", a["observed"]) for a in json.load(open("mine/bench.json"))["assertions"]]'
```

```text
blue-on pass | 15.84390625 ms after 200 ms
status pass | 7 frames, 0 more with other data
xcp-answer pass | 1 frames, 0 more with other data
```

Take the expected values from your source or from a manual, not from a first run. The JSON report also has the frames and edges that decided each check. A longer test of the same program is [buttons-pot-can.yaml](../scenarios/buttons-pot-can.yaml).

A board potentiometer stands in the middle until the first `turn`.

## 4. PWM fault

[pwm-fault](../firmware/acceptance/pwm-fault/main.c) makes 1 kHz with 40 % on J1-1. A low level on J6-17 switches it off in hardware.

```sh
firmware/acceptance/build.sh
target/release/e200-sim test scenarios/pwm-fault-shutdown.yaml scenarios/pwm-fault-during-pulse.yaml
```

```text
pwm_fault_shutdown: pass
pwm_fault_during_pulse: pass
```

The second scenario pulls the fault input low at 50.25 ms, in the middle of a pulse:

```sh
target/release/e200-sim test scenarios/pwm-fault-during-pulse.yaml --capture mine/pulse.vcd
awk '/^#/ {t = substr($0, 2)} /^[01z]!$/ {printf "%.6f ms %s\n", t / 1e9, $0}' mine/pulse.vcd | tail -4
```

```text
49.055312 ms 1!
49.455312 ms 0!
50.055312 ms 1!
50.250000 ms 0!
```

How to read it:

- The pulse at 49.055 ms lasts 0.4 ms, which is 40 % of 1 ms.
- The next one would end at 50.455 ms. It ends at the time of the fault, and nothing follows.
- The delay is zero, because the model has no gate delays. That does not say how fast the real chip is.

The first scenario trips at 50 ms, when the PWM is low anyway. There `becomes: low` holds at once, and only `stays_until` and `no-restart` show the shutdown. So choose the time of a fault with care, or use `edge`.

## 5. FreeRTOS, CAN and XCP

FreeRTOS_XCP has a counter task, an ADC task and an XCP server on one CAN controller. The scenario turns the potentiometer, plays the XCP master, reads two variables and switches the blue LED off through a third.

```sh
target/release/e200-sim test scenarios/freertos-xcp.yaml
```

```text
freertos_xcp: pass
```

These lines of [freertos-xcp.yaml](../scenarios/freertos-xcp.yaml) connect and read one byte. The address of the variable comes from `e200-sim inspect FILE --symbols`:

```yaml
stimuli:
  - {at: 155ms, can: {network: dut.CAN0, id: 0x7E0, data: ff 00}}
  - {at: 160ms, can: {network: dut.CAN0, id: 0x7E0, data: f4 01 00 00 40 00 83 dc}}
```

To do the same for your program:

1. Keep the RTOS port that you use on the board. The simulator needs none of its own.
2. Find the start-up time by capturing a pin, and put the checks behind it.
3. Send each command after the answer to the previous one is due. Check the answer by its bytes.
4. Compare the addresses after each build. They move.

Other tools can join the simulated bus through SocketCAN, with `--can dut.CAN0=vcan0`, or all buses with [`--can-host`](cli.md#every-can-bus-of-a-chip). The run then keeps to real time. Such a run cannot be repeated exactly, see [cli.md](cli.md#network-and-can).

## 6. Debug through the GDB protocol

Start the simulator in one terminal. It waits before the first instruction.

```sh
target/release/e200-sim run firmware/DEVKIT-MPC5744P-Examples/examples/basics/Blink5/Blink5.elf --board DEVKIT-MPC5744P --time 100ms --gdb 127.0.0.1:3333 --halt-on-reset
```

A GDB with PowerPC VLE support or an LLDB connects as [debugging.md](debugging.md) describes. That page also says which debuggers were tried. This example uses the small client of this repository, which needs only Python. `inspect --symbols` gives the addresses.

```sh
target/release/e200-sim inspect firmware/DEVKIT-MPC5744P-Examples/examples/basics/Blink5/Blink5.elf --symbols | grep -E ' (blink_task|J1_04_freq_hz)$'
python3 tools/firmware/rsp.py 127.0.0.1:3333 break=0x01007648 continue mem=0x40000008,4
```

```text
0x01007648  0x000000d0  blink_task
0x40000008  0x00000004  J1_04_freq_hz
break=0x01007648 OK
stopped T0520:01007648;thread:1;
40000008: 42000000
```

The core stopped before the first instruction of `blink_task`. The variable holds 0x42000000, which is 32.0 as a `float`. The client then detaches, and the run goes on to its end:

```text
gdb: listening on 127.0.0.1:3333
completed: the requested time was reached
time 100000000000 ps
dut.0 e200z4251n3, 15199638 instructions, pc 0x01003fb2 <prvIdleTask+0x1a>
```

This is the same result as in example 1: reading and breakpoints change nothing.

**Check the line table before you trust source lines.** A debugger takes them from the ELF file, and the compiler can write them wrong. This was measured with clang 24.0.0git, commit `e757016a91a7`, with VLE code at `-O0` and `-O1`. The table ends before the code does, so later instructions get a wrong line or none, and a breakpoint on a source line can stop in the wrong place. Breakpoints on addresses are not affected.

Compare the end of the table with the end of the function, here for the program of example 2:

```sh
target/release/e200-sim inspect mine/blink.elf --symbols | grep ' main$'
"$LLVM_DIR/bin/llvm-dwarfdump" --debug-line mine/blink.elf | grep end_sequence
```

```text
0x01000050  0x00000040  main
0x0000000001000050     36      0      0   0             0       0  is_stmt end_sequence
0x000000000100007c     59      9      0   0             0       0  end_sequence
```

`main` is 0x40 bytes long and ends at 0x01000090. The table ends at 0x0100007C, 20 bytes too early. Both addresses should be equal. If they differ, the table is wrong. If they agree, single lines can still be wrong. `readelf --debug-dump=decodedline` shows the same table. For a single place, compare the source line in the output of `disasm` with the instruction, as in [example 9](#9-a-run-that-stops-at-something-unmodeled).

`Blink5.elf` was built with another commit, `575de68f54d8`. Its table for `blink_task` runs to the end of the function.

## 7. Drive a run from Python

A scenario has fixed stimuli. A script can react to what the firmware does. Save this as `mine/press.py`:

```python
from e200_sil import HIGH, LOW, MS, Client

LED = "dut.LED_BLUE"

with Client.tcp("127.0.0.1", 5000, timeout=300) as sim:
    sim.capture(LED)
    for expected in ("low", "high"):  # low is on
        run = sim.run_for(100 * MS)
        assert run.reason == "time_reached", run.stop
        sim.drive("dut.SW1", HIGH)
        sim.run_for(50 * MS)
        sim.drive("dut.SW1", LOW)
        assert sim.observe(LED)[0].state == expected
    for edge in sim.edges():
        print(f"{edge.time / MS:8.3f} ms {edge.endpoint} {edge.state}")
    frames, _ = sim.can_receive("dut.CAN0")
    print(len(frames), "frames, the last with", frames[-1].data.hex())
```

Start the server in one terminal, and the script in another:

```sh
target/release/e200-sim serve firmware/DEVKIT-MPC5744P-Examples/examples/applications/Buttons_Pot_CAN_MPC5744P/Buttons_Pot_CAN_MPC5744P.elf --board DEVKIT-MPC5744P --timing instruction-timed --tcp 127.0.0.1:5000 --once
```

```sh
PYTHONPATH=clients/python python3 mine/press.py
```

```text
  35.758 ms dut.LED_BLUE high
 115.820 ms dut.LED_BLUE low
 265.856 ms dut.LED_BLUE high
27 frames, the last with 01080080
```

Time stands still between the calls, so the script may take as long as it wants. See the [client](../clients/python/README.md) for pytest, and [pwm_adc_loop.py](../tools/firmware/pwm_adc_loop.py) for a control loop with a plant.

## 8. The browser laboratory

Build and open the page as [browser-lab.md](browser-lab.md#build-and-open) describes. The build needs `wasm-pack` and `wasm-bindgen`. Then:

1. Choose **DEVKIT-MPC5744P Rev E1** and **Instruction-timed**, and tick **Strict**. The page starts with functional timing and without strict mode, unlike the command line.
2. Select **Load ELF** and take `Buttons_Pot_CAN_MPC5744P.elf` from the folder in example 3. The state becomes Ready and Evidence shows Qualifying.
3. Set **Pace** to **As fast as possible**.
4. In the logic analyzer, enter `LED_BLUE` as the endpoint and select **Record**.
5. Enter `100 ms` next to **Run for** and select **Run for duration**.
6. Tick **SW1**, run 50 ms, untick it and run 50 ms more. The lamp LED_BLUE is on now.
7. Select **Show all**. The channel is open at first, then high, and falls at about 116 ms, as in example 7.
8. The **CAN** view lists 17 frames. **Export** saves the waveform as VCD.

The slider of RV1 starts in the middle at 1.650 V, which the program reads as 0x0800. **Resets** stays at None.

## 9. A run that stops at something unmodeled

This variant of the program from example 2 reads a FlexRay register:

```sh
sh mine/build.sh flexray -DUSE_FLEXRAY
target/release/e200-sim run mine/flexray.elf --board DEVKIT-MPC5744P --time 50ms
```

```text
stopped: unsupported: dut: FLEXRAY_0+0x2, 16-bit read: no model exists for this block (core 0 at PC 0x01000074, time 9687500 ps)
time 9687500 ps
dut.0 e200z4251n3, 155 instructions, pc 0x01000074 <main+0x24>
e200-sim: unsupported: dut: FLEXRAY_0+0x2, 16-bit read: no model exists for this block (core 0 at PC 0x01000074, time 9687500 ps)
```

The exit status is 3. The program did nothing wrong. The simulator refuses to guess what the register holds.

1. The message has the block, the offset in it and the program counter. The last line gives the function, `main`. The disassembly shows the instruction:

   ```sh
   target/release/e200-sim disasm mine/flexray.elf --device MPC5744P --start 0x01000074 --end 0x01000076 | grep -v '^;'
   ```

   ```text
    1000074:  a144      se_lhz r4, 2(r4)
   ```

   Without the `grep`, the output also names source lines. They are as good as the line table that the compiler wrote. The clang used here writes a wrong one for VLE code: it names line 58 for this read, which stands in line 50. [Example 6](#6-debug-through-the-gdb-protocol) shows how to check a table.

2. See what is known about the block:

   ```sh
   target/release/e200-sim capabilities --device MPC5744P | grep 'FLEXRAY_0:'
   ```

   ```text
   unsupported     FLEXRAY_0: no model exists for this block
   ```

3. If the test does not need the block, leave that part out of the test build, or let its registers read as zero:

   ```sh
   target/release/e200-sim run mine/flexray.elf --board DEVKIT-MPC5744P --time 50ms --no-strict --allow-unmodeled 0xFFE50000-0xFFE53FFF
   ```

   ```text
   completed: the requested time was reached
   time 50000000000 ps
   dut.0 e200z4251n3, 800000 instructions, pc 0x01000082 <main+0x32>
   not evidence: the program used a part without a model
   ```

The last line means that the result cannot count as evidence, and why. A driver that waits for a flag in such a block will wait forever.

## 10. An unexpected reset

A reset does not end a run, so look for it. This variant turns the watchdog on and never services it:

```sh
sh mine/build.sh watchdog -DUSE_WATCHDOG
target/release/e200-sim run mine/watchdog.elf --board DEVKIT-MPC5744P --time 50ms
```

```text
completed: the requested time was reached
time 50000000000 ps
dut functional resets: 1, first at 14107312500 ps, by FCCU, long reaction (MC_RGM FES flag 0x20)
dut.0 e200z4251n3, 800000 instructions, pc 0x0100008c <main+0x3c>
```

The third line has the number, the time and the cause. The exit status is still 0. How to go on:

- The FCCU reset the chip, so ask which fault it saw. The program enabled a reaction to input 14 only, the reset request of SWT_0.
- The times fit. The watchdog expires after 10 ms. The FCCU then waits in its alarm state for 65535 clocks of 16 MHz, 4.1 ms.
- There is no second reset, because the program now hangs at `main+0x3c`. This is the first `while` loop. A functional reset does not clear the FCCU, so it is not in the normal state and refuses OP1.

To fail a test on any reset, add this to a scenario:

```yaml
assertions:
  - {id: no-reset, resets: {device: dut, count: 0}}
```

**The two chips differ.** On the MPC5744P, a time-out of SWT_0 is only a fault signal to the FCCU. By default the FCCU does not reset the chip for it (Reference Manual Rev. 6, 7.9.2, and Addendum Rev. 2, 2.4.13). A program that forgets the watchdog therefore runs on. On the MPC5748G the watchdog resets the chip directly. This is `hello` from the [acceptance tests](acceptance.md), run for 60 ms on DEVKIT-MPC5748G-rev-D:

```text
completed: the requested time was reached
time 60000000000 ps
dut destructive resets: 3, first at 20000000000 ps, by time-out of SWT_0 (MC_RGM DES flag 0x80)
dut.0 e200z4204n3, 960000 instructions, pc 0x01000000
dut.1 e200z4204n3, 960000 instructions, pc 0x011d0000
dut.2 e200z210n3, 480000 instructions, pc 0x013a0000
```

If your chip has a DCF record that turns SWT_0 off, use `--watchdog off`, or `watchdog: false` in a scenario. With it, `hello` runs without a reset.

## 11. One core without a device

`core` runs a program on a core with plain memory. It suits instruction tests and algorithms. The file is a small test program of this repository.

```sh
target/release/e200-sim core crates/e200-debug/tests/data/inline.elf --profile e200z4251n3 --instructions 1000
```

```text
completed: the requested instruction count was reached
time 10000000 ps
dut.0 e200z4251n3, 1000 instructions, pc 0x01000036 <_start+0xe>
```

The program may not touch a peripheral. `mine/blink.elf` stops at its first access to the watchdog, with exit status 3. `capabilities --profile e200z4251n3` lists the instruction groups of a core. `crates/e200-isa` and `crates/e200-core` can also be used as Rust libraries.
