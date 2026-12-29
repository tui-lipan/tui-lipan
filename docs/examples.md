# Example Catalog

Run framework examples in `examples/` from the repository root.

```bash
cargo run --example <name>
```

The optional [`lipan-game`](https://crates.io/crates/lipan-game) companion includes **Night Ferry**, a sailing game
in `crates/lipan-game/examples/night_ferry/`. Run
`cargo run -p lipan-game --example night_ferry`. Use the arrows or WASD
to gather three lights and dock at the tower. Press M for untimed play,
P to pause, R to restart and Q to quit.

[Edit and share the web examples](web-backend.md#web-examples-in-this-repo)
in a browser. Each runs as a standalone WASM crate.

- `examples/web/hello` lets you style a counter and choose its starting value and step.
- `examples/web/search_palette` lets you change the modal and search your own entries.

Feature-gated examples require `--features`:

```bash
cargo run --example image --features image
cargo run --example markdown_editor_sync --features markdown,syntax-syntect
```

---

## Getting Started

| Example | Description |
|---------|-------------|
| `todo` | Classic todo app: text input, add, toggle, scroll, delete confirmation |
| `todo_ui` | Same todo app expressed with the `ui!` macro instead of `rsx!` |
| `dashboard` | Multi-panel dashboard: `Grid`, `Sparkline`, `StatusBar`, `Badge` |
| [`on_call`](#on-call-incident-desk) | Filter live alerts, sort incidents, inspect a dependency graph and edit an assignment |
| `process_monitor` | Dense process inspector with metric cards, selectable process table, memory chart, and command bar |
| `async_resource` | Keyed async loading with `Resource<K, V, E>`: bounded LRU cache, refresh, explicit retry, invalidation, cancellation, and stale-result protection |
| `forms` | Form patterns: `Radio`, `Select`, `ComboBox`, `Slider`, `DatePicker` |
| `booking_form` | Linked calendars, time, numeric drafts, validation commands and focus on errors |
| `custom_widget` | [Color palette](widgets/custom.md) with intrinsic measurement, clipped drawing, arrow keys and pointer selection |
| `form_validation` | Login-style validation: `Validator`, `Input::error(...)`, Enter-to-submit |
| `mockup` | Dashboard-style layout prototyping with `mockup!` (no `Component` code) |
| `ui_snapshot` | Agent-oriented UI snapshot export via `TestBackend::capture_ui_snapshot()` |
| `sketches` | Kept design sketches driven by `Sketch`; run all with `cargo snap sketches`, or one with `cargo snap sketches -- login` |
| `network_client_sketch` | Design-first `Mockup` sketch for a TUI Postman/Insomnia-style HTTP + GraphQL client; `-- --capture` writes markdown, plus font-backed PNG variants with `ui-snapshot-png` |
| `lazygit` | Lazygit-style multi-panel layout with focus hints and number-key switching |
| `showcase` | Broad demo: tabs, accordion, fuzzy palette, context menu, tree, toast, tooltip |
| `whack_a_mole` | Whack-a-mole arcade (terminal); same layout and rules as the WASM showcase tab |
| `opencode_home` | Opencode-inspired home shell layout |
| `tui-lipan` | Braille logo showcase with Hero/Void/Neon/CRT/Quad visual modes |

---

## On-call incident desk

Run `cargo run --example on_call` for a simulated shift. The
[example](../examples/on_call.rs) adds an event every two seconds.
It uses in-memory records and requires no network access or credentials.

1. Press `/`, type `P1` and press Enter. The filter applies to both the
   incident queue and the live stream. Click **Clear** or press Esc in the queue
   to remove it.
2. Use the arrows to choose a row and column. Press Ctrl+Enter or click a
   header to sort. Sorting by **Events** can move the selected row while
   new data arrives. The selection follows the incident ID.
3. Press Enter, double-click a row or choose **Open**. Use Down, Left and
   Right or click a dependency to inspect its status. Below 100 columns the
   record replaces the queue. Choose **Back** or press Esc to return.
4. Press `E` or choose **Edit owner**. Enter a name of up to 16 characters.
   Enter saves, and Esc cancels. The draft stays with the open record.
5. Press `P` or choose **Pause** to freeze the event stream. Selecting an event
   also pauses the stream. Enter opens the selected incident. **Resume**
   catches up with the live buffer. The queue keeps receiving events throughout.

Press `Q` outside a text field to exit. To inspect the layout, capture one viewport
at a time and allow the asynchronous log filter to finish.

```bash
TUI_LIPAN_SNAPSHOT=on-call.png TUI_LIPAN_SNAPSHOT_VIEWPORTS=120x30 \
  TUI_LIPAN_SNAPSHOT_SCRIPT="sleep:300; key:enter; key:down" cargo snap on_call
```

---

## Layout & Containers

| Example | Description |
|---------|-------------|
| `length_percent` | `Length::Percent` for horizontal and vertical sizing |
| `grid_basic` | `Grid`: column/row tracks, auto-flow, gap, and spanning cells |
| `frame_hub` | Frame demos hub: border merge, decorations, and divider/tab features |
| `splitter` | Keyboard and pointer resizing in classic and frame-join modes |
| `keyboard_workspace` | Reorder panels with Space and arrows, undo via toast or link, record a shortcut and restore focus |
| `window_manager` | Hyprland-style tiling/floating window manager showcase with `Canvas`, `Transition<FloatRect>` geometry, workspaces, hover/framework focus integration, animated focus chrome, Alt-only keybindings, fullscreen, configurable title/focus/animation policy, smart local split-axis toggles, animated tiled drag/drop reflow, remembered floating geometry, position-aware float-to-tile toggles, persistent dwindle-tree target splitting for tiled windows, and corner-aware resize |
| `modal_auto_height` | `Modal` + `List` with `Auto` vs `max_height` constraints |
| `visibility_animation` | Interactive Animation Studio: Portal, Scan, and Fade across Modal, Popover, Toast, and Accordion; guided tour, slow mode, and reversal |
| `modal_animation` | Custom portal reveal driven by modal lifecycle progress, retained exit, and reversal |
| `modal_percent_repro` | Modal height, root vs local scope and outside-click dismissal |
| `mouse_region_click` | `MouseRegion`: passthrough vs capturing button/region clicks |
| `exit_animation` | Keyed `ExitQueue` state retaining removed rows through `Animated` exits |
| `auto_exit` | Automatic exit animations via `Animated::auto_exit`, with no app-side removal bookkeeping |
| `powerline_bar` | Badge cap styles and neighbor-background threading for compact segment chains |
| `flow_badges` | `Flow` chip/badge wrapping |
| `context_provider` | `ContextProvider` DI example |
| `multi_window` | Multiple OS windows sharing state via `HostServices::open_window` / `focus_window` / `close_window` (graceful fallback in terminals) |

---

## Animation Studio

Run `cargo run --example visibility_animation` to compare the same visibility recipe across
four widgets. Press `D` for a guided tour, `1`/`2`/`3` to select Portal/Scan/Fade, and `S` for
slow mode. `M`, `P`, `T`, and `A` toggle Modal, Popover, Toast, and Accordion. Toggle a widget
again during its exit to see reversal from the current progress. `Q` exits.

Portal and Scan restore the live content underneath closing overlays. The Accordion's marker
row moves with its animated height; the tour briefly closes and reopens it mid-transition.
The layout uses two columns in wider terminals and a scrollable single column in narrow ones.

---

## Input Widgets

| Example | Description |
|---------|-------------|
| `inputs` | Single-line and multi-line inputs: username, password, search, bio |
| `drag_drop_kanban` | Generic `DragSource` / `DropTarget` kanban board with preview and cancel |
| `sidebar_tabs` | Rich vertical sidebar tabs composed from primitives: label + description + status spinner per item, drag to reorder with insertion indicator |
| `code_editor` | Code preset, Ctrl+G position prompt, clickable indentation folds (F2), F3 multiple cursors, F4 select next occurrence, multi-line indentation, comments and undo |
| `text_area` | `TextArea` editor paired with read-only viewer: scroll, selection, line numbers, Vim modal editing |
| `text_area_sentinels` | `TextArea` sentinels: `@` file picker tokens, stash/restore snapshots |
| `text_area_virtual_text` | `TextArea` virtual text: inline inlay hints and end-of-line diagnostics absent from the buffer |
| `multi_select` | `MultiSelect`: space toggle, enter commit |
| `hex_area` | `HexArea` with shared binary deltas, cursor, selection and scrolling |

---

## Data Widgets

| Example | Description |
|---------|-------------|
| `table` | `Table`: header, rows, selection, scroll + inspector preset (tabs, sections, key/value, disclosure) |
| `list_headers` | `List` with section headers and spacers |
| `list_rows` | `List` with composed rows: hover reveals per-row Snooze and Settle buttons |
| `list_description_spinners` | Spinners anchored to row text in `List` and `SearchPalette`, across every `DescriptionPlacement` |
| `log_viewer` | `LogView` over a sample file: filter, follow, pause, level coloring |
| `provided_file_tree` | Async application-provided `FileTree` listings with loading, Git, and ignore metadata |
| `file_drag_out` | `FileTree` entries dragged out to other applications, with how each drag ended |
| `tree_showcase` | Interactive `FileTree` and `Tree` demo in two tabs, with the shared layout options in the same order on both. FileTree: guide styles, indent width, file icons, independent arrows and arrow glyphs, content and icon gaps, Git marks, separate diff counts, per-file highlighting, and theme accents. Tree: the same layout options with row icons, plus tinted folded arrows, always-open rows, root section headings, and two-line detail rows. Either tab can hide its options |
| `tree_rows` | Generic Tree with multiple roots, composed rows, and independent actions |

---

## Tabs & Navigation

| Example | Description |
|---------|-------------|
| `tabs_hub` | Tabs demos hub: `TabVariant` styles plus `DraggableTabBar` reorder, transfer, and pill caps |
| `pagination_composed` | Composed pagination controls with page-size dropdown |

---

## Search & Overlays

| Example | Description |
|---------|-------------|
| `search_palette_hub` | `SearchPalette` hub: uncontrolled, controlled, delete-confirm, description placement, popover overlays |
| `command_palette` | `CommandPalette` + command registry demo: open with `p`, app and child commands |
| `search_lists` | Global `/` search plus per-panel filters over files, branches, tasks |

---

## Display & Visualization

| Example | Description |
|---------|-------------|
| `ascii_canvas_ghost` | ASCII ghost animation using `AsciiCanvas` with frame sequences |
| `ascii_canvas_scroll` | `AsciiCanvas` inside `ScrollView`: row-skip clipping and gradient rendering |
| `animated_showcase` | `Animated` opacity, height, and keyed position transitions with easing/duration controls |
| `animated_sequential_swap` | Sequential fade between subtrees via `on_opacity_transition_end` (fg+bg, fg-only, framed), and a crossfade over a held `auto_exit` layer |
| `chart_showcase` | `Chart` with multiple series, thresholds, axes, legend, grid |
| `diagram_showcase` | Tabbed diagram hub covering `SequenceDiagram`, `ClassDiagram`, `ErDiagram`, `StateDiagram`, and `GanttDiagram` examples |
| `flowchart_showcase` | `Flowchart` with branching, cycles, dashed/thick edges, nested subgraphs, class styles, and item callbacks |
| `graph_showcase` | Scrollable `Graph` layouts with compact and rounded node/edge variants, clickable nodes, hover styling, and path status |
| `pan_view` | `PanView` with a centered clickable `Graph`: bounded free panning, arrow/hjkl controls, and animated reset-to-center |
| `sparkline_showcase` | Animated `Sparkline` samples (CPU-like usage, download/upload) |
| `heatmap` | Heatmap-style grid with color gradients |
| `progress_zones` | Several `ProgressBar` styles/zones (CPU, memory, disk, network) |
| `visual_effects` | `EffectScope` post-processing: monochrome, palettes, scanlines, rainbow, CRT presets |
| `effects_ripple` | Phase-owned ripple effects: looping background wave plus one-shot burst |
| `effect_scope_dot_field` | Tabbed full-screen custom `EffectScope` shaders: neon bloom, veiled lights, ember drift, hearth glow |
| `effect_backdrop_transitions` | Screen transitions from custom effects that read their backdrop: iris, wipe, dissolve, per-cell crossfade |

---

## Styling & Themes

| Example | Description |
|---------|-------------|
| `theme_showcase` | All 30 built-in theme presets through `ThemeProvider`, with palette swatches, widgets, Markdown, and syntax (`markdown`, `syntax-syntect` optional) |
| `live_host_colors` | `App::system_theme()` plus runner-managed host terminal color refresh for app-owned tokens |
| `alpha_foreground_backdrop` | Repro for alpha foreground blending against parent backgrounds vs terminal fallback |
| `color_contrast` | Automatic text readability on varied backgrounds |
| `gradient_widgets` | Gradient-themed `ProgressBar`, `Slider`, `Table`, `SearchPalette` |
| `hover` | Hover styles across interactive widgets |
| `in_process_hot_reload` | [Edit a running task queue](design/in-process-hot-reload.md) through JSON while keeping focus, selection and typed state. |
| `watched_file` | Change labels and layout in a file with [`WatchedFile`](design/in-process-hot-reload.md#add-it-to-an-app) while typing a note |

---

## Inline Mode

| Example | Description |
|---------|-------------|
| `inline` | Inline viewport: draft input and `ctx.append_transcript_lines` rich log lines |
| `native_scroll_chat` | Claude Code / Gemini CLI style transcript using `ctx.append_transcript_element` + native scrollback |
| `inline_choices` | Inline theme/target pickers and apply-to-insert summary |
| `inline_list_picker` | Inline list picker over command list |
| `inline_auto_height` | Inline viewport auto-height behavior |
| `inline_autowrap` | Inline viewport autowrap behavior |

---

## ScrollView

| Example | Description |
|---------|-------------|
| `scroll_view_scroll_to_key` | `ScrollView` + smooth `scroll_to_key`: search jumps to matching keyed message |
| `scroll_view_both_axes` | `ScrollView` with `ScrollAxis::Both`: vertical + horizontal pan and scrollbars |
| `smooth_scroll_targets` | Distance-adaptive smooth target scrolling across `ScrollView`, `DocumentView`, and `TextArea` with user-cancel behavior |
| `scroll_view_stress` | Stress: many `Frame` + `DocumentView` children (FPS) |
| `scroll_view_opencode_repro` | Opencode-like session: sidebar, timeline, search/theme overlays |

---

## Diagnostics & Stress Tests

| Example | Description |
|---------|-------------|
| `diagnostics` | Render/mouse diagnostics hub: active, idle, and tabbed behavior metrics |
| `stress_test` | Large list + text field + optional FPS overlay |
| `widget_gallery` | Built-in widgets: checkboxes, progress bars, spinners, sliders |
| `widgets` | Filterable demo: tabs, list, table, scroll, border toggles |
| `auto_height_test` | `TextArea` + `DocumentView` with `Length::Auto` height behavior |
| `ssh_host` | [OpenSSH forced command](hosting.md#openssh-forced-command) with native TTY input and resize, plus [reconnection](hosting.md#reconnect-over-ssh) on a personal account |
| `ssh_resume` | [Reconnect to a running app](hosting.md#with-the-terminal-widget) on a Unix shell account (requires `terminal`) |
| `hosted` | A [host](hosting.md) without a window: its own event loop, frames drawn from their damage, and services |
| `ansi_passthrough` | Render styled text from raw ANSI escape strings |
| `ascii_canvas_exporter` | Materialize `AsciiCanvas` art + effects into `FrameSequence` JSON |
| `paint` | Braille paint canvas demo |
| `theme_audit` | Render a console UI across built-in theme presets for visual audit |
| `theme_tokens` | Showcase syntax/diff/markdown theme token palettes |
| `transition_color` | Property-scoped `ctx.transition(...)` color/value interpolation |

---

## Feature-Gated Examples

### `big-text`

| Example | Description |
|---------|-------------|
| `big_text` | `BigText`: FIGlet fonts, horizontal/vertical/rainbow gradients |
| `figlet_editor` | FIGlet editor: per-character glyphs, font selection, import/export |
| `burst_effects` | Charge-and-release burst effects on BigText glyphs |

```bash
cargo run --example big_text --features big-text
cargo run --example figlet_editor --features big-text
cargo run --example burst_effects --features big-text
```

### `diff-view`

| Example | Description |
|---------|-------------|
| `diff_hub` | `DiffView` hub: before/after compare and patch-based unified/split modes |
| `diff_hunk_navigation` | Global hunk navigation across one auto-height patch-backed `DiffView` per file inside a keyed `ScrollView` |
| `diff_inline_comments` | Click a source row or drag through its line-number gutter to create highlighted single- or multiline review ranges with editable full-width comments |

```bash
cargo run --example diff_hub --features diff-view
cargo run --example diff_hunk_navigation --features diff-view
cargo run --example diff_inline_comments --features diff-view
```

### `qr-code`

| Example | Description |
|---------|-------------|
| `qr_code` | `QrCode` across render modes, error correction levels, quiet zones, and payload sizes, with a viewport fit check that swaps in a fallback rather than clipping the symbol |

```bash
cargo run --example qr_code --features qr-code
```

### `image`

| Example | Description |
|---------|-------------|
| `image` | `Image` widget: procedural PNG, GIF, playback controls |
| `image_modes` | `TextArea` inline image sentinels vs attachment mode |
| `messenger` | Chat UI with plain/rich messages and optional images |

```bash
cargo run --example image --features image
cargo run --example image_modes --features image
cargo run --example messenger --features image
```

### `markdown`

| Example | Description |
|---------|-------------|
| `markdown_hub` | Markdown hub: preview, table rendering options, and hyperlink handling |
| `document_view_mermaid` | Markdown `DocumentView` rendering Mermaid fenced blocks, including Gantt schedules, for supported diagram types |

```bash
cargo run --example markdown_hub --features markdown
cargo run --example document_view_mermaid --features markdown
```

### `markdown` + `syntax-syntect`

| Example | Description |
|---------|-------------|
| `markdown_editor_sync` | Live markdown editor + preview with bidirectional scroll sync |

```bash
cargo run --example markdown_editor_sync --features markdown,syntax-syntect
```

### `syntax-syntect` and `syntax-extra`

| Example | Description |
|---------|-------------|
| `syntax_theme_compare` | Side-by-side syntax highlighting themes |
| `yazi` | Compact Yazi-inspired file browser: resizable borderless panes, keyboard/mouse navigation, full-row selection, directory previews, Nerd Font icons, and syntax-highlighted file previews |

```bash
cargo run --example syntax_theme_compare --features syntax-syntect
cargo run --example yazi --features syntax-extra
```

`yazi` requires `syntax-extra` because its shared file-path detection is used to
demonstrate the extended grammar set.

### `terminal`

| Example | Description |
|---------|-------------|
| `managed_terminal` | Start, restart and inspect the exit of a widget-owned child process |
| `terminal_filetree_devtools` | `FileTree` + `ManagedTerminal` devtools split |
| `terminal_search_highlight` | Display-column search highlighting through snapshot decorations |
| `terminal_copy_mode` | Vim-style copy-mode navigation, selection copying, and copy feedback |
| `terminal_hints` | URL/OSC 8 link/path/Git/custom hint mode with end labels, immediate lowercase-copy/uppercase-open activation, and copy flash |
| `animated_panes` | Moving and resizing terminal panes via `Animated` (`position_transition` + `size_transition`) with surface motion and deferred PTY resize |

```bash
cargo run --example managed_terminal --features terminal
cargo run --example terminal_filetree_devtools --features terminal
cargo run --example terminal_search_highlight --features terminal
cargo run --example terminal_copy_mode --features terminal
cargo run --example terminal_hints --features terminal
cargo run --example animated_panes --features terminal
```

### `terminal-images`

| Example | Description |
|---------|-------------|
| `terminal_images` | Kitty graphics escapes drawn inside a terminal pane child's output |
| `terminal_patch_layers` | Native Kitty images with ordinary text/block overlays, mode transitions and host resizing |
| `image_backdrop` | Terminal-pane and `Image` widget pictures dimming with the cells beside them under a modal backdrop |

```bash
cargo run --example terminal_images --features terminal-images
cargo run --example image_backdrop --features terminal-images
```

### `theme-reload`

| Example | Description |
|---------|-------------|
| `theme_hot_reload` | Live theme reload from a watched TOML file |

```bash
cargo run --example theme_hot_reload --features theme-reload
```

### `devtools`

| Example | Description |
|---------|-------------|
| `devtools` | Minimal app that emits periodic `debug_log!` lines for the DevTools logs tab |
| `inspector` | Three components, a clipped table, a modal and a slow save to take apart with the DevTools inspector (`Shift+F12`) |

```bash
cargo run --example devtools --features devtools
```
