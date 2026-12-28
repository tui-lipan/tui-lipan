import { button, column, connect, progress, row, text } from "../node/lipan.mjs";

const app = await connect();

let paused = false;
let ticks = 0;
let lastNote = "none";

const pad = (n) => String(n).padStart(2, "0");

app.surface("clock", () => {
  const now = new Date();
  const time = `${pad(now.getHours())}:${pad(now.getMinutes())}:${pad(now.getSeconds())}`;
  const sec = now.getSeconds();
  return column([
    text(`Clock (${app.host.name})`, { bold: true, tone: "accent" }),
    text(time, { bold: true }),
    progress(sec / 60, { label: `${pad(sec)}s`, tone: paused ? "muted" : "success" }),
    text(`Host note: ${lastNote}`, { tone: "muted" }),
    row([
      button("toggle", paused ? "Resume" : "Pause", () => {
        paused = !paused;
      }),
      button("ping", "Ping host", () => {
        app.send("ping", { time, ticks });
      }),
    ]),
  ], { gap: 1, padding: 1, border: true });
});

app.onMessage((name, data) => {
  if (name === "note" && typeof data?.text === "string") {
    lastNote = data.text;
    app.redraw("clock");
  }
});

setInterval(() => {
  if (!paused) {
    ticks += 1;
    app.redraw("clock");
  }
}, 1000);
