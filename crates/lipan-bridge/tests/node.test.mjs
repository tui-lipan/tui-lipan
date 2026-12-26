import assert from "node:assert/strict";
import test from "node:test";
import {
  BridgeError, Session, button, column, focus, inputField, quit, render, slider, tabs, text,
} from "../node/lipan.mjs";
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
