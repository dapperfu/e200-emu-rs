// The page's side of the worker.

export class EngineError extends Error {
  constructor({ kind, message, fatal = false }) {
    super(message);
    Object.assign(this, { kind, fatal });
  }
}

export class Engine extends EventTarget {
  #worker;
  #waiting = new Map();
  #id = 0;
  #dead = false;

  constructor() {
    super();
    this.#start();
  }

  #start() {
    this.#dead = false;
    this.#worker = new Worker(new URL("./worker.js", import.meta.url), { type: "module" });
    this.#worker.onmessage = ({ data }) => {
      if (data.error?.fatal) this.#dead = true;
      if (data.event) {
        const detail = data.event === "error" ? new EngineError(data.error) : data;
        this.dispatchEvent(new CustomEvent(data.event, { detail }));
        return;
      }
      const waiting = this.#waiting.get(data.id);
      this.#waiting.delete(data.id);
      if (data.error) waiting?.reject(new EngineError(data.error));
      else waiting?.resolve(data.result);
    };
    this.#worker.onerror = (e) => {
      this.#fail(e.message || "The simulation worker did not start. Was web/pkg built?");
    };
  }

  #fail(message) {
    this.#dead = true;
    const error = new EngineError({ kind: "internal", message, fatal: true });
    for (const w of this.#waiting.values()) w.reject(error);
    this.#waiting.clear();
  }

  /** Calls a method of the engine. A new simulation gets a new worker after a crash. */
  call(method, ...args) {
    if (this.#dead && (method === "create" || method === "demo")) {
      this.#worker.terminate();
      this.#start();
    }
    if (this.#dead) {
      return Promise.reject(new EngineError({ kind: "internal", message: "The simulator stopped after an internal fault. Create a new simulation." }));
    }
    const id = ++this.#id;
    return new Promise((resolve, reject) => {
      this.#waiting.set(id, { resolve, reject });
      this.#worker.postMessage({ id, method, args });
    });
  }
}
