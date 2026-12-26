import { parseSgrMouse } from "./sgr_mouse.js";

// The URL contains only the controls' initial settings. Keys, queries, clipboard
// contents and other interactions with the running app stay out of the link.
function edit(app, configure) {
  const panel = document.querySelector("#settings");
  const fields = [...panel.querySelectorAll("[name]")];
  const status = document.querySelector("#status");
  const copy = document.querySelector("#copy");
  const link = document.querySelector("#link");
  const values = () => fields.map(field => [field.name, field.value]);
  const encode = () => new URLSearchParams(values()).toString();
  const defaults = new URLSearchParams(values());
  const prefix = "#v1&";
  let saveTimer;

  function validationError() {
    // Programmatically assigned values bypass HTML maxlength. Also exclude
    // terminal control sequences, including the C1 variants of ESC sequences.
    for (const field of fields) {
      if (!field.validity.valid) return field.validationMessage;
      const limit = field.type === "number" ? 16 : field.maxLength;
      if (limit >= 0 && field.value.length > limit) return "Shorten this setting.";
      if (/[\x00-\x09\x0b-\x1f\x7f-\x9f]/.test(field.value)) {
        return "Use plain text without control characters.";
      }
    }
    return "";
  }

  function save() {
    clearTimeout(saveTimer);
    const url = new URL(location.href);
    const settings = encode();
    url.hash = settings === defaults.toString() ? "" : prefix + settings;
    if (url.href !== location.href) history.replaceState(null, "", url);
    return url.href;
  }

  function preview() {
    link.hidden = true;
    const error = validationError();
    copy.disabled = Boolean(error);
    status.textContent = error;
    if (error) return false;
    configure(app, Object.fromEntries(values()));
    return true;
  }

  function restore(hash) {
    clearTimeout(saveTimer);
    if (hash.startsWith(prefix) && hash.length <= 16384) {
      const payload = hash.slice(prefix.length);
      const params = new URLSearchParams(payload);
      for (const field of fields) field.value = params.get(field.name) ?? "";
      // Reject missing, duplicate, malformed and unknown fields. Nothing is
      // dispatched to WASM until the entire fragment has passed validation.
      if (encode() === payload && preview()) return;
    }
    for (const field of fields) field.value = defaults.get(field.name);
    preview();
    if (hash) status.textContent = "Invalid example link. Showing the defaults.";
  }

  panel.addEventListener("input", () => {
    clearTimeout(saveTimer);
    if (preview()) saveTimer = setTimeout(save, 350);
  });
  panel.addEventListener("change", () => {
    if (!copy.disabled) save();
  });
  document.querySelector("#reset").addEventListener("click", () => {
    restore("");
    save();
  });
  copy.addEventListener("click", async () => {
    const url = save();
    try {
      await navigator.clipboard.writeText(url);
      status.textContent = "Link copied.";
    } catch {
      status.textContent = "Copy the selected link.";
      link.value = url;
      link.hidden = false;
      link.select();
    }
  });
  window.addEventListener("hashchange", () => restore(location.hash));
  // Enable validation only once the defaults and listeners are in place.
  panel.disabled = false;
  restore(location.hash);
}

export function start(Terminal, FitAddon, Handle, configure) {
  const el = document.getElementById("term");
  const term = new Terminal({
    fontFamily: "monospace",
    screenReaderMode: true,
    theme: { background: "#15141b" },
  });
  const fit = new FitAddon();
  term.loadAddon(fit);
  term.open(el);
  fit.fit();
  const app = new Handle(term, term.cols, term.rows);
  edit(app, configure);

  term.attachCustomKeyEventHandler(event => {
    if (event.type !== "keydown") return true;
    if (event.key === "Tab") return false; // Let focus leave the preview.
    // Leave browser zoom shortcuts alone, including Ctrl+Shift+= and Cmd+-.
    if ((event.ctrlKey || event.altKey || event.metaKey) && ["+", "=", "-", "_"].includes(event.key)) {
      return false;
    }
    const paste = (event.ctrlKey && event.key.toLowerCase() === "v") ||
      (event.shiftKey && event.key === "Insert");
    if (paste && navigator.clipboard?.readText) {
      navigator.clipboard.readText()
        .then(text => app.prime_clipboard_text(text))
        .catch(() => {})
        .finally(() => app.on_key_down(event));
    } else {
      app.on_key_down(event);
    }
    return false;
  });
  term.onData(data => {
    const m = parseSgrMouse(data);
    if (m) app.on_mouse(m.x, m.y, m.button, m.phase, m.isWheel, m.shift, m.alt, m.ctrl);
  });
  term.onResize(({ cols, rows }) => app.resize(cols, rows));
  new ResizeObserver(() => requestAnimationFrame(() => fit.fit())).observe(el);
}
