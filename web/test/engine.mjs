// The WebAssembly build itself, on the scripted demo. Needs web/pkg.
import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import test from "node:test";

const pkg = new URL("../pkg/", import.meta.url);
const built = existsSync(new URL("sim_wasm_bg.wasm", pkg));
if (!built) console.log("NOT RUN: web/pkg is missing. Build it as docs/browser-lab.html describes.");

test("the demo in WebAssembly", { skip: !built }, async () => {
  const { initSync, Lab, catalog, takePanic } = await import(new URL("sim_wasm.js", pkg));
  initSync({ module: readFileSync(new URL("sim_wasm_bg.wasm", pkg)) });
  assert.equal(JSON.parse(catalog()).boards.length, 3);
  const lab = Lab.demo(false);
  assert.deepEqual([...lab.capture(["dut.PA3", "dut.PE0"])], [0, 1]);
  assert.equal(lab.runSlice("2000000000", "9007199254740993"), true);
  assert.equal(JSON.parse(lab.status()).time, "2000000000");

  const e = lab.edges("0", 100);
  assert.ok(e.times instanceof BigUint64Array && e.microvolts instanceof BigInt64Array);
  const own = [...e.channels].flatMap((c, i) => (c === 0 ? [[e.times[i], e.states[i]]] : []));
  assert.deepEqual(own, [[0n, 1], [1_000_000_000n, 2], [2_000_000_000n, 3]]);

  const saved = lab.snapshot();
  assert.ok(saved instanceof Uint8Array);
  lab.runSlice("3000000000", "3000000000");
  lab.restore(saved);
  assert.equal(JSON.parse(lab.status()).time, "2000000000");

  assert.throws(() => lab.runSlice("18446744073709551616", "1"), (e) => JSON.parse(e).kind === "invalid");
  assert.throws(() => lab.runSlice("1", "1"), (e) => JSON.parse(e).message.includes("past"));
  assert.throws(() => lab.writeMemory(0, 0x40000000, new Uint8Array([1]), false), (e) => JSON.parse(e).kind === "invalid");
  assert.equal(JSON.parse(lab.disassembly(0, 0xfffffffc, 9)).rows[0].address, 0xfffffffc);
  assert.equal(takePanic(), undefined);
});
