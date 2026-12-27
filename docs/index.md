# tui-lipan Documentation

**tui-lipan** is a cross-platform, component-based Rust framework for terminal
and native desktop applications.

Build a UI from widgets and update it with typed messages. The same components
can run in a terminal, a [native desktop window](https://github.com/tui-lipan/tui-lipan-desktop),
a [browser](./web-backend.md), or a [headless test](./testing.md).

[Try the live demos on tui-lipan.dev →](https://tui-lipan.dev/#/showcase)

This site follows the latest published release. For unreleased changes, see the
[development documentation](https://github.com/tui-lipan/tui-lipan/tree/main/docs).

## Where to start

- **Working with a coding agent?** [Choose a workflow](agents.md) and
  [check the starter](agent-checks.md) without a terminal. The site also
  serves the workflow guide as plain Markdown at `/llms.txt`.
- **New here?** Read the [Quick Start](./quick-start.md) - five minutes from
  zero to running app.
- **Learning by example?** The [tutorial](./tutorial.md) walks through a complete
  application end-to-end.
- **Building a large app?** See [Large app shells](large-app-shells.md) -
  structure and diagnostics for multi-pane, root-routed apps.
- **App feels slow?** See [Performance](./perf.md) for update granularity,
  scrolling, memoization, tracing, and repeatable benchmarks.
- **How fast is the renderer?** Compare [frameworks and grid engines](rendering/comparison.md)
  or follow the [rendering experiments](rendering/README.md).
- **Reference?** Jump straight into [Components](./components.md),
  [Testing](./testing.md), [UI Macros](./macros.md), or the
  [widget reference](./widgets/index.md).

## What's outside this site

| Where | What you'll find there |
|-------|------------------------|
| [tui-lipan.dev](https://tui-lipan.dev) | Interactive demos, example apps and benchmarks |
| [docs.rs/tui-lipan](https://docs.rs/tui-lipan) | Auto-generated rustdoc API reference |
| [github.com/tui-lipan/tui-lipan](https://github.com/tui-lipan/tui-lipan) | Source code, issues, releases |
| [github.com/tui-lipan/tui-lipan/tree/main/examples](https://github.com/tui-lipan/tui-lipan/tree/main/examples) | Runnable demos |

## Status

See the [roadmap to 1.0](../ROADMAP.md) for current priorities and ways to contribute.

tui-lipan is **approaching stability**. The widget set, runtime model, and
public API surface are mature. While the crate is on `0.x.y`:

- A **minor** bump (`0.1` → `0.2`) signals breaking changes.
- A **patch** bump (`0.1.0` → `0.1.1`) is backward-compatible only. It can add features.

All changes are tracked in
[GitHub Releases](https://github.com/tui-lipan/tui-lipan/releases).

## License

Licensed under the [Mozilla Public License 2.0 (MPL-2.0)](https://www.mozilla.org/en-US/MPL/2.0/).
See the [LICENSE](https://github.com/tui-lipan/tui-lipan/blob/main/LICENSE) file for
the complete terms. Commercial
[support and services](https://github.com/tui-lipan/tui-lipan/blob/main/COMMERCIAL.md)
are also available.
