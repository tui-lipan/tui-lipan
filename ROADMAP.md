# tui-lipan roadmap

For 1.0, our priorities are a stable Rust API, accessible controls and
predictable performance as applications grow. One component tree should work
across terminals, web, embedded hosts and headless tests.

## Now

- **API consistency.** Align builders, callbacks, validation and styling across
  widgets. Keep [`ui!` and `rsx!`](docs/macros.md) equivalent to the builder API.
- **Reliable interaction.** Preserve focus, selection and edits as data changes.
  Keep the active item consistent across keyboard, pointer and screen reader use.
- **Performance.** Keep allocations, redraws and input latency within the
  [regression limits](docs/perf.md#regression-gate) as workloads grow.

## Next

- **[Binary size](docs/design/binary-size.md).** Track stripped release sizes and
  reduce how much code applications keep for widgets they never construct.
- **[Developer tools](docs/design/developer-tools.md).** Expand the searchable
  playground beyond its first 18 widget examples.

## Later

- Improve [large-file editing](docs/text-editing.md) with folding and multiple cursors.
- Expand [Python, JavaScript and TypeScript bindings](crates/lipan-bridge/README.md) with
  shared behavior tests.
- Make browser examples editable and shareable.
- Update [`FileTree`](docs/widgets/data.md#filetree) incrementally in very large workspaces.

## Exploring

These ideas are open for discussion and carry no commitment.

- [In-process view reload](docs/design/in-process-hot-reload.md) beyond [native rebuild and restore](docs/quick-start.md#reload-a-running-app), and a debugger that can replay input.
- Language server integration, React and Solid adapters, and a widget registry.
- Reconnectable SSH sessions and richer audio, video and game tooling.
- **Native app panes in Rozi Desktop.** Embed a [`HostedApp`](docs/hosting.md#driving-an-app)
  alongside terminal panes with GPU-rendered images, animations and smooth scrolling.
  Prototype focus and resizing in one process, then explore a reusable protocol
  so apps launched from a shell can use the pane directly and fall back to
  terminal rendering when the host lacks support.

## Contribute

Pick an **Open** case in the [widget coverage inventory](tests/widget-coverage.md)
or [propose a use case](CONTRIBUTING.md#filing-issues). See
[GitHub Releases](https://github.com/tui-lipan/tui-lipan/releases) for shipped work.
