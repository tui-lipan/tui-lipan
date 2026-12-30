import { spawn } from "node:child_process";
import { Console } from "node:console";
import { once } from "node:events";
import { createInterface } from "node:readline";

export const VERSION = "0.64.1";
const PROTOCOL_VERSION = 1;

function assertFinite(name, values) {
  for (const value of values) {
    if (value !== null && value !== undefined && !Number.isFinite(value)) {
      throw new BridgeError(`${name} values, bounds and step must be finite`);
    }
  }
}

export function column(children, { gap = 0, padding = 0, border = false } = {}) {
  return { kind: "stack", horizontal: false, children, gap, padding, border };
}

export function row(children, { gap = 1, padding = 0, border = false } = {}) {
  return { kind: "stack", horizontal: true, children, gap, padding, border };
}

export function text(value, { bold = false, color = null, tone = null } = {}) {
  return { kind: "text", value, bold, color, tone };
}

export function progress(value, { label = null, tone = null } = {}) {
  assertFinite("progress", [value]);
  return { kind: "progress", value, label, tone };
}

export function button(id, label, onPress, { disabled = false } = {}) {
  return { kind: "button", id, label, disabled, handlers: { press: onPress } };
}

export function checkbox(id, label, checked, onToggle, { disabled = false } = {}) {
  return { kind: "checkbox", id, label, checked, disabled, handlers: { toggle: onToggle } };
}

export function tabs(id, label, items, selected, onSelect, { disabled = false } = {}) {
  return { kind: "tabs", id, label, items, selected, disabled, handlers: { select: onSelect } };
}

export function slider(id, label, value, onChange,
    { min = 0, max = 100, step = 1, disabled = false } = {}) {
  assertFinite("slider", [value, min, max, step]);
  return {
    kind: "slider", id, label, value, min, max, step, disabled,
    handlers: { slide: onChange },
  };
}

export function inputField(id, label, value, onChange,
    { onSubmit, placeholder = "", masked = false, disabled = false } = {}) {
  return {
    kind: "input", id, label, value, placeholder, masked, disabled,
    submit: onSubmit !== undefined, handlers: { change: onChange, submit: onSubmit },
  };
}

export function textArea(id, label, value, onChange,
    { placeholder = "", rows = null, wrap = true, border = true, readOnly = false, disabled = false } = {}) {
  return {
    kind: "textarea", id, label, value, placeholder, rows, wrap, border,
    read_only: readOnly, disabled, handlers: { change: onChange },
  };
}

export function numberInput(id, label, value, onChange,
    { min = null, max = null, step = 1, placeholder = "", required = false, disabled = false } = {}) {
  assertFinite("numberInput", [value, min, max, step]);
  return {
    kind: "number", id, label, value, min, max, step, placeholder, required, disabled,
    handlers: { number: onChange },
  };
}

export function select(id, label, options, selected, onSelect,
    { placeholder = "Select...", disabled = false } = {}) {
  return {
    kind: "select", id, label, options, selected, placeholder, disabled,
    handlers: { select: onSelect },
  };
}

export function radio(id, label, options, selected, onSelect,
    { horizontal = false, disabled = false } = {}) {
  return {
    kind: "radio", id, label, options, selected, horizontal, disabled,
    handlers: { select: onSelect },
  };
}

export const focus = (id) => ({ focus: id });
export const quit = () => ({ quit: true });
export class BridgeError extends Error {}

function send(stream, message) {
  stream.write(JSON.stringify(message) + "\n");
}

class Mount {
  handlers = new Map();

  constructor(view) {
    this.view = view;
  }

  encode({ handlers, children, ...node }) {
    if (handlers) this.handlers.set(node.id, handlers);
    if (children) node.children = children.map((child) => this.encode(child));
    return node;
  }

  respond(stream, event) {
    let effect;
    if (event) {
      const handler = this.handlers.get(event.id)[event.event];
      effect = event.event === "press" ? handler() : handler(event.value);
      if (typeof effect?.then === "function") {
        throw new BridgeError("event handlers must be synchronous");
      }
    }
    if (effect?.quit) {
      send(stream, { op: "quit" });
      return;
    }
    this.handlers.clear();
    send(stream, { op: "view", root: this.encode(this.view()), focus: effect?.focus });
  }
}

export async function run(view) {
  if (process.env.LIPAN_BRIDGE_NATIVE !== "1") {
    throw new BridgeError("launch with lipan-bridge run node app.mjs");
  }
  const binaryVersion = process.env.LIPAN_BRIDGE_VERSION;
  if (binaryVersion && binaryVersion !== VERSION) {
    throw new BridgeError(
      `bridge version mismatch: binary is ${binaryVersion}, client is ${VERSION}`,
    );
  }
  const app = new Mount(view);
  const input = createInterface({ input: process.stdin });
  try {
    app.respond(process.stdout);
    for await (const line of input) app.respond(process.stdout, JSON.parse(line));
  } finally {
    input.close();
  }
}

class Frame {
  constructor(reply) {
    Object.assign(this, reply);
  }

  control(id) {
    const control = this.controls.find((item) => item.id === id);
    if (!control) throw new BridgeError("unknown control " + id);
    return control;
  }
}

export class Session {
  #app;
  #child;
  #lines;
  #exit;
  #busy = false;
  #closed = false;
  #frame;

  static async open(view, width = 80, height = 24) {
    const binary = process.env.LIPAN_BRIDGE || "lipan-bridge";
    const child = spawn(binary, ["offscreen"], {
      stdio: ["pipe", "pipe", "inherit"],
    });
    try {
      await once(child, "spawn");
    } catch (error) {
      if (error?.code === "ENOENT") {
        throw new BridgeError(
          `lipan-bridge executable not found (${binary}); install lipan-bridge ${VERSION} or set LIPAN_BRIDGE`,
        );
      }
      throw error;
    }
    const session = new Session(view, child);
    await session.#step({ width, height, client_version: VERSION });
    return session;
  }

  constructor(view, child) {
    this.#app = new Mount(view);
    this.#child = child;
    this.#exit = once(child, "close");
    this.#lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
    // A rejected request can close the read end while a view is flushing.
    // The response or EOF reports the error through the awaited operation.
    child.stdin.on("error", () => child.stdin.destroy());
  }

  get frame() { return this.#frame; }
  get closed() { return this.#closed; }

  async close() {
    if (!this.#closed) {
      this.#closed = true;
      this.#child.stdin.end('{"op":"close"}\n');
    }
    await this.#exit;
  }

  async #step(action) {
    if (this.#closed || this.#busy) {
      throw new BridgeError("session is closed or already processing an action");
    }
    this.#busy = true;
    const writer = this.#child.stdin;
    try {
      send(writer, action);
      if (!action.op) this.#app.respond(writer);
      for (;;) {
        const { value, done } = await this.#lines.next();
        if (done) throw new BridgeError("unexpected end of bridge output");
        const reply = JSON.parse(value);
        if (reply.event) {
          this.#app.respond(writer, reply);
        } else if (reply.error) {
          throw new BridgeError(reply.error);
        } else if (reply.quit) {
          await this.close();
          return this.frame;
        } else {
          this.#frame = new Frame(reply);
          return this.frame;
        }
      }
    } catch (error) {
      await this.close();
      throw error;
    } finally {
      this.#busy = false;
    }
  }

  focus(id) { return this.#step({ op: "focus", id }); }
  click(id) { return this.#step({ op: "click", id }); }
  hover(id) { return this.#step({ op: "hover", id }); }
  key(key) { return this.#step({ op: "key", key }); }
  typeText(text) { return this.#step({ op: "type", text }); }
  resize(width, height) { return this.#step({ op: "resize", width, height }); }
}

export async function render(view, width, height) {
  const session = await Session.open(view, width, height);
  await session.close();
  return session.frame;
}

function encodeTree(node, handlers) {
  const { handlers: nodeHandlers, children, ...props } = node;
  if (nodeHandlers) handlers.set(props.id, nodeHandlers);
  if (children) props.children = children.map((child) => encodeTree(child, handlers));
  return props;
}

function redirectConsoleToStderr() {
  const errConsole = new Console(process.stderr, process.stderr);
  for (const method of ["log", "info", "debug", "warn", "dir", "table", "trace"]) {
    console[method] = errConsole[method].bind(errConsole);
  }
}

export async function connect() {
  redirectConsoleToStderr();
  const out = process.stdout;
  out.on("error", () => {});

  const rl = createInterface({ input: process.stdin });
  const lines = rl[Symbol.asyncIterator]();
  const first = await lines.next();
  if (first.done) {
    rl.close();
    throw new BridgeError("stdin closed before init handshake");
  }
  const init = JSON.parse(first.value);
  if (init?.op !== "init" || init?.protocol !== PROTOCOL_VERSION) {
    rl.close();
    throw new BridgeError(
      `unsupported protocol handshake: expected init protocol ${PROTOCOL_VERSION}`,
    );
  }

  let closed = false;
  const write = (message) => {
    if (!closed) {
      send(out, message);
    }
  };
  write({ op: "ready", protocol: PROTOCOL_VERSION });

  const surfaces = new Map();
  const messageHandlers = [];
  // Messages that arrive before the first handler. The host cannot know when setup is done.
  const earlyMessages = [];
  const dispatch = (handler, msg) => {
    Promise.resolve()
      .then(() => handler(msg.name, msg.data))
      .catch((error) => console.error(error));
  };

  const drawSurface = (name, entry) => {
    try {
      const nextHandlers = new Map();
      const root = encodeTree(entry.view(), nextHandlers);
      entry.handlers = nextHandlers;
      write({ op: "view", surface: name, ack: entry.lastAck, root });
    } catch (error) {
      console.error(error);
    }
  };

  const app = {
    host: init.host,
    settings: init.settings,
    surface(name, view) {
      const entry = { view, handlers: new Map(), lastAck: 0, chain: Promise.resolve() };
      surfaces.set(name, entry);
      drawSurface(name, entry);
    },
    redraw(name) {
      const entry = surfaces.get(name);
      if (!entry) return;
      drawSurface(name, entry);
    },
    removeSurface(name) {
      const entry = surfaces.get(name);
      surfaces.delete(name);
      write({ op: "view", surface: name, ack: entry?.lastAck ?? 0, root: null });
    },
    onMessage(handler) {
      messageHandlers.push(handler);
      for (const msg of earlyMessages.splice(0)) dispatch(handler, msg);
    },
    send(name, data = null) {
      write({ op: "message", name, data });
    },
  };

  (async () => {
    try {
      for (;;) {
        const { value, done } = await lines.next();
        if (done) break;
        let msg;
        try {
          msg = JSON.parse(value);
        } catch (error) {
          console.error(error);
          continue;
        }
        if (msg.op === "event") {
          const entry = surfaces.get(msg.surface);
          if (!entry) continue;
          const seq = typeof msg.seq === "number" ? msg.seq : entry.lastAck;
          entry.chain = entry.chain.then(async () => {
            if (surfaces.get(msg.surface) !== entry) return;
            try {
              const handler = entry.handlers.get(msg.id)?.[msg.event];
              if (handler) {
                await (msg.event === "press" ? handler() : handler(msg.value));
              }
            } catch (error) {
              console.error(error);
            } finally {
              if (seq > entry.lastAck) entry.lastAck = seq;
              if (surfaces.get(msg.surface) === entry) {
                drawSurface(msg.surface, entry);
              }
            }
          });
        } else if (msg.op === "message") {
          for (const handler of messageHandlers) dispatch(handler, msg);
          if (messageHandlers.length === 0) {
            if (earlyMessages.length === 256) earlyMessages.shift();
            earlyMessages.push(msg);
          }
        }
      }
    } finally {
      closed = true;
      rl.close();
      process.exit(0);
    }
  })();

  return app;
}
