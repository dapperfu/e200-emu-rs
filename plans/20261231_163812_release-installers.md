# Installers for Windows and Ubuntu, published as GitHub releases

Prompt: Add github actions to create both a Windows 10/11 install and an Ubuntu 24.04/26.04 (Different deb if they need to be because of dependency reasonsn). Retain the last 2 releases of each kind on GitHub. Link to releases from both the landigpage and the GithubPages.

## What exists

- `ci.yml` checks pull requests. Nothing builds a package, and there is no tag and no release.
- `e200-sim` needs only the C library and libgcc. Definitions are compiled in.
- GitHub Pages serves `docs/` of `main` without Jekyll. There is no `index.html`, so the address of the site gives 404.

## Design

- One workflow, `release.yml`. A tag `v<version>` builds, tests and publishes. A pull request that changes the packaging, or a start by hand on a branch, builds and tests only.
- One deb, built on Ubuntu 24.04. The older C library makes it fit 26.04 too. `dpkg-shlibdeps` writes the dependencies.
- One Inno Setup installer for x86-64 Windows 10 and 11. The C runtime is linked in, so nothing else has to be installed.
- Each package is installed on a clean system and has to pass `scenarios/blink5.yaml` before anything is published: containers of Ubuntu 24.04 and 26.04, and Windows Server 2022 and 2025, which share their base with Windows 10 and 11.
- One release holds both packages, so keeping two releases keeps two of each kind.
- File names follow `.rules/claude/packaging.md`.

## TODO

- [x] Save this plan
- [ ] Name packages after the Git state, with tests
- [ ] Build the deb
- [ ] Build the Windows installer
- [ ] Add the release workflow, which keeps two releases
- [ ] Link the releases from the README
- [ ] Link the releases from GitHub Pages
- [ ] Describe how to make a release

## Questions

Answered by the user:

1. Which systems? Windows 10 and 11, Ubuntu 24.04 and 26.04.
2. One deb or two? Two only when the dependencies need it.
3. How many releases stay? The last two of each kind.

Answered with an assumption, until the user says otherwise:

4. What starts a release? A tag. Pushes do not, because this project pushes after every edit.
5. Are the tags of removed releases deleted too? No. They mark the history and cost nothing.
6. What if only one system builds? Nothing is published, so a release always has both kinds.
7. What is the landing page? The README, which GitHub shows first. The site gets an `index.html` of its own.
8. Which processors? x86-64 only.
9. Is the installer signed? No, there is no certificate. Windows shows a warning, and `SHA256SUMS` allows a check.
10. Does the Windows installer need an administrator? No. It installs for one user, and offers all users as a choice.
11. Does it change `PATH`? Yes, and the uninstaller takes the entry out again.
12. May the tag differ from the version in `Cargo.toml`? No, the workflow stops.
13. Is there an apt repository? No. The deb is downloaded and installed by hand.
