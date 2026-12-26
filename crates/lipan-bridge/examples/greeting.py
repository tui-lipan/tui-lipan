"""Run with lipan-bridge run python3 examples/greeting.py."""

from lipan import (
    Element, Focus, Quit, button, checkbox, column, input_field, row, run, slider, tabs, text,
)


class Greeting:
    def __init__(self) -> None:
        self.name = ""
        self.loud = False
        self.salutation = "Hello"
        self.marks = 1
        self.message = "Enter a name to preview your greeting."

    def edit(self, value: str) -> None:
        self.name = value

    def toggle(self, checked: bool) -> None:
        self.loud = checked

    def select(self, value: str) -> None:
        self.salutation = value

    def adjust(self, value: float) -> None:
        self.marks = int(value)

    def greet(self) -> Focus:
        if self.name.strip():
            message = f"{self.salutation}, {self.name.strip()}" + "!" * self.marks
            self.message = message.upper() if self.loud else message
        return Focus("name")

    def __call__(self) -> Element:
        return column(
            text("Greeting card", bold=True, color="#6ee7cf"),
            text("Name"),
            input_field(
                "name",
                "Name",
                self.name,
                self.edit,
                placeholder="Ada",
                on_submit=lambda _: self.greet(),
            ),
            checkbox("loud", "Uppercase", self.loud, self.toggle),
            tabs("salutation", "Greeting", ("Hello", "Hi", "Hey"), self.salutation, self.select),
            slider("marks", "Exclamation marks", self.marks, self.adjust, max=3),
            row(
                button("greet", "Greet", self.greet, disabled=not self.name.strip()),
                button("quit", "Quit", Quit),
            ),
            text(self.message, bold=True),
            text("Tab moves focus. Enter submits. Ctrl+Q quits."),
            padding=1,
            border=True,
        )


if __name__ == "__main__":
    run(Greeting())
