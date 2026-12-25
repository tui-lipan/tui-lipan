# tui-lipan-macro

Procedural macros for [**tui-lipan**](https://tui-lipan.dev), a component-based
Rust framework for terminal and native desktop applications.

Import `ui!` and `rsx!` from `tui-lipan`. These macros carry their defining
crate through re-exports, so a library can expose them to downstream apps
without requiring a second direct dependency on `tui-lipan`:

```toml
[dependencies]
tui-lipan = "0.61"
```

```rust
use tui_lipan::prelude::*;
```

For direct users of `tui-lipan-macro`, the default `standalone` feature
looks up a renamed `tui-lipan` dependency. Keep that feature enabled when
calling the procedural macros directly with a renamed dependency. The
framework entry points work with any dependency name without this lookup.

See the [tui-lipan documentation](https://docs.rs/tui-lipan) and
[repository](https://github.com/tui-lipan/tui-lipan) for usage, examples, and the
full feature set.

## License

Licensed under the **Mozilla Public License 2.0** (MPL-2.0), the same as
tui-lipan. See the [LICENSE](https://github.com/tui-lipan/tui-lipan/blob/main/LICENSE).
