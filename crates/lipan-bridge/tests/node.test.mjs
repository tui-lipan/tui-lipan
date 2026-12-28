import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { createInterface } from "node:readline";
import test from "node:test";
import { fileURLToPath } from "node:url";
import {
  BridgeError, Session, VERSION, button, column, focus, inputField, numberInput,
  progress, quit, radio, render, select, slider, tabs, text, textArea,
} from "../node/lipan.mjs";
import formScenario from "./form.json" with { type: "json" };
import scenario from "./mixer.json" with { type: "json" };

test("shared mixer", async () => {
  let selected = "Master";
  let gain = 0;
  const events = [];
  const channels = ["Master", "音楽", "Voice"];
  const app = await Session.open(() => column([
    tabs("channel", "Channel", channels, selected, (channel) => {
      events.push(channel);
      if (selected === "Master") channels.shift();
      selected = channel;
      return focus("gain");
    }),
    slider("gain", "Gain", gain, (value) => {
      events.push(value);
      gain = value;
    }, { min: -1, max: 1, step: 0.25, disabled: selected === "Master" }),
    button("quit", "Quit", quit),
  ]), 32, 5);
  try {
    assert.equal(app.frame.control("channel").role, "tablist");
    assert.equal(app.frame.control("gain").role, "slider");
    for (const step of scenario.steps) {
      if (step.width) await app.resize(step.width, 5);
      else if (step.click) await app.click(step.click);
      else await app.key(step.key);
      const { frame } = app;
      assert.equal(frame.control(step.focus).focused, true);
      assert.equal(frame.control("channel").value, step.selected);
      assert.equal(frame.control("gain").value, step.gain);
      assert.equal(frame.control("gain").enabled, step.selected !== "Master");
    }
    assert.deepEqual(events, scenario.events);
  } finally {
    await app.close();
  }
});

test("shared form controls", async () => {
  assert.ok(VERSION);
  let notes = "";
  let qty = 2;
  let size = null;
  let priority = "Low";
  const events = [];
  const app = await Session.open(() => column([
    textArea("notes", "Notes", notes, (value) => {
      notes = value;
      events.push(["notes", value]);
    }, { placeholder: "Details", rows: 2 }),
    numberInput("qty", "Quantity", qty, (value) => {
      qty = value;
      events.push(["qty", value]);
    }, { min: 1, max: 10, step: 1 }),
    select("size", "Size", ["Small", "Medium", "Large"], size, (value) => {
      size = value;
      events.push(["size", value]);
    }, { placeholder: "Size" }),
    radio("priority", "Priority", ["Low", "Normal", "High"], priority, (value) => {
      priority = value;
      events.push(["priority", value]);
    }, { horizontal: true }),
    button("reset", "Reset", () => {
      notes = "";
      qty = 1;
      size = "Small";
      priority = "Low";
      events.push(["reset", null]);
      return focus("qty");
    }),
  ]), 44, 18);
  try {
    assert.equal(app.frame.control("notes").role, "textarea");
    assert.equal(app.frame.control("notes").value, undefined);
    assert.equal(app.frame.control("qty").role, "spinbutton");
    assert.equal(app.frame.control("size").role, "combobox");
    assert.equal(app.frame.control("priority").role, "radiogroup");
    for (const step of formScenario.steps) {
      if (step.focus) await app.focus(step.focus);
      else if (step.click) await app.click(step.click);
      else if (step.type !== undefined) await app.typeText(step.type);
      else if (step.width) await app.resize(step.width, 18);
      else await app.key(step.key);
      const { frame } = app;
      if (step.focused) assert.equal(frame.control(step.focused).focused, true);
      assert.equal(notes, step.notes);
      assert.equal(frame.control("notes").value, undefined);
      assert.equal(frame.control("qty").value, step.qty);
      assert.equal(frame.control("qty").invalid, step.invalid);
      assert.equal(frame.control("size").value, step.size);
      assert.equal(frame.control("size").expanded, step.expanded);
      assert.equal(frame.control("priority").value, step.priority);
    }
    assert.deepEqual(events, formScenario.events);
  } finally {
    await app.close();
  }
});

test("each view replaces callbacks, including recycled IDs", async () => {
  const seen = [];
  let generation = 0;
  const view = () => {
    const current = generation++;
    return button("next", "Next", () => { seen.push(current); });
  };
  const app = await Session.open(view);
  try {
    await app.focus("next");
    await app.key("enter");
    await app.key("space");
    assert.deepEqual(seen, [0, 1]);
  } finally {
    await app.close();
  }
  await assert.rejects(app.click("next"), BridgeError);
});

test("reports invalid controls and invalid actions, with no pending reader", async () => {
  await assert.rejects(render(() => button("two words", "No", quit)), BridgeError);
  await assert.rejects(render(() => text("invalid size"), -1), BridgeError);
  const app = await Session.open(() => column([text("empty")]));
  await assert.rejects(app.click("missing"), BridgeError);
  assert.equal(app.closed, true);
});

test("redacts masked fields from text and ANSI", async () => {
  const frame = await render(() => inputField("pin", "PIN", "1357", () => {}, { masked: true }));
  assert.match(frame.text, /••••/);
  assert.doesNotMatch(frame.text + frame.ansi, /1357/);
});

test("a throwing handler rejects the action and closes the process", async () => {
  const app = await Session.open(() => button("save", "Save", () => { throw Error("offline"); }));
  await assert.rejects(app.click("save"), /offline/);
  assert.equal(app.closed, true);
});

test("tone text and progress render and validate", async () => {
  const frame = await render(() => column([
    text("Synced", { tone: "success" }),
    progress(0.75, { label: "75%", tone: "warning" }),
  ]), 30, 4);
  assert.match(frame.text, /Synced/);
  assert.match(frame.text, /75%/);
  await assert.rejects(
    render(() => text("Bad", { color: "#fff", tone: "error" })),
    BridgeError,
  );
  await assert.rejects(
    render(() => progress(1.2)),
    BridgeError,
  );
});

test("connect handles handshake, async handlers, errors, messages and stdin close", async () => {
  const modulePath = fileURLToPath(new URL("../node/lipan.mjs", import.meta.url));
  const script = `
import { connect, column, text, button, progress } from ${JSON.stringify(modulePath)};
const app = await connect();
console.log("debug-to-stderr");
let count = 0;
app.surface("main", () => column([
  text("host:" + app.host.name + " count:" + count, { tone: "accent" }),
  progress(Math.min(1, count / 10), { label: count + "/10", tone: "success" }),
  button("inc", "Inc", async () => {
    await new Promise((r) => setTimeout(r, 10));
    count += 1;
  }),
  button("boom", "Boom", async () => {
    throw new Error("handler-boom");
  }),
]));
app.onMessage(async (name, data) => {
  if (name === "ping") {
    app.send("pong", { seen: data, settings: app.settings });
  } else if (name === "remove") {
    app.removeSurface("main");
  }
});
`;
  const child = spawn(process.execPath, ["--input-type=module", "-e", script], {
    stdio: ["pipe", "pipe", "pipe"],
  });
  let stderr = "";
  child.stderr.setEncoding("utf8");
  child.stderr.on("data", (chunk) => { stderr += chunk; });
  const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  const nextJson = async () => {
    const { value, done } = await lines.next();
    assert.equal(done, false, `stdout closed early; stderr=${stderr}`);
    return JSON.parse(value);
  };

  child.stdin.write(JSON.stringify({
    op: "init", protocol: 1,
    host: { name: "opencode", version: "0.9.0" },
    settings: { flag: true },
  }) + "\n");

  assert.deepEqual(await nextJson(), { op: "ready", protocol: 1 });
  const firstView = await nextJson();
  assert.equal(firstView.op, "view");
  assert.equal(firstView.surface, "main");
  assert.equal(firstView.ack, 0);
  assert.equal(firstView.root.children[0].value, "host:opencode count:0");

  child.stdin.write(JSON.stringify({ op: "event", surface: "main", seq: 1, event: "press", id: "inc" }) + "\n");
  const afterInc = await nextJson();
  assert.equal(afterInc.op, "view");
  assert.equal(afterInc.ack, 1);
  assert.equal(afterInc.root.children[0].value, "host:opencode count:1");

  // Throwing handler logs to stderr and keeps extension running with updated ack.
  child.stdin.write(JSON.stringify({ op: "event", surface: "main", seq: 2, event: "press", id: "boom" }) + "\n");
  const afterBoom = await nextJson();
  assert.equal(afterBoom.op, "view");
  assert.equal(afterBoom.ack, 2);

  child.stdin.write(JSON.stringify({ op: "message", name: "ping", data: { k: 7 } }) + "\n");
  assert.deepEqual(await nextJson(), {
    op: "message", name: "pong", data: { seen: { k: 7 }, settings: { flag: true } },
  });

  child.stdin.write(JSON.stringify({ op: "message", name: "remove", data: null }) + "\n");
  const removed = await nextJson();
  assert.deepEqual(removed, { op: "view", surface: "main", ack: 2, root: null });

  child.stdin.end();
  const [code] = await once(child, "exit");
  assert.equal(code, 0);
  assert.match(stderr, /debug-to-stderr/);
  assert.match(stderr, /handler-boom/);
});

test("messages sent during setup reach the first handler in order", async () => {
  const modulePath = fileURLToPath(new URL("../node/lipan.mjs", import.meta.url));
  const child = spawn(process.execPath, ["--input-type=module", "-e", `
import { connect } from ${JSON.stringify(modulePath)};
const app = await connect();
await new Promise((r) => setTimeout(r, 200));
const seen = [];
app.onMessage((name, data) => {
  seen.push(data);
  if (name === "last") app.send("seen", seen);
});
`], { stdio: ["pipe", "pipe", "inherit"] });
  const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  const write = (message) => child.stdin.write(JSON.stringify(message) + "\n");
  write({ op: "init", protocol: 1, host: { name: "t", version: "1" }, settings: null });
  assert.equal(JSON.parse((await lines.next()).value).op, "ready");
  for (let i = 0; i < 5; i++) write({ op: "message", name: i === 4 ? "last" : "n", data: i });
  assert.deepEqual(JSON.parse((await lines.next()).value).data, [0, 1, 2, 3, 4]);
  child.stdin.end();
});
