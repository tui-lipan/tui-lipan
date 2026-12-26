import { createEffect, createMemo, createRenderEffect, onCleanup } from "solid-js";
import { mount } from "./mount.js";

export function LipanTerminal(props) {
  const element = document.createElement("div");
  createRenderEffect(() => {
    element.className = props.className ?? "";
  });
  const handle = createMemo(() => props.handle);
  createEffect(() => {
    const session = mount(element, handle());
    onCleanup(session.dispose);
    // Keep signal reads inside update independent of the lifetime of the app.
    createEffect(() => props.update?.(session.app));
  });
  return element;
}
