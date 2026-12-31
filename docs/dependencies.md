# Reviewed dependencies

Portable crates may use only the crates below. A new entry needs a reason and a check for `unsafe` code (IMPL-003). Safe project code does not prove that a dependency is safe.

| Crate | Used for | Contains `unsafe` |
|---|---|---|
| `serde` | State, protocol and definition encoding | To be recorded |
| `postcard` | Compact snapshot encoding | To be recorded |
| `toml` | Definition files | To be recorded |
| `proptest` | Property tests, development only | To be recorded |
| `addr2line` 0.27 | Source lines and inlined functions by address (`e200-debug`). It saves writing a function and line index over DWARF | No in the parts built here. Only the `loader` feature, which is off, has it |
| `gimli` 0.34 | DWARF parser under `addr2line` | Yes. `read/util.rs` has a fixed-capacity array type used for abbreviations and evaluation stacks. The `endian-reader` feature, which has more, is off |
| `sha2` 0.10 | Firmware identity (`e200-debug`) | Yes. It casts a slice of blocks to arrays. `force-soft` leaves out the processor-specific code. Its helpers `block-buffer`, `generic-array` and `cpufeatures` also contain `unsafe` |

`e200-debug` reads ELF files with its own parser of a few hundred lines without `unsafe`. The `object` crate was not taken, because only one class, byte order and machine are needed.
