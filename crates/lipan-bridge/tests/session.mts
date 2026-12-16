import {
  type Component, type Frame, Session, button, checkbox, column, focus,
  inputField, quit, render, row, text,
} from "../node/lipan.mjs";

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
