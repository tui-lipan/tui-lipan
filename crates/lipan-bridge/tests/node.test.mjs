import assert from "node:assert/strict";
import test from "node:test";
import {
  BridgeError, Session, button, column, inputField, quit, render, text,
} from "../node/lipan.mjs";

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
