# Editor completion for `rsx!`

`lipan lsp` is a language server for the widgets and properties inside
[`rsx!`](macros.md#the-rsx-macro). Run it next to rust-analyzer, which
handles the rest of your Rust code.

## Set up your editor

Install the CLI with `cargo install lipan-cli`. Your editor starts
`lipan lsp` itself and talks to it over standard input and output.

**Neovim 0.11 or newer** (`init.lua`):

```lua
vim.lsp.config("lipan", {
  cmd = { "lipan", "lsp" },
  filetypes = { "rust" },
  root_markers = { "Cargo.toml" },
})
vim.lsp.enable("lipan")
```

**Helix** (`languages.toml`):

```toml
[language-server.lipan]
command = "lipan"
args = ["lsp"]

[[language]]
name = "rust"
language-servers = ["rust-analyzer", "lipan"]
```

**Other editors** need a way to start a custom language server for Rust files.
Use the command `lipan` with the argument `lsp`. VS Code needs an extension
for this. Its [snippets](macros.md#editor-snippets) work without one.

### Team and third-party widgets

Pass one or more `--registry PATH` arguments to index offline
[widget registry](widget-registry.md) JSON files alongside the built-in catalog:

```lua
cmd = { "lipan", "lsp", "--registry", "team-widgets.json" }
```

```toml
args = ["lsp", "--registry", "team-widgets.json"]
```

`lipan lsp` validates each registry file strictly on startup using the same
rules as `lipan widgets --registry` (regular JSON files only, no shadowing of
built-ins, no unknown fields, no terminal escapes). It never installs crates,
fetches URLs, runs code, or scans directories.

## Try it

Type this in a Rust file and ask for completion at the end of the second line.

```text
rsx! {
    Button { on_
```

The list shows the callbacks of `Button`. Hover over `Button` or a property for
its signature, default and description.

| Where | Completion |
| --- | --- |
| Root of `rsx!` | Built-in and `--registry` widgets |
| Inside a widget | Its properties, then the children it accepts. `List` offers `ListItem`, for example. |
| Inside a `for` or `if` body | Children |
| After `property:` | Nothing. The value is ordinary Rust. |

A widget's required property comes first. Properties that you have already set
come last. If your editor supports snippets, choosing a widget also adds its
braces and required property.

## Go to definition

`lipan lsp` handles `textDocument/definition` for widgets and properties inside
`rsx!`:

- **Registry widgets and members** jump directly to the widget or property
  entry inside the local `--registry` JSON file.
- **Built-in widgets and properties** jump to the local Rust declaration when
  the server can locate it in a `tui-lipan` checkout. If a builder lives in a
  separate module or the checkout is unavailable, the server uses the local
  guide or a temporary Markdown reference generated from the bundled docs.
- **Unknown custom widgets** return `null` so rust-analyzer handles them
  without bogus URIs. Use a bare widget name or the import path from the
  registry. An unrelated path such as `model::Text` stays with rust-analyzer.

## Diagnostics

As you open and edit Rust files, `lipan lsp` publishes conservative diagnostics
(`source: "lipan"`) for mistakes it can prove inside `rsx!`:

- Missing required constructor property on a closed built-in node (e.g.
  `Button {}` without `label:`).
- `child:` or `children:` properties, which `rsx!` always rejects in favor of
  direct children.
- `key:` on non-`Element` companions that do not support it (`Tab`,
  `DraggableTab`, `AccordionItem`, `GraphNode`).
- Unknown properties on known built-in widgets (with closest-name suggestions).
- Children inside leaf widgets, incompatible built-in child types (such as
  `ListItem` in `VStack` or `Text` in `List`), multiple sibling children in a
  single-child widget (such as `Frame`), and non-`Element` roots.

Unfinished edits (unclosed braces, half-typed names, empty property values),
custom widgets, unknown module paths (`model::Text`), and registry widgets are
kept quiet to avoid false positives. Stale diagnostics clear automatically on
edits and when a document is closed.

## What it knows

Constructor keys, element constraints and child rules are generated into the
CLI's bundled API data directly from the `rsx!` macro and `UiChildren` trait,
matching the `tui-lipan` release with the same version. The server works
offline and never runs Cargo. Use rust-analyzer for
[`ui!`](macros.md#the-ui-macro-autocomplete-friendly) and builder chains.
