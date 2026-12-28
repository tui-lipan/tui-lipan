import {
  type Component, type EmbeddedApp, type Frame, type Tone, Session, VERSION, button, checkbox,
  column, connect, focus, inputField, numberInput, progress, quit, radio, render, row, select,
  slider, tabs, text, textArea,
} from "../node/lipan.mjs";
import formScenario from "./form.json" with { type: "json" };
import scenario from "./mixer.json" with { type: "json" };

function check(ok: boolean, message: string) {
  if (!ok) throw new Error(message);
}

let draft = "";
let preview = "";
let selected = false;
const view: Component = () => column([
  inputField("draft", "New item", draft, (value) => { draft = value; }, {
    onSubmit: (value) => {
      preview = value;
      return focus("select");
    },
  }),
  checkbox("select", "Include", selected, (checked) => { selected = checked; }),
  row([
    button("clear", "Clear", () => { draft = ""; }, { disabled: draft === "" }),
    button("exit", "Quit", quit),
  ]),
  text(selected ? preview : "Nothing selected", { color: "#3e8", bold: true }),
]);

const session = await Session.open(view, 32, 8);
try {
  const first: Frame = session.frame;
  check(!first.control("clear").enabled, "Clear must start disabled");
  check(first.control("draft").name === "New item", "accessible name missing");
  check((await session.key("tab")).control("draft").focused, "Tab missed the input");
  await session.typeText("東京");
  await session.key("left");
  await session.typeText("A");
  check(draft === "東A京", "cursor or edit lost across updates");
  check((await session.key("enter")).control("select").focused, "submit lost focus");
  await session.key("space");
  check(session.frame.control("select").checked === true, "checkbox state stale");
  await session.resize(8, 4);
  const restored = await session.resize(32, 8);
  check(restored.ansi.includes("東A京"), "wide glyph lost");
  check(restored.text === (await render(view, 32, 8)).text, "resize differs from fresh mount");
  await session.hover("clear");
  check(!(await session.click("clear")).control("clear").enabled, "click failed");
  await session.click("exit");
  check(session.closed, "Quit did not close the session");
} finally {
  await session.close();
}

const channels = ["Master", "音楽", "Voice"] as const;
let channel: string = channels[0];
let gain = 0;
const mixer = await Session.open(() => column([
  tabs("channel", "Channel", channel === "Master" ? channels : channels.slice(1), channel, (name) => {
    channel = name;
    return focus("gain");
  }),
  slider("gain", "Gain", gain, (value) => { gain = value; }, {
    min: -1, max: 1, step: 0.25, disabled: channel === "Master",
  }),
  button("quit", "Quit", quit),
]), 32, 5);
try {
  for (const step of scenario.steps) {
    if (step.width !== undefined) await mixer.resize(step.width, 5);
    else if (step.click !== undefined) await mixer.click(step.click);
    else await mixer.key(step.key);
    const { frame } = mixer;
    check(frame.control(step.focus).focused, "unexpected mixer focus");
    check(frame.control("channel").value === step.selected, "stale channel selection");
    check(frame.control("gain").value === step.gain, "wrong slider value");
    check(frame.control("gain").enabled === (step.selected !== "Master"), "gain availability");
  }
} finally {
  await mixer.close();
}

check(VERSION.length > 0, "VERSION missing");
let notes = "";
let qty: number | null = 2;
let size: string | null = null;
let priority: string | null = "Low";
const formEvents: [string, string | number | null][] = [];
const form = await Session.open(() => column([
  textArea("notes", "Notes", notes, (value) => {
    notes = value;
    formEvents.push(["notes", value]);
  }, { placeholder: "Details", rows: 2 }),
  numberInput("qty", "Quantity", qty, (value) => {
    qty = value;
    formEvents.push(["qty", value]);
  }, { min: 1, max: 10, step: 1 }),
  select("size", "Size", ["Small", "Medium", "Large"], size, (value) => {
    size = value;
    formEvents.push(["size", value]);
  }, { placeholder: "Size" }),
  radio("priority", "Priority", ["Low", "Normal", "High"], priority, (value) => {
    priority = value;
    formEvents.push(["priority", value]);
  }, { horizontal: true }),
  button("reset", "Reset", () => {
    notes = "";
    qty = 1;
    size = "Small";
    priority = "Low";
    formEvents.push(["reset", null]);
    return focus("qty");
  }),
]), 44, 18);
try {
  check(form.frame.control("notes").role === "textarea", "textarea role");
  check(form.frame.control("qty").role === "spinbutton", "spinbutton role");
  check(form.frame.control("size").role === "combobox", "combobox role");
  check(form.frame.control("priority").role === "radiogroup", "radiogroup role");
  for (const step of formScenario.steps) {
    if (step.focus !== undefined) await form.focus(step.focus);
    else if (step.click !== undefined) await form.click(step.click);
    else if (step.type !== undefined) await form.typeText(step.type);
    else if (step.width !== undefined) await form.resize(step.width, 18);
    else if (step.key !== undefined) await form.key(step.key);
    const { frame } = form;
    if (step.focused !== undefined) check(frame.control(step.focused).focused, "unexpected form focus");
    check(notes === step.notes, "textarea mismatch");
    check(frame.control("notes").value === undefined, "textarea must not expose value");
    check(frame.control("qty").value === step.qty, "number value mismatch");
    check(frame.control("qty").invalid === step.invalid, "number invalid state mismatch");
    check(frame.control("size").value === step.size, "select value mismatch");
    check(frame.control("size").expanded === step.expanded, "select expanded mismatch");
    check(frame.control("priority").value === step.priority, "radio value mismatch");
  }
  check(
    JSON.stringify(formEvents) === JSON.stringify(formScenario.events),
    `unexpected form events: ${JSON.stringify(formEvents)}`,
  );
} finally {
  await form.close();
}

const tone: Tone = "success";
const tonedFrame = await render(() => column([
  text("Done", { tone }),
  progress(0.5, { label: "50%", tone: "accent" }),
]), 30, 4);
check(tonedFrame.text.includes("Done") && tonedFrame.text.includes("50%"), "tone/progress failed");

const _checkConnectType: () => Promise<EmbeddedApp> = connect;
void _checkConnectType;
