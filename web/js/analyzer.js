// The logic analyzer: recording, drawing and cursors.
// Reference: Req: WEB-011, plans/20261230_215228_e200-sim-parallel-build.md

import { $, el, onSubmit } from "./dom.js";
import { formatTime, frequency } from "./format.js";
import { ANALOG, CONTENTION, Channel, HIGH, LOW, OPEN, UNKNOWN, View, tick } from "./wave.js";

const ROW = 34, AXIS = 22, NAMES = 118, BATCH = 65536;
const STATE = { low: LOW, high: HIGH, "high-z": OPEN, unknown: UNKNOWN };

export function analyzer(ctx) {
  const canvas = $("wave"), g = canvas.getContext("2d");
  const view = new View();
  /** Engine channel number to channel. A removed channel keeps recording in the engine. */
  let channels = new Map(), hidden = new Set(), selected = null, cursor = "0", now = 0n, followed = 0n, a = null, b = null;

  const shown = () => [...channels].filter(([n]) => !hidden.has(n)).map(([, c]) => c);

  async function add(names) {
    const numbers = await ctx.call("capture", names);
    const seen = await ctx.call("observe", names);
    if (!numbers || !seen) return;
    const time = BigInt(ctx.status.time);
    names.forEach((name, i) => {
      hidden.delete(numbers[i]);
      if (channels.has(numbers[i])) return;
      const c = new Channel(name), o = seen[i];
      if (!o.error) {
        const analog = o.microvolts != null;
        c.push(time, (analog ? ANALOG : STATE[o.logic]) | (o.contention ? CONTENTION : 0), BigInt(o.microvolts ?? 0));
      }
      channels.set(numbers[i], c);
      selected ??= c;
    });
    await refresh();
  }

  async function refresh() {
    now = BigInt(ctx.status?.time ?? 0);
    while (channels.size) {
      const e = await ctx.call("edges", cursor, BATCH);
      if (!e) return;
      for (let i = 0; i < e.times.length; i++) channels.get(e.channels[i])?.push(e.times[i], e.states[i], e.microvolts[i]);
      if (e.lost !== "0") $("w-lost").textContent = `${e.lost} edges were lost. The recording has a gap.`;
      cursor = e.next;
      if (e.times.length < BATCH) break;
    }
    draw();
  }

  function draw() {
    if ($("w-follow").checked && now !== followed) {
      followed = now;
      const start = now - BigInt(Math.round(view.span * 0.95));
      view.start = start < 0n ? 0n : start;
    }
    const list = shown(), ratio = devicePixelRatio || 1;
    const width = canvas.clientWidth, height = Math.max(list.length, 2) * ROW + AXIS;
    canvas.style.height = `${height}px`;
    canvas.width = width * ratio;
    canvas.height = height * ratio;
    g.setTransform(ratio, 0, 0, ratio, 0, 0);
    const css = getComputedStyle(canvas);
    // The canvas cannot read light-dark(), so the colors come from elements that use them.
    const color = { ink: css.color, muted: getComputedStyle($("wave-keys")).color, line: css.borderTopColor, accent: getComputedStyle($("run")).backgroundColor, bad: getComputedStyle($("error-title")).color };
    g.font = `11px ${css.getPropertyValue("--mono")}`;
    g.textBaseline = "middle";
    const plot = width - NAMES, x = (t) => NAMES + view.fraction(t) * plot;

    g.strokeStyle = color.line;
    g.fillStyle = color.muted;
    const step = tick(view.span, plot / 110), stepBig = BigInt(step);
    for (let t = (view.start / stepBig + 1n) * stepBig; t < view.end; t += stepBig) {
      const px = x(t);
      line(px, 0, px, height - AXIS + 4);
      g.fillText(formatTime(t), px + 3, height - AXIS / 2);
    }
    if (!list.length) g.fillText("No channels. Record an endpoint, or select a pin on the board.", NAMES, ROW);
    list.forEach((c, i) => {
      const top = i * ROW + 7, bottom = (i + 1) * ROW - 7;
      g.fillStyle = c === selected ? color.accent : color.ink;
      g.fillText((c === selected ? "> " : "  ") + c.name.replace(/^dut\./, ""), 4, (top + bottom) / 2, NAMES - 8);
      trace(c, top, bottom, plot, x, color);
    });
    for (const [t, name] of [[a, "A"], [b, "B"]]) {
      if (t === null || t < view.start || t > view.end) continue;
      g.strokeStyle = g.fillStyle = color.accent;
      line(x(t), 0, x(t), height - AXIS);
      g.fillText(name, x(t) + 3, 6);
    }
    g.clearRect(NAMES - 1, 0, 1, height - AXIS);
    readout(list);
  }

  function line(x1, y1, x2, y2, dash = []) {
    g.setLineDash(dash);
    g.beginPath();
    g.moveTo(x1, y1);
    g.lineTo(x2, y2);
    g.stroke();
    g.setLineDash([]);
  }

  /** Draws one channel. States differ in shape and letter, not only in color. */
  function trace(c, top, bottom, plot, x, color) {
    const middle = (top + bottom) / 2, stop = Math.min(x(now), NAMES + plot);
    const range = Number((c.high ?? 0n) - (c.low ?? 0n)) || 1;
    let i = Math.max(c.at(view.start), 0), before = null;
    while (i < c.length) {
      const from = Math.max(x(c.times[i]), NAMES);
      if (from >= stop) break;
      const s = c.states[i], conflict = s & CONTENTION;
      let next = i + 1;
      let to = next < c.length ? Math.min(x(c.times[next]), stop) : stop;
      if (to - from < 1) {
        // Several edges in one pixel are drawn as a bar.
        next = c.at(view.time((from + 1 - NAMES) / plot)) + 1;
        next = Math.max(next, i + 1);
        g.fillStyle = color.muted;
        g.fillRect(from, top, 1, bottom - top);
        before = null;
        i = next;
        continue;
      }
      g.strokeStyle = conflict ? color.bad : s === UNKNOWN || s === OPEN ? color.muted : color.ink;
      g.fillStyle = g.strokeStyle;
      let y = middle;
      if (conflict || s === UNKNOWN) {
        g.strokeRect(from, top, to - from, bottom - top);
        g.save();
        g.beginPath();
        g.rect(from, top, to - from, bottom - top);
        g.clip();
        for (let h = from - (from % 6) - 20; h < to; h += 6) {
          line(h, bottom, h + bottom - top, top);
          if (conflict) line(h, top, h + bottom - top, bottom);
        }
        g.restore();
        label(conflict ? "CONFLICT" : "X", from, to, middle, color);
        before = null;
      } else {
        if (s === OPEN) {
          line(from, middle, to, middle, [3, 3]);
          label("Z", from, to, middle, color);
        } else {
          y = s === HIGH ? top : s === LOW ? bottom : bottom - (Number(c.values[i] - c.low) / range) * (bottom - top);
          line(from, y, to, y);
        }
        if (before !== null) line(from, before, from, y);
        before = y;
      }
      i = next;
    }
  }

  function label(text, from, to, y, color) {
    const w = g.measureText(text).width + 6;
    if (to - from < w + 4) return;
    const at = (from + to - w) / 2, ink = g.fillStyle;
    g.fillStyle = getComputedStyle(canvas).backgroundColor;
    g.fillRect(at, y - 7, w, 14);
    g.fillStyle = ink;
    g.fillText(text, at + 3, y);
  }

  function readout(list) {
    const parts = [];
    if (a !== null) parts.push(`A ${formatTime(a)}`);
    if (b !== null) parts.push(`B ${formatTime(b)}`);
    if (a !== null && b !== null && a !== b) {
      const d = b - a;
      parts.push(`B - A ${formatTime(d)}`, `1/(B - A) ${frequency(1e12 / Math.abs(Number(d)))}`);
    }
    const text = parts.join("    ") || "No cursors set.";
    if ($("w-cursors").textContent !== text) $("w-cursors").textContent = text;
    // Without two cursors the visible part is measured.
    let [from, to] = a !== null && b !== null ? (a < b ? [a, b] : [b, a]) : [view.start, view.end < now ? view.end : now];
    if (to < from) to = from;
    $("w-range").textContent = a !== null && b !== null ? "Edges A to B" : "Edges in view";
    const cells = list.map((c) => {
      const m = c.measure(from, to), end = to > now ? now : to;
      return [c.name, a === null ? "-" : c.text(a > now ? now : a), b === null ? "-" : c.text(b > now ? now : b), String(m.edges), m.hz ? frequency(m.hz) : "-", m.high === null || end !== to ? "-" : `${(m.high * 100).toFixed(2)} %`];
    });
    const rows = $("w-rows");
    if (rows.children.length !== list.length || list.some((c, i) => rows.children[i].channel !== c)) {
      rows.replaceChildren(...list.map((c) => {
        const row = el("tr", {}, ...Array.from({ length: 6 }, () => el("td")));
        row.channel = c;
        row.firstChild.append(
          el("button", { textContent: c.name, title: "Select this channel", onclick: () => { selected = c; draw(); } }), " ",
          el("button", { textContent: "Hide", ariaLabel: `Hide ${c.name}`, onclick: () => hide(c) }));
        return row;
      }));
    }
    cells.forEach((texts, i) => {
      const row = rows.children[i];
      row.setAttribute("aria-selected", list[i] === selected);
      texts.forEach((t, k) => { if (k && row.children[k].textContent !== t) row.children[k].textContent = t; });
    });
  }

  function hide(c) {
    for (const [n, x] of channels) if (x === c) hidden.add(n);
    if (selected === c) selected = shown()[0] ?? null;
    draw();
  }
  function free() {
    $("w-follow").checked = false;
  }
  function zoom(factor, around) {
    view.zoom(factor, around);
    draw();
  }
  function fit() {
    free();
    const first = shown().filter((c) => c.length).map((c) => c.times[0]).sort((p, q) => (p < q ? -1 : 1))[0] ?? 0n;
    view.show(first, now > first ? now : first + 1000n);
    draw();
  }
  function jump(forward) {
    const t = selected?.edge(a ?? view.time(0.5), forward);
    if (t == null) return;
    free();
    a = t;
    if (t < view.start || t > view.end) {
      const start = t - BigInt(Math.round(view.span / 2));
      view.start = start < 0n ? 0n : start;
    }
    draw();
  }

  const at = (e) => Math.max((e.offsetX - NAMES) / (canvas.clientWidth - NAMES), 0);
  let drag = null;
  canvas.onpointerdown = (e) => {
    drag = { x: e.offsetX, start: view.start, moved: false };
    canvas.setPointerCapture(e.pointerId);
  };
  canvas.onpointermove = (e) => {
    if (!drag || (!drag.moved && Math.abs(e.offsetX - drag.x) < 4)) return;
    drag.moved = true;
    free();
    view.start = drag.start;
    view.pan((drag.x - e.offsetX) / (canvas.clientWidth - NAMES));
    draw();
  };
  canvas.onpointerup = (e) => {
    if (drag && !drag.moved) {
      if (e.offsetX < NAMES) selected = shown()[Math.floor(e.offsetY / ROW)] ?? selected;
      else if (e.shiftKey) b = view.time(at(e));
      else a = view.time(at(e));
      draw();
    }
    drag = null;
  };
  canvas.addEventListener("wheel", (e) => {
    e.preventDefault();
    free();
    zoom(e.deltaY < 0 ? 0.8 : 1.25, at(e));
  }, { passive: false });
  const keys = {
    ArrowLeft: () => { free(); view.pan(-0.1); },
    ArrowRight: () => { free(); view.pan(0.1); },
    ArrowUp: () => { const l = shown(); selected = l[Math.max(l.indexOf(selected) - 1, 0)] ?? null; },
    ArrowDown: () => { const l = shown(); selected = l[Math.min(l.indexOf(selected) + 1, l.length - 1)] ?? null; },
    "+": () => view.zoom(0.5),
    "=": () => view.zoom(0.5),
    "-": () => view.zoom(2),
    a: () => { a = view.time(0.5); },
    b: () => { b = view.time(0.5); },
    n: () => jump(true),
    p: () => jump(false),
    f: fit,
  };
  canvas.onkeydown = (e) => {
    const key = keys[e.key.length === 1 ? e.key.toLowerCase() : e.key];
    if (!key || e.ctrlKey || e.metaKey || e.altKey) return;
    e.preventDefault();
    key();
    draw();
  };
  $("w-in").onclick = () => zoom(0.5, 0.5);
  $("w-out").onclick = () => zoom(2, 0.5);
  $("w-fit").onclick = fit;
  $("w-prev").onclick = () => jump(false);
  $("w-next").onclick = () => jump(true);
  onSubmit("channel", () => add([ctx.endpoint($("channel-name").value)]));
  new ResizeObserver(draw).observe(canvas.parentElement);
  matchMedia("(prefers-color-scheme: dark)").addEventListener("change", draw);

  /** Reads everything again, for a new simulation or a restored one. */
  async function reload(fresh) {
    const names = fresh ? [] : await ctx.call("channels");
    cursor = "0";
    a = b = selected = null;
    hidden = new Set();
    channels = new Map((names ?? []).map((n, i) => [i, new Channel(n)]));
    selected = shown()[0] ?? null;
    $("w-lost").textContent = "";
    $("w-follow").checked = true;
    await refresh();
  }
  return { refresh, add, reload };
}
