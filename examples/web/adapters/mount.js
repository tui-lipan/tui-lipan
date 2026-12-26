import { Terminal } from "@xterm/xterm/lib/xterm.mjs";
import { FitAddon } from "@xterm/addon-fit/lib/addon-fit.mjs";
import { parseSgrMouse } from "../shared/sgr_mouse.js";

// Each component owns one xterm and one wasm-bindgen handle. The page owns
// WASM initialization so a pending download can never mount into a stale ref.
export function mount(element, Handle) {
  const term = new Terminal({ fontFamily: "monospace", screenReaderMode: true });
  const fit = new FitAddon();
  let app;
  let frame;
  const observer = new ResizeObserver(() => {
    cancelAnimationFrame(frame);
    frame = requestAnimationFrame(() => fit.fit());
  });

  // Read only the paste the browser delivered to this terminal. No permission
  // prompt or promise which might complete after a route change.
  function paste(event) {
    if (!event.clipboardData) return;
    event.preventDefault();
    event.stopPropagation();
    app.prime_clipboard_text(event.clipboardData.getData("text/plain"));
    app.on_key_down(new KeyboardEvent("keydown", { key: "v", ctrlKey: true }));
  }

  // WebTerminal accepts one Unicode scalar per character key. Let the IME
  // consume its own candidate-selection keys and forward only committed text.
  function commit(event) {
    for (const key of event.data) {
      app.on_key_down(new KeyboardEvent("keydown", { key }));
    }
  }

  function dispose() {
    observer.disconnect();
    cancelAnimationFrame(frame);
    element.removeEventListener("compositionend", commit);
    element.removeEventListener("paste", paste, true);
    try {
      app?.free();
    } finally {
      term.dispose();
    }
  }

  try {
    term.loadAddon(fit);
    term.open(element);
    fit.fit();
    app = new Handle(term, term.cols, term.rows);

    if (app.prime_clipboard_text) element.addEventListener("paste", paste, true);
    element.addEventListener("compositionend", commit);
    term.attachCustomKeyEventHandler(event => {
      if (event.type !== "keydown") return true;
      if (event.isComposing || event.keyCode === 229) return false;
      if (event.defaultPrevented || event.key === "Tab") return false;
      const key = event.key;
      if ((event.ctrlKey || event.metaKey || event.altKey) && ["+", "=", "-", "_"].includes(key)) {
        return false;
      }
      const pasting = ((event.ctrlKey || event.metaKey) && key.toLowerCase() === "v") ||
        (event.shiftKey && key === "Insert");
      if (!pasting || !app.prime_clipboard_text) app.on_key_down(event);
      return false;
    });
    term.onData(data => {
      const m = parseSgrMouse(data);
      if (m && app.on_mouse) {
        app.on_mouse(m.x, m.y, m.button, m.phase, m.isWheel, m.shift, m.alt, m.ctrl);
      }
    });
    term.onResize(({ cols, rows }) => app.resize(cols, rows));
    observer.observe(element);
    return { app, dispose };
  } catch (error) {
    dispose();
    throw error;
  }
}
