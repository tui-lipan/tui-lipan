import { createElement, useEffect, useRef } from "react";
import { mount } from "./mount.js";

export function LipanTerminal({ handle, className, update }) {
  const element = useRef(null);
  const app = useRef(null);
  useEffect(() => {
    const session = mount(element.current, handle);
    app.current = session.app;
    return () => {
      app.current = null;
      session.dispose();
    };
  }, [handle]);
  useEffect(() => {
    update?.(app.current);
  }, [handle, update]);
  return createElement("div", { ref: element, className });
}
