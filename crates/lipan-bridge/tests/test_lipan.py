import json
import os
import subprocess
import sys
import unittest
from pathlib import Path

from lipan import (
    BridgeError,
    Element,
    Focus,
    Quit,
    Session,
    __version__,
    button,
    checkbox,
    column,
    input_field,
    number_input,
    progress,
    radio,
    render,
    row,
    select,
    slider,
    tabs,
    text,
    text_area,
)


class BindingTests(unittest.TestCase):
    def test_shared_mixer(self) -> None:
        selected = "Master"
        gain = 0.0
        events: list[str | float] = []

        def select(channel: str) -> Focus:
            nonlocal selected
            events.append(channel)
            selected = channel
            return Focus("gain")

        def adjust(value: float) -> None:
            nonlocal gain
            events.append(value)
            gain = value

        def view() -> Element:
            channels = ["Master", "音楽", "Voice"]
            if selected != "Master":
                channels.pop(0)
            return column(
                tabs("channel", "Channel", channels, selected, select),
                slider(
                    "gain", "Gain", gain, adjust, min=-1, max=1, step=0.25,
                    disabled=selected == "Master",
                ),
                button("quit", "Quit", Quit),
            )

        scenario = json.loads(Path(__file__).with_name("mixer.json").read_text(encoding="utf-8"))
        with Session(view, 32, 5) as app:
            self.assertEqual(app.frame.control("channel").role, "tablist")
            self.assertEqual(app.frame.control("gain").role, "slider")
            for step in scenario["steps"]:
                with self.subTest(step=step):
                    if "width" in step:
                        frame = app.resize(step["width"], 5)
                    elif "click" in step:
                        frame = app.click(step["click"])
                    else:
                        frame = app.key(step["key"])
                    self.assertTrue(frame.control(step["focus"]).focused)
                    self.assertEqual(frame.control("channel").value, step["selected"])
                    self.assertEqual(frame.control("gain").value, step["gain"])
                    self.assertEqual(frame.control("gain").enabled, step["selected"] != "Master")
            self.assertEqual(events, scenario["events"])

    def test_shared_form_controls(self) -> None:
        notes = ""
        qty: float | None = 2.0
        size: str | None = None
        priority: str | None = "Low"
        events: list[list[object]] = []

        def on_notes(value: str) -> None:
            nonlocal notes
            notes = value
            events.append(["notes", value])

        def on_qty(value: float | None) -> None:
            nonlocal qty
            qty = value
            events.append(["qty", value])

        def on_size(value: str) -> None:
            nonlocal size
            size = value
            events.append(["size", value])

        def on_priority(value: str) -> None:
            nonlocal priority
            priority = value
            events.append(["priority", value])

        def on_reset() -> Focus:
            nonlocal notes, qty, size, priority
            notes = ""
            qty = 1.0
            size = "Small"
            priority = "Low"
            events.append(["reset", None])
            return Focus("qty")

        def view() -> Element:
            return column(
                text_area("notes", "Notes", notes, on_notes, placeholder="Details", rows=2),
                number_input("qty", "Quantity", qty, on_qty, min=1, max=10, step=1),
                select("size", "Size", ("Small", "Medium", "Large"), size, on_size, placeholder="Size"),
                radio("priority", "Priority", ("Low", "Normal", "High"), priority, on_priority, horizontal=True),
                button("reset", "Reset", on_reset),
            )

        scenario = json.loads(Path(__file__).with_name("form.json").read_text(encoding="utf-8"))
        with Session(view, 44, 18) as app:
            self.assertTrue(__version__)
            self.assertEqual(app.frame.control("notes").role, "textarea")
            self.assertIsNone(app.frame.control("notes").value)
            self.assertEqual(app.frame.control("qty").role, "spinbutton")
            self.assertEqual(app.frame.control("size").role, "combobox")
            self.assertEqual(app.frame.control("priority").role, "radiogroup")
            for step in scenario["steps"]:
                with self.subTest(step=step):
                    if "focus" in step:
                        frame = app.focus(step["focus"])
                    elif "click" in step:
                        frame = app.click(step["click"])
                    elif "type" in step:
                        frame = app.type_text(step["type"])
                    elif "width" in step:
                        frame = app.resize(step["width"], 18)
                    else:
                        frame = app.key(step["key"])
                    if "focused" in step:
                        self.assertTrue(frame.control(step["focused"]).focused)
                    self.assertEqual(notes, step["notes"])
                    self.assertIsNone(frame.control("notes").value)
                    self.assertEqual(frame.control("qty").value, step["qty"])
                    self.assertEqual(frame.control("qty").invalid, step["invalid"])
                    self.assertEqual(frame.control("size").value, step["size"])
                    self.assertEqual(frame.control("size").expanded, step["expanded"])
                    self.assertEqual(frame.control("priority").value, step["priority"])
            self.assertEqual(events, scenario["events"])

    def test_controlled_edit_preserves_cursor_and_focus(self) -> None:
        value = ""
        submitted: list[str] = []

        def change(draft: str) -> None:
            nonlocal value
            value = draft

        def submit(draft: str) -> Focus:
            submitted.append(draft)
            return Focus("done")

        def view() -> Element:
            return column(
                input_field("title", "Card title", value, change, on_submit=submit),
                row(button("done", "Done", Quit, disabled=not value)),
                text(value, color="#fed", bold=True),
            )

        with Session(view, 26, 7) as app:
            self.assertFalse(app.frame.control("done").enabled)
            self.assertEqual(app.frame.control("title").name, "Card title")
            self.assertTrue(app.key("tab").control("title").focused)
            app.type_text("界é")
            app.key("left")
            frame = app.type_text("AB")
            self.assertIn("界ABé", frame.text)
            self.assertIn("界ABé", frame.ansi)
            self.assertTrue(frame.control("done").enabled)
            self.assertTrue(app.key("enter").control("done").focused)
            self.assertEqual(submitted, ["界ABé"])
            app.key("space")
            self.assertTrue(app.closed)
        with self.assertRaises(BridgeError):
            app.key("enter")

    def test_focused_control_moves_with_its_handler(self) -> None:
        order = ["first", "second"]
        presses = []

        def action(id: str) -> Element:
            def activate() -> None:
                presses.append(id)
                order.reverse()

            return button(id, id, activate)

        with Session(lambda: column(*(action(id) for id in order)), 24, 4) as app:
            app.hover("first")
            frame = app.click("first")
            self.assertTrue(frame.control("first").focused)
            self.assertLess(frame.control("second").y, frame.control("first").y)
            app.key("enter")
            self.assertEqual(presses, ["first", "first"])

    def test_checkbox_state_survives_resize(self) -> None:
        checked = False

        def toggle(new: bool) -> None:
            nonlocal checked
            checked = new

        def view() -> Element:
            return column(checkbox("x", "Enabled", checked, toggle), text(str(checked)))

        with Session(view, 40, 4) as app:
            app.focus("x")
            self.assertTrue(app.key("space").control("x").checked)
            app.resize(6, 2)
            restored = app.resize(40, 4)
            self.assertEqual(restored.text, render(view, 40, 4).text)
            self.assertIn("True", restored.text)
            self.assertTrue(restored.control("x").focused)
            self.assertFalse(app.click("x").control("x").checked)

    def test_masks_hide_value_in_both_formats(self) -> None:
        frame = render(lambda: input_field("x", "PIN", "1357", lambda _: None, masked=True))
        self.assertIn("••••", frame.text)
        self.assertNotIn("1357", frame.text + frame.ansi)

    def test_handler_failure_closes_session(self) -> None:
        def fail() -> None:
            raise ValueError("save failed")

        with Session(lambda: button("save", "Save", fail)) as app:
            with self.assertRaisesRegex(ValueError, "save failed"):
                app.click("save")
            self.assertTrue(app.closed)

    def test_view_and_action_errors(self) -> None:
        with self.assertRaises(BridgeError):
            render(lambda: slider("gain", "Gain", float("nan"), lambda _: None))
        with self.assertRaises(BridgeError):
            render(lambda: number_input("qty", "Qty", float("inf"), lambda _: None))
        with self.assertRaisesRegex(BridgeError, "duplicate"):
            render(lambda: row(button("x", "A", Quit), button("x", "B", Quit)))
        # Force the view write to exceed the pipe capacity. The bridge
        # rejects the size without reading the view.
        with self.assertRaisesRegex(BridgeError, "expected width"):
            render(lambda: text("x" * 2_000_000), width=65535)
        with Session(lambda: button("off", "Off", Quit, disabled=True)) as app:
            with self.assertRaises(BridgeError):
                app.click("off")
            self.assertTrue(app.closed)

    def test_tone_and_progress(self) -> None:
        frame = render(
            lambda: column(
                text("Ready", tone="success"),
                progress(0.5, label="50%", tone="accent"),
            ),
            30,
            4,
        )
        self.assertIn("Ready", frame.text)
        self.assertIn("50%", frame.text)
        with self.assertRaises(BridgeError):
            render(lambda: text("Bad", color="#fff", tone="error"))
        with self.assertRaises(BridgeError):
            render(lambda: progress(1.5))

    def _embedded(self, script: str) -> subprocess.Popen[str]:
        env = os.environ.copy()
        env["PYTHONPATH"] = str(Path(__file__).resolve().parent.parent / "python")
        proc = subprocess.Popen(
            [sys.executable, "-c", script],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            env=env,
        )
        assert proc.stdin is not None
        init = {"op": "init", "protocol": 1, "host": {"name": "t", "version": "1"}, "settings": None}
        proc.stdin.write(json.dumps(init) + "\n")
        proc.stdin.flush()
        return proc

    def test_messages_sent_during_setup_arrive_in_order(self) -> None:
        proc = self._embedded("""
import time
from lipan import connect
app = connect()
time.sleep(0.3)
seen = []
def on_message(name, data):
    time.sleep(0.05 if data == 0 else 0)
    seen.append(data)
    if name == "last":
        app.send("seen", seen)
app.on_message(on_message)
app.wait()
""")
        assert proc.stdin is not None and proc.stdout is not None
        for index in range(5):
            message = {"op": "message", "name": "last" if index == 4 else "n", "data": index}
            proc.stdin.write(json.dumps(message) + "\n")
        proc.stdin.flush()
        self.assertEqual(json.loads(proc.stdout.readline())["op"], "ready")
        self.assertEqual(json.loads(proc.stdout.readline())["data"], [0, 1, 2, 3, 4])
        proc.communicate(timeout=5)
        self.assertEqual(proc.returncode, 0)

    def test_failed_setup_ends_the_process(self) -> None:
        for failure, code in (("raise RuntimeError('no key')", 1), ("raise SystemExit(3)", 3)):
            proc = self._embedded(f"import time\nfrom lipan import connect\napp = connect()\ntime.sleep(0.1)\n{failure}\n")
            # The host keeps stdin open.
            self.assertEqual(proc.wait(timeout=5), code)
            proc.communicate()

    def test_connect_embedded_protocol(self) -> None:
        script = """
import asyncio
from lipan import connect, column, text, button, progress

app = connect()
print("py-debug-to-stderr")
count = 0

async def inc() -> None:
    global count
    await asyncio.sleep(0.01)
    count += 1

async def boom() -> None:
    raise RuntimeError("py-handler-boom")

app.surface("main", lambda: column(
    text(f"host:{app.host['name']} count:{count}", tone="accent"),
    progress(min(1.0, count / 10.0), label=f"{count}/10", tone="success"),
    button("inc", "Inc", inc),
    button("boom", "Boom", boom),
))

async def on_msg(name: str, data: object) -> None:
    if name == "ping":
        app.send("pong", {"seen": data, "settings": app.settings})
    elif name == "remove":
        app.remove_surface("main")

app.on_message(on_msg)
app.wait()
"""
        env = os.environ.copy()
        env["PYTHONPATH"] = str(Path(__file__).resolve().parent.parent / "python")
        proc = subprocess.Popen(
            [sys.executable, "-c", script],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            env=env,
        )
        assert proc.stdin and proc.stdout and proc.stderr
        try:
            proc.stdin.write(
                json.dumps(
                    {
                        "op": "init",
                        "protocol": 1,
                        "host": {"name": "opencode", "version": "0.9.0"},
                        "settings": {"flag": True},
                    }
                ).encode("utf-8")
                + b"\n"
            )
            proc.stdin.flush()

            self.assertEqual(json.loads(proc.stdout.readline()), {"op": "ready", "protocol": 1})
            first = json.loads(proc.stdout.readline())
            self.assertEqual(first["op"], "view")
            self.assertEqual(first["surface"], "main")
            self.assertEqual(first["ack"], 0)
            self.assertEqual(first["root"]["children"][0]["value"], "host:opencode count:0")

            proc.stdin.write(
                b'{"op":"event","surface":"main","seq":1,"event":"press","id":"inc"}\n'
            )
            proc.stdin.flush()
            after_inc = json.loads(proc.stdout.readline())
            self.assertEqual(after_inc["ack"], 1)
            self.assertEqual(after_inc["root"]["children"][0]["value"], "host:opencode count:1")

            proc.stdin.write(
                b'{"op":"event","surface":"main","seq":2,"event":"press","id":"boom"}\n'
            )
            proc.stdin.flush()
            after_boom = json.loads(proc.stdout.readline())
            self.assertEqual(after_boom["ack"], 2)

            proc.stdin.write(b'{"op":"message","name":"ping","data":{"k":7}}\n')
            proc.stdin.flush()
            self.assertEqual(
                json.loads(proc.stdout.readline()),
                {"op": "message", "name": "pong", "data": {"seen": {"k": 7}, "settings": {"flag": True}}},
            )

            proc.stdin.write(b'{"op":"message","name":"remove","data":null}\n')
            proc.stdin.flush()
            self.assertEqual(
                json.loads(proc.stdout.readline()),
                {"op": "view", "surface": "main", "ack": 2, "root": None},
            )

            proc.stdin.close()
            stderr_text = proc.stderr.read().decode("utf-8")
            self.assertEqual(proc.wait(timeout=3), 0)
            self.assertIn("py-debug-to-stderr", stderr_text)
            self.assertIn("py-handler-boom", stderr_text)
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()
            proc.stdin.close()
            proc.stdout.close()
            proc.stderr.close()


if __name__ == "__main__":
    unittest.main()
