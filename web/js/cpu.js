// Registers, disassembly, source and breakpoints of the selected core.
// Reference: Req: WEB-006, WEB-007, USER-004, plans/20261230_215228_e200-sim-parallel-build.md
// Reference: Req: WEB-016, plans/20261231_184647_select-folder-and-files.md

import { $, el, onSubmit } from "./dom.js";
import { hex, parseNumber } from "./format.js";

export function cpu(ctx) {
  let core = 0, address = null, before = new Map(), last = "", breaks = [];
  const base = (path) => path.split(/[\\/]/).pop();

  async function editRegister(name, value) {
    const text = await ctx.confirmWrite(`Write register ${name} of the selected core. It now holds ${value}.`, value);
    if (text === null) return;
    await ctx.call("writeRegister", core, name, text.trim(), true);
    await ctx.refresh();
  }

  function registers(rows) {
    const box = $("registers");
    if (box.children.length !== rows.length) {
      box.replaceChildren(...rows.map((r) => el("button", { title: `Change ${r.name}` }, el("span", { className: "name", textContent: r.name }), el("span"))));
    }
    rows.forEach((r, i) => {
      const button = box.children[i], value = button.lastChild;
      const text = r.value ?? "not available";
      const changed = before.has(r.name) && before.get(r.name) !== text;
      value.textContent = text;
      value.className = changed ? "changed" : r.error ? "name" : "";
      button.title = r.error ?? `Change ${r.name}${changed ? " (changed since the last stop)" : ""}`;
      button.disabled = !!r.error;
      button.onclick = () => editRegister(r.name, text);
    });
    if (!ctx.running) before = new Map(rows.map((r) => [r.name, r.value ?? "not available"]));
  }

  async function toggle(at, kind, on, length = 4) {
    const done = await ctx.call(on ? "setBreakpoint" : "clearBreakpoint", core, kind, at, ...(on ? [length] : []));
    if (done === null) return;
    breaks = breaks.filter((b) => b.core !== core || b.at !== at || b.kind !== kind);
    if (on) breaks.push({ core, at, kind });
    $("breaks").replaceChildren(...breaks.map((b) => el("li", {},
      `${b.kind} ${hex(b.at)} core ${b.core}`,
      el("button", { textContent: "Remove", ariaLabel: `Remove ${b.kind} ${hex(b.at)}`, onclick: () => { core = b.core; $("core").value = b.core; toggle(b.at, b.kind, false); } }))));
    last = "";
    await refresh();
  }

  function listing({ pc, rows }) {
    const place = rows.find((r) => r.address === pc);
    $("code-place").textContent = place?.file ? `PC is at ${base(place.file)}:${place.line}` : `PC is at ${hex(pc)}`;
    return rows.flatMap((r) => [
      r.symbol && el("div", { className: "sym", textContent: `${r.symbol}:` }),
      el("div", { className: r.address === pc ? "row at" : "row" },
        el("button", { textContent: r.breakpoint ? "●" : "○", ariaPressed: r.breakpoint, ariaLabel: `Breakpoint at ${hex(r.address)}`, onclick: () => toggle(r.address, "execute", !r.breakpoint) }),
        el("span", { textContent: r.address === pc ? "▶" : "", ariaLabel: r.address === pc ? "current instruction" : "" }),
        el("span", { className: "dim", textContent: r.address.toString(16).toUpperCase().padStart(8, "0") }),
        el("span", { className: "dim", textContent: r.bytes }),
        el("span", { textContent: r.text })),
    ].filter(Boolean));
  }

  /** Why the text of a source file cannot be shown. */
  function noText(name, { matches, error }) {
    if (error) return `${name} cannot be read: ${error} Select the folder or the file again.`;
    if (matches) return `The build folder has ${matches} files that fit ${name} equally well. Add the right one to show it.`;
    if (ctx.files.folder) return `The folder ${ctx.files.folder} has no ${name}. Select a folder that holds the sources, or add the file.`;
    return `The ELF file names the source but does not hold its text. Select the build folder, or add ${name}.`;
  }

  function sourceRows(s, found) {
    if (!s.available) {
      $("code-place").textContent = "The program has no line information.";
      return [];
    }
    if (!s.file) {
      $("code-place").textContent = "The PC is outside the code with line information.";
      return [];
    }
    $("code-place").textContent = `${s.file}:${s.line}${s.symbol ? ` in ${s.symbol}` : ""}${found?.path ? `, text from ${found.path}` : ""}`;
    const text = s.text ?? found.text;
    if (text === undefined) return [el("p", { className: "dim", textContent: noText(base(s.file), found) })];
    return text.split("\n").map((t, i) => el("div", { className: i + 1 === s.line ? "row text at" : "row text" },
      el("span", { textContent: i + 1 === s.line ? "▶" : "" }), el("span", { className: "dim", textContent: i + 1 }), el("span", { textContent: t })));
  }

  async function refresh() {
    if (!ctx.status) return;
    const cores = ctx.status.cores;
    if ($("core").children.length !== cores.length) {
      $("core").replaceChildren(...cores.map((c, i) => el("option", { value: i, textContent: `${c.name} (${c.profile})` })));
      core = 0;
    }
    const rows = await ctx.call("registers", core);
    if (rows) registers(rows);
    const source = $("show-source").checked;
    $("source-label").hidden = !source;
    const data = source ? await ctx.call("source", core) : await ctx.call("disassembly", core, address ?? undefined, 40);
    if (!data) return;
    const version = ctx.files.version;
    const found = source && data.file && data.text == null ? await ctx.files.source(data.file) : null;
    // The list is rebuilt only when it changed, so that focus and scrolling stay.
    const key = JSON.stringify([source, data, version]);
    if (key === last) return;
    last = key;
    const box = $("code"), focus = document.activeElement?.ariaLabel;
    box.replaceChildren(...(source ? sourceRows(data, found) : listing(data)));
    if (focus && document.activeElement === document.body) box.querySelector(`[aria-label="${CSS.escape(focus)}"]`)?.focus();
    const at = box.querySelector(".at");
    if (at && address === null && (at.offsetTop - box.offsetTop < box.scrollTop || at.offsetTop - box.offsetTop > box.scrollTop + box.clientHeight - 40)) {
      box.scrollTop = at.offsetTop - box.offsetTop - box.clientHeight / 3;
    }
  }

  $("core").onchange = () => { core = Number($("core").value); before.clear(); refresh(); };
  $("show-asm").onchange = $("show-source").onchange = refresh;
  $("follow").onclick = () => { address = null; $("goto-address").value = ""; last = ""; refresh(); };
  onSubmit("goto", () => ctx.guard(() => {
    const text = $("goto-address").value;
    address = text.trim() ? parseNumber(text) : null;
    return refresh();
  }));
  onSubmit("break", () => ctx.guard(() => toggle(parseNumber($("break-address").value), $("break-kind").value, true, parseNumber($("break-length").value))));
  $("source-files").onchange = (e) => {
    ctx.addFiles([...e.target.files]);
    e.target.value = "";
  };

  return {
    refresh,
    get core() { return core; },
    reload() {
      breaks = [];
      $("breaks").replaceChildren();
      $("core").replaceChildren();
      before.clear();
      address = null;
      last = "";
      $("goto-address").value = "";
    },
  };
}
