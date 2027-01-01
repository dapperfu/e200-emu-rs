# Packages and releases

`.github/workflows/release.yml` builds one deb and one Windows installer, installs both on clean systems and runs `scenarios/blink5.yaml` and `e200-spice` with them.

To make a release, set the version in `Cargo.toml`, run `cargo update --workspace` in the root, `fuzz`, `tools/wasm-guest` and `crates/sim-spice`, merge to `main` and push the matching tag:

```sh
git tag v0.1.0
git push origin v0.1.0
```

The workflow stops when the tag and the version differ. After it has published, it removes all releases but the newest two. Their tags stay. To build without publishing, start the workflow by hand on a branch, or open a pull request that changes this folder.

| File | Purpose |
|---|---|
| `build-id.sh` | Tag, date and commit in the package names. `test-build-id.sh` tests it |
| `deb.sh OUT_DIR` | Builds the deb. A deb built on one Ubuntu also fits later ones |
| `windows/e200-sim.iss` | Inno Setup script. The workflow calls it |
| `licenses/` | License texts that a crate needs but does not contain |
| `release-notes.md` | Text above the list of changes |

## Contents

Both packages have `e200-sim`, `e200-spice`, the license, the list of dependencies and two files of notices. `THIRD-PARTY-NOTICES.txt` has the license texts of all crates in the programs. `RUST-LIBRARY-NOTICES.html` comes from the Rust toolchain. `e200-verify notices DIR` writes both, and fails when a crate has no license text.

## Names

```
e200-emu[-<latest tag>]~<YYYYMMDDHHMMSS>.<commit>[.+dirty].deb
e200-emu-v0.1.0~20261208040000.fa4c65502927.deb
```

The Windows installer has the same name with `.exe`. The time is that of the commit, in UTC. The latest tag is the nearest one in the history of the commit, and it is left out while there is none. `.+dirty` marks a build from changed files. The Debian package is called `e200-sim`.

GitHub does not store `~` in the name of a release file. There it is a dot, and the label shows the real name.
