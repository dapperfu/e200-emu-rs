# Packages and releases

`.github/workflows/release.yml` builds one deb and one Windows installer, installs both on clean systems and runs `scenarios/blink5.yaml` with them.

To make a release, set the version in `Cargo.toml`, merge to `main` and push the matching tag:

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
| `release-notes.md` | Text above the list of changes |

## Names

```
e200-emu[-<latest tag>]~<YYYYMMDDHHMMSS>.<commit>[.+dirty].deb
e200-emu-v0.1.0~20261208040000.fa4c65502927.deb
```

The Windows installer has the same name with `.exe`. The time is that of the commit, in UTC. The latest tag is the nearest one in the history of the commit, and it is left out while there is none. `.+dirty` marks a build from changed files. The installed command and the Debian package are called `e200-sim`.

GitHub does not store `~` in the name of a release file. There it is a dot, and the label shows the real name.
