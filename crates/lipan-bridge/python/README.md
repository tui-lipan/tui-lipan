# lipan-bridge (Python)

Declarative [tui-lipan](https://tui-lipan.dev) terminal UI components for Python 3.10+.
Pure Python with zero third-party dependencies and inline PEP 561 type annotations (`py.typed`).

## Requirements

Install the matching `lipan-bridge` standalone binary (same version as `lipan.__version__`)
on `PATH`, or point `LIPAN_BRIDGE` at the executable path.

```sh
lipan-bridge --version
```

## Quick example

```python
from lipan import Element, Session, button, column, text

class Counter:
    count = 0

    def add(self) -> None:
        self.count += 1

    def __call__(self) -> Element:
        return column(text(f"Count {self.count}"), button("add", "Add", self.add))

with Session(Counter(), 24, 4) as app:
    app.click("add")
    assert "Count 1" in app.frame.text
```

For interactive terminal sessions, replace `Session` with `run(Counter())` and start it with
`lipan-bridge run python3 app.py`.

See the [lipan-bridge README](../README.md) for the full builder reference, version matching
rules, release procedure and limits.
