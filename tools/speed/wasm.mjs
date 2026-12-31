// Measures the WebAssembly engine on scenario files, in Node.js.
//
// Purpose: Give the speed of the browser engine for the same scenarios as the native program.
// Reference: Req: RES-003, RES-004, plans/20261231_111250_simulation-speed.md
//
// usage: node tools/speed/wasm.mjs PKG SCENARIO...
// PKG is web/pkg or another output folder of wasm-pack. A scenario has one firmware file. The
// first run of each scenario warms up the compiler and does not count.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";

const [pkg, ...scenarios] = process.argv.slice(2);
const { initSync, Lab } = await import(pathToFileURL(resolve(pkg, "sim_wasm.js")));
const wasm = initSync({ module: readFileSync(resolve(pkg, "sim_wasm_bg.wasm")) });
// A scenario builds its own simulation. The program only has to be loaded into one.
const setup = { board: null, package: null, fidelity: "Functional", strict: true };
for (const file of scenarios) {
  const text = readFileSync(file, "utf8");
  const path = /^\s+path: *(\S+)/m.exec(text)[1];
  setup.board = /^\s+board: *(\S+)/m.exec(text)[1];
  const lab = Lab.create(JSON.stringify(setup));
  lab.loadElf(readFileSync(path), false);
  const times = [];
  let verdicts;
  for (let n = 0; n < 3; n++) {
    const start = performance.now();
    verdicts = JSON.parse(lab.runScenario(text)).map((o) => o.verdict);
    times.push(performance.now() - start);
  }
  const seconds = (Math.min(...times.slice(1)) / 1000).toFixed(2);
  const memory = wasm.memory.buffer.byteLength >> 20;
  console.log(`${file}: ${verdicts[0]}, ${seconds} s, ${memory} MiB`);
}
