# Developer tools

Use the [inspector](../perf.md#inspect-a-widget-and-its-input) to find the
widget at a cell and follow an input through to the frame it causes. Use
[the playground](../quick-start.md#try-the-cli) to try a widget in isolation.

## Widget explorer

Run `lipan playground` to explore the [widget index](../widgets/index.md).
Press `f`, type `Button` and press Enter.
Edit the label, press Esc to leave the field and press `v` to change the button variant.
Press `t` to try a theme and `s` to constrain the preview size. The size label shows
how much room the preview actually has when space is tight. Press `c` to copy
the builder expression. Paste it into a Rust view with
`use tui_lipan::prelude::*;` in scope.

The CLI includes the optional widget features. Enable the feature named at
the top of the copied snippet in your app. For example, `QrCode` needs
`qr-code`. The two terminal helpers `TerminalPty` and `TerminalScreen` have
reference entries in `lipan describe` and the bundled guides. Use `Terminal`
to preview output or `ManagedTerminal` to edit the idle placeholder. Neither
preview starts a shell.

Try these interactions to see how the builder code changes as you edit.

- Change the root label and layout direction of a `Graph`.
- Enter a URL in `QrCode`. If the full symbol won't fit, enlarge the preview.
  The copied `fit_within` uses the preview dimensions. In a resizable app,
  update that budget when the space available to the QR code changes.
- Edit the text in `BigText` and cycle the font with `v`.
- Switch `DiffView` between unified and split views.
- Type in `TextArea` and switch between absolute and relative line numbers.
- Open `Select` or toggle several rows in `MultiSelect`.
- Expand a branch in `Tree` or switch `FileTree` to changed files only.
  The sample workspace and Git changes live in memory.
- Edit the title, text or placement of `Modal`, `CommandPalette`, `Popover`,
  `Tooltip` or `ContextMenu`. All five use `OverlayScope::Local` to stay inside
  the preview.
- Change the query and match mode in `SearchPalette`.

Press Esc to leave a focused preview widget or property input before quitting.
The copied expression leaves application state and message handling to the
caller. Press `g` to read the widget's guide or `/` to search all the bundled
guides offline.

Pass `--registry PATH` (repeatable) to browse an offline
[widget registry](../widget-registry.md) alongside built-ins: press `R` (or
search with `f` and `/`) to inspect a registry widget's docs, compatibility,
properties, callbacks and read-only example snippet (`c` copies it) without
compiling or executing third-party code.

![FileTree preview with Git changes, editable properties and the Rust code for the in-memory workspace](/widget-explorer.png)

## Look up widgets without a terminal

`lipan widgets` lists every widget with its category, purpose and Cargo
features. `lipan describe` shows the API of one. Both work offline, outside a
project and without a TTY. Pass `--registry PATH` to include offline
[widget registry](../widget-registry.md) catalogs.

```sh
lipan widgets
lipan describe TextArea
lipan describe text-area --json
lipan describe TextAreaGutter
```

Names ignore case and separators. A widget's details name the types its
builders and callbacks use. Pass one of those names to `describe` for its
fields, variants, constructors and builders. A name that matches nothing
suggests close ones and exits with status 1.

The data describes the framework release that shares the CLI's version. Compare
`tui_lipan` in the JSON with the version in your `Cargo.lock`.

### JSON format

`--json` prints one document on stdout, including for errors. `version` is `1`.
New fields may appear without a new version, so ignore ones you do not know.
Empty and unknown values are left out.

| Field | Found in | Content |
| --- | --- | --- |
| `version`, `ok` | Every document | Format version and success |
| `tui_lipan` | Successful results | Framework version described |
| `widgets` | `lipan widgets` | `name`, `category`, `description` and any `features` |
| `widget` | `lipan describe` with a widget | The fields below |
| `type` | `lipan describe` with a companion type | `import`, `kind`, `fields`, `variants`, `constructors`, `builders` and `used_by` |
| `code`, `error`, `suggestions` | Failures | `unknown_widget` or `usage`, a message and names to try |

A `widget` holds these fields.

| Field | Content |
| --- | --- |
| `import`, `type` | Path for a `use` line. `type` gives the bounds of a generic widget such as `SearchPalette<T>` |
| `constructors`, `methods` | `name`, `signature` and `description` |
| `properties` | Builder methods with `name`, `parameters`, `description` and any known `default` |
| `callbacks` | The same, plus the `payload` a handler receives and what it `returns` |
| `types` | The shape of each type named above. Describe a type for its documentation |
| `element_methods` | Signatures shared by all elements, such as `key` |
| `snippets`, `examples` | Up to two samples from the guide, and commands to run in a framework checkout |
| `source`, `guide`, `api_url` | Links to the source file, guide and API docs of this release |

`default` is the Rust expression the backing field starts with after `new`. A
style that starts as `StyleSlot::Inherit` follows the theme. A missing `default`
means the value depends on an argument, is computed or has no public name.
Check the description or source for those.

`features` lists the Cargo features an item needs beyond those of the widget.
When there is more to it, such as a Unix-only method, `cfg` has the full
condition.

### Where the data comes from

Names, categories and descriptions come from the [widget guides](../widgets/index.md)
bundled with the CLI. Members the guides leave out use their API documentation.
Signatures, defaults, payloads, feature gates and `rsx!` macro metadata come from
the Rust source through `scripts/generate-widget-api.py`, which writes
`crates/lipan-cli/src/widgets/api.json`. `scripts/check-format` fails when that
file is stale. Update it with `python3 scripts/generate-widget-api.py --write`.

## Keeping the code and preview in sync

The [catalog](../../crates/lipan-cli/src/playground/catalog/mod.rs) describes the
editable controls and builds both the preview and the Rust expression.
The [playground tests](../../crates/lipan-cli/src/playground/tests.rs)
capture copies with a private clipboard provider. They compile the snippets
in a cached Cargo project, render them at the preview dimensions and compare
the resulting cells. Separate interaction tests cover search, keyboard focus,
editing and layout at narrow widths.
