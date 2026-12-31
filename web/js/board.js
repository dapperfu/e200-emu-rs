// Pins, lamps, switches and potentiometers of the selected board.
// Reference: Req: WEB-008, WEB-010, USER-002, USER-003, plans/20261230_215228_e200-sim-parallel-build.md

import { $, el } from "./dom.js";
import { lampText, stateText } from "./format.js";

export function board(ctx) {
  let view = null, picked = null, pins = [], lamps = [], pots = [];
  const full = (name) => `dut.${name}`;

  function build(v) {
    view = v;
    picked = null;
    $("pin-detail").replaceChildren(el("p", { className: "note", textContent: "Select a pin to see its endpoint, drive it or record it." }));
    lamps = v.leds.map((led) => {
      const lamp = el("span", { className: `lamp ${led.color}` }), text = el("span");
      return { led, lamp, text, node: el("div", { className: "part" }, lamp, text) };
    });
    const switches = v.switches.map((s) => {
      const box = el("input", { type: "checkbox" }), text = el("span", { textContent: `${s.name} (${s.pad}) open` });
      box.onchange = () => {
        text.textContent = `${s.name} (${s.pad}) ${box.checked ? "pressed" : "open"}`;
        drive(s.name, box.checked ? (s.active_high ? "high" : "low") : "release");
      };
      return el("label", { className: "check part" }, box, text);
    });
    pots = v.potentiometers.map((p) => {
      const range = el("input", { type: "range", min: p.low_mv, max: p.high_mv, step: 1 }), text = el("span");
      range.oninput = () => drive(p.name, `uv:${range.value * 1000}`);
      return { p, range, text, node: el("label", { className: "part" }, `${p.name} (${p.pad})`, range, text) };
    });
    $("parts").replaceChildren(...lamps.map((l) => l.node), ...switches, ...pots.map((p) => p.node));

    pins = [];
    $("connectors").replaceChildren(...v.groups.map((group, i) => {
      const box = el("div", { className: group.name === "MCU" ? "pins" : "pins two" });
      const details = el("details", { open: i < 2 || v.groups.length === 1 },
        el("summary", {}, el("strong", { textContent: group.name }), ` ${group.pins.length} pins. `, el("span", { className: "note", textContent: group.note ?? "" })), box);
      details.ontoggle = refresh;
      for (const pin of group.pins) {
        const signal = pin.kind === "pad" || pin.kind === "dedicated";
        const state = el("span", { textContent: signal ? "" : pin.kind });
        const node = el("button", { className: signal ? "pin" : "pin fixed", ariaPressed: "false", title: `${pin.endpoint} is ${pin.signal}` },
          el("span", { className: "num", textContent: pin.number }), el("span", { className: "sig", textContent: pin.signal + (pin.open_jumper ? ` (${pin.open_jumper} open)` : "") }), state);
        node.onclick = () => pick(pin);
        box.append(node);
        pins.push({ pin, node, state, details, signal });
      }
      return details;
    }));
    filter();
  }

  async function drive(name, level) {
    await ctx.call("drive", full(name), level);
    await ctx.refresh();
  }

  function pick(pin) {
    picked = pin;
    for (const p of pins) p.node.setAttribute("aria-pressed", p.pin === pin);
    detail(null);
    refresh();
  }

  function detail(o) {
    const pin = picked, signal = pin.kind === "pad" || pin.kind === "dedicated";
    const facts = [`${full(pin.endpoint)}, ${pin.kind} ${pin.signal}`];
    if (pin.open_jumper) facts.push(`Jumper ${pin.open_jumper} disconnects this pin as delivered`);
    if (o) {
      facts.push(`State: ${stateText(o)}`);
      if (o.error) facts.push(o.error);
      else facts.push(`Pad drives: ${o.pad_drive ?? "not reported"}`);
    }
    const text = facts.join(". ") + ".";
    const box = $("pin-detail");
    if (box.pin === pin) {
      if (box.firstChild.textContent !== text) box.firstChild.textContent = text;
      return;
    }
    box.pin = pin;
    const button = (label, action, on = true) => el("button", { textContent: label, disabled: !on, onclick: action });
    box.replaceChildren(el("p", { textContent: text }), el("div", { className: "bar" },
      button("Drive high", () => drive(pin.endpoint, "high"), pin.drivable),
      button("Drive low", () => drive(pin.endpoint, "low"), pin.drivable),
      button("Pull up", () => drive(pin.endpoint, "resistor-high"), pin.drivable),
      button("Pull down", () => drive(pin.endpoint, "resistor-low"), pin.drivable),
      button("Release", () => drive(pin.endpoint, "release"), pin.drivable),
      button("Record in analyzer", () => ctx.record(full(pin.endpoint)), signal),
      pin.drivable ? null : el("span", { className: "note", textContent: `A ${pin.kind} pin takes no external driver.` })));
  }

  function filter() {
    const text = $("pin-filter").value.trim().toUpperCase();
    for (const p of pins) p.node.hidden = !!text && !p.pin.signal.toUpperCase().includes(text) && !p.pin.endpoint.toUpperCase().includes(text);
    if (text) for (const p of pins) if (!p.node.hidden) p.details.open = true;
  }
  $("pin-filter").oninput = () => { filter(); refresh(); };

  async function refresh() {
    if (!view || $("p-board").hidden) return;
    const live = pins.filter((p) => p.signal && !p.node.hidden && p.details.open);
    const names = [...live.map((p) => full(p.pin.endpoint)), ...lamps.map((l) => full(l.led.name)), ...pots.map((p) => full(p.p.name)), ...(picked ? [full(picked.endpoint)] : [])];
    const asked = view, seen = await ctx.call("observe", names);
    // Another board may have come in the meantime.
    if (!seen || view !== asked) return;
    live.forEach((p, i) => {
      const text = stateText(seen[i]);
      if (p.state.textContent === text) return;
      p.state.textContent = text;
      p.state.className = seen[i].contention ? "conflict" : "";
    });
    lamps.forEach((l, i) => {
      const text = lampText(seen[live.length + i], l.led.active_high);
      l.lamp.classList.toggle("on", text === "on");
      l.text.textContent = `${l.led.name} (${l.led.pad}) ${text}`;
    });
    // The engine knows where a knob stands: in the middle at the start, or as a snapshot had it.
    pots.forEach((p, i) => {
      const o = seen[live.length + lamps.length + i];
      p.text.textContent = stateText(o);
      if (o.microvolts != null && !p.range.matches(":active")) p.range.value = Math.round(o.microvolts / 1000);
    });
    if (picked && names.at(-1) === full(picked.endpoint)) {
      const signal = picked.kind === "pad" || picked.kind === "dedicated";
      detail(signal ? seen.at(-1) : null);
    }
  }
  return { refresh, build };
}
