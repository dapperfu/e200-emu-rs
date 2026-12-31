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

GitHub does not store `~` in the name of a release file. There it is a dot, and the label shows the real name.
