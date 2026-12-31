# Site and README: why a clean-room simulator, how to use it, how fast it is

Prompt: on the README and GitHub Pages do a full writeup of why a cleanroom implementation insntead of continuing with qemu. Point to wasm, web emulation, having a clean rewrite to add the embedded hooks instead of tacking them on later. And then point to the speed improvements. docs/style.css. Multiple pages. How to use it to emulate. How to use the SIL portion to test embedded stuff. Light color, professional theme, pick complementarry colors.

Second prompt: the docs/ folder should all be converted to html. Logically indexed, and then linked in the nav bar on the landing page.

## Design

- Plain HTML in `docs/`, one shared `docs/style.css`, no build step, no script and nothing loaded from another host. Pages serves `docs/` of `main`.
- Light theme only. Blue is the main color and orange, its complement, marks the one thing that matters in a view.
- Pages: `index.html`, `why.html`, `emulate.html`, `sil.html`, `speed.html`. `qemu-benchmark.html` takes the same header and stylesheet.
- Numbers come from `qemu-benchmark.md` and `docs/performance.md`. Where QEMU is faster, the page says so.
- Commands on the pages were run before they were written down.
- The README gets a section with the reasons, the numbers and links to the pages.

## TODO

- [x] Save this plan
- [x] Write `docs/style.css`
- [x] Write `docs/index.html`
- [x] Write `docs/why.html`
- [x] Write `docs/emulate.html`
- [x] Write `docs/sil.html`
- [x] Write `docs/speed.html`
- [x] Put `docs/qemu-benchmark.html` on the shared stylesheet
- [x] Write `docs/documentation.html`, the grouped index, and link it in the header
- [ ] Convert the 20 Markdown pages, each with the files that cite it
- [ ] Let the audit and the scenario test read HTML
- [ ] Add the reasons and the speed to the README
- [ ] Check links and layout, also at the width of a phone

## Questions

Answered with an assumption, until the user says otherwise:

1. What does "clean room" mean here? The rule of the project: written from the manuals, the source of QEMU is not opened, and QEMU runs only as a black box for comparison. It is not a legal statement.
2. Is QEMU presented as bad? No. It executes busy code 28 times faster, and the pages say so.
3. Which speed numbers? Only those already measured and recorded. No new benchmark.
4. Does the site have a dark mode? No. The prompt asks for light colors.
5. Which complementary colors? Blue and orange.
6. Is a logo used? No. Ten candidates lie in `docs/logos`, and none has been chosen.
7. Is the browser laboratory hosted on Pages? Not in this change. The pages link to the board that already runs in the browser, and say how to build the laboratory.
8. A generator for the site? No. Six pages do not need one.
9. Are the Markdown documents converted? Yes, answered by the second prompt. The HTML replaces them, so there is one source. `proposal.md` stays, because `build.py` makes a page from it.
   Links from the README go to the site, because GitHub shows HTML files as source.
10. Who adds the links to releases? The release plan does. There is no release yet.
11. Does the old proposal stay online? Yes, unchanged. It is linked as the original design.
12. When does the site change? When this branch is merged into `main`.
