// Run: node --test web/test/
import assert from "node:assert/strict";
import test from "node:test";
import { bytes, formatTime, lampText, parseBytes, parseNumber, parseTime, resetText, stateText } from "../js/format.js";
import { ANALOG, CONTENTION, Channel, HIGH, LOW, OPEN, View, tick } from "../js/wave.js";

test("times are exact", () => {
  assert.equal(formatTime(0n), "0 ps");
  assert.equal(formatTime(1_500_000n), "1.5 us");
  assert.equal(formatTime(2n ** 64n - 1n), "18446744.073709551615 s");
  assert.equal(formatTime(-2_000n), "-2 ns");
  assert.equal(parseTime("10 ms"), 10_000_000_000n);
  assert.equal(parseTime("1.5us"), 1_500_000n);
  assert.equal(parseTime("18446744.073709551615 s"), 2n ** 64n - 1n);
  for (const bad of ["10", "-1 ms", "1.5 ps", "18446744.073709551616 s", "1e3 ns", ""]) assert.throws(() => parseTime(bad), undefined, bad);
});

test("numbers and bytes", () => {
  assert.equal(parseNumber("0xFFFFFFFF"), 0xffffffff);
  assert.throws(() => parseNumber("0x100000000"));
  assert.throws(() => parseNumber("12x"));
  assert.deepEqual([...parseBytes("DE ad,01")], [0xde, 0xad, 1]);
  assert.throws(() => parseBytes("ABC"));
  assert.equal(bytes([1, 255]), "01 FF");
});

test("states have words", () => {
  assert.equal(stateText({ logic: "high-z" }), "Z open");
  assert.equal(stateText({ logic: "unknown", contention: true }), "CONFLICT");
  assert.equal(stateText({ logic: "unknown", microvolts: "1650000" }), "1.650 V");
  assert.equal(lampText({ logic: "low" }, false), "on");
  assert.equal(lampText({ logic: "high-z" }, false), "off");
  assert.equal(lampText({ logic: "low", contention: true }, false), "unknown");
});

test("resets have a number and a cause", () => {
  assert.equal(resetText([]), "None");
  const resets = [{ kind: "destructive", cause: "time-out of SWT_0", count: "2" }, { kind: "power-on", cause: "request from outside", count: "1" }];
  assert.equal(resetText(resets), "2 destructive by time-out of SWT_0, 1 power-on by request from outside");
});

const channel = (...edges) => {
  const c = new Channel("x");
  for (const [t, s, v = 0n] of edges) c.push(BigInt(t), s, v);
  return c;
};

test("a 1 kHz wave with 30 % high time", () => {
  const edges = [[0, LOW]];
  // Enough periods to grow the arrays.
  for (let n = 0; n < 1000; n++) edges.push([n * 1e9 + 1e8, HIGH], [n * 1e9 + 4e8, LOW]);
  const m = channel(...edges).measure(0n, 1_000_000_000_000n);
  assert.deepEqual([m.edges, m.hz, m.high], [2000, 1000, 0.3]);
});

test("an open or conflicting level has no high time", () => {
  assert.equal(channel([0, HIGH], [50, OPEN]).measure(0n, 100n).high, null);
  assert.equal(channel([0, HIGH | CONTENTION], [50, LOW]).measure(0n, 100n).high, null);
  assert.equal(channel([10, HIGH]).measure(0n, 100n).high, null);
  assert.equal(channel([0, HIGH]).measure(0n, 100n).high, 1);
});

test("edges are found on both sides of a time", () => {
  const c = channel([10, LOW], [20, HIGH], [30, ANALOG, 2_500_000n]);
  assert.deepEqual([c.at(9n), c.at(10n), c.at(29n)], [-1, 0, 1]);
  assert.deepEqual([c.edge(20n, true), c.edge(20n, false), c.edge(25n, false)], [30n, 10n, 20n]);
  assert.deepEqual([c.edge(30n, true), c.edge(10n, false)], [null, null]);
  assert.deepEqual([c.text(5n), c.text(20n), c.text(30n)], ["not recorded", "1 high", "2.500 V"]);
  c.push(30n, LOW, 0n);
  assert.deepEqual([c.length, c.text(30n)], [3, "0 low"]);
});

test("zoom keeps the time under the pointer", () => {
  const v = new View();
  v.show(1_000_000n, 3_000_000n);
  v.zoom(0.5, 0.25);
  assert.equal(v.time(0.25), 1_500_000n);
  assert.equal(v.span, 1_000_000);
  v.pan(-5);
  assert.equal(v.start, 0n);
  assert.deepEqual([tick(1000, 10), tick(1100, 10), tick(3000, 10)], [100, 200, 500]);
});
