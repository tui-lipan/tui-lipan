import {
  type Component, button, checkbox, column, focus, inputField, quit, row, run, text,
} from "../node/lipan.mjs";

function greeting(): Component {
  let name = "";
  let loud = false;
  let message = "Enter a name to preview your greeting.";

  function greet() {
    if (name.trim()) {
      message = `Hello, ${name.trim()}!`;
      if (loud) message = message.toUpperCase();
    }
    return focus("name");
  }

  return () => column([
    text("Greeting card", { bold: true, color: "#6ee7cf" }),
    text("Name"),
    inputField("name", "Name", name, (value) => { name = value; }, {
      placeholder: "Ada", onSubmit: greet,
    }),
    checkbox("loud", "Uppercase", loud, (checked) => { loud = checked; }),
    row([
      button("greet", "Greet", greet, { disabled: !name.trim() }),
      button("quit", "Quit", quit),
    ]),
    text(message, { bold: true }),
    text("Tab moves focus. Enter submits. Ctrl+Q quits."),
  ], { padding: 1, border: true });
}

await run(greeting());
