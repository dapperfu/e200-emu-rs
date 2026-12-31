# Scenarios

A scenario describes a software-in-the-loop test in one YAML file: the devices and their firmware, the wiring, what the test equipment does and when, and what must be observed. The crate `sim-scenario` reads and runs it. No script is needed.

Examples are in [`scenarios/`](../scenarios). Editors can check a file against [`scenario.schema.json`](../crates/sim-scenario/schema/scenario.schema.json).

```yaml
schema: 1
name: pwm_fault_shutdown
devices:
  dut:
    device: MPC5744P
    revision: "2"
    board: DEVKIT-MPC5744P
    firmware: {path: controller.elf}
duration: 100ms
timing: instruction-timed
nets:
  pwm: {connect: [dut.J1-1]}
  fault: {connect: [dut.J6-17]}
stimuli:
  - {at: 0ms, drive: {signal: fault, value: high}}
  - {id: trip, at: 50ms, drive: {signal: fault, value: low}}
assertions:
  - id: pwm-frequency
    frequency: {signal: pwm, between: [10ms, 49ms], equals: 1kHz, tolerance: 1%}
  - id: shutdown
    response: {after: {stimulus: trip}, within: 100us, signal: pwm, becomes: low, stays_until: 100ms}
```

## Values

| Kind | Units | Resolution |
|---|---|---|
| Time | `s`, `ms`, `us` or `µs`, `ns`, `ps` | 1 ps |
| Voltage | `V`, `mV`, `uV` or `µV` | 1 µV |
| Frequency | `MHz`, `kHz`, `Hz`, `mHz` | 1 mHz |
| Percentage | `%` | 0.0001 % |

A value without a unit is refused, and so is one that is finer than the resolution. Values are held as integers, so `50.1ms` is exact. Unknown fields, duplicate keys and other versions of `schema` are refused. An error gives the line and column, and the path of the entry.

A signal is the name of a net in this file, or `<device>.<pin>`. A pin is a pad (`dut.PA4`), a package pin (`dut.MCU-73`), a connector pin (`dut.J1-5`) or a board part (`dut.LED_RED`). With a `board`, names are checked before the run, and a connector pin that a jumper disconnects is refused.

## Top level

| Field | Meaning | Default |
|---|---|---|
| `schema` | Version of this format: 1 | required |
| `name`, `description` | | name required |
| `devices` | One entry for each device | required |
| `duration` | Virtual time to run | required |
| `timing` | `functional`, `instruction-timed` or `cycle-accurate` | `functional` |
| `strict` | Refuse everything that is not modeled | `true` |
| `limits` | `instructions`, `queued_events`, `captured_edges`, `guest_memory` (bytes) | those of the simulator |
| `allow_unmodeled` | Registers that may read as zero: `first`, `last` (included), `reason`. Not in strict mode | none |
| `nets` | `<name>: {connect: [<device>.<pin>, ...]}` | none |
| `components` | Parts outside the boards | none |
| `stimuli` | Actions of the test equipment | none |
| `capture` | Signals to record besides those of the assertions | none |
| `assertions` | What must hold | none |

A device has `device`, `revision`, `firmware: {path, sha256}`, and optionally `package`, `board`, `jumpers: {J19: [2-3]}`, `watchdog`, `crystals: {XOSC: 20MHz}`, `environment: {adc_reference: 5V}` and `boot` (`boot-header`, the default, or `entry`). A board is named `DEVKIT-MPC5744P` or, with its revision, `DEVKIT-MPC5748G-rev-D`. A name with several revisions needs the longer form. If `sha256` is given and the file differs, the run is an error.

`watchdog: false` stands for a chip whose DCF record turns SWT_0 off. By default SWT_0 runs after every reset, as the manuals say for a chip without such a record. What happens to a program that neither services nor disables it depends on the device. The MPC5748G is reset at every time-out. On the MPC5744P a time-out only sets the fault NCF14 of the FCCU, which resets the device only if the program has configured that reaction (Reference Manual Rev. 6, 7.9.2).

`lockstep` says what the checker core of the MPC5744P does. `off`, the default, does not simulate it. `on` runs it `lockstep_delay` core clock cycles behind core 0 (0 to 1000, default 2) and compares every output. A difference sets NCF[11] of the FCCU, or NCF[12] for the data memory at 0x50800000, and what follows is up to the firmware. `disabled` stands for a chip whose DCF record turns the checker off, which sets NCF[45]. The manuals of the MPC5744P give no delay for the core. 2 is the value of two related chips. Both cores run the same code of the simulator, so its own mistakes are not found, and the share of detected faults says nothing about the diagnostic coverage of the chip.

`crystals` and `environment` replace what the board gives. A value outside its range is an error, and so is a name that is not in this table. The temperature and the I/O supply cannot be set, because no model depends on them.

| Device | Name | Range | Source |
|---|---|---|---|
| MPC5744P | crystal `XOSC` | 8 MHz to 40 MHz | RM Rev. 6, Table 2-1 |
| MPC5744P | `adc_reference` | 3.15 V to 5.5 V | RM Rev. 6, Table 2-1 |
| MPC5748G | crystal `FXOSC` | 8 MHz to 40 MHz | RM Rev. 7.1, 9.9.2 |
| MPC5748G | crystal `SXOSC` | 32 kHz to 40 kHz | Data Sheet Rev. 6, Table 23 |
| MPC5748G | `adc_reference`, for ADC_1 | 3.0 V to 5.5 V | Data Sheet Rev. 6, Table 6 |
| MPC5748G | `adc_supply`, also the reference of ADC_0 | 3.25 V to 3.6 V | Data Sheet Rev. 6, Table 6 |

On the DEVKIT-MPC5744P the potentiometer hangs on the reference, so `turn` is refused with a changed `adc_reference`.

### Components

| Component | Fields | Effect |
|---|---|---|
| `switch` | `signal`, `closes_to`, `pull`, `ohms` | Drives `closes_to` strongly while pressed. `pull` is a resistor to that level all the time |
| `potentiometer` | `signal`, `low`, `high` | Drives a voltage between `low` and `high` after its first `turn` |
| `pull` | `signal`, `to`, `ohms` | Resistor to that level from time 0 |
| `source` | `signal`, `voltage` | Voltage from time 0 |

A pull of a scenario or of a board is a resistor outside the chip. An output wins against it, and it wins against the pull inside a pad. Two pulls outside the chip in opposite directions are contention. This is a rule, not a calculation: the MPC5748G Data Sheet Rev. 6 gives the pull of a pad as 15 to 50 uA at 3.3 V (Table 15, page 24) and 30 to 80 uA at 5 V (Table 17, page 26), and the pull-down of an input-only pad as up to 85 and 130 uA. At 10 kOhm the resistor still sets a valid level. A very large one, such as 1 MOhm, would lose on a board, and a very small one could overload an output. `ohms` is optional, for the value on the schematic. Values outside 2200 to 10000 are refused, because the rule does not hold for all of them. Without `ohms` the scenario states that the resistor is in that range. The data sheet of the MPC5744P is not in the references, so the same rule is an assumption there.

Switches and potentiometers of a board need no entry: use `dut.SW1` or `dut.RV1`. A board potentiometer stands in the middle until its first `turn`. The voltages of a board potentiometer are those of the board as delivered. If the scenario changes a jumper that affects them, `turn` is refused, and a `drive` with a voltage does the job.

## Stimuli

Each entry has `at`, optionally `id`, and one action.

| Action | Fields |
|---|---|
| `drive` | `signal`, `value`: `low`, `high`, `unknown`, `release` or a voltage. `strength`: `strong` (default), `resistor` or `weak`, which is the strength of the pull inside a pad. `source` |
| `release` | `signal`, `source` |
| `periodic` | `signal`, `period`, `high`, `count`, `source`. Each period starts high. It stays low after the last one |
| `waveform` | `signal`, `points: [{after, value}]`, `repeat: {period, count}`, `source` |
| `press`, `open` | `part`. `press` takes `for`, after which the switch opens |
| `turn` | `part`, `to`: a percentage of the travel |
| `can` | `network`, `id`, `extended`, `fd`, `brs` and `esi` (only with `fd`), `remote`, `data` (hexadecimal), `repeat: {period, count}` |
| `fault` | One of `disconnect`, `stuck_high`, `stuck_low` (a signal) or `short` (two signals), and `until`. Or `memory_cell: {device, address, wrong_bits}`, without `until` |

`memory_cell` makes one or two bits (`wrong_bits`) wrong in the doubleword of SRAM or flash at `address`. It is a faulty cell and not a write: only a read shows it, and a write by the firmware repairs it. The ECC corrects one wrong bit and detects two. Then the MEMU and the FCCU answer as the firmware configured them.

```yaml
- {id: upset, at: 100us, fault: {memory_cell: {device: dut, address: 0x40000004, wrong_bits: 1}}}
```

`core: {device, core, target, mask, mode, after_instructions}` makes the bits of `mask` wrong inside core 0 (`core: main`) or its `checker`. `target` is `r0` to `r31`, `pc`, `lr`, `ctr`, `cr`, `xer`, `msr`, `spefscr` or `sprN`, or `address`, `write_data` or `read_data` of the next access that has the bits. `mode` is `flip` (default, once), `stuck_high` or `stuck_low`, and only the last two take `until`. `after_instructions` waits for so many more instructions of core 0. The checker needs `lockstep: on`.

```yaml
- {id: upset, at: 5ms, fault: {core: {device: dut, core: main, target: write_data, mask: 1}}}
```

A CAN network is named `<device>.<controller>`, with the controller name of the board definition, such as `dut.CAN0`.

Every `source` is a separate driver, and all drivers of a net are resolved together. Actions without a `source` share the driver `stimulus`, so a later one replaces an earlier one. Without `count`, a repetition goes on to the end of the run. Actions at the same time happen in the order of the file. A stimulus after the end of the run is refused. All stimuli together may expand to at most 1 048 576 actions.

## Time and intervals

- A run covers 0 to `duration`, both included.
- The state at a time is the state after every event at that time. This matches `run_until`.
- An interval `[a, b]` is closed at the start and open at the end. An edge at `a` belongs to it and an edge at `b` does not. So two adjacent intervals never count an edge twice.
- `{from: a, to: b, include_end: true}` closes the end too.
- Deadlines are included: a response exactly `within` the time passes.
- Tolerances are included: a value exactly at the limit passes.

## Assertions

Each entry has `id`, optionally `requirements` (a list of identifiers), and one check.

| Check | Passes when |
|---|---|
| `level_at` | The signal has the level or voltage `equals` at `at` |
| `level_throughout` | It has it during all of `between`. A pulse of zero length counts too |
| `edge_count` | The number of `edge` edges (`rising`, `falling`, `any`) is `count`: a number, or `{min, max}` |
| `no_edge` | There is no `edge` edge (default `any`) |
| `edge_order` | The edges of the listed kinds are exactly those in `order`, one after the other. Two edges at one time have no order and fail |
| `pulse_width` | Every whole pulse of `level` lasts `equals` |
| `period` | Every time from one rising edge to the next is `equals` |
| `frequency` | The mean over all whole cycles is `equals` |
| `duty` | The high share of all whole cycles is `equals` |
| `response` | See below |
| `never_together` | No two of `signals` have `level` at the same time |
| `can_frames` | The frames with this `id`, `data` and length, and with `fd`, `brs` and `esi` where given, match `count` (default at least 1) and `period` |
| `uart_text` | A UART sends the `lines` on the pin. See below |
| `resets` | `device` was reset `count` times after its start. With `cause`, only resets whose cause contains this text count |
| `core_fault` | The core fault with the id `fault` had this `outcome` at the end: `detected`, `no_effect` (both cores have the same state) or `hidden` (they differ, and no output has shown it). `within` limits the time from the first wrong bit to the detection. Inconclusive when the fault never began or the cores were not compared |

The report lists all resets under `resets`, whether checked or not. It lists faulty memory cells under `memory_cell_faults` and faults inside cores with their outcome under `core_faults`. Both fields are absent in a run without them.

`equals` for a level is `low`, `high`, `high-z` or a voltage. For an LED of a board, such as `dut.LED_RED`, it can also be `lit` or `dark`, from the level and the polarity in the board definition. An LED without a driver is dark. With an unknown or analog level it is neither, and the assertion is inconclusive. `becomes` takes the same values except a voltage. Unknown cannot be expected.

`tolerance` is a percentage of the expected value or an absolute value with a unit. It is always required, except for a digital level. For `duty` it is in percentage points: `40%` with `1%` allows 39 % to 41 %. Tolerances belong to the test. They say nothing about the timing of the MCU.

A signal that stops must not pass because of its earlier cycles:

- `period` and `can_frames` with a period also fail when the start or the end of the interval has no edge or frame for longer than the longest allowed period.
- `frequency` fails when there is no rising edge for more than two of the longest allowed periods.
- `duty` is Inconclusive when there is no rising edge for more than about twice the longest cycle seen.
- `pulse_width` fails when a pulse that the interval cuts off is already too long.

`frequency` and `duty` are averages. Use `period` or `pulse_width` when each cycle matters.

### Responses

`after` names the start: `{stimulus: <id>}`, `{time: 50ms}` or `{edge: {signal, edge, between}}`. With an edge, every such edge needs a response, and at least one must occur.

- `becomes: low` passes when the signal is low at some time up to `within`. A signal that is low already passes at once.
- `edge: falling` wants an edge instead. The edge that starts the check does not count as its own response.
- `not_before` sets the earliest allowed response.
- `stays_until` wants the level from the deadline up to that time. Use it for a shutdown, because a PWM signal is low in every cycle anyway.

### UART text

`uart_text` reads a pin as a UART receiver does. `baud` is the bit rate in bits per second. `format` is `8N1` (the default), `8E1`, `8O1`, `7E1` or `7O1`. A falling edge begins a character, and every bit is read in its middle, so a wrong bit rate or format garbles the text or gives an error.

```yaml
- {id: text, uart_text: {signal: dut.PD9, between: [0ms, 200ms], baud: 19200, lines: ["pot=184[23]", "sw=?"]}}
```

`lines` are patterns for whole lines. `?` is any one character, `[23]` is one of the characters in the brackets, and everything else is literal. To ask for `?` or `[` itself, write `[?]` or `[[]`.

- The lines must come in this order. Other lines may come between them.
- A line counts only with its line feed. A carriage return before it is not compared.
- A low stop bit, a wrong parity bit or a start bit shorter than half a bit is a Fail, whatever the text is.
- A character that the end of the interval cuts off is not read.
- The line must be idle at the start of the interval. Otherwise the receiver may begin in the middle of a character.
- Nothing is read after a level that is neither low nor high, and the check is then Inconclusive or, after an earlier error, a Fail. A transmit pin is High-Z until the firmware configures it. Add a `pull` component to keep the line idle, as a receiver with a pull-up does.

### CAN

`data` gives all bytes of the frame, so its length is compared too. `mask` has the same length, and only bits that are 1 are compared. The time of a frame is the one the simulator reports for its completion.

## Verdicts

| Verdict | Meaning |
|---|---|
| Pass | The observations show that the assertion holds |
| Fail | The observations show that it does not |
| Inconclusive | The observations do not decide it |
| Error | The test did not work |

The verdict of a scenario is the worst one in it, in the order Pass, Inconclusive, Fail, Error. Only Pass is a success.

A violation that was seen is a Fail, even when another part of the interval is not known. Without a violation, these make an assertion Inconclusive:

| Condition | Effect |
|---|---|
| Level Unknown, or drivers in contention | The level is not known there. This includes an unknown level at the start |
| High-Z | A definite state for `level_at`, `level_throughout` and `becomes`: it fails `low` and `high`. Every measurement of edges is Inconclusive, because a floating input may read either level |
| Edges lost by the simulator | Every channel is unknown from the last edge that was read to its next edge |
| The run stopped early | Nothing is known from the stop time on, that time included |
| No whole pulse, period or cycle, or no starting edge | There is nothing to measure |
| Digital check of a voltage, or the other way round | No level or voltage is known. The simulator does not convert one to the other |

These concern the run as a whole:

| Condition | Verdict of the run |
|---|---|
| The file is wrong, a firmware is missing or has another hash, or a name is unknown | Error |
| `timing` asks for more than is available | Error, before anything runs |
| Behavior that is not modeled, or a fault in the simulator | Error |
| A limit, a breakpoint or a pause ended the run | Inconclusive |
| A debugger changed guest state | Inconclusive |
| No assertion | Inconclusive |

## Results

| Output | Content |
|---|---|
| JSON (`Report::to_json`) | Verdicts, `expected` and `observed` as text, the edges or frames that decided, contention, and the evidence record. Times are decimal strings in picoseconds |
| JUnit XML (`to_junit`) | One suite for each scenario, with a test case `run` for the run itself. Fail is a `failure`. Inconclusive and Error are an `error`, never `skipped` |
| VCD (`Report::to_vcd`) | All captured signals with 0, 1, x and z. `<name>_contention` is 1 while drivers fight. `<name>_volts` is a real and keeps its last value while no voltage is known |
| CSV and JSON Lines (`sim_trace::to_csv`, `to_json_lines`) | Every change with its sequence number. `missing` marks a gap |

An assertion keeps at most 32 items of evidence: the first and the last 16. `evidence_omitted` counts the rest.

The evidence record has the firmware hashes, the devices with their revisions, the simulator version, the fidelity, the hash of the scenario file and every effective setting. A setting with `default: true` was not in the file. There is no host time in any output, so equal runs give equal files.

## Using the crate

`run(name, text, files, factory)` returns a `Report` in every case. `files` is a `Resolver` that supplies the bytes of a firmware file. `factory` is a `Factory` that names the available fidelity, turns the bytes into an image and builds the simulation. The crate itself reads no files, so it also works in a browser.
