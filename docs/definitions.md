# Device, package and board definitions

The files in `definitions/` describe silicon, packages and boards as TOML. The crates embed them, so nothing is read from disk at run time.

| Folder | Content | Reader |
|---|---|---|
| `definitions/devices/<name>.toml` | cores, boot header, memory, clocks, resets, peripherals, routes | `sim_mcu::definition` |
| `definitions/devices/<name>-pads.toml` | pads and input multiplexers | `sim_mcu::definition` |
| `definitions/packages/` | package pin to signal | `sim_board::definition` |
| `definitions/boards/` | connectors, jumpers and components | `sim_board::definition` |

## Rules for all files

- `schema = 1` is the format version. Any other version is refused, and so is any unknown field.
- `source` cites the document and table for each section. An entry may carry its own `source`.
- `missing` lists what the references do not give. Nothing is guessed. Add a line there if you leave something out.
- Bit numbers follow the manuals: bit 0 is the most significant bit.
- An error names the file, the entry and the problem. The loader reports all problems at once.

## Device file

| Table | Meaning |
|---|---|
| `core` | `profile` names a file in `definitions/cores`. `reset` is `boot-code`, `held` or `lockstep`. |
| `boot` | Search order of the boot header. A header is valid when `word & mask == value`. `vector` gives the offset of each start address. |
| `memory`, `flash_block` | Regions and erase blocks. `wait_states` names the register that sets the timing. |
| `reset_domain` | The reset causes that clear the blocks in the domain. |
| `clock.source`, `.pll`, `.selector`, `.divider` | Nodes of the clock tree. A selector without `control` follows the mode in MC_ME. A divider divides by its field plus one, or by `fixed`. A source with `crystal_hz`, its lowest and highest frequency, takes a crystal from the board or the configuration. |
| `environment` | A voltage around the device that a model uses and a configuration may set, with `range_uv` and its citation. A value without documented limits is left out. |
| `peripheral` | One instance. See below. |
| `route` | A connection inside the device, for example a PWM trigger to a CTU input or a fault to `FCCU` `NCFn`. |
| `fault` | What each FCCU input `NCFn` stands for. An input that a `route` uses must be here. |
| `dedicated` | Signals with a pin and no MSCR. `drivable = false` refuses an external driver. |

A peripheral has `base` (register offsets count from here), `window` (first decoded offset, for blocks that share a slot) and `size` (bytes from `base + window`). `pctl` is the MC_ME peripheral control number. `irq` maps a line to an INTC vector. `dma` maps a request to a DMAMUX slot. `clock` maps a clock input to a clock node. Every modeled block needs all clock inputs that its model uses. An input that the device does not have, or that no node supplies, is named in `no_clock` with the reason and the source, and so is a block whose model counts no clock and for which no manual names one. Anything else is a definition error. `param` holds instance facts such as `channels`. A block without a model has `model = "unmodeled"`, so an access to it is reported by name. A test compares this with the models that the simulator builds. A model that only stores register values has the capability `registers only`.

## Pad file

- `out` lists MSCR output selections by `sss`. SSS 0 is GPIO and is not listed.
- `input = true` marks an output selection that the manual uses for an input.
- `analog` gives the converter and channel. `last_channel` appears where an external multiplexer adds channels.
- `direct` lists inputs that need no IMCR.
- `reset` holds the MSCR fields after reset. A field that is absent is 0.
- `[[input]]` is one IMCR. Each `select` value has a `pad`, a fixed `level`, or a source block in `from`.

## Package and board files

A pin has one of `pad`, `dedicated`, `supply`, `ground`, `reserved` or `unconnected`. Every pad of the device is either on one pin or in `unbonded`.

On a board, `open` lists connector pins that a jumper disconnects as delivered. The name still resolves, and `Board::open_jumper` reports the jumper.

| Name | Example |
|---|---|
| Pad | `PA0`, `PA[0]`, `A[0]` |
| Package pin | `MCU-73` |
| Connector pin | `J3-17` |
| Component | `LED_RED`, `SW1`, `RV1` |
| Dedicated signal | `RESET_B` |

`A0` is not a pad name, because `J1` would then mean both a connector and a pad.

## Known gaps

- The MPC5744P data sheet is not in the references. Pad cell types, supply rails and electrical limits are absent.
- The Ethernet PHY address straps on DEVKIT-MPC5748G are not resolved.
- Each file lists its own gaps in `missing`.
