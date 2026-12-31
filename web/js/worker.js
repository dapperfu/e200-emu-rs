// Runs the simulation away from the page. Messages in: {id, method, args}. Messages out:
// {id, result} or {id, error}, and {event: "status", status, running} while it runs.
//
// Purpose: Keep the page responsive during a run.
// Reference: Req: WEB-015, WEB-002, API-005, plans/20261230_215228_e200-sim-parallel-build.md

import init, { Lab, catalog, takePanic } from "../pkg/sim_wasm.js";
import { MAX_TIME } from "./format.js";

const PARSED = new Set(["status", "board", "describe", "registers", "disassembly", "source", "memory", "observe", "canFrames", "checkScenario", "runScenario"]);
/** Calls that end a run first. */
const STOPS = new Set(["create", "demo", "loadElf", "step", "reset", "restore", "runScenario", "run", "pause"]);
/** Wall time of one part of a run, in milliseconds. */
const SLICE_MS = 8;
const STATUS_MS = 60;

const ready = init();
let lab = null;
let run = null;

const status = () => (lab ? JSON.parse(lab.status()) : null);
const report = () => postMessage({ event: "status", status: status(), running: run !== null });

/** Turns anything thrown into {kind, message}. A trap leaves the engine unusable. */
function failure(e) {
  if (e instanceof WebAssembly.RuntimeError) {
    lab = null;
    run = null;
    return { kind: "internal", fatal: true, message: takePanic() ?? String(e) };
  }
  try {
    return typeof e === "string" ? JSON.parse(e) : { kind: "invalid", message: e.message };
  } catch {
    return { kind: "invalid", message: String(e) };
  }
}

function pause() {
  if (!run) return;
  run = null;
  lab.pause();
}

/** Lets waiting messages in without the delay of a timer. */
const yieldTo = (() => {
  const { port1, port2 } = new MessageChannel();
  let wake;
  port1.onmessage = () => wake();
  return () => new Promise((r) => { wake = r; port2.postMessage(0); });
})();
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

/** `pace` is simulated time per wall time, and 0 means no limit. */
async function execute(until, pace) {
  const mine = (run = {});
  const began = performance.now();
  const from = BigInt(JSON.parse(lab.status()).time);
  let slice = 10_000_000, shown = 0;
  report();
  while (run === mine) {
    const start = performance.now();
    let part = BigInt(Math.round(slice));
    if (pace) {
      const due = from + BigInt(Math.round((start - began + SLICE_MS) * pace * 1e9));
      const now = BigInt(JSON.parse(lab.status()).time);
      if (due <= now) {
        await sleep(SLICE_MS);
        continue;
      }
      if (due - now < part) part = due - now;
    }
    let done;
    try {
      done = lab.runSlice(until, String(part));
    } catch (e) {
      run = null;
      const error = failure(e);
      postMessage({ event: "error", error });
      report();
      return;
    }
    const took = performance.now() - start;
    slice = Math.min(Math.max(slice * Math.min(Math.max(SLICE_MS / Math.max(took, 0.1), 0.25), 2), 1000), 1e12);
    if (done) {
      run = null;
      report();
      return;
    }
    if (start - shown > STATUS_MS) {
      shown = start;
      report();
    }
    await (pace ? sleep(1) : yieldTo());
  }
}

function edges(cursor, max) {
  const e = lab.edges(cursor, max);
  const out = { times: e.times, channels: e.channels, states: e.states, microvolts: e.microvolts, next: e.next, lost: e.lost };
  e.free();
  return out;
}

function call(method, args) {
  if (method === "catalog") return JSON.parse(catalog());
  if (STOPS.has(method)) pause();
  if (method === "create" || method === "demo") {
    const next = method === "demo" ? Lab.demo(args[0]) : Lab.create(JSON.stringify(args[0]));
    lab?.free();
    lab = next;
    return null;
  }
  if (method === "pause" && !lab) return null;
  if (!lab) throw new Error("There is no simulation. Create one or start the scripted demo.");
  if (method === "run") {
    execute(args[0] ?? String(MAX_TIME), args[1]);
    return null;
  }
  if (method === "pause") return null;
  if (method === "edges") return edges(...args);
  const result = lab[method](...args);
  return PARSED.has(method) ? JSON.parse(result) : result;
}

onmessage = async ({ data: { id, method, args } }) => {
  try {
    await ready;
    const result = call(method, args);
    if (STOPS.has(method) || method === "faultMemoryCell") report();
    postMessage({ id, result });
  } catch (e) {
    postMessage({ id, error: failure(e) });
    report();
  }
};
