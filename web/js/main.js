// Connects the page to the engine: set-up, execution controls, status and errors.
// Reference: Req: WEB-003, WEB-004, WEB-005, USER-003, USER-004, SEC-007, plans/20261230_215228_e200-sim-parallel-build.md
// Reference: Req: WEB-016, WEB-017, plans/20261231_184647_select-folder-and-files.md

import { analyzer } from "./analyzer.js";
import { board } from "./board.js";
import { Engine } from "./client.js";
import { cpu } from "./cpu.js";
import { $, el, onSubmit } from "./dom.js";
import { Files, isElf } from "./files.js";
import { MAX_TIME, formatTime, hex, parseTime, resetText } from "./format.js";
import { can, exports, memory, scenario, scope, wiring } from "./panels.js";

const REFRESH_MS = 150;
const HINTS = {
  unsupported: "The model does not cover this, so the simulation stopped instead of guessing. Results up to this time stay valid. Reset or create a new simulation to continue.",
  internal: "This is a fault in the simulator, not in the firmware. Create a new simulation to continue.",
  strict: "Strict mode refuses this. Create a simulation without strict mode to use it.",
  limit: "A configured limit ended the run.",
};
const TITLES = { unsupported: "Not supported", internal: "Simulator fault", strict: "Refused in strict mode", limit: "Resource limit reached", state: "Not possible now" };

const engine = new Engine();
let program = null, shownStop = null, refreshing = false, again = false;

const ctx = {
  engine,
  status: null,
  running: false,
  files: new Files(),
  addFiles(list) {
    ctx.files.add(list);
    showFiles();
    return refresh();
  },
  /** Calls the engine. An error goes to the error panel, and the result is then null. */
  async call(method, ...args) {
    try {
      return (await engine.call(method, ...args)) ?? undefined;
    } catch (e) {
      fail(e);
      return null;
    }
  },
  async guard(action) {
    try {
      return await action();
    } catch (e) {
      fail(e);
      return null;
    }
  },
  endpoint: (text) => (/^(dut\.|net:)/.test(text.trim()) ? text.trim() : `dut.${text.trim()}`),
  record: (name) => waves.add([name]),
  core: () => core.core,
  refresh,
  fail,
  /** Asks before a debugger write. Returns the text, or null when it was refused. */
  confirmWrite(text, value) {
    if (ctx.status?.strict) {
      fail({ kind: "strict", message: "A debugger write would change guest state." });
      return Promise.resolve(null);
    }
    const dialog = $("confirm");
    $("confirm-text").textContent = text;
    $("confirm-input-label").hidden = value === undefined;
    $("confirm-input").value = value ?? "";
    dialog.showModal();
    (value === undefined ? $("confirm-no") : $("confirm-input")).focus();
    return new Promise((resolve) => {
      dialog.firstElementChild.onsubmit = (e) => resolve(e.submitter?.value === "yes" ? $("confirm-input").value : null);
      dialog.oncancel = () => resolve(null);
    });
  },
  async restored() {
    await waves.reload(false);
    await refresh();
  },
};

const waves = analyzer(ctx), core = cpu(ctx), pins = board(ctx), wires = wiring(ctx), bus = can(ctx), mem = memory(ctx);
let model = null;
scenario(ctx);
exports(ctx);

/** Shows why an action failed, or why the simulation stopped. */
function fail(e, stopped = false) {
  $("error-title").textContent = stopped && e.kind === "unsupported" ? "Stopped: unsupported behavior" : TITLES[e.kind] ?? "The action failed";
  $("error-text").textContent = e.message;
  $("error-hint").textContent = e.kind === "unsupported" && !stopped ? "" : HINTS[e.kind] ?? "";
  $("error").hidden = false;
}
$("error-close").onclick = () => { $("error").hidden = true; };

function showStatus() {
  const s = ctx.status, set = (id, text) => { if ($(id).textContent !== text) $(id).textContent = text; };
  for (const id of ["run", "step", "reset", "run-for"]) $(id).disabled = !s || (ctx.running && id !== "reset");
  $("pause").disabled = !ctx.running;
  $("demo-banner").hidden = !s?.demo;
  if (!s) {
    set("s-time", "-");
    set("s-state", "No simulation");
    for (const id of ["s-stop", "s-fidelity", "s-strict", "s-evidence", "s-resets", "s-retired"]) set(id, "-");
    return;
  }
  set("s-time", formatTime(BigInt(s.time)));
  $("s-time").title = `${s.time} ps`;
  set("s-state", ctx.running ? "Running" : s.state === "Unconfigured" ? "No program loaded" : s.state);
  set("s-stop", ctx.running || !s.stop ? "-" : s.stop.message);
  set("s-fidelity", s.demo ? "None: scripted" : s.fidelity);
  set("s-strict", s.strict ? "On" : "Off");
  set("s-evidence", s.demo ? "Not qualifying: scripted demo" : s.flaws.length ? `Not qualifying: ${s.flaws.join(", ")}` : s.qualifying ? "Qualifying" : "Not qualifying");
  const cells = s.memoryCellFaults;
  if (cells.length) $("s-evidence").textContent += `, with ${cells.length} injected memory fault${cells.length > 1 ? "s" : ""}`;
  $("cell-faults").replaceChildren(...cells.map((f) => el("li", { textContent: `Injected at ${formatTime(BigInt(f.time))}: ${f.wrongBits} wrong bit${f.wrongBits > 1 ? "s" : ""} at ${hex(f.address)}. A write repairs it.` })));
  set("s-resets", resetText(s.resets));
  set("s-retired", s.cores.map((c) => c.retired ?? "-").join(" / "));
  set("s-program", s.demo ? "None: scripted" : program ?? "None");
  $("s-program").title = s.sha256 ? `SHA-256 ${s.sha256}` : "";
  // A stop is reported once, and again only after another run.
  const bad = !ctx.running && s.stop && ["unsupported", "internal", "limit"].includes(s.stop.kind) ? `${s.time} ${s.stop.message}` : null;
  if (bad && bad !== shownStop) fail({ kind: s.stop.kind, message: `At ${formatTime(BigInt(s.time))}: ${s.stop.message}` }, true);
  shownStop = bad;
}

/** Shows the selected folder and files. */
function showFiles() {
  const { folder, inFolder, single } = ctx.files;
  $("s-folder").textContent = folder ? `${folder}, ${inFolder.size} files` : "None";
  // No view reads these two kinds yet, and the page must not suggest that one does.
  $("s-files").textContent = [...single.keys()].map((n) => (/\.(a2l|dbc)$/i.test(n) ? `${n} (not used yet)` : n)).join(", ") || "None";
}

/** Updates the visible views. Requests during an update lead to one more. */
async function refresh() {
  if (refreshing) {
    again = true;
    return;
  }
  refreshing = true;
  try {
    do {
      again = false;
      if (!ctx.status) break;
      for (const view of [waves, core, pins, bus, mem]) await view.refresh();
    } while (again && !ctx.running);
  } finally {
    refreshing = false;
  }
}
let last = 0;
engine.addEventListener("status", ({ detail }) => {
  ctx.status = detail.status;
  ctx.running = detail.running;
  showStatus();
  if (!ctx.running || performance.now() - last > REFRESH_MS) {
    last = performance.now();
    refresh();
  }
});
engine.addEventListener("error", ({ detail }) => fail(detail));

async function begin(method, argument) {
  $("error").hidden = true;
  if (await ctx.call(method, argument) === null) return false;
  program = null;
  const [description, view] = [await ctx.call("describe"), await ctx.call("board")];
  if (!description || !view) return false;
  core.reload();
  pins.build(view);
  wires.reload(description);
  bus.reload(description);
  model.reload(description, view);
  await waves.reload(true);
  await refresh();
  return true;
}
const create = () => {
  const option = $("target").selectedOptions[0];
  return begin("create", { board: null, package: null, [option.dataset.kind]: option.value, fidelity: $("fidelity").value, strict: $("strict").checked, watchdog: $("watchdog").checked });
};
onSubmit("setup", create);
$("demo").onclick = async () => {
  if (!await begin("demo", $("strict").checked)) return;
  await waves.add(["PA11", "PA10", "PA3", "J1-2", "PE0", "LED_RED"].map(ctx.endpoint));
};

/** Reads the file in this browser and hands it to the worker. */
async function loadElf(file) {
  if ((!ctx.status || ctx.status.demo) && !await create()) return;
  const data = new Uint8Array(await file.arrayBuffer());
  if (await ctx.call("loadElf", data, $("boot").value === "entry") === null) return;
  program = file.name;
  ctx.status = await ctx.call("status");
  showStatus();
  await refresh();
}
/** Loads the ELF file of a selection as the program and keeps the other files. */
const select = (list) => ctx.guard(async () => {
  const programs = [], others = [];
  for (const file of list) (await isElf(file) ? programs : others).push(file);
  if (programs.length > 1) throw new Error(`Only one program can be loaded. The selection has ${programs.map((f) => f.name).join(", ")}.`);
  if (others.length) await ctx.addFiles(others);
  if (programs.length) await loadElf(programs[0]);
});
$("files").onchange = (e) => {
  // Clearing the input empties its list, and lets the same file be selected again.
  const list = [...e.target.files];
  e.target.value = "";
  select(list);
};
$("folder").onchange = (e) => {
  const list = [...e.target.files];
  e.target.value = "";
  if (!list.length) return;
  ctx.files.setFolder(list);
  showFiles();
  refresh();
};
const files = (e) => e.dataTransfer?.types.includes("Files");
addEventListener("dragover", (e) => { if (files(e)) { e.preventDefault(); $("drop").hidden = false; } });
addEventListener("dragleave", (e) => { if (!e.relatedTarget) $("drop").hidden = true; });
addEventListener("drop", (e) => {
  if (!files(e)) return;
  e.preventDefault();
  $("drop").hidden = true;
  select([...e.dataTransfer.files]);
});

const pace = () => Number($("pace").value);
$("run").onclick = () => ctx.call("run", null, pace());
$("pause").onclick = () => ctx.call("pause");
$("step").onclick = () => ctx.call("step", core.core);
$("reset").onclick = () => ctx.call("reset");
$("run-for").onclick = () => ctx.guard(() => {
  const until = BigInt(ctx.status.time) + parseTime($("duration").value);
  return ctx.call("run", String(until > MAX_TIME ? MAX_TIME : until), pace());
});

const tabs = [...document.querySelectorAll("[role=tab]")];
function open(tab) {
  for (const t of tabs) {
    t.setAttribute("aria-selected", t === tab);
    t.tabIndex = t === tab ? 0 : -1;
    $(t.getAttribute("aria-controls")).hidden = t !== tab;
  }
  tab.focus();
  refresh();
}
tabs.forEach((tab, i) => {
  tab.onclick = () => open(tab);
  tab.onkeydown = (e) => {
    const to = { ArrowRight: i + 1, ArrowLeft: i - 1 + tabs.length, Home: 0, End: tabs.length - 1 }[e.key];
    if (to !== undefined) open(tabs[to % tabs.length]);
  };
});

showStatus();
const catalog = await ctx.call("catalog");
model = scope(catalog?.gaps ?? []);
if (catalog) {
  const group = (label, kind, names) => el("optgroup", { label }, ...names.map((n) => el("option", { value: n, textContent: n.replace("-rev-", " Rev "), "data-kind": kind })));
  $("target").replaceChildren(group("Boards", "board", catalog.boards), group("Device packages", "package", catalog.packages));
}
