# SPICE simulation of the LEDs and the potentiometer

Prompt: In a branch, set up spice simulation. There is spice-rs a rust based spice emulator in /projects/spice-rs/. Use the electrical characterists of the MPC5744P as well as reasonable estimations as to how the LEDs on the broadboard are wired, as well as the potentiometer.

## What exists

- Nets carry levels and voltages, but no currents. An LED is on or off. The potentiometer sets its voltage at once.
- PAD-032 says that this model must not pass for SPICE. So the circuit stays outside of it, as a plant model on `SimControl` (BOARD-010).
- `spice-rs` d720d9c is on GitHub and can be read without a login. It takes a netlist as text.

## Sources of the values

- Wiring: DEVKIT-MPC5744P schematic SCH-29333 Rev E1, sheet 9. It is in `e200_references`, so the wiring is not an estimate. D7 is a CLV1A-FKB-CK1vw1de1BB7C3C3 with its common anode on 3V3_SR2 and 270 ohm (R68, R69, R70) from each cathode to PC11, PC12 and PC13. RV1 is 5 kohm from VDD_AREF to ground, with 0.1 uF (C57) at the wiper and 0 ohm (R65) to PE12.
- Pads and ADC input: MPC5744P Data Sheet Rev. 6.1, Tables 20, 27 and 39.
- LED: Cree data sheet CLD-CT874.012, pages 2 and 5.

Estimates, marked as such in the netlist: the resistance of a pad driver, from the slowest edge into 200 pF; the resistance of a pull, from the middle of its current range; the diode parameters, fitted to the printed curve, which ends at 9 mA.

## Design

- `definitions/spice/devkit-mpc5744p-rev-e1.cir` is a complete netlist, which ngspice runs too. Element names bind it to the board: `VPC11` and `RPC11` are the driver of pad PC11.
- The crate `sim-spice` sets values in the netlist, solves it with `spice-rs`, and couples it to a running `SimControl`: pad drives go in, LED currents come out, and the wiper voltage goes back to `RV1`.
- The program `e200-spice` runs firmware with the circuit. It is separate from `e200-sim`, because the sparse solver has LGPL parts and `e200-sim` is shipped as a package.

## TODO

- [x] Save this plan
- [x] Require the circuit model and the sources of its values
- [x] Write the netlist
- [x] Add the crate that solves the netlist
- [x] Couple the circuit to a running simulation
- [x] Add the program `e200-spice`
- [x] Test the circuit against hand calculation, ngspice and real firmware
- [x] Review the new dependencies
- [ ] Describe it in the documentation

## Questions

Answered by the user:

1. Which solver? `spice-rs`.
2. Which parts? The LEDs and the potentiometer.

Answered with an assumption, until the user says otherwise:

3. Path or Git dependency? Git, at the commit that `/projects/spice-rs` has now. A path would break CI and every other checkout.
4. Does the circuit replace the digital nets? No. Runs without it stay as they are.
5. Does the firmware feel the circuit? Yes, through the voltage at PE12. The LED pads stay digital, because the largest LED current moves a pad by less than its thresholds.
6. Typical or worst case values? Typical where the data sheet has them, otherwise the estimate named above.
7. Which temperature? 27 C, the default of SPICE. The LED does not heat up in the model.
8. What happens when the knob turns? It jumps, and C57 makes the voltage follow. A jump is the hardest case.
9. What does an undriven LED pad do? It leaks up to 2.5 uA by the data sheet. The model uses 1 Gohm, so the LED is dark.
10. What does a contended or unknown pad give? No current is reported, instead of a guess.
11. Is J19 followed? Yes. In position 2-3 the reference and the top of RV1 are at 5 V.
12. Is the MPC5748G board covered? No. It needs its own netlist.
13. Is a browser version wanted? Not now.
14. Do the packages include `e200-spice`? No, until somebody decides about the LGPL parts.
