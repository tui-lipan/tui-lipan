import { Session, button, column, row, text } from "../node/lipan.mjs";

let count = 0;
const counter = () => column([
  text(`Count: ${count}`, { bold: true }),
  row([
    button("minus", "−", () => { count--; }),
    button("plus", "+", () => { count++; }),
  ]),
]);

const session = await Session.open(counter, 24, 3);
try {
  await session.click("plus");
  await session.key("enter");
  console.log(session.frame.text);
} finally {
  await session.close();
}
