import json
import unittest
from pathlib import Path

from lipan import (
    BridgeError,
    Element,
    Focus,
    Quit,
    Session,
    button,
    checkbox,
    column,
    input_field,
    render,
    row,
    slider,
    tabs,
    text,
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
        with self.assertRaisesRegex(BridgeError, "duplicate"):
            render(lambda: row(button("x", "A", Quit), button("x", "B", Quit)))
        with self.assertRaises(BridgeError):
            render(lambda: text("overflow"), width=65535)
        with Session(lambda: button("off", "Off", Quit, disabled=True)) as app:
            with self.assertRaises(BridgeError):
                app.click("off")
            self.assertTrue(app.closed)


if __name__ == "__main__":
    unittest.main()
