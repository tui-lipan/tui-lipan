"""Declarative tui-lipan components for Python 3.10+."""

from __future__ import annotations

import json
import math
import os
import subprocess
import sys
from collections.abc import Callable
from dataclasses import dataclass, field
from typing import IO, Any, Literal, TypeAlias, final


@dataclass(frozen=True)
class Focus:
    """Return from a handler to move focus after the new view mounts."""

    id: str


@dataclass(frozen=True)
class Quit:
    """Return from a handler to finish the application."""


Effect: TypeAlias = Focus | Quit | None
_Handler: TypeAlias = Callable[..., Effect]


@dataclass(frozen=True)
class Element:
    """Build elements with the stack, text and control functions."""

    _props: dict[str, object]
    _children: tuple[Element, ...] = ()
    _handlers: dict[str, _Handler] = field(default_factory=dict)


Component: TypeAlias = Callable[[], Element]


def column(*children: Element, gap: int = 0, padding: int = 0, border: bool = False) -> Element:
    return Element(
        {"kind": "stack", "horizontal": False, "gap": gap, "padding": padding, "border": border},
        children,
    )


def row(*children: Element, gap: int = 1, padding: int = 0, border: bool = False) -> Element:
    return Element(
        {"kind": "stack", "horizontal": True, "gap": gap, "padding": padding, "border": border},
        children,
    )


def text(value: str, *, bold: bool = False, color: str | None = None) -> Element:
    return Element({"kind": "text", "value": value, "bold": bold, "color": color})


def button(
    id: str, label: str, on_press: Callable[[], Effect], *, disabled: bool = False
) -> Element:
    return Element(
        {"kind": "button", "id": id, "label": label, "disabled": disabled},
        _handlers={"press": on_press},
    )


def checkbox(
    id: str,
    label: str,
    checked: bool,
    on_toggle: Callable[[bool], Effect],
    *,
    disabled: bool = False,
) -> Element:
    return Element(
        {"kind": "checkbox", "id": id, "label": label, "checked": checked, "disabled": disabled},
        _handlers={"toggle": on_toggle},
    )


def tabs(
    id: str,
    label: str,
    items: list[str] | tuple[str, ...],
    selected: str,
    on_select: Callable[[str], Effect],
    *,
    disabled: bool = False,
) -> Element:
    """Select by unique tab label, independent of display order."""
    return Element(
        {
            "kind": "tabs",
            "id": id,
            "label": label,
            "items": items,
            "selected": selected,
            "disabled": disabled,
        },
        _handlers={"select": on_select},
    )


def slider(
    id: str,
    label: str,
    value: float,
    on_change: Callable[[float], Effect],
    *,
    min: float = 0,
    max: float = 100,
    step: float = 1,
    disabled: bool = False,
) -> Element:
    """Adjust a numeric value within an inclusive range."""
    if not all(math.isfinite(n) for n in (value, min, max, step)):
        raise BridgeError("slider values, bounds and step must be finite")
    return Element(
        {
            "kind": "slider",
            "id": id,
            "label": label,
            "value": value,
            "min": min,
            "max": max,
            "step": step,
            "disabled": disabled,
        },
        _handlers={"slide": on_change},
    )


def input_field(
    id: str,
    label: str,
    value: str,
    on_change: Callable[[str], Effect],
    *,
    on_submit: Callable[[str], Effect] | None = None,
    placeholder: str = "",
    masked: bool = False,
    disabled: bool = False,
) -> Element:
    handlers: dict[str, _Handler] = {"change": on_change}
    if on_submit is not None:
        handlers["submit"] = on_submit
    return Element(
        {
            "kind": "input",
            "id": id,
            "label": label,
            "value": value,
            "placeholder": placeholder,
            "submit": on_submit is not None,
            "masked": masked,
            "disabled": disabled,
        },
        _handlers=handlers,
    )


@dataclass(frozen=True)
class Control:
    id: str
    role: Literal["button", "checkbox", "textbox", "slider", "tablist"]
    name: str
    enabled: bool
    focused: bool
    checked: bool | None
    x: int
    y: int
    width: int
    height: int
    value: str | float | None = None


@dataclass(frozen=True)
class Frame:
    width: int
    height: int
    text: str
    ansi: str
    controls: tuple[Control, ...]

    def control(self, id: str) -> Control:
        for control in self.controls:
            if control.id == id:
                return control
        raise KeyError(id)


class BridgeError(RuntimeError):
    """The Rust runner rejected the view or action, or closed its pipe."""


def _send(stream: IO[bytes], message: dict[str, object]) -> None:
    data = json.dumps(message, ensure_ascii=False, separators=(",", ":"), allow_nan=False)
    stream.write(data.encode("utf-8") + b"\n")
    stream.flush()


class _Mount:
    def __init__(self, view: Component) -> None:
        self.view = view
        self.handlers: dict[tuple[str, str], _Handler] = {}

    def encode(self, node: Element) -> dict[str, object]:
        props = node._props.copy()
        if props["kind"] == "stack":
            props["children"] = [self.encode(child) for child in node._children]
        for name, handler in node._handlers.items():
            self.handlers[str(props["id"]), name] = handler
        return props

    def respond(self, stream: IO[bytes], event: dict[str, Any] | None = None) -> None:
        effect = None
        if event is not None:
            handler = self.handlers[event["id"], event["event"]]
            effect = handler(event["value"]) if "value" in event else handler()
        if isinstance(effect, Quit):
            _send(stream, {"op": "quit"})
            return
        self.handlers.clear()
        _send(
            stream,
            {
                "op": "view",
                "root": self.encode(self.view()),
                "focus": effect.id if isinstance(effect, Focus) else None,
            },
        )


def run(view: Component) -> None:
    """Run under 'lipan-bridge run python3 app.py'. Stdout belongs to the bridge."""
    if os.environ.get("LIPAN_BRIDGE_NATIVE") != "1":
        raise BridgeError("launch with lipan-bridge run python3 app.py")
    app = _Mount(view)
    app.respond(sys.stdout.buffer)
    for line in sys.stdin.buffer:
        app.respond(sys.stdout.buffer, json.loads(line))


@final
class Session:
    """Persistent offscreen component. Use as a context manager."""

    frame: Frame

    def __init__(self, view: Component, width: int = 80, height: int = 24) -> None:
        self._app = _Mount(view)
        self._process = subprocess.Popen(
            [os.environ.get("LIPAN_BRIDGE", "lipan-bridge"), "offscreen"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
        )
        self.closed = False
        self._busy = False
        self._step(width=width, height=height)

    def __enter__(self) -> Session:
        return self

    def __exit__(self, *exc: object) -> None:
        self.close()

    def close(self) -> None:
        if self.closed:
            return
        self.closed = True
        # Drain pending output even when a handler raised midway through a reply.
        self._process.communicate(b'{"op":"close"}\n')

    def _step(self, **action: object) -> Frame:
        if self.closed or self._busy:
            raise BridgeError("session is closed or already processing an action")
        self._busy = True
        reader, writer = self._process.stdout, self._process.stdin
        assert reader and writer
        try:
            _send(writer, action)
            if "op" not in action:
                self._app.respond(writer)
            for line in reader:
                reply = json.loads(line)
                if "event" in reply:
                    self._app.respond(writer, reply)
                elif "error" in reply:
                    raise BridgeError(reply["error"])
                elif "quit" in reply:
                    self.close()
                    return self.frame
                else:
                    reply["controls"] = tuple(Control(**item) for item in reply["controls"])
                    self.frame = Frame(**reply)
                    return self.frame
            raise BridgeError("unexpected end of bridge output")
        except BaseException:
            self.close()
            raise
        finally:
            self._busy = False

    def focus(self, id: str) -> Frame:
        return self._step(op="focus", id=id)

    def click(self, id: str) -> Frame:
        return self._step(op="click", id=id)

    def hover(self, id: str) -> Frame:
        return self._step(op="hover", id=id)

    def key(self, key: str) -> Frame:
        return self._step(op="key", key=key)

    def type_text(self, text: str) -> Frame:
        return self._step(op="type", text=text)

    def resize(self, width: int, height: int) -> Frame:
        return self._step(op="resize", width=width, height=height)


def render(view: Component, width: int = 80, height: int = 24) -> Frame:
    """Capture a single frame without a terminal."""
    with Session(view, width, height) as session:
        return session.frame
