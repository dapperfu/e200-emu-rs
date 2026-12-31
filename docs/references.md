# Reference documents

The code and the definitions cite manuals by document, revision and section. This register lists each cited document. It was collected on 2026-12-31 from the citations in `crates`, `definitions`, `scenarios`, `firmware/acceptance`, `tests`, `tools` and `reqs`. The PDF files are in the submodule `e200_references`, which is not needed to build or run the simulator.

**No document is cited with two different revisions.** Three are cited without any, see [below](#open-points).

"Verified" in this project means tested against these documents. It never means compared with a chip.

## Devices

| Document | Revision cited | Used by |
|---|---|---|
| MPC5744P Reference Manual (MPC5744PRM) | Rev. 6, 06/2016 | `sim-peripherals`, `sim-mcu`, `sim-board`, `sim-pads`, `e200-core`, `e200-memory`, `e200-isa`, device, package and core definitions, scenarios, `firmware/acceptance` |
| MPC5744P Reference Manual Addendum (MPC5744PRMAD) | Rev. 2, 10/2017 | `sim-mcu`, `sim-board`, tests of `e200-core`, MPC5744P device, pad and package definitions, `firmware/acceptance/pwm-adc-loop` |
| MPC5748G Reference Manual (MPC5748GRM) | Rev. 7.1, 01/2019 | `sim-peripherals`, `sim-mcu`, `sim-board`, `e200-core`, device definitions, scenarios |
| IO_Signal_Description_and_Input_Multiplexing_Tables, workbook attached to MPC5748GRM | Rev. 6 | MPC5748G pad and package definitions |
| MPC5748G Data Sheet | Rev. 6, 11/2018 | Pad levels in `sim-board`, tests of `sim-pads`, flash times in `sim-peripherals`. Also used for the MPC5744P, whose data sheet is not in the references |
| MPC5607B Reference Manual | Rev. 7.1 | `sim-pads` |

## Boards

| Document | Revision cited | Used by |
|---|---|---|
| DEVKIT-MPC5744P schematic SCH-29333 | Rev E1 | `definitions/boards/devkit-mpc5744p-rev-e1.toml`, tests of `sim-board` |
| DEVKIT-MPC5748G schematic SCH-29030 | Rev B and Rev D | One board definition for each revision, tests of `sim-board`. These are two boards, not a conflict |

## Architecture and instruction sets

| Document | Revision cited | Used by |
|---|---|---|
| EREF 2.0 | Rev. 0, 09/2011 | `e200-isa`, `e200-core`, `definitions/isa/booke.toml`, `vle32.toml` |
| VLEPEM | Rev. 0, 07/2007 | `e200-isa`, `definitions/isa/vle16.toml`, `vle32.toml`, `booke.toml` |
| SPEPEM | Rev. 0, 01/2008 | `definitions/isa/spe.toml`, `efpu.toml`, `e200-isa` |
| LSPAPURM | Rev. 3, 12/2012 | `definitions/isa/lsp.toml`, `e200-isa` |
| SPE2PIM | Rev. 1.0, 08/2013 | `definitions/isa/spe2.toml` |
| EB689 | Rev. 0, 2/2008 | `definitions/isa/efpu.toml`, `e200-isa`, e200z3 and e200z6 core profiles |
| EB696 | Rev. 0, 07/2008 | `definitions/isa/vle32.toml`, `e200-isa`, e200z0, e200z0h, e200z1 and e200z335 core profiles |
| Power ISA | 2.07 B | `e_sc` in `definitions/isa/vle32.toml`, encoding test of `e200-isa` |

## Cores

| Document | Revision cited | Used by |
|---|---|---|
| AN4802 | Rev. 0, 10/2013 | Most files in `definitions/cores` |
| e200z0CORERM | Rev. 0, 4/2008 | `e200-core`, e200z0 profiles |
| e200z1CORERM | Rev. 0, 09/2008 | `e200-core`, e200z1 profile |
| e200z3CORERM | Rev. 2, 06/2008 | `e200-core`, e200z3 profiles |
| e200z4RM | Rev. 0, 10/2009 | `e200-core`, `e200-isa`, `e200-memory`, instruction tables |
| e200z6RM | Rev. 0, 6/2004 | `e200-core`, e200z6 profiles |
| e200z759n3CRM | Rev. 2, 01/2015 | `e200-core`, e200z759n3 profile |
| e200z760RM | Rev. 2, 06/2012 | `e200-core`, e200z760n3 profile |

## Other devices, for a core profile or a comparison

| Document | Revision cited | Used by |
|---|---|---|
| MPC5553_MPC5554_RM | Rev. 5 | `e200z6.toml`, `e200z6_8k.toml` |
| MPC5565RM | Rev. 1 | `e200z6_vle_8k.toml` |
| MPC5566RM | none | `e200z6_vle.toml` |
| MPC5534RM | none | `e200z3.toml` |
| RM0349 | none | `e200z0h.toml` |
| RM0387 | Rev. 4, 06/2018 | Note in `e200z420n3.toml` |
| S32R274RM | Rev. 5 | `tests/differential/known.toml`, `reqs/open-questions.toml` |

## Standards

| Document | Edition cited | Used by |
|---|---|---|
| Power Architecture 32-bit ABI Supplement, Embedded | 1.0 | `e200-debug` |
| ISO 11898-1 | 2015 in `sim-scenario`, none in `sim-protocol` | CAN frame lengths |
| IEEE 802.3, clause 22 | none | PHY registers of the ENET model |
| RFC 6455 | - | WebSocket test of `sim-native` |

## Open points

- MPC5566RM, MPC5534RM and RM0349 are cited without a revision. The files in `e200_references` are Rev. 2.1, Rev. 2.1 and Rev 6. The citations do not confirm that these were used.
- Some places cite a manual by name only, although another place gives its revision. The table shows the revision given elsewhere.
- Some files carry a later number on the cover than the citation, because the manual was reissued together with an addendum: MPC5744PRM 6.1, MPC5607B 7.2, MPC5553_MPC5554_RM 5.1, MPC5565RM 1.1 and S32R274RM 5.1.
- The cover of SPE2PIM says 1.0-2. The covers of the e200z1 and e200z3 manuals say e200z1RM and e200z3coreRM.
- The MPC5744P data sheet is not in the references. Its pad levels and flash times are assumptions, see [definitions.md](definitions.md#known-gaps).

## Keeping it current

A change that cites a new document or a new revision also changes this table. When a revision changes, check every citation of that document, because section numbers move.
