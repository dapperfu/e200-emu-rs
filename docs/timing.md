# Access times

What the manuals state about the time of a memory or register access, and what the instruction-timed mode does with it. Functional timing takes one clock for each instruction and has no access times. Instruction-timed results are unqualified: they follow manuals and were never compared with a chip.

"P" is the MPC5744P Reference Manual Rev. 6, "PA" its Addendum Rev. 2, and "G" the MPC5748G Reference Manual Rev. 7.1. Collected on 2026-12-31. A clock without a name is a clock of the bus. "Wait state" means a clock beyond an access that takes one address and one data clock.

**Few numbers are stated.** Complete and usable are flash, the optional wait state of SRAM reads, and the data memory of the core. For registers, for the way through crossbar and gaskets, and for two masters at one port, the manuals describe the mechanism without its duration.

## Clocks

| Part | MPC5744P (PA 2.9.1, Figure 2-8) | MPC5748G (G Table 9-5) |
|---|---|---|
| Core | SYS_CLK, up to 200 MHz | Z4: S160. Z2: S80 |
| Crossbar | SYS_CLK | S160 at the ports of the Z4 cores, flash and SRAM |
| Flash controller | SYS_CLK | S160 |
| SRAM controller | SYS_CLK | S160 |
| SRAM cells | HALFSYS_CLK, half of SYS_CLK | S160 |
| Peripheral bridges | PBRIDGEx_CLK, up to 50 MHz | FS80 |
| DMA | HALFSYS_CLK | FS80 |

## Lockstep checker

The checker core of the MPC5744P runs a fixed number of SYS_CLK cycles behind core 0. The manuals of the MPC5744P give a delay of 2 for the DMA checker and none for the core. The manuals of two related chips say 2 for the core, so the simulator takes 2, and `--lockstep-delay` changes it. Pipeline and caches are not modeled, so the time to a detection is an estimate. Its accesses take the time that those of core 0 took, because it gets their recorded answers. So it never changes the timing of core 0.

## Stated with a number

| Access | Time | Source | Instruction-timed mode |
|---|---|---|---|
| Flash read, line not buffered | PFCR1[RWSC] + 1 wait states | P 31.5.8.1; G 73.6.10.1 | Yes, see [flash buffers](#flash-buffers) |
| Flash read, line buffered | No wait state | P 31.5; G 10.3.1 | Yes |
| SRAM read, PRCR1[FT_DIS] = 0 | 2 clocks, no wait state. On the MPC5744P 2 or 3, see below | P 30.3.1.2, Table 7-21; G 72.4.1.2 | Yes, with 2 clocks |
| SRAM read, PRCR1[FT_DIS] = 1 | 1 wait state more | The same | Yes, for the Z4 cores. A fetch pays once for each doubleword |
| SRAM write, aligned 64 bits | No wait state | P 30.3.2.1; G 72.4.2.1 | Yes |
| SRAM write, smaller or unaligned | 1 wait state, for read-modify-write | P 30.3.2.2, 30.3.2.3; G 72.4.2.2, 72.4.2.3 | No, see store buffer |
| Core data memory, own core | No wait state | P 14.4.8, 15.10.1 | Yes |
| Core data memory, other masters | 1 wait state | P 14.4.8 | No, see DMA |

FT_DIS is 0 after a reset (P 30.2.1). At 160 MHz the MPC5748G needs FT_DIS = 1 (G 10.2.1 and Table 6-1). For the MPC5744P the wait state is only for debugging (P 7.6.1.1).

## Stated without enough to compute it

**SRAM of the MPC5744P, 2 or 3 clocks.** The cells run at half the clock of the controller (PA Figure 2-8). With slower cells a first access "may take 3 clock cycles" (P 30.3.1.2), and Table 7-21 gives 2/3 clocks, or 3/4 with FT_DIS = 1. No rule says when it is the larger number. The mode uses the smaller one, so a read from SRAM can be one clock too fast.

**Bursts.** The sections disagree. With FT_DIS = 1 and optimized bursts, P 30.2.1 gives 2-1-1-1, 30.3.1.2 gives 3-2-2-2 and Table 7-21 gives 3/4-2-2-2. Bursts fill cache lines, and caches are not modeled.

**Peripheral registers.** P 2.3 gives a lower limit for the MPC5744P: at least 3 AMBA cycles for an unbuffered write and at least 2 clocks for a read. At full speed the bridge has a quarter of the core clock, and no section gives the clocks for the crossing or the wait states of the single blocks. Some blocks sit behind another clock bridge (PA Figure 2-8: FlexPWM, eTimer, SAR ADC). The DMA chapter calculates with 2 wait states for a read and 3 for a write, but as an assumption that not all devices meet (P 22.4.4.1). P chapter 19 and G chapter 17 describe the bridges without any time. The MPC5748G manual gives no number at all.

**Crossbar.** An access to a free slave port that is parked on the master passes without a wait state (P 17.3.1, G 16.4.1). A port that is parked elsewhere costs wait states, but their number is not given. In low-power parking, CRSn[PCTL] = 10, an unused port costs one extra clock (P 17.2.2, G 16.3.2). Whether a port is unused in a given clock depends on the pipeline of the core, which is not modeled.

**Contention.** Arbitration is by fixed priority or round robin (CRSn[ARB], PRSn), and in the SRAM controller by PRCR1[PRI]. The waiting master waits until the port can serve it (P 17.3.1, G 16.4.1). This depends on the clock in which each access begins. The mode knows only the clock in which an instruction begins, and the difference is as large as the effect.

**Register wall of the MPC5748G.** The gasket between the two crossbars lies between the cores and SRAM. It adds latency and can be bypassed (G 6.2), and it depends on the clock ratio (G chapter 20). No number is given.

**Store buffer.** The Z4 cores of both devices have 8 entries that separate the end of a store in the core from the end on the bus (P 15.7.1, G 58.3.6). So the wait state of a small SRAM write is not a delay of the core as long as the buffer has room. How it drains, and whether guarded stores wait, is not stated for these cores. The manual of another core, the e200z759n3, lets cache-inhibited guarded stores wait (11.9). The list of features of the Z2 core names no store buffer (G 58.2), but it does not say how the core handles a wait state at half the clock of the SRAM.

**DMA.** Its clock is slower than that of SRAM on both devices, by half at full speed. How one wait state of the memory appears in clocks of the DMA is not stated.

**Caches.** Hits need no bus access. The core models have no cache, so each access goes to memory. This makes a program slower than on the chip, while the missing times above make it faster.

## Flash buffers

Each port of the flash controller has eight buffers of 256 bits, in four sets of two ways (P 31.5.4, G 73.6.6). The MPC5744P has one port (P 31.2). On the MPC5748G, G Table 16-1 gives port 0 to the instructions of the Z4a and the data of the Z4b, port 1 to the data of the Z4a and the instructions of the Z4b, and port 2 to the Z2 and the DMA.

| Rule | Source |
|---|---|
| A read from a buffer has no wait state | P 31.5, G 73.6 |
| A read from the array takes 1 + RWSC clocks for the access and one more for the controller, so it has RWSC + 1 wait states | P 31.4.1 and 31.5.8.1, G 73.5.1 and 73.6.10.1 |
| PFLIM = 0: no prefetch and no buffering | P 31.4.1, G 73.5.1 |
| PFLIM = 1: a miss loads its line. PFLIM = 2 or 3: a hit also loads the next line, if it is missing | The same |
| That needs BFEN, IPFEN or DPFEN for the kind of read, and MnPFE for the logical master | P 31.5.4 to 31.5.6, G 73.6.6 to 73.6.8 |
| A new line replaces the one of its set that was used longest ago. A prefetched line counts as used after its first hit | P 31.5.4, G 73.6.6 |
| WCFG = 2: way 0 for instructions, way 1 for data | P 31.5.7, G 73.6.9 |
| BFEN = 0 clears the buffers of a port | P 31.4.1, G 73.5.1 |
| An interlock write clears the buffers of the port that it uses | P 31.5.8.1, G 73.5 |

**After a reset nothing is buffered**, because PFLIM is 0, although BFEN is 1. A program that never writes PFCR1 pays for each 64 bits of code. This follows the words "no prefetching or buffering is performed", the only direct statement of the manuals about PFLIM = 0. It is an **unconfirmed reading**: the description of BFEN alone could be read as if hits were possible, and nothing was compared with hardware.

Of the 35 programs that the scenarios run, two write PFCR1. `Hello_World` stores 0x00152117 (RWSC = 1, PFLIM = 3, prefetch on) and `hello` of the MPC5748G does the same for its ports, both through a routine that they copy to RAM. From then on the simulator buffers and prefetches for them. The other 33 leave PFCR1 at its reset value and turn no cache on, so all their code comes from the array. The reading decides how fast these run: `RGB_LED_Blink` switches its LEDs on 10.1 ms after a reset, against 5.6 ms if BFEN alone were enough, and `ECM1` 50.2 ms against 16.1 ms. A measurement of one of these times on a board would settle the question.

The manuals leave these points open. The simulator takes the simplest reading:

- A prefetched line is there at the next read. In fact its access begins one clock after the request and takes as long as any other. When the core reaches the line earlier, the simulator is too fast.
- Address bits 27 and 28 select the set, so that eight lines in sequence fill all buffers.
- A lookup searches both ways, also with WCFG = 2. The reserved values of WCFG do not split the ways.
- Every reset clears the buffers. During a program or erase operation nothing is prefetched.
- The second word of a doubleword costs nothing if the core fetched the first one just before.
- Wait states count in clocks of the core. At full speed the Z2 has half the clock of the flash controller, and no manual says how a wait state appears there.
- Overlapping accesses (APC), the arbitration between ports (ARBM) and its delays have no effect.
- The buffers hold no data. The chip can return an outdated line after a program or erase operation when software does not clear the buffers of the other port. The simulator always returns the array, so it does not show this error.
