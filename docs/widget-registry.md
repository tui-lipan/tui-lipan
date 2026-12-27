# Offline widget registry

Use `--registry PATH` with `lipan widgets`, `lipan describe`, `lipan lsp`, and
`lipan playground` to index third-party or internal team widgets alongside the
built-in catalog.

The registry is opt-in and strict data only. `lipan` reads only the JSON
file(s) you pass explicitly. It never installs crates, fetches URLs, runs code,
or scans directories. Without `--registry`, default CLI output is unchanged.

## Browse, filter and describe

```sh
# List built-in widgets together with a team catalog
lipan widgets --registry team-widgets.json

# Filter by query, category, Cargo feature or origin
lipan widgets --registry team-widgets.json --search "kpi delta"
lipan widgets --registry team-widgets.json --category Display --feature metrics
lipan widgets --registry team-widgets.json --source registry --json

# Combine multiple catalogs
lipan widgets --registry team-widgets.json --registry vendor-widgets.json

# Inspect a registry widget's docs, features, compatibility and example
lipan describe MetricCard --registry team-widgets.json
lipan describe metric-card --registry team-widgets.json --json

# Browse registry docs, examples and compatibility in the interactive playground (read-only)
lipan playground --registry team-widgets.json

# Serve completion, hover and go-to-definition for registry widgets inside rsx!
lipan lsp --registry team-widgets.json
```

In `lipan playground --registry PATH`, press `R` to open the searchable
read-only registry catalog, or use `f` (Find widget) and `/` (Widget reference)
to search built-in and registry widgets together. Selecting a registry widget
opens a non-executing detail view with its import path, compatibility,
documentation, properties, callbacks and example snippet (`c` copies the
snippet). No third-party code is compiled or executed.

In [`lipan lsp`](lsp.md#team-and-third-party-widgets), passing one or more
`--registry PATH` arguments enables offline completion, hover and
go-to-definition (jumping straight to the widget or member entry in the local
JSON file) using the same validated catalog.

Lookups ignore case and separators (`MetricCard`, `metric-card`, and
`acme_lipan_widgets::MetricCard` resolve to the same entry). Built-in widgets
and companion types remain available when `--registry` is passed.

### Filter options on `lipan widgets`

| Option | Purpose |
| --- | --- |
| `--registry PATH` | Load a `tui-lipan.widget-registry/1` JSON file (repeatable, up to 16 files) |
| `--search QUERY` | Match all words across name, category, description, crate, registry, tags and features |
| `--category NAME` | Case-insensitive match against widget category |
| `--feature NAME` | Keep widgets that declare the given Cargo feature |
| `--source KIND` | Restrict to `built-in` (or `builtin`) or `registry` entries |
| `--json` | Emit one versioned JSON document (`version: 1`) on stdout |

## Example manifest

Save a catalog as a regular JSON file, for example `team-widgets.json`:

```json
{
  "schema": "tui-lipan.widget-registry/1",
  "name": "acme-widgets",
  "description": "Internal dashboard widgets for Acme TUI apps",
  "widgets": [
    {
      "name": "MetricCard",
      "category": "Display (Read-Only)",
      "description": "Compact KPI card with label, value, and delta badge",
      "crate": "acme-lipan-widgets",
      "version": "0.3.0",
      "import": "acme_lipan_widgets::MetricCard",
      "features": ["metrics"],
      "tags": ["kpi", "dashboard", "card"],
      "compatibility": {
        "tui_lipan": ">=0.61, <0.62",
        "rust": "1.96",
        "platforms": ["unix", "windows"],
        "notes": "Uses halfblock glyphs when truecolor is unavailable."
      },
      "docs": "Displays a titled metric with an optional trend delta.\nFits narrow sidebars down to 16 cells.",
      "docs_url": "https://internal.example/acme-lipan-widgets/metric-card",
      "repository": "https://github.com/acme/acme-lipan-widgets",
      "properties": [
        {
          "name": "delta",
          "type": "impl Into<Arc<str>>",
          "default": "None",
          "description": "Optional trend badge shown beside the value"
        }
      ],
      "callbacks": [
        {
          "name": "on_select",
          "payload": "MetricSelectEvent",
          "description": "Fired when the card is activated"
        }
      ],
      "example": "MetricCard::new(\"Requests\", \"1,240/s\")\n    .delta(\"+4.2%\")\n    .into()"
    }
  ]
}
```

## Manifest format

Top-level fields:

| Field | Required | Content |
| --- | --- | --- |
| `schema` | Yes | Must be `"tui-lipan.widget-registry/1"` |
| `name` | No | Short catalog label shown in listings and `describe` |
| `description` | No | Single-line summary of the catalog |
| `widgets` | Yes | Array of widget entries (up to 1,000 total across loaded catalogs) |

Widget entry fields:

| Field | Required | Content |
| --- | --- | --- |
| `name` | Yes | ASCII PascalCase Rust type identifier |
| `category` | Yes | Category heading (matches a built-in heading to merge, or adds a new one) |
| `description` | Yes | Single-line summary |
| `import` | Yes | Qualified Rust path ending with `name` (cannot start with `tui_lipan`, `crate`, `self`, or `super`) |
| `crate` | No | Cargo package name |
| `version` | No | Package version string |
| `features` | No | Cargo feature flags required by the widget |
| `tags` | No | Extra search keywords |
| `compatibility` | No | Object with at least one of `tui_lipan`, `rust`, `platforms`, or `notes` |
| `docs` | No | Plain-text documentation (`\n` allowed) |
| `docs_url` | No | `http://` or `https://` reference link (never fetched) |
| `repository` | No | `http://` or `https://` repository link (never fetched) |
| `properties` | No | Array of `{ name, type?, default?, description?, features? }` |
| `callbacks` | No | Array of `{ name, payload?, type?, default?, description?, features? }` |
| `example` | No | Short Rust snippet (`\n` and `\t` allowed) |

## Validation and safety

- **Strict data only**: unknown fields at any level are rejected so manifests cannot carry install hooks, scripts, or executable directives.
- **Regular files only**: `--registry` must point to a regular file under 2 MiB; directories, pipes, and devices are rejected and directories are never scanned.
- **No shadowing or ambiguity**: widget names are checked after case- and separator-folding. Any entry colliding with a built-in widget, a built-in companion type, or another registry widget fails with `registry_conflict`.
- **No terminal escapes**: ASCII control characters, C1 controls (`U+0080..=U+009F`), carriage returns, and Unicode bidirectional override characters are rejected across keys, values, and paths (only `\n` in `docs`/`compatibility.notes` and `\n`/`\t` in `example` are permitted).

## JSON contract

`--json` keeps the `version: 1` envelope documented in
[developer tools](design/developer-tools.md#json-format).

- Without `--registry`, `lipan widgets --json` and `lipan describe --json` produce the unchanged built-in format.
- With `--registry`, `lipan widgets --json` adds a `registries` summary array and marks registry entries with `"origin": "registry"`, `"registry_path"`, and their optional metadata.
- With `--registry`, `lipan describe NAME --json` returns the registry entry under `"widget"` with `"origin": "registry"`, `"import"`, `"compatibility"`, `"docs"`, `"features"`, `"properties"`, `"callbacks"`, and `"example"` (omitting absent fields).
- Registry validation failures exit non-zero with `"ok": false` and `"code": "invalid_registry"` or `"code": "registry_conflict"`.
