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
| Root of `rsx!` | Widgets |
| Inside a widget | Its properties, then the children it accepts. `List` offers `ListItem`, for example. |
| Inside a `for` or `if` body | Children |
| After `property:` | Nothing. The value is ordinary Rust. |

A widget's required property comes first. Properties that you have already set
come last. If your editor supports snippets, choosing a widget also adds its
braces and required property.

## What it knows

The descriptions are built into the CLI and match the tui-lipan release with
the same version. The server works offline. It sees the files your
editor has open and does not read your project or run Cargo. It cannot list
the properties of your own widgets or follow a renamed import.

Use rust-analyzer for [`ui!`](macros.md#the-ui-macro-autocomplete-friendly)
and builder chains.
