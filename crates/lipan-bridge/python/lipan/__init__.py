"""Declarative tui-lipan components for Python 3.10+."""

from __future__ import annotations

import asyncio
import inspect
import json
import math
import os
import queue
import subprocess
import sys
import threading
import traceback
from collections import deque
from collections.abc import Awaitable, Callable, Iterator
from dataclasses import dataclass, field
from typing import IO, Any, Literal, TypeAlias, final

__version__ = "0.65.0"
_PROTOCOL_VERSION = 1

__all__ = [
    "BridgeError",
    "Component",
    "Control",
    "Effect",
    "Element",
    "EmbeddedApp",
    "Focus",
    "Frame",
    "Quit",
    "Session",
    "Tone",
    "__version__",
    "button",
    "checkbox",
    "column",
    "connect",
    "input_field",
    "number_input",
    "progress",
    "radio",
    "render",
    "row",
    "run",
    "select",
    "slider",
    "tabs",
    "text",
    "text_area",
]


@dataclass(frozen=True)
class Focus:
    """Return from a handler to move focus after the new view mounts."""

    id: str


@dataclass(frozen=True)
class Quit:
    """Return from a handler to finish the application."""


Effect: TypeAlias = Focus | Quit | None
_HandlerResult: TypeAlias = Effect | Awaitable[Effect]
_Handler: TypeAlias = Callable[..., _HandlerResult]
Tone: TypeAlias = Literal["muted", "accent", "success", "warning", "error"]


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


def text(
    value: str,
    *,
    bold: bool = False,
    color: str | None = None,
    tone: Tone | None = None,
) -> Element:
    return Element({"kind": "text", "value": value, "bold": bold, "color": color, "tone": tone})


def progress(
    value: float,
    *,
    label: str | None = None,
    tone: Tone | None = None,
) -> Element:
    """Single-line progress bar for values in 0..1."""
    if not math.isfinite(value):
        raise BridgeError("progress value must be finite")
    return Element({"kind": "progress", "value": value, "label": label, "tone": tone})


def button(
    id: str, label: str, on_press: Callable[[], _HandlerResult], *, disabled: bool = False
) -> Element:
    return Element(
        {"kind": "button", "id": id, "label": label, "disabled": disabled},
        _handlers={"press": on_press},
    )


def checkbox(
    id: str,
    label: str,
    checked: bool,
    on_toggle: Callable[[bool], _HandlerResult],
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
    on_select: Callable[[str], _HandlerResult],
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
    on_change: Callable[[float], _HandlerResult],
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
    on_change: Callable[[str], _HandlerResult],
    *,
    on_submit: Callable[[str], _HandlerResult] | None = None,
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


def text_area(
    id: str,
    label: str,
    value: str,
    on_change: Callable[[str], _HandlerResult],
    *,
    placeholder: str = "",
    rows: int | None = None,
    wrap: bool = True,
    border: bool = True,
    read_only: bool = False,
    disabled: bool = False,
) -> Element:
    """Multi-line controlled text editor."""
    return Element(
        {
            "kind": "textarea",
            "id": id,
            "label": label,
            "value": value,
            "placeholder": placeholder,
            "rows": rows,
            "wrap": wrap,
            "border": border,
            "read_only": read_only,
            "disabled": disabled,
        },
        _handlers={"change": on_change},
    )


def number_input(
    id: str,
    label: str,
    value: float | None,
    on_change: Callable[[float | None], _HandlerResult],
    *,
    min: float | None = None,
    max: float | None = None,
    step: float = 1,
    placeholder: str = "",
    required: bool = False,
    disabled: bool = False,
) -> Element:
    """Editable numeric field that validates and commits on Enter, blur or stepping."""
    for number in (value, min, max, step):
        if number is not None and not math.isfinite(number):
            raise BridgeError("number_input values, bounds and step must be finite")
    return Element(
        {
            "kind": "number",
            "id": id,
            "label": label,
            "value": value,
            "min": min,
            "max": max,
            "step": step,
            "placeholder": placeholder,
            "required": required,
            "disabled": disabled,
        },
        _handlers={"number": on_change},
    )


def select(
    id: str,
    label: str,
    options: list[str] | tuple[str, ...],
    selected: str | None,
    on_select: Callable[[str], _HandlerResult],
    *,
    placeholder: str = "Select...",
    disabled: bool = False,
) -> Element:
    """Dropdown picker with unique option labels."""
    return Element(
        {
            "kind": "select",
            "id": id,
            "label": label,
            "options": options,
            "selected": selected,
            "placeholder": placeholder,
            "disabled": disabled,
        },
        _handlers={"select": on_select},
    )


def radio(
    id: str,
    label: str,
    options: list[str] | tuple[str, ...],
    selected: str | None,
    on_select: Callable[[str], _HandlerResult],
    *,
    horizontal: bool = False,
    disabled: bool = False,
) -> Element:
    """Single-choice radio group with unique option labels."""
    return Element(
        {
            "kind": "radio",
            "id": id,
            "label": label,
            "options": options,
            "selected": selected,
            "horizontal": horizontal,
            "disabled": disabled,
        },
        _handlers={"select": on_select},
    )


@dataclass(frozen=True)
class Control:
    id: str
    role: Literal[
        "button",
        "checkbox",
        "textbox",
        "textarea",
        "spinbutton",
        "slider",
        "tablist",
        "combobox",
        "radiogroup",
    ]
    name: str
    enabled: bool
    focused: bool
    checked: bool | None
    x: int
    y: int
    width: int
    height: int
    invalid: bool = False
    expanded: bool | None = None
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

    def response(self, event: dict[str, Any] | None = None) -> dict[str, object]:
        effect: _HandlerResult = None
        if event is not None:
            handler = self.handlers[event["id"], event["event"]]
            effect = handler(event["value"]) if "value" in event else handler()
            if inspect.isawaitable(effect):
                raise BridgeError("event handlers must be synchronous")
        if isinstance(effect, Quit):
            return {"op": "quit"}
        self.handlers.clear()
        return {
            "op": "view",
            "root": self.encode(self.view()),
            "focus": effect.id if isinstance(effect, Focus) else None,
        }


def run(view: Component) -> None:
    """Run under 'lipan-bridge run python3 app.py'. Stdout belongs to the bridge."""
    if os.environ.get("LIPAN_BRIDGE_NATIVE") != "1":
        raise BridgeError("launch with lipan-bridge run python3 app.py")
    binary_version = os.environ.get("LIPAN_BRIDGE_VERSION")
    if binary_version and binary_version != __version__:
        raise BridgeError(
            f"bridge version mismatch: binary is {binary_version}, client is {__version__}"
        )
    app = _Mount(view)
    _send(sys.stdout.buffer, app.response())
    for line in sys.stdin.buffer:
        _send(sys.stdout.buffer, app.response(json.loads(line)))


@final
class Session:
    """Persistent offscreen component. Use as a context manager."""

    frame: Frame

    def __init__(self, view: Component, width: int = 80, height: int = 24) -> None:
        self._app = _Mount(view)
        binary = os.environ.get("LIPAN_BRIDGE", "lipan-bridge")
        try:
            self._process = subprocess.Popen(
                [binary, "offscreen"],
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
            )
        except FileNotFoundError as error:
            raise BridgeError(
                f"lipan-bridge executable not found ({binary!r}); "
                f"install lipan-bridge {__version__} or set LIPAN_BRIDGE"
            ) from error
        self.closed = False
        self._busy = False
        self._step(width=width, height=height, client_version=__version__)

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
                view = self._app.response()
                try:
                    _send(writer, view)
                except BrokenPipeError:
                    # An invalid size or mismatched binary can reject the
                    # handshake before the view is ready. Read its error below.
                    pass
            for line in reader:
                reply = json.loads(line)
                if "event" in reply:
                    _send(writer, self._app.response(reply))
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


def _encode_tree(node: Element, handlers: dict[tuple[str, str], _Handler]) -> dict[str, object]:
    props = node._props.copy()
    if props["kind"] == "stack":
        props["children"] = [_encode_tree(child, handlers) for child in node._children]
    for name, handler in node._handlers.items():
        handlers[str(props["id"]), name] = handler
    return props


def _run_maybe_async(result: Any) -> None:
    if inspect.isawaitable(result):
        async def _consume(awaitable: Awaitable[Any]) -> None:
            await awaitable

        asyncio.run(_consume(result))


def _read_lines(fd: int) -> Iterator[bytes]:
    # Unbuffered on purpose: a daemon thread blocked in a buffered read of stdin holds its lock, and
    # Python aborts when it cannot take that lock at exit.
    pending = b""
    while chunk := os.read(fd, 65536):
        *lines, pending = (pending + chunk).split(b"\n")
        yield from lines
    if pending:
        yield pending


class _SurfaceEntry:
    def __init__(self, view: Component) -> None:
        self.view = view
        self.handlers: dict[tuple[str, str], _Handler] = {}
        self.last_ack = 0
        self.events: queue.Queue[dict[str, Any] | None] = queue.Queue()
        self.lock = threading.Lock()


@final
class EmbeddedApp:
    """Embedded extension handle returned by :func:`connect`."""

    def __init__(
        self,
        host: dict[str, str],
        settings: Any,
        proto_in: Iterator[bytes],
        proto_out: IO[bytes],
    ) -> None:
        self.host = host
        self.settings = settings
        self.closed = False
        self._in = proto_in
        self._out = proto_out
        self._write_lock = threading.Lock()
        self._state_lock = threading.Lock()
        self._surfaces: dict[str, _SurfaceEntry] = {}
        self._message_queues: list[queue.Queue[tuple[str, Any]]] = []
        # Messages that arrive before the first handler. The host cannot know when setup is done.
        self._early_messages: deque[tuple[str, Any]] = deque(maxlen=256)
        self._reader = threading.Thread(
            target=self._read_loop,
            name="lipan-embed-stdin",
            daemon=True,
        )
        self._reader.start()

    def _write(self, message: dict[str, object]) -> None:
        with self._write_lock:
            if self.closed:
                return
            try:
                _send(self._out, message)
            except BrokenPipeError:
                self.closed = True

    def _draw_surface(self, name: str, entry: _SurfaceEntry) -> None:
        try:
            with entry.lock:
                next_handlers: dict[tuple[str, str], _Handler] = {}
                root = _encode_tree(entry.view(), next_handlers)
                entry.handlers = next_handlers
                ack = entry.last_ack
            self._write({"op": "view", "surface": name, "ack": ack, "root": root})
        except Exception:
            traceback.print_exc(file=sys.stderr)

    def _surface_worker(self, name: str, entry: _SurfaceEntry) -> None:
        while True:
            event = entry.events.get()
            if event is None:
                return
            with self._state_lock:
                if self._surfaces.get(name) is not entry:
                    return
            seq_val = event.get("seq")
            seq = seq_val if isinstance(seq_val, int) else entry.last_ack
            try:
                with entry.lock:
                    handler = entry.handlers.get((str(event["id"]), str(event["event"])))
                if handler is not None:
                    result = handler(event["value"]) if "value" in event else handler()
                    _run_maybe_async(result)
            except Exception:
                traceback.print_exc(file=sys.stderr)
            finally:
                with entry.lock:
                    if seq > entry.last_ack:
                        entry.last_ack = seq
                with self._state_lock:
                    still_mounted = self._surfaces.get(name) is entry
                if still_mounted:
                    self._draw_surface(name, entry)

    def surface(self, name: str, view: Component) -> None:
        entry = _SurfaceEntry(view)
        with self._state_lock:
            old = self._surfaces.get(name)
            self._surfaces[name] = entry
        if old is not None:
            old.events.put(None)
        worker = threading.Thread(
            target=self._surface_worker,
            args=(name, entry),
            name=f"lipan-surface-{name}",
            daemon=True,
        )
        worker.start()
        self._draw_surface(name, entry)

    def redraw(self, name: str) -> None:
        with self._state_lock:
            entry = self._surfaces.get(name)
        if entry is None:
            return
        self._draw_surface(name, entry)

    def remove_surface(self, name: str) -> None:
        with self._state_lock:
            entry = self._surfaces.pop(name, None)
        ack = 0
        if entry is not None:
            entry.events.put(None)
            with entry.lock:
                ack = entry.last_ack
        self._write({"op": "view", "surface": name, "ack": ack, "root": None})

    def on_message(self, handler: Callable[[str, Any], Any]) -> None:
        """Handle host messages one at a time, in order. Start a thread for slow work.

        The first handler also receives the messages that arrived before it was registered.
        """
        messages: queue.Queue[tuple[str, Any]] = queue.Queue()
        with self._state_lock:
            while self._early_messages:
                messages.put(self._early_messages.popleft())
            self._message_queues.append(messages)
        threading.Thread(
            target=self._message_worker,
            args=(handler, messages),
            name="lipan-messages",
            daemon=True,
        ).start()

    def send(self, name: str, data: Any = None) -> None:
        self._write({"op": "message", "name": name, "data": data})

    def wait(self) -> None:
        """Run until the host closes the connection. End the script with this call."""
        self._reader.join()

    def _message_worker(
        self, handler: Callable[[str, Any], Any], messages: queue.Queue[tuple[str, Any]]
    ) -> None:
        while True:
            name, data = messages.get()
            try:
                _run_maybe_async(handler(name, data))
            except Exception:
                traceback.print_exc(file=sys.stderr)

    def _read_loop(self) -> None:
        try:
            for raw in self._in:
                try:
                    msg = json.loads(raw)
                except Exception:
                    traceback.print_exc(file=sys.stderr)
                    continue
                op = msg.get("op")
                if op == "event":
                    surface_name = msg.get("surface")
                    if not isinstance(surface_name, str):
                        continue
                    with self._state_lock:
                        entry = self._surfaces.get(surface_name)
                    if entry is not None:
                        entry.events.put(msg)
                elif op == "message":
                    msg_name = msg.get("name")
                    if not isinstance(msg_name, str):
                        continue
                    msg_data = msg.get("data")
                    with self._state_lock:
                        for messages in self._message_queues:
                            messages.put((msg_name, msg_data))
                        if not self._message_queues:
                            self._early_messages.append((msg_name, msg_data))
        finally:
            self.closed = True
            with self._state_lock:
                entries = list(self._surfaces.values())
            for entry in entries:
                entry.events.put(None)


def connect() -> EmbeddedApp:
    """Connect to a host embedding this extension. Redirects stdout prints to stderr."""
    proto_out = sys.stdout.buffer
    proto_in = _read_lines(sys.stdin.fileno())
    sys.stdout = sys.stderr

    raw = next(proto_in, None)
    if raw is None:
        raise BridgeError("stdin closed before init handshake")
    init = json.loads(raw)
    if init.get("op") != "init" or init.get("protocol") != _PROTOCOL_VERSION:
        raise BridgeError(
            f"unsupported protocol handshake: expected init protocol {_PROTOCOL_VERSION}"
        )
    _send(proto_out, {"op": "ready", "protocol": _PROTOCOL_VERSION})
    host = init.get("host")
    if not isinstance(host, dict):
        host = {}
    return EmbeddedApp(host=host, settings=init.get("settings"), proto_in=proto_in, proto_out=proto_out)
