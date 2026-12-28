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

## Exploring

These ideas are open for discussion and carry no commitment.

- **[Native application panes](docs/hosting.md#native-application-panes).**
  Try desktop controls, shaped text and trackpad input in an ordinary Rozi
  Desktop shell. Explore paragraph reflow and a shared accessibility tree
  for embedded apps while preserving terminal fallback.

## Contribute

Use the [widget coverage inventory](tests/widget-coverage.md) to find a test
to extend, or [propose a use case](CONTRIBUTING.md#filing-issues). See
[GitHub Releases](https://github.com/tui-lipan/tui-lipan/releases) for shipped work.
