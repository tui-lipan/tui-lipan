# Dependencies and advisories

Check the license allowlist in `deny.toml` and the [MSRV checklist](../../CONTRIBUTING.md#toolchain).
Run `cargo deny --all-features check licenses sources advisories bans`.
Install the tool with `cargo install cargo-deny --locked` if needed.

Prefer a patched version for a new RustSec advisory. When no fix exists, only
ignore it in `deny.toml` if untrusted input through tui-lipan cannot reach the
affected path. Document the reason beside the entry. Remove obsolete ignores.
