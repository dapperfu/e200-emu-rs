// Recorded waveforms and the measurements on them. No drawing here.

export const LOW = 0, HIGH = 1, OPEN = 2, UNKNOWN = 3, ANALOG = 4, CONTENTION = 0x80;

/** Transitions of one channel in growing typed arrays. Times are exact picoseconds. */
export class Channel {
  constructor(name) {
    this.name = name;
    this.length = 0;
    this.times = new BigUint64Array(256);
    this.states = new Uint8Array(256);
    this.values = new BigInt64Array(256);
    this.low = null;
    this.high = null;
  }

  push(time, state, uv) {
    if (this.length === this.times.length) {
      for (const k of ["times", "states", "values"]) {
        const bigger = new this[k].constructor(this[k].length * 2);
        bigger.set(this[k]);
        this[k] = bigger;
      }
    }
    // Several changes at one time leave the last value.
    const i = this.length && this.times[this.length - 1] === time ? this.length - 1 : this.length++;
    this.times[i] = time;
    this.states[i] = state;
    this.values[i] = uv;
    if ((state & 7) === ANALOG) {
      if (this.low === null || uv < this.low) this.low = uv;
      if (this.high === null || uv > this.high) this.high = uv;
    }
  }

  /** Index of the last transition at or before `time`, or -1. */
  at(time) {
    let a = 0, b = this.length;
    while (a < b) {
      const m = (a + b) >> 1;
      if (this.times[m] <= time) a = m + 1;
      else b = m;
    }
    return a - 1;
  }

  /** Time of the next edge after `time`, or the previous one before it. */
  edge(time, forward) {
    let i = this.at(time);
    if (forward) i += 1;
    else if (i >= 0 && this.times[i] === time) i -= 1;
    return i >= 0 && i < this.length ? this.times[i] : null;
  }

  text(time) {
    const i = this.at(time);
    if (i < 0) return "not recorded";
    const s = this.states[i];
    if (s & CONTENTION) return "CONFLICT";
    if (s === ANALOG) return `${(Number(this.values[i]) / 1e6).toFixed(3)} V`;
    return ["0 low", "1 high", "Z open", "X unknown"][s];
  }

  /**
   * Transitions after `from` and up to `to`, the rate of rising edges, and the share of high
   * time. The share is null when the level is not a known digital level all the way through.
   */
  measure(from, to) {
    const first = this.at(from);
    let level = first < 0 ? null : this.states[first];
    let known = first >= 0, high = 0n, mark = from, edges = 0, rises = 0, start = null, end = null;
    known &&= level === LOW || level === HIGH;
    for (let i = first + 1; i < this.length && this.times[i] <= to; i++) {
      const s = this.states[i], t = this.times[i];
      edges++;
      if (level === HIGH) high += t - mark;
      if (s === HIGH && level === LOW) {
        rises++;
        start ??= t;
        end = t;
      }
      if (s !== LOW && s !== HIGH) known = false;
      level = s;
      mark = t;
    }
    if (level === HIGH) high += to - mark;
    return {
      edges,
      hz: rises > 1 ? ((rises - 1) * 1e12) / Number(end - start) : null,
      high: known && to > from ? Number(high) / Number(to - from) : null,
    };
  }
}

/** The visible part of the time axis. */
export class View {
  constructor() {
    this.start = 0n;
    this.span = 10_000_000_000;
  }
  get end() {
    return this.start + BigInt(this.span);
  }
  time(fraction) {
    const t = this.start + BigInt(Math.round(this.span * fraction));
    return t < 0n ? 0n : t;
  }
  fraction(time) {
    return Number(time - this.start) / this.span;
  }
  pan(fraction) {
    this.start = this.time(fraction);
  }
  zoom(factor, around = 0.5) {
    const fixed = this.time(around);
    this.span = Math.round(Math.min(Math.max(this.span * factor, 100), 2 ** 63));
    const start = fixed - BigInt(Math.round(this.span * around));
    this.start = start < 0n ? 0n : start;
  }
  show(from, to) {
    this.start = from;
    this.span = Math.max(Number(to - from), 100);
  }
}

/** Round step for the time axis: 1, 2 or 5 times a power of ten. */
export function tick(span, count) {
  const raw = Math.max(span / count, 1);
  const base = 10 ** Math.floor(Math.log10(raw));
  return base * [1, 2, 5, 10].find((m) => base * m >= raw * 0.999999);
}
