import assert from "node:assert/strict";
import test from "node:test";
import {
  BridgeError, Session, VERSION, button, column, focus, inputField, numberInput,
  quit, radio, render, select, slider, tabs, text, textArea,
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
