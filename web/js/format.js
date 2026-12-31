// Conversion between text and values. Times are BigInt picoseconds.

const UNITS = [["s", 12], ["ms", 9], ["us", 6], ["ns", 3], ["ps", 0]];
export const MAX_TIME = 2n ** 64n - 1n;

/** An exact time in the largest unit that keeps it at 1 or above. */
export function formatTime(ps) {
  const sign = ps < 0n ? "-" : "";
  const t = ps < 0n ? -ps : ps;
  const [unit, power] = UNITS.find(([, p]) => t >= 10n ** BigInt(p)) ?? ["ps", 0];
  const digits = t.toString().padStart(power + 1, "0");
  const cut = digits.length - power;
  const rest = digits.slice(cut).replace(/0+$/, "");
  return `${sign}${digits.slice(0, cut)}${rest && "." + rest} ${unit}`;
}

/** Reads `10 ms` or `1.5us`. Throws on anything that is not a whole number of picoseconds. */
export function parseTime(text) {
  const m = /^\s*(\d+)(?:\.(\d+))?\s*(s|ms|us|µs|ns|ps)\s*$/.exec(text);
  if (!m) throw new Error(`"${text}" is not a time. Write a number and a unit, such as 10 ms.`);
  const power = UNITS.find(([u]) => u === m[3].replace("µ", "u"))[1];
  const fraction = (m[2] ?? "").replace(/0+$/, "");
  if (fraction.length > power) throw new Error(`"${text}" is finer than one picosecond.`);
  const ps = BigInt(m[1] + fraction.padEnd(power, "0"));
  if (ps > MAX_TIME) throw new Error(`"${text}" is longer than the simulator can count.`);
  return ps;
}

export function parseNumber(text, max = 0xffffffff) {
  const t = text.trim();
  if (!/^(0x[0-9a-f]+|\d+)$/i.test(t)) throw new Error(`"${text}" is not a number. Write decimal or 0x and hexadecimal.`);
  const n = Number(t);
  if (n > max) throw new Error(`"${text}" is above ${hex(max)}.`);
  return n;
}

export function parseBytes(text) {
  const t = text.replace(/[\s,]+/g, "");
  if (t.length % 2 || /[^0-9a-f]/i.test(t)) throw new Error(`"${text}" is not a list of hexadecimal bytes.`);
  return Uint8Array.from(t.match(/../g) ?? [], (b) => parseInt(b, 16));
}

export const hex = (n, digits = 8) => "0x" + n.toString(16).toUpperCase().padStart(digits, "0");
export const bytes = (b) => Array.from(b, (x) => x.toString(16).toUpperCase().padStart(2, "0")).join(" ");

/** Volts from microvolts, as BigInt or decimal text. */
export const volts = (uv) => `${(Number(uv) / 1e6).toFixed(3)} V`;

export function frequency(hz) {
  if (!Number.isFinite(hz)) return "-";
  const [scale, unit] = hz >= 1e6 ? [1e6, "MHz"] : hz >= 1e3 ? [1e3, "kHz"] : [1, "Hz"];
  return `${(hz / scale).toPrecision(6)} ${unit}`;
}

/** The state of an observation in words. */
export function stateText(o) {
  if (!o) return "-";
  if (o.error) return "not available";
  if (o.contention) return "CONFLICT";
  if (o.microvolts != null) return volts(o.microvolts);
  return { low: "0 low", high: "1 high", "high-z": "Z open", unknown: "X unknown" }[o.logic];
}

/** Every kind of reset with its cause, such as `2 destructive by time-out of SWT_0`. */
export const resetText = (resets) => resets.map((r) => `${r.count} ${r.kind} by ${r.cause}`).join(", ") || "None";

export function lampText(o, activeHigh) {
  if (!o || o.error || o.contention || o.microvolts != null) return "unknown";
  if (o.logic === "high-z") return "off";
  if (o.logic === "unknown") return "unknown";
  return (o.logic === "high") === activeHigh ? "on" : "off";
}
