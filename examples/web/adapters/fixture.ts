import { createElement, StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { createComponent, createSignal } from "solid-js";
import { render } from "solid-js/web";
import { LipanTerminal as ReactTerminal } from "@tui-lipan/web/react";
import { LipanTerminal as SolidTerminal } from "@tui-lipan/web/solid";
import init, { WebHelloHandle } from "../hello/pkg/tui_lipan_web_hello.js";

await init();

const root = document.getElementById("root")!;
const live = new Set<WebHelloHandle>();
const keys: string[] = [];

class Counter extends WebHelloHandle {
  constructor(...args: ConstructorParameters<typeof WebHelloHandle>) {
    super(...args);
    live.add(this);
  }

  increment() {
    this.on_key_down(new KeyboardEvent("keydown", { key: "+" }));
  }

  override on_key_down(event: KeyboardEvent) {
    keys.push(event.key);
    super.on_key_down(event);
  }

  override on_mouse(...args: Parameters<WebHelloHandle["on_mouse"]>) {
    root.dataset.mouse = args.slice(2, 4).join(",");
    super.on_mouse(...args);
  }

  override prime_clipboard_text(text: string) {
    root.dataset.paste = text;
    super.prime_clipboard_text(text);
  }

  override free() {
    live.delete(this);
    super.free();
  }
}

class Fresh extends Counter {}

function react() {
  const tree = createRoot(root);
  function show(narrow: boolean, handle = Counter) {
    tree.render(createElement(StrictMode, null, createElement(ReactTerminal<Counter>, {
      handle,
      className: narrow ? "small" : "large",
      update: app => { if (narrow) app.increment(); },
    })));
  }
  show(false);
  return { shrink: () => show(true), replace: () => show(false, Fresh), unmount: () => tree.unmount() };
}

function solid() {
  const [mode, setMode] = createSignal(0);
  const narrow = () => mode() === 1;
  const unmount = render(() => createComponent(SolidTerminal<Counter>, {
    get handle() { return mode() === 2 ? Fresh : Counter; },
    get className() { return narrow() ? "small" : "large"; },
    update: app => { if (narrow()) app.increment(); },
  }), root);
  return { shrink: () => setMode(1), replace: () => setMode(2), unmount };
}

Object.assign(window, location.search === "?react" ? react() : solid(), {
  handles: () => live.size,
  keys,
});
