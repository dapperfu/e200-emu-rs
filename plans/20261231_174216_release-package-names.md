# New names for the release packages

Prompt: Add github actions to create both a Windows 10/11 install and an Ubuntu 26.04. Following naming <e200-emu>-<latest tag>~<date><time>.<gitid>[.+dirty]). Retain the last 2 releases of each kind on GitHub. Link to releases from both the landing and the GithubPages.

## What exists

`plans/20261231_163812_release-installers.md` already added the workflow, the deb, the Windows installer, the limit of two releases and both links. Only the names differ from this prompt.

## Design

`e200-emu[-<latest tag>]~<YYYYMMDDHHMMSS>.<12 digits of the commit>[.+dirty]`, then `.deb` or `.exe`.

The prompt overrides `.rules/claude/packaging.md` in this project: the tag may be on an ancestor, the time is included, `git` is left out and the mark of a changed tree is `.+dirty`. The rest of that rule stays.

## TODO

- [x] Save this plan
- [x] Print the new names, with tests, and use them for the deb
- [ ] Use the new names for the Windows installer
- [ ] Give the workflow the history that the latest tag needs
- [ ] Describe the names

## Questions

Answered by the user:

1. What is the stem? `e200-emu`.
2. Which tag? The latest one, not only a tag on the same commit.
3. How many releases stay? The last two of each kind.

Answered with an assumption, until the user says otherwise:

4. Which tag is the latest? The nearest one in the history of the commit, so a tag on another branch does not count.
5. What if there is no tag yet? The tag is left out. A release always has one.
6. Which date and time? Those of the commit in UTC, so both packages of a release agree and a rebuild has the same name.
7. Is the mark `.dirty` or `.+dirty`? `.+dirty`, as written.
8. Does the installer keep `-setup` in its name? No, the pattern has no such part. `.exe` tells the kinds apart.
9. Are the command and the Debian package renamed too? No. They stay `e200-sim`, which the documentation and the requirements use.
10. Does Ubuntu 24.04 stay? Yes. The same deb fits 24.04 and 26.04, and both are tested.
11. What if several tags are on the commit? The build stops until `RELEASE_TAG` selects one, as before.
12. What if the clone has no history? The build stops, because the latest tag cannot be known.
