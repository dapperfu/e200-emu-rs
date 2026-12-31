# Versions and migration

Each format has its own version number. A reader accepts exactly the version it knows and refuses every other one with a message. No format is converted automatically, and there is no conversion tool.

| Format | Version now | Where it stands | Defined in |
|---|---|---|---|
| Scenario | 1 | `schema: 1` in the YAML or JSON file | [scenarios.md](scenarios.md), [scenario.schema.json](../crates/sim-scenario/schema/scenario.schema.json) |
| Device, package and board definitions | 1 | `schema = 1` in each TOML file | [definitions.md](definitions.md) |
| SIL protocol | 1 | `v` in each message, `versions` in `HELLO` | [protocol.md](protocol.md), [protocol.schema.json](protocol.schema.json) |
| Snapshot | `VERSION` in the source | Bytes 4 to 7 of the file, after `E2SN` | `crates/sim-board/src/snapshot.rs` |
| JSON reports of the command line | 1 | `format` and `schema` in the report | [cli.md](cli.md) |

The program version is separate. `e200-sim --version` prints it, and each report holds it. Core profiles in `definitions/cores` and instruction tables in `definitions/isa` have no version number. They are compiled in and must match the source tree they belong to.

Version 0.1.0 is the first version of all formats except the snapshot. So there is no migration yet for the others, and this page says what to do when one comes.

## Before an update

1. Note `e200-sim --version` and keep the old program until the new one passes.
2. Keep scenarios, definitions and firmware. Do not rely on stored snapshots.
3. After the update, run `e200-sim test FILE --check` on each scenario. It reads the file and runs nothing.
4. Run the scenarios and compare the reports. A changed result with an unchanged format is a change of the model, not of the format.

## Scenario

A file of another version is refused with exit status 2:

```text
e200-sim: mine/v2.yaml: line 1 column 9: schema: version 2 is not supported, this simulator reads version 1
```

Unknown fields are refused too, so a file for a newer simulator does not run with half of its content ignored. To migrate, change the fields that the new [scenarios.md](scenarios.md) describes differently, then the number, and run `--check`. Do not change the number alone.

The hash of the scenario file is part of the evidence. A migrated file has a new hash, so its earlier results do not count for it.

## Configuration

The settings of a run come from the scenario, from the command line or from the protocol. They have no version of their own. The definitions of devices, packages and boards are compiled into the program. A program therefore never meets a definition file of another version, unless the source tree was changed. Then the build or the first use reports the file and the field.

To migrate a definition of your own, compare it with a definition in the new source tree and run `cargo test -p sim-mcu -p sim-board`.

## SIL protocol

The client lists the versions it speaks in `HELLO`. When the server speaks none of them, it answers with an error:

```text
unsupported_version: this server speaks version 1
```

A client that has to work with several servers lists all versions it knows and uses the one in the reply. The Python client in `clients/python` belongs to the source tree. Update it together with the program.

[protocol-migration.md](protocol-migration.md) describes the move from the older "SIL JSON Lines version 2" of `qemu-eabivle-sil`. That is another protocol, not an earlier version of this one.

## Snapshot

A snapshot holds the internal state of the models. Its layout changes with them, so expect a new version often. A snapshot of another version is refused:

```text
snapshot_rejected: snapshot rejected: another version of the simulator wrote it
```

It is also refused when it belongs to a different configuration or when the checksum is wrong. There is no migration: run the scenario again from the start and store a new snapshot. Keep the scenario and the ELF file, because they can make the snapshot again. Do not keep a snapshot as the only record of a result.

## Reports

A program that reads the JSON output should check `format` and `schema` first and stop at a version it does not know.

## Changing a format

For those who change the simulator:

- **Snapshot.** Raise `VERSION` in `snapshot.rs` with every change of a stored type. The body has no field names, so an old file could otherwise be read as wrong values.
- **Scenario, protocol, definitions.** Raise the number when an existing file or client would be refused or would mean something else. The constants are `SCHEMA_VERSION` in `crates/sim-scenario/src/format.rs`, `VERSION` in `crates/sim-protocol` and `SCHEMA` in `crates/sim-mcu/src/definition/schema.rs`.
- Update the table above and add a section with the old and the new form.
- The protocol schema file is generated. Run `E200_WRITE_SCHEMA=1 cargo test -p sim-protocol` to write it again.
