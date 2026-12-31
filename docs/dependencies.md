# Reviewed dependencies

Portable crates may use only the crates below. A new entry needs a reason and a check for `unsafe` code (IMPL-003). Safe project code does not prove that a dependency is safe.

| Crate | Used for | Contains `unsafe` |
|---|---|---|
| `serde` | State, protocol and definition encoding | To be recorded |
| `postcard` | Compact snapshot encoding | To be recorded |
| `toml` | Definition files | To be recorded |
| `proptest` | Property tests, development only | To be recorded |
