# How the SPICE co-simulation works

Two simulators run together. `e200-sim` runs the firmware on a model of the MPC5744P. `spice-rs`, a port of ngspice to Rust, solves the circuit around the chip: the RGB LED and the potentiometer of the DEVKIT-MPC5744P. The program `e200-spice` exchanges values between them.

**The results are estimates.** The wiring comes from the schematic and most values from data sheets, but nothing was measured on a board. Reference: Req: BOARD-016, BOARD-017, BOARD-018.

The same text with its images is in [docs/spice.html](docs/spice.html).

## What goes back and forth

| From | To | Value | When |
|---|---|---|---|
| Firmware | Circuit | Level of PC11, PC12 and PC13 | At the exact time of each edge |
| Firmware | Circuit | Drive strength and pull of these pads | Every millisecond |
| Circuit | Firmware | Voltage at PE12, which the ADC samples | At every step of the solved curve |
| Circuit | You | Current of each LED, now and on average | At the end, or every change with `--csv` |

## One round

1. **Plan.** The next stop is the next voltage of the potentiometer, 1 ms from now, or the end of the run, whichever is first.
2. **Run.** `e200-sim` runs the firmware up to that stop and records each edge of the LED pads.
3. **Translate.** Each pad becomes a voltage behind a resistance. A pad that drives low is 0 V behind 68 ohm.
4. **Solve.** `e200-spice` writes these two values into the netlist, and `spice-rs` finds the operating point. A pad state that was solved before is not solved again, so a dimmed LED costs almost nothing.
5. **Add up.** The current counts from the time of the edge, which gives the average.

The potentiometer goes the other way. When the knob turns, `spice-rs` solves the whole curve of the wiper voltage at once. `e200-spice` then sets each of its points at the ADC pin when its time comes, and the firmware reads it with its normal ADC code.

The two do not run in lockstep. This works because the LEDs do not act back on the firmware, and because the wiper does not depend on it.

## The circuit of the LEDs

![Circuit of the RGB LED](docs/spice/led-circuit.svg)

The anodes are at 3.3 V, so a low pad lights its LED. For red, 1.55 V remain for 338 ohm outside of the LED, which gives 4.57 mA. Green and blue need more voltage and get 1.98 mA.

## The circuit of the potentiometer

![Circuit of the potentiometer](docs/spice/pot-circuit.svg)

The knob divides 5 kohm into two resistors. C57 makes the voltage follow with a time constant of `p (1 - p) * 5 kohm * 0.1 uF`, 125 us in the middle. C57 is 11,000 times larger than all capacitances in the ADC, so a sample moves the voltage by less than half a count.

## An LED edge in nanoseconds

`e200-spice` jumps from one settled current to the next. A second netlist shows what happens in between. It adds the ramp of the pad and the capacitance of the LED.

![The red LED turns on](docs/spice/red-on.svg)

![The red LED turns off](docs/spice/red-off.svg)

![The green LED turns on](docs/spice/green-on.svg)

- **On.** The falling pad first charges the capacitance of the LED. Current flows in the wire, but there is no light until the LED has its forward voltage.
- **Off.** The light ends before the pad has reached 3.3 V. Then the LED gives back its charge, and the current in the wire is negative.
- **Green is later than red.** It has more capacitance and needs more voltage.

Time after the pad starts to change, in nanoseconds, until the light has made this part of its change:

| LED | Change | 10 % | 50 % | 90 % | 99 % | Peak in the wire |
|---|---|---|---|---|---|---|
| Red | on | 34 | 39 | 48 | 51 | 4.57 mA |
| Red | off | 3 | 14 | 26 | 32 | -1.45 mA |
| Green | on | 108 | 119 | 130 | 142 | 5.52 mA |
| Green | off | 4 | 12 | 24 | 33 | -5.28 mA |

A green pulse is about 0.1 us shorter than its pad pulse. At the 10 ms period with which Buttons_Pot_CAN dims its LED, that is 0.001 % of the period. So `e200-spice` leaves the edge out.

These times depend on estimates more than the settled currents do:

- **The ramp.** 40 ns from 10 % to 90 % is the maximum for the reset value of the drive setting. There is no minimum, so a real edge can be faster.
- **The capacitance.** The data sheet of the LED has none. 17 pF for red and 110 pF for green come from a similar three-color LED, the [HSMF-C118](https://www.omo-ic.com/pdf/433587/hsmf-c118-broadcom/P1-P3.html).
- **The light.** It is taken as equal to the current through the junction. A real LED follows some nanoseconds later.

## Where it is

| File | Purpose |
|---|---|
| `definitions/spice/devkit-mpc5744p-rev-e1.cir` | The circuit, with the source of every value |
| `definitions/spice/led-edge-mpc5744p-rev-e1.cir` | The LED edge |
| `crates/sim-spice/src/netlist.rs` | Changes values of a netlist and calls `spice-rs` |
| `crates/sim-spice/src/circuit.rs` | What the elements mean on the board |
| `crates/sim-spice/src/plant.rs` | The rounds described above |

It is optional. `crates/sim-spice` is a workspace of its own, and nothing else needs it.

## Try it

```sh
e200-spice FILE.elf --time 1s --turn 200ms=25 --csv waves.csv --netlist board.cir
ngspice -b board.cir
```

In a clone, these run it, test it and make the waveform images again:

```sh
cargo run --release --manifest-path crates/sim-spice/Cargo.toml -- FILE.elf --time 1s
cargo test --manifest-path crates/sim-spice/Cargo.toml
cargo run --manifest-path crates/sim-spice/Cargo.toml --example edge_figures
```

The tests compare both netlists with ngspice when it is installed.
