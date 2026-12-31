# Adding a core, a board or a device

Definitions are TOML files that are compiled into the program. After each change, build again. [definitions.md](definitions.md) describes the format of device, pad, package and board files, and how each value names its source. If your board uses a chip that exists already, you need only the board section.

The steps for a core and a board were tried on 2026-12-31 with copies of existing files. The steps for a device were not tried. They come from reading the code.

## A core

One file in `definitions/cores` describes one core profile. The build reads every file there, so there is nothing to register.

1. Copy the profile of the nearest core, for example `e200z4251n3.toml`, and give the copy a new `name`.
2. Set the values. `features` takes the names of `Feature` in `crates/e200-isa/src/profile.rs`, in lower case with underscores: `EfpuScalar` is `efpu_scalar`. An unknown feature or key stops the build.
3. Leave out `pvr` if no manual states it. A read of PVR then stops the run instead of giving an invented value.
4. Name the document, revision and section in `reference`, and doubts in `notes`. Add a new document to [references.md](references.md).

```sh
cargo build --release --locked -p e200-cli
target/release/e200-sim capabilities --profile my-core
target/release/e200-sim core crates/e200-debug/tests/data/inline.elf --profile my-core --instructions 1000
```

The first command after the build lists the instruction groups that the profile has. An instruction that no profile has yet also needs an entry in `definitions/isa` and a handler in `crates/e200-isa/src/exec`.

## A board

1. Write `definitions/boards/<name>-rev-<revision>.toml`. Start with a copy of a board with the same package. Take the pins from the schematic of your revision, and list what you leave out in `missing`.
2. Add a function for it in `crates/sim-board/src/definition/builtin.rs`, next to `devkit_mpc5744p`:

   ```rust
   /// MY-BOARD Rev A.
   pub fn my_board_rev_a() -> Result<Board, Vec<DefinitionError>> {
       Board::load(text!("boards/my-board-rev-a.toml"), LQFP144, mpc5744p()?)
   }
   ```

3. Export it in `crates/sim-board/src/definition/mod.rs`.
4. Add it to the list in `boards()` in two files: `crates/sim-board/src/assembly.rs` and `crates/e200-cli/src/select.rs`.

```sh
cargo build --release --locked -p e200-cli
target/release/e200-sim boards
target/release/e200-sim boards MY-BOARD
```

The board appears as `MY-BOARD-rev-A`. A mistake in the file is reported with the file and the field.

You can also test firmware for your own board without a definition. Choose the package with `package: MPC5744P-LQFP144` instead of a board, and describe the parts under `nets` and `components` of the scenario.

## A device

A new device is more than a file, because the models of its blocks need their parameters.

1. Write `definitions/devices/<name>.toml` and `<name>-pads.toml`, and at least one file in `definitions/packages`.
2. Add a function in `crates/sim-mcu/src/definition/builtin.rs` and export it in `mod.rs` beside it.
3. Register the package in `crates/sim-board/src/definition/builtin.rs`, and the device in `Unit::new` in `crates/sim-board/src/assembly.rs` and in `devices()` in `crates/e200-cli/src/select.rs`.
4. Add the name to `known` in `crates/sim-mcu/src/factory.rs`. Until then the simulator refuses the device. Give each block its parameters in the same file, and check `layout.rs` and `wiring.rs` beside it.

**Take care with step 4.** These files ask only whether the device is the MPC5744P. Once `known` accepts a name, every block that you missed gets the parameters of the MPC5748G, without a message. Go through each such place before you trust a result.

Set `model = "unmodeled"` for a block that you have not checked. The factory builds a block by its `model`, so it then has none. Add the device to the test `definitions_and_models_agree` in `factory.rs`.

## Tests

```sh
cargo test --release --locked -p e200-isa -p sim-mcu -p sim-board
```

These check the definition files and the models. Add tests for what is new, with the expected values from a manual. [verification.md](verification.md) describes how a test is linked to a requirement.
