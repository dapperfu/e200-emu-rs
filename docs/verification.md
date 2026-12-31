# Verification tools

`e200-verify` checks the simulator and writes its evidence to `target/verify/`. Build it in release mode, because the comparisons are slow otherwise.

```text
cargo run --release -p e200-verify -- COMMAND
```

| Command | Purpose | Output |
|---|---|---|
| `record --workspace` | Run the tests and store every outcome | `run.json` |
| `trace` | Link requirements, code, tests and commits | `trace.md`, `trace.json` |
| `manifest` | List what is modeled, partial, missing or open | `capabilities.md`, `capabilities.json` |
| `audit` | Check the dependencies against [dependencies.md](dependencies.md) | |
| `equivalence` | Compare the native and the WebAssembly build | `blink5.txt` |
| `differential` | Compare single instructions with QEMU | `differential.md` |
| `layout` | Compare the types in a snapshot with `reqs/snapshot-layout.txt` | |
| `fuzz` | Run changed inputs against decoder, core and parsers | `fuzz/` |

A command ends with status 1 when it finds a problem. Set `E200_FIRMWARE` to a checkout of the firmware examples if the submodule is not there.

None of these results comes from hardware.

## Test outcomes

`record` runs every test binary and stores Passed, Failed or Not Run for each test. Two options add programs outside `cargo test`:

- `--acceptance` runs every file in `scenarios/` and `tools/firmware/pwm_adc_loop.py` with a release build of `e200-sim`. A missing ELF is Not Run, and a scenario without a decision is Inconclusive. [acceptance.md](acceptance.md) tells how to build the ELFs.
- `--comparisons` runs `equivalence` and `differential`.

Each result is stored with the SHA-256 of its inputs: scenario or script, ELF files and tool. `trace` ignores a result when the scenario or script has changed since.

A test is Not Run in two cases:

- `cargo test` lists it as ignored, as for the firmware tests of `e200-cli`.
- Its output contains "not run", or a line on standard error starts with `NOT RUN`. Tests print this when a firmware file, a `vcan` interface or the QEMU binary is missing. `cargo test` itself counts them as passed.

A new test with an optional input has to do one of the two.

## Requirement links

`trace` reads five sources:

- the identifiers in `reqs/e200-sim-SRS.md`
- comments with `Reference: Req:` in the code
- comments with `Verifies` in the tests
- the `Requirements:` lines of the commits
- the `requirements` lists in the scenario files, for the programs that `record` ran

It fails on an unknown identifier and on one that is defined twice. `reqs/trace-corrections.toml` replaces the `Requirements:` line of a commit that names the wrong ones, because history is not rewritten.

| Status | Meaning |
|---|---|
| Passed | All linked tests passed, a review calls the coverage full, and every other verification method has evidence |
| Failed | A linked test failed |
| Inconclusive | Tests passed, but the coverage is partial or not reviewed, or a program gave no decision |
| Not Run | No linked test ran |
| Not Applicable | A review says so |

So a test alone never makes a requirement Passed. The judgments are in `reqs/verification-status.toml`:

```toml
[requirement.QUAL-012]
coverage = "partial"    # full, partial or not-applicable
reason = "Short runs only."
evidence = { A = ["docs/analysis.md"] }   # for methods other than test
```

Somebody other than the author of the code has to judge `full`. No requirement has this judgment yet, so none is Passed.

## Capability manifest

The states come from `e200-sim capabilities --json`. The manifest adds the open questions of `reqs/open-questions.toml` and the coverage of a Blink5 run. Coverage shows what the firmware used, not that the results are correct.

## Comparison with WebAssembly

`equivalence` builds `tools/wasm-guest` for `wasm32-unknown-unknown` and runs it in the interpreter `wasmi`. Both builds run the same inputs, and their records must be equal byte for byte:

- Random valid programs on every core profile. The record has every step, access and register, and the final memory. `--steps` sets the length.
- Blink5 on the DEVKIT-MPC5744P. The record has the register accesses of the first 20 ms, interrupts, pin edges, coverage and the final snapshot. The default of 65 ms ends after the first LED change. `--micros` sets the length.

This shows that the builds agree, not that either is right. A browser engine was not used.

## Comparison with QEMU

`differential` starts `/opt/e200-toolchain/bin/qemu-system-e200`, or the program in `E200_QEMU`, with the machine `e200-cpu`. It controls it only through the GDB protocol. Nobody may read the source of QEMU for this work.

Each case sets random registers and memory, executes one valid instruction in both and compares registers, memory and interrupts. Four profiles run: e200z0, e200z4251n3, e200z7260n3 and e200z760n3. `--cases` sets the number for each instruction form, `--seed` the random values. Cases whose address is outside the RAM are left out.

`tests/differential/known.toml` explains the differences. A difference that no entry explains fails the check.

| Verdict | Meaning |
|---|---|
| `ours-wrong` | The manual contradicts `e200-core` |
| `qemu-wrong` | The manual contradicts QEMU |
| `qemu-missing` | QEMU lacks the instruction or the feature. This is no evidence for our result |
| `undefined` | The manual leaves the bits undefined |
| `unresolved` | The manuals do not decide the case |

Rules for an entry:

- `passage` says in other words what the cited text states. A rule of a neighboring instruction does not count.
- `items` and `when` cover only what the passage decides. The conditions are in `conditions` in `differential.rs`.
- `"*"` stands for every register and is for cases in which one side does not complete the instruction.

The report gives the number of cases for each verdict, and for each form of an entry how many cases agreed without any entry.

Limits:

- The verdicts were reviewed only in part, and none was checked on hardware.
- This QEMU runs no LSP instruction, so LSP was never compared.
- Agreement is weak evidence where both follow the same reading of a manual.
- Timing, caches, address translation and more than one instruction in a row are not compared.

## Snapshot layout

A snapshot has no field names, so a changed type would read old bytes as wrong values. `reqs/snapshot-layout.txt` holds the snapshot version and a hash of the declaration of each type that serde can both write and read. A test fails when a declaration changes and `VERSION` in `crates/sim-board/src/snapshot.rs` does not.

1. Raise `VERSION`.
2. Run `e200-verify layout --write` and commit the file with the change.

The hash covers fields, variants, their order and types, serde attributes, and the constants and aliases that a type names. Comments, visibility and other values have no effect. Some of the types are in no snapshot. If only those changed, or a type moved to another file, step 2 is enough.

A list whose length the program sets at run time can change without notice, and so can the meaning of a field.

## Random inputs

`fuzz --seconds N` changes valid inputs for N seconds per target and stores every input that panics or takes longer than 5 seconds. `--target NAME --input FILE` runs a stored input again.

Coverage finds more. `fuzz/` builds the same targets with libFuzzer and needs nightly Rust:

```text
E200_FUZZ_TARGET=elf cargo +nightly fuzz run any
```

The variable takes the names that `fuzz` prints.

## Continuous integration

`.github/workflows/ci.yml` runs these checks on pull requests and when started by hand, but not on a push. It leaves out `differential`, which needs the QEMU binary. The firmware submodules are not fetched, so the firmware tests are Not Run there. It does not use `--acceptance` or `--comparisons`.
