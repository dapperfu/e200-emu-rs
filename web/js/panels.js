// The smaller views: wiring, CAN, memory, scenario, export and model scope.
// Reference: Req: WEB-009, WEB-012, WEB-013, WEB-014, plans/20261230_215228_e200-sim-parallel-build.md

import { $, el, onSubmit, options, save } from "./dom.js";
import { bytes, formatTime, hex, parseBytes, parseNumber } from "./format.js";

export function wiring(ctx) {
  const item = (list, text, label, undo) => {
    const row = el("li", {}, text, el("button", { textContent: label, ariaLabel: `${label}: ${text}`, onclick: async () => {
      if (await undo() !== null) row.remove();
      ctx.refresh();
    } }));
    $(list).append(row);
  };
  onSubmit("wire", async () => {
    const net = $("wire-net").value.trim(), ends = [$("wire-a").value, $("wire-b").value].map(ctx.endpoint);
    if (await ctx.call("connect", net, ends) === null) return;
    // The name says which end is taken off the net again.
    item("wires", `${net}: ${ends.join(" to ")}`, `Disconnect ${ends[1]}`, () => ctx.call("disconnect", ends[1]));
    ctx.refresh();
  });
  const cell = () => $("fault-kind").value === "memory-cell";
  $("fault-kind").onchange = () => {
    $("fault-other").hidden = $("fault-kind").value !== "short";
    $("fault-end").hidden = $("fault-a").disabled = cell();
    $("fault-cell").hidden = !cell();
  };
  onSubmit("fault", async () => {
    // The status shows these faults, because nothing here can take one back.
    if (cell()) return ctx.guard(async () => {
      await ctx.call("faultMemoryCell", parseNumber($("fault-address").value), Number($("fault-bits").value));
      ctx.refresh();
    });
    const kind = $("fault-kind").value, a = ctx.endpoint($("fault-a").value);
    const b = kind === "short" ? ctx.endpoint($("fault-b").value) : "";
    if (await ctx.call("fault", kind, a, b, true) === null) return;
    item("faults", `${kind} ${a} ${b}`.trim(), "Remove fault", () => ctx.call("fault", kind, a, b, false));
    ctx.refresh();
  });
  return {
    reload(d) {
      $("wires").replaceChildren();
      $("faults").replaceChildren();
      $("endpoints").replaceChildren(...d.endpoints.map((e) => el("option", { value: e.name.replace(/^dut\./, "") })));
    },
  };
}

const CAN_ROWS = 500;

export function can(ctx) {
  let cursor = "0", frames = [];
  const network = () => $("can-network").value;

  function show() {
    const filter = $("can-filter").value.trim().replace(/^0x/i, "").toUpperCase();
    const list = frames.filter((f) => !filter || f.id.toString(16).toUpperCase() === filter);
    $("can-count").textContent = `${list.length} of ${frames.length} frames${list.length > CAN_ROWS ? `, the last ${CAN_ROWS} shown` : ""}`;
    const box = $("can-rows").closest(".scroll"), bottom = box.scrollTop + box.clientHeight > box.scrollHeight - 30;
    $("can-rows").replaceChildren(...list.slice(-CAN_ROWS).map((f) => el("tr", {}, ...[
      formatTime(BigInt(f.time)), hex(f.id, f.extended ? 8 : 3), [f.extended ? "extended" : "standard", f.fd && "FD", f.brs && "BRS", f.esi && "ESI", f.remote && "remote"].filter(Boolean).join(" "), f.data.length, bytes(f.data), f.source,
    ].map((t) => el("td", { textContent: t })))));
    if (bottom) box.scrollTop = box.scrollHeight;
  }
  async function refresh() {
    if (!network() || $("p-can").hidden) return;
    const seen = frames.length;
    for (;;) {
      const got = await ctx.call("canFrames", network(), cursor);
      if (!got) return;
      cursor = got.next;
      if (got.lost !== "0") ctx.fail({ kind: "lost", message: `${got.lost} CAN frames were lost. The list has a gap.` });
      frames.push(...got.frames);
      if (!got.frames.length) break;
    }
    if (frames.length !== seen) show();
  }
  $("can-network").onchange = () => { cursor = "0"; frames = []; show(); refresh(); };
  $("can-filter").oninput = show;
  $("can-clear").onclick = () => { frames = []; show(); };
  onSubmit("can-send", () => ctx.guard(async () => {
    const flags = ["extended", "remote", "fd", "brs", "esi"].filter((f) => $(`can-${f}`).checked);
    const id = parseNumber($("can-id").value), data = parseBytes($("can-data").value);
    await ctx.call("canSend", network(), id, data, flags);
    await ctx.refresh();
  }));
  return {
    refresh,
    reload(d) {
      options($("can-network"), d.can);
      cursor = "0";
      frames = [];
      show();
    },
  };
}

export function memory(ctx) {
  let address = 0x40000000, length = 256;
  async function refresh() {
    if ($("p-memory").hidden || !ctx.status) return;
    const rows = await ctx.call("memory", ctx.core(), address, length);
    if (!rows) return;
    const text = rows.map((r) => {
      const at = r.address.toString(16).toUpperCase().padStart(8, "0");
      if (r.error) return `${at}  (${r.error})`;
      const ascii = r.bytes.map((b) => (b > 31 && b < 127 ? String.fromCharCode(b) : ".")).join("");
      return `${at}  ${bytes(r.bytes)}  ${ascii}`;
    }).join("\n");
    if ($("mem-rows").textContent !== text) $("mem-rows").textContent = text;
  }
  const move = (by) => {
    address = Math.min(Math.max(address + by, 0), 0xfffffff0);
    $("mem-address").value = hex(address);
    refresh();
  };
  onSubmit("mem", () => ctx.guard(() => {
    address = parseNumber($("mem-address").value) & ~15;
    address >>>= 0;
    length = parseNumber($("mem-length").value, 65536);
    return refresh();
  }));
  $("mem-back").onclick = () => move(-length);
  $("mem-next").onclick = () => move(length);
  onSubmit("mem-write", () => ctx.guard(async () => {
    const to = parseNumber($("mem-to").value), data = parseBytes($("mem-data").value);
    if (await ctx.confirmWrite(`Write ${data.length} bytes at ${hex(to)}: ${bytes(data)}`) === null) return;
    await ctx.call("writeMemory", ctx.core(), to, data, true);
    await ctx.refresh();
  }));
  return { refresh };
}

export function scenario(ctx) {
  const say = (text) => { $("scn-state").textContent = text; };
  async function check() {
    $("scn-problems").replaceChildren();
    if (!ctx.status) return say("Not checked. Create a simulation first.");
    const text = $("scn-text").value;
    try {
      const problems = await ctx.engine.call("checkScenario", text);
      if (text !== $("scn-text").value) return;
      say(problems.length ? `${problems.length} problems.` : "Valid.");
      $("scn-problems").replaceChildren(...problems.map((p) => el("li", {},
        p.line ? el("button", { textContent: `Line ${p.line}`, onclick: () => select(p.line) }) : null, p.message)));
    } catch (e) {
      say(`Not checked: ${e.message}`);
    }
  }
  function select(line) {
    const area = $("scn-text"), rows = area.value.split("\n");
    const from = rows.slice(0, line - 1).reduce((n, r) => n + r.length + 1, 0);
    area.focus();
    area.setSelectionRange(from, from + (rows[line - 1]?.length ?? 0));
  }
  let timer;
  $("scn-text").oninput = () => {
    say("Changed, not checked.");
    clearTimeout(timer);
    timer = setTimeout(check, 500);
  };
  $("scn-check").onclick = check;
  $("scn-run").onclick = async () => {
    say("Running.");
    const results = await ctx.call("runScenario", $("scn-text").value);
    say(results ? `Finished with ${results.length} results.` : "Did not run.");
    $("scn-results").hidden = !results;
    $("scn-rows").replaceChildren(...(results ?? []).map((r) => el("tr", {},
      el("td", { textContent: r.name }), el("td", { textContent: r.verdict.toUpperCase() }), el("td", { textContent: r.detail }))));
    ctx.refresh();
  };
  $("scn-file").onchange = async (e) => {
    const file = e.target.files[0];
    if (file) $("scn-text").value = await file.text();
    e.target.value = "";
    check();
  };
  $("scn-save").onclick = () => save("scenario.yaml", $("scn-text").value, "text/plain");
}

export function exports(ctx) {
  const get = async (method, name, type) => {
    const data = await ctx.call(method);
    if (data !== null) save(name, data, type);
  };
  $("save-vcd").onclick = () => get("vcd", "e200-sim.vcd", "text/plain");
  $("save-results").onclick = () => get("results", "e200-sim-results.json", "application/json");
  $("save-snapshot").onclick = () => get("snapshot", "e200-sim.snapshot", "application/octet-stream");
  $("load-snapshot").onchange = async (e) => {
    const file = e.target.files[0];
    e.target.value = "";
    if (file && await ctx.call("restore", new Uint8Array(await file.arrayBuffer())) !== null) await ctx.restored();
  };
}

export function scope(gaps) {
  const table = (head, rows) => el("table", {}, el("thead", {}, el("tr", {}, ...head.map((h) => el("th", { textContent: h })))), el("tbody", {}, ...rows.map((r) => el("tr", {}, ...r.map((t) => el("td", { textContent: t }))))));
  const list = (items) => el("ul", {}, ...items.map((t) => el("li", { textContent: t })));
  const part = (title, node) => [el("h3", { textContent: title }), node];
  const missing = gaps.length ? part("Not in this build", list(gaps)) : [];
  $("scope").replaceChildren(...missing);
  return {
    reload(d, board) {
      $("scope").replaceChildren(...missing,
        ...part("Capabilities", table(["Feature", "Status", "Note"], d.capabilities)),
        ...(board.jumpers.length ? part("Jumpers as delivered", table(["Jumper", "Joined pins", "Purpose"], board.jumpers.map(([n, d, note]) => [n, d || "none", note]))) : []),
        ...(board.missing.length ? part("Not described by the references", list(board.missing)) : []));
    },
  };
}
