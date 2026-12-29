# Display Widgets (Read-Only)

Structural and Mermaid-style diagram widgets (`Graph`, `Flowchart`,
`SequenceDiagram`, `ClassDiagram`, `StateDiagram`, `ErDiagram`, `GanttDiagram`)
live on their own page: [Diagrams](diagrams.md).

## Text

Renders styled text.

| Prop | Type | Description |
|------|------|-------------|
| `content` | `impl Into<String>` | **Constructor** - text content |
| `from_spans` | `impl IntoIterator<Item = Span>` | Construct from styled spans |
| `from_source` | `TextSource` | Construct a live label, defaulting to flexible width and one-row height |
| `from_source_auto` | `TextSource` | Live label measured from current content on both axes |
| `from_ansi` | `&str` | Construct from ANSI-escaped string (SGR sequences → styled spans) |
| `style` | `Style` | Text style |
| `overflow` | `Overflow` | Choose clipping, ellipsis, or wrapping |
| `marquee` | `impl Into<Marquee>` | Configure motion for overflowing single-line text |
| `presentation` | `LabelPresentation` | Set overflow, marquee, and the overflow effect together |
| `fade_overflow` | `u16` | Clip and fade clipped edges over this many columns |
| `width` | `Length` | Width |
| `height` | `Length` | Height |

```rust
use tui_lipan::Marquee;

Text::new("Long document title")
    .width(Length::Px(16))
    .height(Length::Px(1))
    .fade_overflow(4)
    .marquee(Marquee::looping())
```

`marquee(true)` starts at the head, waits 450 ms, scrolls one column every 90 ms,
and pauses 720 ms at the tail before restarting. `marquee(false)` restores the
label at rest. Use `Marquee::looping()` to scroll through a dimmed ` · `
separator. The active loop uses every visible column when the head comes back
into view. Use `loop_delay` to hold that starting window after each lap, and
`start_delay` to set the initial pause. Use `Marquee::ping_pong()` to reverse at each end, or `Marquee::once()` to
stop at the far end. Set `interval`, `start_delay`, `end_delay`, `direction`,
`repeat`, `easing`, `separator`, or `trigger` on any preset. Use
`MarqueeTrigger::Hover` to activate motion while the pointer is over the text.

`LabelPresentation::overflow_effect` accepts a `VisualEffect`, including an
[`EdgeFade`](layout.md#edge-fade). This builder preserves the selected overflow
strategy. `fade_overflow(width)` is shorthand for `Overflow::Clip` with a
background fade that takes 180 ms to appear when scrolling clips an edge.
Set `overflow_transition` to choose another duration. Each fade clears as soon
as that edge shows a complete title boundary or reaches the loop separator.
The label's own width determines overflow. An ancestor may clip the painted
label without moving the fade. Text uses motion and overflow effects when
allocated one row and the content is a single line. Wrapped text uses ordinary
wrapping.

In a `Text` struct literal, replace `overflow: mode, marquee: enabled` with
`presentation: LabelPresentation::new().overflow(mode).marquee(enabled)`.
Use `LabelPresentation::default()` for automatic overflow with no marquee or
effect. The `overflow(...)` and `marquee(bool)` builders still work.

```rust
Text::new("Hello, World!")
    .style(Style::new().fg(Color::Cyan).bold())
    .overflow(Overflow::Ellipsis)
```

```rust
// Render ANSI-styled output (ls --color, compiler errors, git diff, etc.)
Text::from_ansi("\x1b[31merror\x1b[0m: file not found")
```

`TextSource` shares immutable styled spans between app state and a mounted label. Call
`source.set([Span::new("Working")])` to update it, then return `Update::paint()` without
rebuilding the view. With the `terminal` feature, `Update::terminal_paint()` can repaint just
changed source rows together with terminal damage. Keep the label's allocated width and height
independent of its contents for paint-only updates; use `Update::render()` for content-sized text.
Source updates preserve styling, truncation, and the renderer's ordinary compositing rules.

```rust
use tui_lipan::TextSource;

let source = TextSource::new([Span::new("Ready")]);
let label = Text::from_source(source.clone()).overflow(Overflow::Ellipsis);
// Later, in update():
source.set([Span::new("Working")]);
// Return Update::paint(), or Update::terminal_paint() when only live sources changed.
```

For a changing description, let the label measure its current spans. Return
`Update::render()` so wrapping and the position of following siblings change
together. A retained label reads the latest source during measurement.

```rust
use tui_lipan::TextSource;

let description = TextSource::new([Span::new("Loading…")]);
let label = Text::from_source_auto(description.clone()).overflow(Overflow::Wrap);

// In update()
if description.set([Span::new("Ready\nThree files changed")]) {
    Update::render()
} else {
    Update::none()
}
```

The debug paint guard permits content updates from the same source when both dimensions are
independent of content. Changing the source binding, base style, overflow, or sizing still requires
reconciliation; content-sized labels still require layout.

For existing `Text` or `TextNode` struct literals, add `source: None` or use the constructors.
These types now carry UI-thread state through an optional `TextSource` and are no longer
`Send`/`Sync`. Send plain strings or spans through a command and update the source on the UI thread.

---

## DocumentView

Read-only rich document renderer with pluggable formatting.

Use it for markdown previews, formatted logs, and custom read-only views where
display content differs from source text.

| Prop | Type | Description |
|------|------|-------------|
| `value` | `impl Into<Arc<str>>` | **Constructor** - source text |
| `content_type` | `Arc<str>` | Optional formatter hint (`"markdown"`, etc.) |
| `formatter` | `impl ContentFormatter` | Custom formatting strategy for the whole document |
| `image_resolver` | `DocumentImageResolver` | Opt into still previews below image links. Decoding requires `image` |
| `code_syntax_strategy` | `impl TextAreaColorStrategy` | Highlight code blocks with `syntax-lipan` or `syntax-syntect` |
| `width` | `Length` | Width |
| `height` | `Length` | Height |
| `wrap` | `bool` | Word-wrap long lines (default: `true`) |
| `border` | `bool` | Show/hide outer border (default: `false`) |
| `border_style` | `BorderStyle` | Border glyph variant |
| `hover_border_style` | `BorderStyle` | Border variant when hovered |
| `padding` | `impl Into<Padding>` | Inner padding |
| `table_wrap` | `bool` | Wrap table cell text within column width |
| `table_width_mode` | `DocumentTableWidthMode` | `Content` (natural) or `Fill` (stretch to viewport) |
| `table_outer_frame` | `bool` | Show/hide outer table frame |
| `table_inner_frame` | `bool` | Show/hide inner table separators |
| `table_cell_padding` | `u16` | Horizontal padding inside each table cell |
| `table_border_variant` | `BorderStyle` | Table border glyph variant (`Plain`, `Rounded`, `Double`, etc.) |
| `table_border_style` | `Style` | Style for table borders (color/emphasis) |
| `line_numbers` | `bool` | Source-mapped line-number gutter |
| `line_number_mode` | `DocumentLineNumberMode` | `Visual` (visual row index) or `Source` (source line mapping) |
| `min_line_number_width` | `u8` | Minimum line-number gutter digit width |
| `line_number_separator` | `bool` | Show/hide built-in line-number separator (`" │ "`, default: `true`) |
| `line_number_content_gap` | `u16` | Empty cells between built-in line numbers and content |
| `line_number_style` | `Style` | Style override for built-in line-number gutter text |
| `gutter_inset` | `u16` | Empty cells before the gutter / line numbers |
| `line_bar` | `impl Fn(usize, &Theme) -> Option<Color> + 'static` | Mark each visible wrap of a zero-based source line with a heavy left stroke. Return `None` to skip a line. Uses a touching border, frame decoration, vertical divider or single-cell splitter handle, then an existing blank gutter cell. Reserves no width. Hover and drag keep the handle visible. |
| `style` | `Style` | Base style |
| `hover_style` | `Style` | Hover style |
| `extend_hover_style` / `inherit_hover_style` | `Style` / `()` | Extend or inherit the hover theme role instead of replacing it |
| `focus_style` | `Style` | Focus chrome style |
| `extend_focus_style` / `inherit_focus_style` | `Style` / `()` | Extend or inherit the focus theme role instead of replacing it |
| `focus_content_style` | `Style` | Text content style when focused |
| `selection_style` | `Style` | Text selection style |
| `extend_selection_style` / `inherit_selection_style` | `Style` / `()` | Extend or inherit the text-selection theme role instead of replacing it |
| `highlight_full_width` | `bool` | Extend per-line background highlights across full content width |
| `doc_styles` | `DocumentStyles` | Replace all element styles (heading/code/link/table/hr/diagram/etc.); the theme's document styles no longer apply |
| `code_block_style` | `Style` | Shortcut - sets `doc_styles.code_block_style` (merged over active theme) |
| `code_block_header_style` | `Style` | Shortcut - sets `doc_styles.code_block_header_style` for language header labels |
| `code_block_width` | `Length` | Width of fenced code-block background rectangles (`Flex(1)` default, `Auto`, `Px(n)`, `Percent(p)`). `Px`/`Percent` are fixed while wrapping and minimum widths with `wrap(false)` |
| `code_block_padding` | `CodeBlockPadding` | Vertical padding around fenced code blocks (`None` default, `HalfBlock`, `Full`) |
| `code_block_inset` | `u16` | Blank columns between a code block's edge and its code (default `1`) |
| `code_block_header` | `CodeBlockHeader` | Language header row at top of fenced code blocks (`None` default, `Label`, `Icon`, `IconAndLabel`) |
| `diff_blocks` | `DiffViewMode` | Opt into unified or split rendering for fenced patches (requires `markdown` and `diff-view`) |
| `diff_block_line_numbers` | `bool` | Show source coordinates from patch hunks inside enhanced diff blocks (default `true`) |
| `tooltips` | `TooltipConfig` | Hover tooltips for parts that hide information: an icon-only header names its language, a link shows its URL |
| `scroll_offset` | `usize` | Controlled vertical scroll offset |
| `scroll_to_source_line` | `usize` | Scroll-sync target source line |
| `scroll_behavior` | `ScrollBehavior` | `Instant` by default; opt into smooth `scroll_to_source_line` movement |
| `scroll_transition` | `TransitionConfig` | Shortcut for smooth source-line target movement |
| `scrollbar` | `bool` | Show/hide vertical scrollbar |
| `scrollbar_config` | `ScrollbarConfig` | Full scrollbar configuration (variant, gap, thumb, thumb styles) |
| `h_scrollbar` | `bool` | Show/hide horizontal scrollbar (only when `wrap` is `false`) |
| `scroll_wheel` | `bool` | Enable/disable mouse wheel scrolling (default: `true`) |
| `scroll_wheel_multiplier` | `u16` | Override the app-wide wheel line multiplier for this DocumentView |
| `focusable` | `bool` | Accept keyboard focus (default: `true`); mouse selection and copy shortcuts still work when false |
| `tab_stop` | `bool` | Participate in Tab/Shift-Tab traversal while focusable (default: `true`) |
| `on_focus` / `on_blur` | `Callback<()>` | Focus transition callbacks |
| `on_scroll` | `Callback<ScrollEvent>` | Scroll callback |
| `on_click` | `Callback<DocumentClickEvent>` | Click callback with source-line mapping |
| `on_context_menu` | `Callback<(DocumentClickEvent, MouseEvent)>` | Right-button press with source line, link URL if hit, and popup coordinates; preserves selection |
| `on_select` | `Callback<DocumentSelectEvent>` | Text selection callback |
| `on_key` | `KeyHandler` | Focused keyboard handler |
| `shared_selection_id` | `Arc<str>` | Group id for cross-DocumentView selection/copy within the same `ScrollView` |
| `triple_click_mode` | `TripleClickSelectionMode` | Triple-click selects a visual line or paragraph |

`DocumentView` ships with `PlainFormatter` by default.

For inline/message-style read-only blocks, wrapped `DocumentView` now
implicitly behaves like `height: Length::Auto` when all of these are true:
default `height: Flex(1)`, `wrap: true`, `scrollbar: false`,
`h_scrollbar: false`, and `focusable: false`. Set `.height(...)`
explicitly when you want viewport-style behavior instead.

When using `DocumentView::markdown()`, default heading/link/code/table styling is
derived from `Theme::document`. Use `.doc_styles(...)` or a custom
`MarkdownFormatter::styles(...)` only when you want local overrides.

### Image links and previews

Markdown `![alt](src)` displays a clickable label. An empty label displays `src`.
With the optional `image` feature, a resolver can also supply a preview directly below
the line. Wrapped labels keep one preview. Its rows point to the label's source line
and clicking either reports the same [document event](../events.md#documentclickevent).
Selection and copy include the label once. The image contributes no extra text or newlines.

This helper uses `markdown` and works with or without `image`.

```rust features=image,markdown
use tui_lipan::{DocumentImage, DocumentImageResolver, DocumentView};

fn article(bytes: &'static [u8]) -> DocumentView {
    let icon = DocumentImage::from_bytes(bytes).map(|p| p.max_size((20, 10)));
    let catalog = DocumentImageResolver::new(move |url| match url {
        "asset:icon" => icon.clone(),
        _ => None,
    });
    DocumentView::new("![App icon](asset:icon)").markdown().image_resolver(catalog)
}
```

- Decode small trusted assets once. `from_bytes` returns `None` on decode failure or in
  a build without `image`, including wasm32. The document never opens paths or fetches URLs.
  Leave unknown or pending destinations unresolved to keep the link alone.
- Keep a clone of the resolver in app state. Layout can call it during measurement and
  reconciliation. Replace the resolver when the catalog changes so cached geometry updates.
  Use a command for external I/O. Only pass trusted bytes to the decoder.
- `max_size((columns, rows))` defaults to `(48, 12)`. Zero hides the preview.
  The available text width excludes padding, gutters and scrollbar space. Hosted frames
  carry pixel placements. Cell captures and inline mode use colored half blocks.
- Custom formatters can call `FormattedLine::image_link(byte_range, destination)` on a
  styled label in both formatting passes. Tables and literal code retain their existing
  cell and code rendering. Use the standalone `Image` widget for animated media.

Try `cargo run --example rich_document --features markdown,image`. Press `p` to toggle
previews. Remove `image` to exercise the link-only build, where `p` toggles line numbers.
`callbacks::open_document_link()` opens only HTTP, HTTPS and mailto destinations.

### Markdown formatting

For [streaming replies](../perf.md#streaming-markdown-into-documentview),
keep passing the full Markdown string as it grows. The built-in formatter
can reuse completed blocks while reinterpreting the trailing text.

With feature `markdown`, you can use `MarkdownFormatter`:

```rust features=markdown
use tui_lipan::MarkdownSpacing;

DocumentView::new("# Hello\n\n| A | B |\n|---|---|\n| 1 | 2 |")
    .markdown()
    .line_numbers(true)
    .wrap(true);

DocumentView::new("# Header\nBody")
    .markdown_spacing(MarkdownSpacing::COMPACT)
```

`MarkdownSpacing` holds the vertical spacing rules between rendered blocks. It
ships three presets:

- `MarkdownSpacing::BALANCED` **(default for `.markdown()`)**: separates sections
  and distinct paragraphs with a single blank row, keeping a blank row above and
  below headings (consecutive headings stay tight unless separated in source),
  keeping colon-terminated lead-in paragraphs (`Bullets:`, `Rust:`, etc.)
  attached to an immediately following list, code block, diagram, table, or
  blockquote, absorbing redundant blank rows around horizontal rules, collapsing
  consecutive blank lines, and trimming leading/trailing blank lines.
- `MarkdownSpacing::LOOSE`: preserves explicit blank source lines between blocks
  (collapsing consecutive blank runs to a single row and trimming leading/trailing
  blank lines) and adds a spacer before fenced code/diagram blocks that
  immediately follow non-blank content.
- `MarkdownSpacing::COMPACT`: drops blank lines and block spacers so blocks sit
  flush against each other, suited for dense previews such as chat cards or
  narrow side panels.

Override single rules with struct update syntax, for example headings that sit
directly on their body:

```rust features=markdown
use tui_lipan::{MarkdownSpacing, SourceSpacing};

DocumentView::new("# Header\nBody").markdown_spacing(MarkdownSpacing {
    heading_after: SourceSpacing::Never,
    ..MarkdownSpacing::BALANCED
})
```

See [`MarkdownSpacing`](../enums.md#markdownspacing) for every field.

Set it on `DocumentView` via `.markdown_spacing(...)` (which
updates an existing `MarkdownFormatter` in place without resetting
`.render_diagrams(...)` or custom styles) or directly on the formatter via
`MarkdownFormatter::spacing(MarkdownSpacing)`. Fenced code blocks follow
CommonMark delimiter matching for both backtick (`` ``` `` / ```` ```` ````)
and tilde (`~~~` / `~~~~`) fences, so longer outer fences preserve shorter
nested fences inside them.

Mermaid fenced blocks render as diagrams for the supported subset: flowchart,
sequence, class, state, ER, pie, and gantt diagrams. To build any of these as a
widget directly (rather than from a markdown fence), see the
[Diagrams](diagrams.md) page. Flowcharts tolerate `subgraph`
grouping and standalone node declarations. Sequence diagrams support
participants, actors, arrow messages, self messages, `loop` grouping, and
single-line `Note over`, `Note left of`, or `Note right of` notes. State
diagrams tolerate composite `state ... { ... }` grouping. Gantt diagrams support
`title`, `dateFormat YYYY-MM-DD`, `section`, task ids, explicit `YYYY-MM-DD`
starts, `after <id>` dependencies, day durations, and `crit` / `active` /
`done` / `milestone` tags. Diagram cells inherit `code_block_style`, then apply
the diagram-specific `DocumentStyles` slots
(`diagram_node_fill_style`, `diagram_node_border_style`,
`diagram_node_label_style`, and `diagram_edge_style`) for flowchart, sequence,
class, state, and ER diagrams. Gantt diagrams use label, primary/border, edge,
and muted diagram slots, then derive foreground-only status task-bar shades from
the primary/border color with the shared gradient utility so `pending`,
`active`, `done`, `critical`, and `milestone` rows remain distinguishable inside
themed markdown previews without painting a task-area background. Pie diagrams
are text-only and inherit only the code-block style.
Flowcharts support Mermaid `style` directives for opaque hex
`fill`, `stroke`, and `color` node colors; those explicit directives override
the diagram theme slots. Alpha hex in Mermaid style directives is rejected for
now rather than silently ignored.

To render mermaid fences as plain code blocks instead of diagrams, call
`.render_diagrams(false)` on a `DocumentView` already configured with
`.markdown()` / `.markdown_spacing(...)`. The setting also exists directly on
`MarkdownFormatter::render_diagrams(bool)` for callers wiring a custom
formatter. Default is `true`.

```rust features=markdown
DocumentView::new("# Example")
    .markdown()
    .render_diagrams(false)
```

Keyboard scrolling (when focused): arrows, `j/k`, `PageUp/PageDown`, `Home/End`.

Under the default `FocusPolicy::OnDemand`, `DocumentView` remains focusable but is not focused at
startup. Tab, pointer focus, or `request_focus(key)` establishes focus. Use `.tab_stop(false)` to
keep explicit/pointer access while omitting the view from traversal.

`scroll_to_source_line(...)` maps the zero-based source line to the first matching
wrapped visual row. Add `.scroll_behavior(ScrollBehavior::smooth_default())`,
`.scroll_behavior(ScrollBehavior::smooth_adaptive())`, or `.scroll_transition(config)`
to animate that programmatic target; adaptive timing derives duration from row
distance and caps long jumps. Controlled `scroll_offset`, mouse wheel/key scrolling,
and scrollbar drag remain immediate and cancel any active smooth target.

Mouse text selection is independent of focusability: `.focusable(false)` removes
the widget from focus traversal while still allowing drag selection.

With `.wrap(false)`, use Shift+wheel or a horizontal wheel gesture to pan long
lines under the pointer. The line numbers and vertical position stay fixed,
even when the horizontal scrollbar is hidden or below the viewport. Horizontal
panning does not emit a vertical `on_scroll` event. Wheel events bubble to
ancestor scroll containers when `.scroll_wheel(false)` is set or the document
cannot scroll farther in that direction.

Use `.scroll_wheel_multiplier(lines)` when one `DocumentView` should scroll a
different number of lines per wheel tick than the app-wide
`App::scroll_wheel_multiplier(...)` setting.

Table drag-selection supports rectangular selection by row/column and copies as TSV.

When sibling `DocumentView` widgets under the same `ScrollView` share
`shared_selection_id`, linear drag selection can continue across widget
boundaries and shared copy concatenates text in visual order with newline
separators between document boundaries.
With `ScrollView::lazy_children`, selected rows stay available for copy after
they leave the built window. Keep row keys stable. Removing a key also removes
its saved selection. Copy only includes rows the user selected, and never
builds skipped rows to fill a gap.

### Code-block rectangles

Fenced code blocks paint `code_block_style`'s background as a straight-edged
rectangle. Any decoration (`code_block_padding`, `code_block_header`, or a
non-`Flex` `code_block_width`) mirrors `code_block_inset` on the right, so code
wraps that many columns earlier. Headers that do not fit are truncated with `…`.
Insets never widen the rectangle: when it is too narrow, they shrink, right side
first, until the widest character of the code fits.

### Tooltips

`.tooltips(config)` shows a tooltip while the pointer rests on a part of the
document that hides information: the icon of a `CodeBlockHeader::Icon` header
names its language, and a link whose text is not its URL shows the URL. The
`TooltipConfig` sets the delay, surface and placement, so the document's
tooltips can match the app's other `Tooltip`s:

```rust features=markdown
use std::time::Duration;
use tui_lipan::CodeBlockHeader;

let tips = TooltipConfig::new()
    .delay(Duration::from_secs(1))
    .placement(PopoverPlacement::AboveStart)
    .container_style(Style::new().bg(Color::rgb(0x2A, 0x2A, 0x2E)))
    .padding((0, 1));

DocumentView::new("# Header\nBody")
    .markdown()
    .code_block_header(CodeBlockHeader::Icon)
    .tooltips(tips)
```

### Custom markdown styles

Element styles come from `Theme::document`. Shortcuts such as
`.code_block_style(...)` and `.table_border_style(...)` patch one element over
the theme. `.doc_styles(...)` replaces every element style exactly, so empty
fields stay empty.

```rust features=markdown
use tui_lipan::{DocumentStyles, MarkdownFormatter};

// Via DocumentView::doc_styles - applies to any formatter
DocumentView::new("# Header\nBody")
    .markdown()
    .doc_styles(DocumentStyles {
        heading_styles: [
            Style::new().bold().fg(Color::Cyan),   // h1
            Style::new().bold().fg(Color::Blue),   // h2
            Style::new().bold().fg(Color::Green),  // h3
            Style::new().bold(),                   // h4
            Style::new().bold(),                   // h5
            Style::new().bold().dim(),             // h6
        ],
        link_style: Style::new().fg(Color::Blue).underline(),
        code_inline_style: Style::new().fg(Color::Green),
        code_block_style: Style::new().bg(Color::rgb(0x1E, 0x1E, 0x1E)),
        emphasis_style: Style::new().italic(),
        strong_style: Style::new().bold(),
        ..DocumentStyles::default()
    });

// Via MarkdownFormatter::styles - same effect, explicit formatter path
DocumentView::new("# Header\nBody")
    .formatter(MarkdownFormatter::default().styles(DocumentStyles {
        strong_style: Style::new().bold().fg(Color::Yellow),
        ..DocumentStyles::default()  // theme fills in the rest automatically
    }));
```

### Syntax highlighting

For a read-only source file, enable `syntax-lipan` and use `LipanSyntax` as
the formatter for the entire document.

```rust features=syntax-lipan
use tui_lipan::{DocumentView, LipanSyntax};

let source = DocumentView::new("print(42)")
    .formatter(LipanSyntax::new("python"));
```

For a Markdown preview, enable `markdown` and a syntax feature. With
`syntax-lipan` alone as the highlighter, `.markdown()` uses the language
tag on each code fence. With `syntax-syntect` enabled, including when both
features are on, `.markdown()` defaults to Syntect's `One Dark (Atom)`.
Choose a strategy explicitly to override that default.

```rust features=markdown,syntax-lipan
use tui_lipan::{DocumentView, LipanSyntax};

let preview = DocumentView::new("```rust\nfn main() {}\n```")
    .markdown()
    .code_syntax_strategy(LipanSyntax::default());
```

For streaming Markdown, keep appending to the same source string and pass
the updated value to `DocumentView`. With Syntect, code fences from 4 KiB
through 2 MiB can reuse highlighting up to the last complete line. The final
line is parsed again because the next chunk can finish a token. Changing
the language, theme or earlier text can require a full parse. Each UI thread
keeps up to 16 recent fences within a combined 2 MiB source budget. Wrapping
and visual layout still run when the document changes.

For broad grammar coverage, enable `syntax-extra` in addition to
`syntax-syntect`. It supplies the bat-curated syntax set, including TOML,
TypeScript/TSX, Dockerfile, Vue, Zig, and Terraform.

### Fenced patches

By default, `diff` and `patch` fences use the document's diff palette for
line coloring. With `markdown` and `diff-view` enabled, opt into DiffView's
word highlights, source line numbers and side-by-side alignment.

```rust features=markdown,diff-view
use tui_lipan::{DiffViewMode, DocumentView};

let patch = "```diff\n--- a/retry.rs\n+++ b/retry.rs\n@@ -42 +42 @@\n-let n = 3;\n+let n = 5;\n```";
let preview = DocumentView::new(patch)
    .markdown()
    .diff_blocks(DiffViewMode::Split)
    .wrap(true);
```

Use `DiffViewMode::Unified` for one column. Split blocks also switch to one
column when fewer than 24 columns are available inside the insets. Both
layouts scroll with the surrounding document. Unified text is selectable
by character. A split block selects and copies as one original unified
patch, without gutters, visual wraps or the divider.

File headers (`---` and `+++`) supply the extension for the configured code
syntax strategy. Hunk headers (`@@`) supply line numbers. Call
`.diff_block_line_numbers(false)` to hide them independently of document
line numbers. Headerless change fragments can still show word highlights.
Unclosed fences, malformed hunks and unsupported patch formats keep their
ordinary code-block presentation, including while Markdown streams in.

Run `cargo snap sketches --features markdown,diff-view,syntax-lipan -- diff-blocks`
to compare both layouts.

---

## AsciiCanvas

Renders ASCII art as text lines, cell grids, or multi-frame sprite sheets.

### Constructors

Choose the constructor that matches your input.

```rust
use std::sync::Arc;
use tui_lipan::{AsciiCanvas, AsciiCell, FrameSequence};

let lines = AsciiCanvas::new(["Line 1", "Line 2"]);
let cells = AsciiCanvas::from_cells(2, 1, [AsciiCell::new('A'), AsciiCell::new('B')]);
let blank = AsciiCanvas::blank(6, 3);
let diagonal = AsciiCanvas::with_cell_fn(6, 3, |x, y| {
    let ch = if x == y { '*' } else { '.' };
    AsciiCell::new(ch).style(Style::new().fg(Color::Cyan))
});

fn sprite(sequence: FrameSequence) -> AsciiCanvas {
    AsciiCanvas::from_sequence(Arc::new(sequence))
}
```

### Frame Sequence API

`FrameSequence::from_json` reads ASCII Motion content, color maps, tags and frame
durations. Use `.frame(index)` or `.frame_by_tag(key, value)` for a static pose.
For automatic playback, share an `Arc<FrameSequence>` across renders and choose
[`AsciiPlayback`](../enums.md#asciiplayback). The first frame sets the natural size,
so give all frames the same grid dimensions.

```rust
use std::sync::Arc;
use tui_lipan::{AsciiCanvas, AsciiPlayback, FrameSequence};

fn activity(sequence: Arc<FrameSequence>) -> AsciiCanvas {
    AsciiCanvas::from_sequence(sequence)
        .frame_by_tag("direction", "left")
        .playback(AsciiPlayback::Loop)
}
```

The app clock starts on the first paint. Changing the sequence, starting frame or
mode restarts playback. Restyling and resizing preserve elapsed time. The app can
still inspect the chosen starting pose with `resolved_cells()`. See the animated
header in `examples/rich_document.rs`.

### Color Remapping

```rust
use std::sync::Arc;
use tui_lipan::{AsciiCanvas, FrameSequence};

fn recolor(seq: Arc<FrameSequence>) -> AsciiCanvas {
    let mut canvas = AsciiCanvas::from_sequence(seq.clone());
    if let Some(&first) = seq.collect_colors().first() {
        canvas = canvas.color_map(vec![(first, Color::Cyan)]);
    }
    if let Some(&fg) = seq.collect_fg_colors().first() {
        canvas = canvas.fg_color_map(vec![(fg, Color::White)]);
    }
    if let Some(&bg) = seq.collect_bg_colors().first() {
        canvas = canvas.bg_color_map(vec![(bg, Color::Black)]);
    }
    canvas
}
```

Per-channel maps take precedence over the unified map for their respective channel.

### Props

| Prop | Type | Description |
|------|------|-------------|
| `lines` | `Vec<String>` | **Constructor** - line-based content |
| `frame` | `usize` | Selected frame or start of playback |
| `playback` | `AsciiPlayback` | `Manual` (default), `Once` or `Loop` for sequences |
| `style` | `Style` | Base style |
| `background` | `Style` | Background-only style |
| `color_map` | `Vec<(Color, Color)>` | Unified fg+bg remap |
| `fg_color_map` | `Vec<(Color, Color)>` | Foreground-only remap |
| `bg_color_map` | `Vec<(Color, Color)>` | Background-only remap |
| `grid_size` | `(u16, u16)` | Grid dimensions (must match cells count) |
| `width` | `Length` | Width |
| `height` | `Length` | Height |

---

## BigText *(requires feature `big-text`)*

Large text rendered with ASCII or pixel fonts.

| Prop | Type | Description |
|------|------|-------------|
| `text` | `impl Into<RichText>` | Text content, set with `.text(...)`; accepts `Vec<Span>` for multicolor |
| `font` | `BigFont` | Font choice (see below) |
| `style` | `Style` | Base style (per-span styles override this) |
| `shadow` | `impl Into<Option<Shadow>>` | Shadow configuration |
| `with_shadow` | `Style` | Quick shadow with given style |
| `custom_figlet` | `impl Into<Arc<str>>` | Custom `.flf` FIGlet font content |
| `custom_figlet_from_file` | `impl AsRef<Path>` | Load custom `.flf` FIGlet font content from a file |
| `gradient` | `ColorGradient`, `GradientDirection` | Render-time color gradient |

`BigText::new()` creates an empty auto-sized widget; set content with `.text(...)`.
It does not expose `width` or `height` builder setters.

| Final builder | Returns | Behavior |
|---|---|---|
| `plain_fallback()` | `Element` | Use a single styled line when the art exceeds the allocated width |

Use `BigText::new().text("Status").font(BigFont::Small).plain_fallback()`
for a responsive heading. The fallback keeps the base and span styles, omits
the shadow and gradient, and uses an ellipsis if the label still overflows.
The full heading remains accessible. Widening the pane restores the art and
its measured height. By default oversized art clips.

**FIGlet fonts**: `Standard`, `Slant`, `Bloody`, `Colossal`, `Roman`, `SubZero`, `Poison`, `Nancyj`, `SmallPoison`, `DosRebel`, `AnsiShadow`, `Small`, `CustomFiglet`

**Pixel fonts**: `Pixel` (8x8 half blocks), `PixelBold`, `Quadrant` (2×2 block mapping)

```rust features=big-text
BigText::new()
    .text("Hello")
    .font(BigFont::AnsiShadow)
    .style(Style::new().fg(Color::Cyan));

// Multicolor via spans
BigText::new()
    .text(vec![
        Span::new("open").fg(Color::Cyan),
        Span::new("code").fg(Color::White),
    ])
    .font(BigFont::Standard);

// Render-time gradients
BigText::new()
    .text("FIRE")
    .font(BigFont::SubZero)
    .gradient(
        ColorGradient::new(Color::Yellow, Color::rgb(200, 0, 0)),
        GradientDirection::Vertical,
    )
```

> FIGlet smushing does not cross span boundaries in multicolor mode.

---

## QrCode *(requires feature `qr-code`)*

Scannable QR code rendered as terminal cells.

Use it to hand something off to a phone: device-flow login URLs, WiFi
credentials, TOTP enrollment secrets, or a link the user wants on another screen.

| Prop | Type | Description |
|------|------|-------------|
| `data` | `impl Into<Arc<str>>` | **Constructor** - payload to encode |
| `ecc` | `QrEcc` | Error correction level (default: `Medium`) |
| `render` | `QrRender` | Module-to-cell mapping (default: `HalfBlock`) |
| `quiet_zone` | `u16` | Light margin in modules (default: `4`, capped at `32`) |
| `dark` | `Color` | Dark module color (default: `Color::Black`) |
| `light` | `Color` | Light module color (default: `Color::White`) |
| `invert` | | Swap `dark` and `light` |
| `fit_within` | `(u16, u16)` | Optional available columns and rows, including the quiet zone |
| `fallback` | `impl IntoElement` | Rendered on encoding failure or when the symbol exceeds the supplied budget |

Two read-only helpers report the symbol's fixed geometry: `module_count()` gives
the symbol width in modules, and `size()` gives the `(width, height)` cell
footprint including the quiet zone. Both return `None` when the payload is too
long to encode.

```rust features=qr-code
use tui_lipan::QrEcc;

QrCode::new("https://tui-lipan.dev")
    .ecc(QrEcc::Quartile)
```

**Render modes**: terminal cells are roughly twice as tall as they are wide, so a
naive one-cell-per-module symbol comes out at a 1:2 aspect ratio that most
scanners reject. Both modes correct for this and differ only in module size:

| Mode | Footprint for `n` modules | Notes |
|------|---------------------------|-------|
| `HalfBlock` | `n` x `ceil(n / 2)` cells | Compact. Two module rows per cell row via `▀ ▄ █` |
| `Wide` | `2n` x `n` cells | Twice the physical size, reads better on low-resolution cameras |

### Sizing

Pass the inner cell budget to `fit_within` on each resize. Subtract any padding,
borders and space used by siblings. The builder checks both axes after applying
all options, and falls back to empty space if no fallback was supplied. Omitting
the budget preserves the previous encoding-only fallback. A larger declared
budget than the actual allocation can still clip the symbol.

```rust features=qr-code
use tui_lipan::{QrCode, Text};

fn handoff(room: (u16, u16)) -> QrCode {
    let url = "https://tui-lipan.dev";
    QrCode::new(url).fit_within(room).fallback(Text::new(url))
}
```

> Scanners expect dark modules on a light background, so the default styling
> paints explicit black on white rather than inheriting the terminal palette. A
> symbol rendered on a dark background is inverted and many readers will not
> decode it - reach for `invert()` only when you know the target scanner handles
> it.

See `cargo run --example qr_code --features qr-code`.

---

## Image *(requires feature `image`)*

Protocol-aware image rendering.

The optional `image` feature enables PNG, JPEG, GIF, and WebP codecs to keep app
binary size modest. Add `image-full-formats` if your app needs the broader
`image` crate default codec set, such as AVIF, BMP, DDS, EXR, HDR, ICO, PNM,
QOI, TGA, or TIFF.

SIXEL preserves up to 256 visible colors at the protocol's whole-percent RGB
precision. For richer images it uses an adaptive palette and ordered dithering.
When the background is known, the renderer composites alpha against it first.
Otherwise, pixels with alpha below 128 stay transparent and the rest are opaque.

| Prop | Type | Description |
|------|------|-------------|
| `src` | `impl Into<String>` | **Constructor** - image file path |
| `bytes` | `Arc<[u8]>` | In-memory image (use `Image::from_bytes(...)`) |
| `fit` | `ImageFit` | `Contain` (default), `Crop`, `Scale`, `Cover` |
| `protocol` | `ImageProtocol` | `Auto`, `Kitty`, `Iterm2`, `Sixel`, `Halfblocks` |
| `style` | `Style` | Container style |
| `alt` | `impl Into<Arc<str>>` | Fallback text and default accessible name. An explicit `semantic_name` takes precedence |
| `playback` | `ImagePlayback` | `Playing`, `Paused` |
| `repeat` | `ImageRepeat` | `Loop`, `Once` |
| `speed_percent` | `u16` | Animation speed percentage |
| `width` | `Length` | Width |
| `height` | `Length` | Height |

```rust features=image
use std::sync::Arc;
use tui_lipan::ImageProtocol;

Image::new("logo.png")
    .fit(ImageFit::Contain)
    .alt("Company Logo");

// From memory
fn logo(bytes: Arc<[u8]>) -> Image {
    Image::from_bytes(bytes).protocol(ImageProtocol::Auto)
}
```

**Animation** (GIF, animated WebP, APNG): advance automatically.
- Small GIFs are preloaded; large GIFs use a bounded worker channel.
- Controls via `playback`, `repeat`, `speed_percent`.
- Native Kitty animations keep the last displayed frame in place while the next frame is encoded
  asynchronously. Once an encoded frame is available, its transmission precedes its placeholders
  in the same paint, so first-loop playback starts immediately without flashing through empty
  frames.

**Under a modal backdrop** the image's pixels dim with the cells around it, encoded once as a
separate cached variant. See
[Terminal image passthrough](terminal-images.md#under-a-modal-backdrop) for what applies.

**Environment knobs:**

| Variable | Default | Description |
|----------|---------|-------------|
| `TUI_LIPAN_IMAGE_MAX_FPS` | `30` | Frame rate cap |
| `TUI_LIPAN_IMAGE_MAX_CATCHUP_MS` | `100` | Frame catch-up window |
| `TUI_LIPAN_IMAGE_ENCODE_WORKERS` | `1` | Async encoding workers (1–2) |
| `TUI_LIPAN_IMAGE_GIF_PRELOAD` | `true` | Eager GIF preloading |
| `TUI_LIPAN_IMAGE_GIF_PRELOAD_MAX_BYTES` | `262144` | Preload size cap |
| `TUI_LIPAN_IMAGE_GIF_PRELOAD_MAX_FRAMES` | `24` | Preload frame cap |
| `TUI_LIPAN_IMAGE_GIF_PRELOAD_BUDGET_MS` | `16` | Preload time cap |
| `TUI_LIPAN_IMAGE_GIF_WORKER_QUEUE` | `2` | Worker queue size (1–4) |
| `TUI_LIPAN_IMAGE_RESIZE_PAUSE_MS` | `0` | Optional pause after each host resize; `0` keeps image rendering active |
| `TUI_LIPAN_IMAGE_LAYOUT_STABILIZE_MS` | `120` | Pause while layout changes |

Host resizes impose no fixed image rendering delay by default, including pictures received from
terminal applications. Set `TUI_LIPAN_IMAGE_RESIZE_PAUSE_MS=180` to restore the previous pause on
hosts where repeated image uploads during a window drag are expensive. Animated `Image` widgets
still use the separate layout stabilization pause above when their geometry changes.

---

## VideoView

The optional `lipan-media` companion crate exports `VideoView`, `VideoFrame`,
`TimelineView`, `Waveform` and, on native targets, `MediaPlayer`, `PlaybackState` and `AudioMix`. Add
it with `cargo add lipan-media`, on the same release series as `tui-lipan`. `VideoView`
composes `Image`, `AsciiCanvas` or `Text` and has no focus or input handlers.

| Builder | Type | Behavior |
|---------|------|----------|
| `VideoView::new(frame)` | `Option<&VideoFrame>` | Display a shared picture or the placeholder |
| `size(columns, rows)` | `u16`, `u16` | Fit inside 40 × 12 cells by default, clamped to 1–1024 columns and 1–512 rows |
| `alt` | `impl Into<Arc<str>>` | Accessible name and placeholder, defaults to “Video” |
| `cells` | `bool` | Force colored half blocks, automatic on wasm. Native text capture otherwise uses the alt label |

```rust features=image
use lipan_media::{VideoFrame, VideoView};
use tui_lipan::Element;

fn camera(frame: Option<&VideoFrame>) -> Element {
    VideoView::new(frame).size(48, 14).alt("Stage camera").into()
}
```

Use `VideoFrame::from_rgb` for host-supplied pixels. Native file playback
requires FFmpeg and ffprobe on PATH. Sound is opt-in and requires ffplay.
From a framework checkout run `cargo run -p lipan-media --example player -- movie.mkv`.
Press Space to pause, arrows to seek, L to loop and M to toggle audio.
Use `[` and `]` to change speed and `0` to reset. Drag the waveform to scrub.

Use `TimelineView::new(position, duration)` to add a seek bar. Pass a `Waveform`
to display audio peaks. Handle `on_seek` to change position and `on_scrub` to
preview a drag before committing the seek. Both callbacks receive a `Duration`.
See `crates/lipan-media/README.md` for the worker loop, mixing and limits.

---

## Sparkline

Minimal inline chart for time-series data.

| Prop | Type | Description |
|------|------|-------------|
| `data` | `impl IntoIterator<Item = u64>` | **Constructor** for integer samples. Use `data_arc(Arc<[u64]>)` for shared data |
| `from_f64` | `impl IntoIterator<Item = f64>` | **Constructor** for signed or fractional samples, scaled to their full extent |
| `from_f64_range` | `(impl IntoIterator<Item = f64>, f64, f64)` | **Constructor** with fixed lower and upper bounds |
| `variant` | `SparklineVariant` | `Bars` (default), `Braille`, `Line` |
| `min` / `max` | `u64` | Lower and upper bounds in integer units |
| `chart_height` | `u16` | Multi-row height for all variants |
| `mirror_x` / `mirror_y` | `bool` | Reverse samples or flip the vertical direction |
| `max_points` | `usize` | Cap the sample count by downsampling |
| `aggregation` | `SparklineAggregation` | `Average`, `Min`, `Max`, `First`, `Last` |
| `zero_policy` | `SparklineZeroPolicy` | `MinGlyph` for a visible baseline at zero |
| `gradient` / `height_gradient` | `ColorGradient` | Map values or row positions to colors |
| `gradient_range` | `(u64, u64)` | Gradient range in integer units |
| `style` | `Style` | Base style |
| `rising_style` / `falling_style` / `flat_style` / `turn_style` | `Style` | Styles for each trend |
| `overflow` | `Overflow` | Default `Auto`. With flexible width, `ClipStart` and `Auto` retain the latest samples, `Wrap` downsamples the whole buffer |
| `width` / `height` | `Length` | Widget dimensions |

The floating-point constructors omit non-finite samples. They map the finite
range to integer units from 0 to 2⁵² before downsampling. Values outside a
fixed range saturate at its edges. The zero policy applies to the low end
of that range. For a live graph, use a fixed range so the same value keeps
the same height and color across updates.

```rust
use tui_lipan::prelude::*;

let trend = Sparkline::from_f64_range([-0.5, 0.25, 0.0, 0.75], -1.0, 1.0)
    .variant(SparklineVariant::Braille)
    .chart_height(4)
    .overflow(Overflow::ClipStart)
    .gradient(ColorGradient::new(Color::Green, Color::Red));
```

---

## Chart

Multi-series chart with axes, legend, thresholds, and viewport windowing.

`ChartSeriesMode::Line` draws one glyph per terminal cell, `Braille` uses a dense 2x4 subcell
grid, and `Bars` draws vertical columns. Custom `point_char` and `line_char` apply to `Line` mode.

| Prop | Type | Description |
|------|------|-------------|
| `series` | `Arc<[ChartSeries]>` / `series_arc` | Data series (`series(...)` collects into `Arc`; prefer `series_arc` when sharing) |
| `x_axis` | `ChartAxis` | X axis configuration |
| `y_axis` | `ChartAxis` | Y axis configuration |
| `thresholds` | `Vec<ChartThreshold>` | Horizontal threshold lines |
| `viewport_start` | `usize` | Start sample index for zoom |
| `viewport_len` | `Option<usize>` | Number of samples to show |
| `show_legend` | `bool` | Show series legend |
| `show_grid` | `bool` | Show background grid |
| `legend_style` | `Style` | Legend style |
| `grid_style` | `Style` | Grid style |
| `legend_separator` | `impl Into<Arc<str>>` | Legend entry separator |
| `border` | `bool` | Draw border |
| `border_style` | `BorderStyle` | Border appearance |
| `padding` | `impl Into<Padding>` | Inner padding |
| `width` | `Length` | Width |
| `height` | `Length` | Height |

```rust
use tui_lipan::prelude::*;
use tui_lipan::ChartThreshold;

let series = ChartSeries::new("CPU", [20.0, 80.0, 92.0, 51.0, 39.0])
    .mode(ChartSeriesMode::Braille)
    .style(Style::new().fg(Color::Cyan));

let chart = Chart::new()
    .series([series])
    .x_axis(ChartAxis::new().label("Time").range(100.0, 200.0))
    .y_axis(ChartAxis::new().label("CPU %").precision(1))
    .viewport_start(1)
    .viewport_len(Some(3))
    .show_legend(true)
    .legend_separator(" | ")
    .show_grid(true)
    .thresholds([ChartThreshold::new(80.0).style(Style::new().fg(Color::Red))]);
```

### Domain and axis labels

All series share the sample indices of the longest series. A shorter series
ends at its own last index. NaN and infinite samples leave gaps in lines,
Braille traces and bars. To keep independent horizontal scales, use separate
charts. The X range maps the first and last indices before windowing. With
five samples and `range(100.0, 200.0)`, a viewport starting at 1 with length
3 spans 125 through 175. An empty window has no numeric X labels and a single
sample has one. The Y range defaults to the finite values in the window.

| `ChartAxis` prop | Type | Description |
|---|---|---|
| `show` | `bool` | Show the axis and its labels |
| `label` | `impl Into<Arc<str>>` | Axis title. Reserve one extra row per title, above the plot for Y and below the ticks for X |
| `range` | `(f64, f64)` | Low and high values across the full domain |
| `precision` | `u8` | Fixed decimal places, capped at 15. Y defaults to two places and X trims trailing zeros |
| `ticks` | `u16` | Grid tick count |
| `tick_labels` | `impl IntoIterator<Item = impl Into<Arc<str>>>` | Replace numeric labels across the visible window |
| `style` | `Style` | Label style |

### Axis tick labels

The X axis labels its ends with sample indices by default (`0` … `59`). When the samples stand for
something else — clock times, dates, bucket names — pass the labels explicitly:

```rust
use tui_lipan::prelude::*;

let series = ChartSeries::new("CPU", [20.0, 80.0, 92.0, 51.0, 39.0]);
let chart = Chart::new()
    .series([series])
    .x_axis(ChartAxis::new().tick_labels([
        "22:40:00", "22:40:15", "22:40:30", "22:40:45", "22:40:59",
    ]));
```

Labels spread evenly across the axis: the first sits flush at the low end, the last flush at the
high end, the rest centre on their fractional position. A label that would collide with the one
before it is skipped, so the same list thins from five entries to three in a narrow plot rather
than overprinting. `tick_labels` works on `y_axis` too, where labels run bottom-to-top and are
right-aligned in the axis gutter.

---

## Heatmap

2D matrix visualization with gradient-colored cells or glyphs.

| Prop | Type | Description |
|------|------|-------------|
| `data` | `impl IntoIterator<Item = impl IntoIterator<Item = f64>>` | **Constructor** for a matrix of values |
| `from_shared` | `Arc<[Vec<f64>]>` | **Constructor** for a shared immutable matrix |
| `precision` | `u8` | Fixed decimal places for cell and legend values, capped at 15 |
| `row_labels` | `Vec<impl Into<Arc<str>>>` | Labels on the left side |
| `column_labels` | `Vec<impl Into<Arc<str>>>` | Labels on top |
| `gradient` | `ColorGradient` | Color gradient for value mapping |
| `range` | `(f64, f64)` | Explicit min/max for gradient normalization |
| `cell_mode` | `HeatmapCellMode` | `Background`, `Glyph(Arc<str>)`, or `GlyphForeground(Arc<str>)` |
| `cell_width` | `u16` | Character width per cell (default: 4) |
| `gap_x` | `u16` | Horizontal gap between cells in characters |
| `gap_y` | `u16` | Vertical gap between heatmap rows in lines |
| `legend_gap` | `u16` | Horizontal gap between legend markers/swatches |
| `legend_spacing` | `u16` | Vertical gap between the heatmap grid and legend |
| `legend_width` | `HeatmapLegendWidth` | Legend alignment: grid width or full inner width |
| `show_values` | `bool` | Display numeric values in cells |
| `show_legend` | `bool` | Show gradient legend below |
| `style` | `Style` | Base style |
| `label_style` | `Style` | Row/column label style |
| `legend_style` | `Style` | Legend style |
| `padding` | `impl Into<Padding>` | Inner padding |
| `border` | `bool` | Draw border |
| `border_style` | `BorderStyle` | Border appearance |
| `width` | `Length` | Width |
| `height` | `Length` | Height |

With `show_values(true)` in background mode, a number wider than the cell
displays `…`. Increase `cell_width` or reduce precision to show the number.
A missing entry in a short row or a non-finite value displays `—` without a
gradient color. Supply an explicit zero for a measured zero. Legend values
are hidden when both labels and one swatch cannot fit.

Use `HeatmapCellMode::Glyph(...)` when you want a repeated glyph texture with colored tile
backgrounds, or `HeatmapCellMode::GlyphForeground(...)` when you want only the glyph colored and
the background left untouched. Both glyph modes accept strings like `" "` as well as single
characters. `gap_x` and `gap_y` work in all modes and make sparse glyph layouts much easier to
read. `legend_gap` separates legend markers from each other, `legend_spacing` adds space between
the heatmap grid and the legend itself, and `legend_width(HeatmapLegendWidth::Full)` lets the
legend ignore the row-label gutter and stretch across the full inner width.

```rust
use tui_lipan::prelude::*;
use tui_lipan::{Heatmap, HeatmapCellMode, HeatmapLegendWidth};

let data = vec![
    vec![10.0, 25.0, 40.0, 55.0],
    vec![20.0, 35.0, 50.0, 65.0],
    vec![30.0, 45.0, 60.0, 75.0],
];

let heatmap = Heatmap::new(data)
    .row_labels(["Low", "Med", "High"])
    .column_labels(["Q1", "Q2", "Q3", "Q4"])
    .gradient(ColorGradient::new(Color::Rgb(60, 179, 113), Color::Rgb(226, 82, 87)))
    .range(0.0, 100.0)
    .cell_mode(HeatmapCellMode::GlyphForeground(" ".into()))
    .gap_x(1)
    .gap_y(1)
    .legend_gap(1)
    .legend_spacing(1)
    .legend_width(HeatmapLegendWidth::Full)
    .show_legend(true)
    .border(true);
```
