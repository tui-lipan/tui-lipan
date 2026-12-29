# tui-lipan roadmap

For 1.0, our priorities are a stable Rust API, accessible controls and
predictable performance as applications grow. One component tree should work
across terminals, web, embedded hosts and headless tests.

## Now

- **API consistency.** Align builders, callbacks, validation and styling across
  widgets. Ship compatible additions as patches and
  [batch migrations](CONTRIBUTING.md#planning-compatible-releases). Keep [`ui!` and `rsx!`](docs/macros.md) equivalent to the builder API.
- **Reliable interaction.** Preserve focus, selection and edits as data changes.
  Keep the active item consistent across keyboard, pointer and screen reader use.
- **Performance.** Keep allocations, redraws and input latency within the
  [regression limits](docs/perf.md#regression-gate) as workloads grow. Exercise
  [long transcripts](docs/widgets/layout.md#building-rows-on-demand) with
  search, keyboard navigation and streaming highlighted code.

## Next

- **[Binary size](docs/design/binary-size.md).** Track stripped release sizes and
  reduce how much code applications keep for widgets they never construct.

## Experimental

- **[Native windows](docs/hosting.md#reflowing-document-prose).** Standalone
  hosts can reflow visible `DocumentView` prose, including styles and selection,
  within the original row allocation. Links and code blocks keep their cells.
- **[Native application panes](docs/hosting.md#native-application-panes).**
  Trusted local hosts can include visible pane controls in a read-only
  accessibility tree. Embedded apps keep per-line text layout and terminal
  fallback.

## Contribute

Use the [widget coverage inventory](tests/widget-coverage.md) to find a test
to extend, or [propose a use case](CONTRIBUTING.md#filing-issues). See
[GitHub Releases](https://github.com/tui-lipan/tui-lipan/releases) for shipped work.
