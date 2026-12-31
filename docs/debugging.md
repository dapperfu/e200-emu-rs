# Debugging firmware

`e200-debug` implements the GDB remote serial protocol in `gdb::GdbStub`. The stub has no socket: a front end passes received bytes to `receive`, calls `poll` while the cores run, and sends the bytes that both return. Each `poll` covers at most `slice` of virtual time (100 µs unless changed), so an interrupt from the debugger takes effect within one slice.

A stub serves one device, because the cores of one device share an address space. Each core is a thread. Thread 1 is the first core that `describe` lists for the device.

## Connecting

The commands below assume a front end that listens on port 3333. `cargo run -p e200-debug --example gdb_server` serves a small test program on that port.

GDB needs PowerPC support, as in `gdb-multiarch`:

```text
gdb-multiarch firmware.elf
(gdb) target remote 127.0.0.1:3333
```

LLDB:

```text
lldb firmware.elf
(lldb) gdb-remote 127.0.0.1:3333
```

Periscope attaches through LLDB with **Session > Connect…**, or with `periscope BUILD_FOLDER --connect 127.0.0.1:3333`. It needs no QEMU for this.

## What was tried

| Client | Result |
|---|---|
| LLDB 14.0.6 (Android NDK r25b) | Connecting, registers, memory, source breakpoints, inlined frames, stepping, watchpoints, interrupt, monitor commands, detach and kill work with `gdb_server`. It has no PowerPC disassembler |
| GDB 17.1 for x86 | The handshake completes. GDB rejects the architecture `powerpc:vle`, which this build does not have. It parses the target description without errors |
| `powerpc-eabivle-gdb`, `gdb-multiarch` | Not run. The first needs a 32-bit C library, the second is not installed on the test machine |
| LLDB of the e200 LLVM fork, Periscope | Not run. The build needs `libpython3.12`, which is not installed on the test machine. Periscope uses the same LLDB calls as the first row |

## Registers

The debugger reads the numbering from the target description (`qXfer:features:read:target.xml`).

| Number | Registers | Feature |
|---|---|---|
| 0 to 31 | `r0` to `r31`, low 32 bits | `org.gnu.gdb.power.core` |
| 32 to 37 | `pc`, `msr`, `cr`, `lr`, `ctr`, `xer` | `org.gnu.gdb.power.core` |
| 38 to 69 | `ev0h` to `ev31h`, high 32 bits of the GPRs | `org.gnu.gdb.power.spe`, only with SPE |
| 70, 71 | `acc` (64 bits), `spefscr` | `org.gnu.gdb.power.spe`, only with SPE |
| the rest | SPRs of the core profile in order of their number, in lower case | `org.e200-rs.spr` |

- The SPR numbers in the protocol start at 38 without SPE and at 72 with it. They are not the architectural SPR numbers. Use the names.
- The list is the union over all cores of the device. A register that a core does not have, or whose value no manual states, is unavailable.
- `g` and `G` carry the registers before the SPRs. SPRs are read one by one.
- For LLDB, `lr` has DWARF number 65. The compilers of the example firmware use it in `.debug_frame`. The Power Architecture 32-bit ABI supplement gives 108 (100 plus the SPR number).

## Breakpoints

| Packet | GDB command | Meaning |
|---|---|---|
| `Z0` | `break` | Stop before the instruction at the address. Memory is not changed |
| `Z1` | `hbreak` | The same mechanism. There is no limit on their number |
| `Z2` | `watch` | Stop after a write |
| `Z3` | `rwatch` | Stop after a read |
| `Z4` | `awatch` | Stop after a read or a write |

They use no debug register of the guest and are set on every core of the device. Detaching, killing and `release` remove them. Conditions are evaluated by the debugger.

## Stops

| Signal | Cause |
|---|---|
| `SIGTRAP` | Breakpoint, watchpoint or finished step |
| `SIGINT` | Interrupt from the debugger |
| `SIGXCPU` | A configured time, instruction or resource limit |
| `SIGABRT` | Behavior that is not modeled, or a fault in the simulator. The console shows the reason |

## Changing state

Writes to registers and memory go through `SimControl`, which marks the run as no evidence. In strict mode it refuses them, and the debugger shows an error. GDB versions that announce `error-message`, such as 17.1, also show the reason. Reading, breakpoints and stepping are allowed in strict mode.

## Monitor commands

`monitor help` in GDB, or `process plugin packet monitor help` in LLDB, lists them: `time`, `state`, `reset`, `reset all` and `pads [text]`. After a reset, GDB still shows old registers until `maintenance flush register-cache`.

### Faults inside a core

`monitor inject CORE TARGET MASK [MODE]` makes bits wrong in core 0 (`main`) or its `checker`, as a hardware fault does. `target` is `r0` to `r31`, `pc`, `lr`, `ctr`, `cr`, `xer`, `msr`, `acc`, `spefscr` or `sprN`, or `address`, `write_data` or `read_data` of the next access that has the bits. `MODE` is `flip`, `stuck_high` or `stuck_low`. `monitor inject clear` ends the faults that stick. `monitor lockstep` shows whether the cores are still equal and what became of each fault.

```
monitor inject main r3 0x10
monitor inject checker write_data 1 stuck_high
```

This needs a simulation with [`--lockstep on`](cli.md) for the checker and for a comparison. It is allowed in strict mode, unlike `set $r3 = 5`. A register that the debugger writes goes to both cores, so it causes no mismatch. The comparison goes on while a debugger is attached. On the chip it does not in debug mode.

## Limits

- All cores stop together, and all cores run together. While one core steps, the others run on in virtual time. The stub says so once when the debugger asks to hold them.
- A step on a core that waits for an interrupt ends when the core retires an instruction. It can be interrupted.
- Signals cannot be passed to the program. Conditions in the stub, tracepoints, reverse execution, non-stop mode, `load` into flash and `run` are not supported.
- A packet body has at most 16384 bytes.
- After connecting while the simulation is in the state Error or Completed, only reading and a reset are possible.
- Source lines were checked with DWARF 4 and 5, which the example firmware uses. Compressed debug sections and split DWARF are not read by `e200-debug`. The debuggers read the ELF file themselves.
