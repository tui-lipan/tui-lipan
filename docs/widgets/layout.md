# Layout & Container Widgets

## Scrolling Model

Several widgets support scrolling. Understand the two modes before choosing:

### Uncontrolled (default)

Do **not** set an explicit scroll offset property. The runtime manages internal scroll state on mouse wheel, key scrolling, and scrollbar drag.

```rust
ScrollView::new()
    .scrollbar(true)   // Draggable scrollbar out of the box
    .child(Text::new("One\nTwo\nThree"))
```

### Controlled

Set an explicit scroll offset property. The parent is the source of truth:

```rust
fn log_view(offset: usize, scrolled: Callback<usize>, content: Element) -> ScrollView {
    ScrollView::new()
        .offset(offset)
        .on_scroll_to(scrolled)
        .child(content)
}
```

### Scroll Callbacks

| Callback | Emits | Used by |
|----------|-------|---------|
| `on_scroll` | `ScrollEvent { offset, metrics, source_line }` | `ScrollView`, `DocumentView`, `TextArea` |
| `on_scroll_to` | `usize` (target offset) | `ScrollView`, `TextArea`, `List`, `Table` |
| `on_viewport_change` | `ScrollViewportEvent` | `ScrollView` |

---

## ThemeProvider

Wrap a child in `ThemeProvider::new(theme).child(child)` to change the theme
for that subtree. Siblings keep the surrounding theme. Explicit widget styles
still take precedence. For example, try a dark preview inside a light settings
screen. See [scoped themes](../styling.md#themeprovider-widget).

## ContextProvider

Use `ContextProvider::new(value).child(child)` to make a value available to
descendant components. Read it in a descendant view with
`ctx.use_context::<T>()`. The nearest provider of that type wins. The result
is `None` if no ancestor provides it.

Choose a distinct type for each setting. A wrapper such as `struct Region(String)`
distinguishes a region from other strings. Values must implement `Clone` and
`PartialEq` and have a `'static` lifetime. See [context methods](../components.md#context-methods).

## VStack / HStack

Vertical/Horizontal stack containers. They default to `gap: 0`, `width: Flex(1)`, and
`height: Flex(1)`.

Stacks fill available space by default. Use `Length::Auto` on either axis when a local
composition wrapper should size itself to its contents.

Layout pitfall checklist:
- Stacks consume remaining space by default. Use `Length::Px(...)` for fixed bars before giving the main content flexible space.
- A wrapping Auto `Flow` treats its wrap height as a floor. Put a `Flex` list (optionally `max_height`-capped) or a `Px` pane next to it: those siblings shrink so the wrapped chips stay whole, but not below a hard `min_height` / `min_width`. A Flow with an explicit Px or Percent size stays rigid. Use `Flow::shrinkable(true)` only when the Flow should truncate first.
- A child can end up with a zero-width or zero-height rect when the parent viewport is too small or fixed siblings consume the available space. Under main-axis overflow, shrinkable children shrink first down to their visible floor. Bordered `Input` and outlined `Button` drop their borders below three rows or columns and drop padding on any axis where it would take up the whole text area. Any remaining deficit hides non-protected shrinkable children from the start of the stack (`0`-sized rects).
- For headless debugging, set an explicit `TestBackend` viewport and capture with `UiSnapshotOptions::diagnostic()`; markdown flags zero-area widgets as `zero-area`.

| Prop | Type | Default | Description |
|------|------|---------|-------------|
| `gap` | `u16` | `0` | Space between children |
| `padding` | `impl Into<Padding>` | `Padding::default()` | Inner padding |
| `align` | `Align` | `Start` (`VStack`), `Center` (`HStack`) | Cross-axis alignment |
| `justify` | `Justify` | `Start` | Main-axis packing |
| `style` | `Style` | `Style::default()` | Container style |
| `border` | `bool` | `false` | Draw border |
| `border_style` | `BorderStyle` | `Plain` | Border appearance |
| `focus_sizing` | `FocusSizing` | `None` | Accordion sizing applies to VStack only. HStack accepts this setter but ignores accordion sizing |
| `focus_scope` | `FocusScope` | `None` | Subtree traversal behavior (`None`, `Exclude`, or `Contain`) |
| `tab_titles` | `IntoIterator<Item = impl Into<RichText>>` | Empty | VStack top border labels |
| `tab_variant` | `TabVariant` | Default | VStack tab appearance |
| `title_prefix` | `impl Into<Arc<str>>` | None | VStack text before the tabs |
| `inactive_tab_style` | `Style` | Default | Inactive VStack tab labels |
| `on_tab_change` | `Callback<TabsEvent>` | None | VStack border tab click |
| `active_tab` | `usize` | `0` | Active border tab index |
| `active_tab_style` | `Style` | Inherited | Active border tab style |
| `extend_active_tab_style` / `inherit_active_tab_style` | `Style` / `()` | N/A | Extend or inherit the selection theme role for the active border tab |
| `width` | `Length` | `Flex(1)` | Requested width |
| `height` | `Length` | `Flex(1)` | Requested height |

**Border tabs belong to VStack.** Enable `.border(true)`, pass `.tab_titles(["Files", "Logs"])`
and set `.active_tab(index)`. Handle `.on_tab_change(...)` by updating the index
and choosing the body in the next view. The strip alone never swaps children.
Bind the same action to keys or use `Tabs` for keyboard navigation.
Use [Frame](#frame) for bottom tabs, grouped labels or decorations.

Scripts and assistive technology see one `Tab` per title in the border of either
widget. Click a tab with `click:@tab=Logs`. A tab that does not fit
in the border stays listed but offers no click.

```rust
fn panel(active: usize, changed: Callback<TabsEvent>, body: Element) -> VStack {
    VStack::new()
        .border(true)
        .tab_titles(["Files", "Logs"])
        .active_tab(active)
        .on_tab_change(changed)
        .child(body)
}
```

**Accordion focus sizing**

```rust
use tui_lipan::{FocusAccordion, FocusSizing};

VStack::new()
    .focus_sizing(FocusSizing::Accordion(FocusAccordion {
        focused_min: 10,
        collapsed: 1,
        ..FocusAccordion::default()
    }))
    .child(Frame::new().title("First").child(Button::new("Build")).key("a"))
    .child(Frame::new().title("Second").child(Button::new("Run")).key("b"))
```

The accordion automatically remembers the last focused child and keeps it expanded when focus moves outside the stack (`sticky: true` by default) - see [`focus.md`](../focus.md#sticky-accordion-remembering-layout-across-focus-changes).

### Pointer hit testing

`NodeTree` depth-first hit testing visits **`VStack` / `HStack` children in reverse document order** (see `depth_first_test` in `src/core/node/tree.rs`). That means the **last** child in the source list is considered **before** earlier siblings when deciding which subtree to search first.

For normal stacked layout, each child receives a **non-overlapping** rectangle on the main axis, so a given `(x, y)` lies inside **at most one** child’s `rect` and traversal order does not change the resolved target.

If you build **overlapping** siblings inside the same stack (uncommon) or need **visual layers** that all share the parent’s full rectangle (foreground decoration over content, dock under a logo, etc.), use a [`ZStack`](#zstack). Set `passthrough` when misses on non-interactive foreground layers should reach the layer below. For shape-specific pointer regions instead of layered passthrough, use `MouseRegion` hit-test refinement, as shown in `examples/burst_effects.rs`.

---

## Flow

Wrapping layout container for chip/tag-like content. `Flow` packs children left-to-right and automatically continues on the next row when a child does not fit the remaining width.

| Prop | Type | Description |
|------|------|-------------|
| `gap` | `u16` | Space between children on both axes |
| `row_gap` | `u16` | Vertical gap between wrapped rows, independent of item `gap` |
| `max_rows` | `u16` | Limit wrapped rows and show the omitted count (default unlimited, zero hides all items) |
| `align` | `Align` | Cross-axis alignment for items inside each wrapped row |
| `justify` | `Justify` | Main-axis distribution of items within each wrapped row |
| `padding` | `Padding` | Inner padding around the content area |
| `border` | `bool` | Draw a border around the container |
| `border_style` | `BorderStyle` | Border style variant |
| `children` | `impl IntoIterator<Item = Element>` | Child elements to place in flow order |
| `style` | `Style` | Container style |
| `width` | `Length` | Width override |
| `height` | `Length` | Height override |
| `shrinkable` | `bool` | Yield before normal siblings and truncate items under pressure. Default `false` keeps the wrap-height floor in a bounded stack. |

```rust
Flow::new()
    .gap(1)
    .align(Align::Start)
    .children(vec![
        Text::new("rust").style(Style::new().bg(Color::Blue).fg(Color::Black).bold()).into(),
        Text::new("tui-lipan").style(Style::new().bg(Color::Cyan).fg(Color::Black).bold()).into(),
        Text::new("layout").style(Style::new().bg(Color::Magenta).fg(Color::Black).bold()).into(),
    ])
```

For a compact filter bar, use `Flow::new().gap(1).row_gap(0).max_rows(2)`.
When another row would be needed, the last row gives up enough items for a
`+N` label. The count includes those displaced items and excludes portals.
If the count itself would be clipped, the marker shows `…` and keeps the full
count as its accessible name. The limit counts
rows of items, so a tall item can still occupy several terminal lines.
Hidden items leave the focus and pointer routes. The marker is ordinary text.
Provide a key or button to raise the limit for interactive filters.

Use `Flow` for mixed-width chips, badges, and quick filters where the number of items is dynamic and row breaks must adapt to container resizing. In a bounded stack, an Auto wrapping Flow's wrap height is a floor unless you set `shrinkable(true)`: Flex and Px siblings shrink so every chip stays whole, stopping at a hard `min_height` / `min_width`. An explicit Px or Percent Flow height stays rigid.

`justify` distributes each row's leftover width independently: `SpaceBetween` pins the first item of every row to the left edge and the last to the right edge, `Center`/`End` shift whole rows, and `SpaceAround`/`SpaceEvenly` pad the edges too. Unlike `HStack`/`VStack`, Flow items are always measured at their natural size, so the space variants work without giving children explicit non-flex sizing:

```rust
Flow::new()
    .gap(1)
    .justify(Justify::SpaceBetween)
    .children([Text::new("A").into(), Text::new("B").into()])
```

---

## ZStack

Overlay container - children stack on top of each other. Each child is laid out with the **same** bounds as the `ZStack`. The **last** child is painted on top.

| Prop | Type | Description |
|------|------|-------------|
| `style` | `Style` | Container style |
| `passthrough` | `bool` | When `true`, pointer routing can fall through non-interactive layers to lower children that share the same bounds (foreground + background pattern). When `false`, only the topmost matching layer is traversed. |
| `child` | `impl Into<Element>` | Append a layer |

The parent assigns the shared rectangle. ZStack has no `width` or `height`
setter. For a fixed overlay area use
`Frame::new().border(false).width(Length::Px(30)).height(Length::Px(6)).child(layers)`.
Each layer can still size its content inside that rectangle.

Scrollbar zones follow the same layering policy as ordinary pointer targets: an interactive
upper layer occludes a lower scrollbar, while a paint-only layer lets it through when
`passthrough` is enabled.

A control under an opaque layer reports `covered` in a semantic snapshot, and a
scripted click on it is refused instead of landing on the layer.

For decorative overlays, set `ZStack::passthrough(true)` so a non-interactive
foreground layer does not block the content below it:

```rust
ui! {
    ZStack::new().passthrough(true) => {
        Button::new("Save"),
        Text::new("Ready")
    }
}
```

Pointer routing still visits the painted foreground first. Interactive layers
remain targets; only misses on non-interactive layers fall through.

---

## Canvas

Absolute-positioned child container. Each child is placed at a `Rect` in
Canvas-local coordinates, then clipped to the Canvas bounds. Children are painted
in declaration order, so later children appear visually on top.

| Prop | Type | Description |
|------|------|-------------|
| `child_at` | `(Rect, impl Into<Element>)` | Add a child at a Canvas-local rectangle |
| `items` | `IntoIterator<Item = CanvasItem>` | Replace all positioned children |
| `style` | `Style` | Canvas background/effect style |
| `passthrough` | `bool` | Let pointer routing pass through non-interactive top layers |
| `width` | `Length` | Requested width (default `Flex(1)`) |
| `height` | `Length` | Requested height (default `Flex(1)`) |

```rust
Canvas::new()
    .child_at(
        Rect { x: 2, y: 1, w: 26, h: 6 },
        Frame::new().title("Logs").child(Text::new("Started")),
    )
    .child_at(
        Rect { x: 18, y: 4, w: 24, h: 7 },
        Frame::new().title("Inspector").child(Text::new("Running")),
    )
```

Use `Canvas` when the application owns geometry directly: floating panes,
drag previews, custom compositors, or demos that intentionally overlap children.
For normal responsive layout, prefer `VStack`, `HStack`, `Grid`, `Flow`, or
`ZStack`. For animated app-owned geometry, use `ctx.transition(...)` or a
state-owned `Transition<FloatRect>`, then pass the current value’s `.to_rect()`
to `child_at(...)`.

Pointer routing follows painter order. With the default `passthrough(false)`, a
Canvas only descends into the topmost child whose rect contains the pointer, so
overlapped regions block lower windows while exposed regions of lower windows
remain clickable. Use `passthrough(true)` for decorative overlays that should let
misses fall through to lower children.

Run `cargo run --example canvas_anchors` to see a footer stay at the lower
right as a grid reflows above it. The root Canvas fills `ctx.viewport()`.
For a nested Canvas use the size assigned to the pane. Clamp the desired
size first, then subtract from the local edges on every resize.

```rust
let area = Rect { x: 0, y: 0, w: 60, h: 12 };
let w = area.w.min(32);
let h = area.h.min(1);
let x = i16::try_from(area.w - w).unwrap_or(i16::MAX);
let y = i16::try_from(area.h - h).unwrap_or(i16::MAX);
Canvas::new().child_at(Rect { x, y, w, h }, Text::new("Ready"))
```

See `examples/window_manager.rs` for draggable floating panes.

---

## Frame

Container with border, positional title/footer labels, and tab affordances.

Border labels are organized into two independent groups. Each group has `left`,
`center`, and `right` positions. Use `.title("...")` for the common left-aligned
heading, or `.titles(BorderLabels)` / `.footer(BorderLabels)` for grouped labels:

```rust
Frame::new()
    .titles(BorderLabels::new().left("Title").right("Status"))
    .footer(
        BorderLabels::new()
            .left("Mode")
            .center("Workspace")
            .right("Time"),
    )
```

For custom styles, group styles provide defaults and per-label styles extend
them. Focus styles are applied only while the frame is focused, and hover styles
and click callbacks make a whole label — or individual segments pushed into it
with `FrameLabel::push` — interactive:

```rust
// Fragment. See examples/frame_hub.rs.
use tui_lipan::FrameLabel;

Frame::new().titles(
    BorderLabels::new()
        .left(
            FrameLabel::new("Project")
                .style(Style::new().fg(Color::Cyan))
                .focus_style(Style::new().bold()),
        )
        .center("Workspace 1")
        .right(
            FrameLabel::empty()
                .push("v1 ")
                .push(
                    FrameLabel::new("Connected")
                        .hover_style(Style::new().underline())
                        .on_click(ctx.link().callback(|_| Msg::OpenConnection)),
                ),
        )
        .style(Style::new().fg(Color::Gray))
        .focus_style(Style::new().fg(Color::White))
        .padding(1),
)
```

Label hit testing and hover styling follow what is actually rendered — including
truncation, alignment, border-label padding (excluded from content hits), border
tabs, compact frames, and joined or merged borders — so clicks on plain parts of
the same border or label keep their normal frame behavior. `on_click` fires on
left-button release after a matching press on the same label or segment without
exceeding the drag threshold, and `PointerMode::Interactive` shows a hand cursor
over clickable labels.

| Prop | Type | Description |
|------|------|-------------|
| `title` / `title_center` / `title_right` | `impl Into<FrameLabel>` | Top border title labels (`left` / `center` / `right`) |
| `titles` | `BorderLabels` | Grouped top border labels (`left` / `center` / `right`) |
| `title_style` / `focus_title_style` | `Style` | Top border title group style (idle / focused) |
| `title_padding` | `impl Into<Padding>` | Horizontal padding around top border title labels |
| `title_content` | `impl Into<Element>` | Live header in the top border or the first row of a borderless frame |
| `footer` / `footer_left` / `footer_center` / `footer_right` | `BorderLabels` / `impl Into<FrameLabel>` | Bottom border labels (`left` / `center` / `right`) |
| `footer_style` / `focus_footer_style` | `Style` | Bottom border footer group style (idle / focused) |
| `footer_padding` | `impl Into<Padding>` | Horizontal padding around bottom border footer labels |
| `focus_style` | `Style` | Frame style when focused |
| `extend_focus_style` / `inherit_focus_style` | `Style` / `()` | Extend or inherit the focus theme role instead of replacing it |
| `hover_style` | `Style` | Frame style when hovered |
| `extend_hover_style` / `inherit_hover_style` | `Style` / `()` | Extend or inherit the hover theme role instead of replacing it |
| `border` | `bool` | Draw border |
| `border_style` | `BorderStyle` | Border appearance |
| `border_edges` | `BorderEdges` | Border geometry (`All` or `HorizontalCaps`) |
| `border_merge_mode` | `BorderMergeMode` | `Replace` \| `Exact` \| `Fuzzy` (default `Exact`) |
| `border_gradient` | `Option<ColorGradient>` | Horizontal RGB gradient for border glyphs in `BorderMergeMode::Replace`. Labels and merged borders retain their solid style. |
| `join_frame` | `bool` | Draw junction caps when adjacent to another bordered Frame |
| `centered_border` | `bool` | Center native strokes in the reserved border cells (default `false`) |
| `heading_mode` | [`HeadingMode`](../enums.md#headingmode) | Draw the native frame independently (default), joined to a heading or detached from it |
| `detached_heading` | `bool` | Shorthand for `Detached` when true or `Joined` when false |
| `active_tab` | `usize` | Active border tab index |
| `tab_titles` | `IntoIterator<Item = impl Into<RichText>>` | Border-embedded tab titles |
| `on_tab_change` | `Callback<TabsEvent>` | Border tab click |
| `tab_edge` | `TabEdge` | Which border draws the tabs: `Top` (default) or `Bottom` |
| `active_tab_style` | `Style` | Active tab style |
| `inactive_tab_style` | `Style` | Inactive tab style |
| `focus_active_tab_style` | `Style` | Active tab when frame focused |
| `focus_inactive_tab_style` | `Style` | Inactive tab when frame focused |
| `compact` | `bool` | Single-line mode |
| `decoration` | `EdgeDecoration` | Append one edge decoration |
| `decorations` | `Vec<EdgeDecoration>` | Replace all edge decorations |
| `padding` | `impl Into<Padding>` | Inner padding |
| `style` | `Style` | Container style |
| `width` | `Length` | Width (default `Flex(1)`) |
| `height` | `Length` | Height (default `Flex(1)`) |
| `focus_scope` | `FocusScope` | Subtree traversal behavior (`None`, `Exclude`, or `Contain`) |

**Border tabs**: `tab_titles` embeds a clickable tab strip in a border line, and `tab_edge` picks
which one. Tabs share their line with that border's own labels, so `TabEdge::Bottom` puts them
beside `footer_left` / `footer_right` while the header labels keep the top line to themselves.

```rust
// Fragment. See examples/tabs_hub.rs.
use tui_lipan::TabEdge;

Frame::new()
    .title("DevTools")
    .tab_titles(["Stats", "Logs", "App"])
    .tab_edge(TabEdge::Bottom)
    .active_tab(active)
    .on_tab_change(ctx.link().callback(Msg::TabChanged))
    .child(body)
```

Reach for bottom tabs when the frame is anchored to the bottom of its container: that edge is the
one that stays put, so the strip keeps its screen position even as the body above it changes
height. Top tabs on a bottom-anchored panel shift every time the content resizes. A `compact`
frame has only one line and draws its tabs there whatever the edge says.

**Native frames** keep the same layout, label actions and scrollbar targets as
their terminal cells. Plain, thick, double and dashed borders keep square
corners, including the background and shadow of a matching overlay.
Light and heavy dashed styles use the same spacing on horizontal and
vertical edges. The rule directly beneath a joined heading stays solid.
For curved edges use `BorderStyle::Rounded` and give overlays a nonzero
chrome radius.
Hosts can draw the outline around a pane or dialog and
interrupt it for embedded header and footer labels. To separate adjacent
frames without spending a row or column on padding, use
`.centered_border(true)`. The strokes and integrated thumbs sit in the
middle of their cells. Outer overlay contours keep their usual placement.

Frames draw independently by default. To share the outline with a padded,
single-row heading directly above an unlabeled frame, set
`.heading_mode(HeadingMode::Joined)` on the frame. The two siblings must
be flush and equally wide. Use `HeadingMode::Detached` to give the heading
its own corners and a small gap above the border. The bottom edge leaves
room for the next bar in a stack. Both gaps fit inside existing border rows.
Setting `SemanticRole::Heading` alone leaves the frame independent.

A full-width `title_content` header keeps its own end caps between the frame
corners. For caps that fill the inner half of each corner cell, set
`.half_cell_caps(true)` on the top border's `EdgeDecoration`. This aligns
the side borders with the caps even when `centered_border` is off.
The default is `false` for all glyphs, including `▐` and `▌`.
When updating an `EdgeDecoration` struct literal, add `half_cell_caps: false`
or use `true` for a header with half-cell caps.
Merged seams, gradients and clipped frames keep their cell paint when a
native stroke would cover detail.

**Clipping**: Children are automatically clipped to the Frame's inner content area (inside borders and padding).

**Horizontal caps**: `Frame::border_edges(BorderEdges::HorizontalCaps)` draws the top and bottom border rows with corner caps, but does not reserve left/right columns for content. Use it for lighter panel chrome when full vertical borders feel too heavy.

**Edge decorations** use `EdgeDecoration::new(Edge::Left)`. Set `.glyph(...)`,
`.thickness(...)`, `.cap_start(...)` and `.cap_end(...)` on the decoration.
The default placement is `DecorationPlacement::Border`. Use `Inside` to overlay
the content edge after padding or `Outside` to reserve a band around the frame.
Fixed frame dimensions include the outside band, leaving less room for content.

With `border: false`, `DecorationPlacement::Border` still draws on the frame body edge; the layout engine reserves those cells so children (and full-width list selection) do not paint over the decoration band.

Native hosts draw thin and heavy lines at the same weights as plain and thick
borders. `AutoBlock` draws a heavy line on vertical edges and a block on
horizontal edges, matching the terminal glyphs.

A standard one-cell `Border` accent runs the full length of
a square edge. On a rounded border it follows the curve, narrowing to the
adjacent line's thickness by the end of the corner cell. The accent keeps
its own color through the bend. `Inside` and `Outside` accents stay in their
allocated bands. A borderless inline frame
stays square in all three placements. A borderless overlay follows its
[overlay chrome](../styling.md#overlay-chrome-native-hosts-only).
On a borderless panel, an outside bottom `HalfBlock` extends the
background half a row. A separate side accent with a `CapBottom` ends at
the same height. Custom glyphs and bands occupied by content retain their cell paint.

Integrated scrollbars (`ScrollbarVariant::Integrated`) treat those bands like a drawn border: a **right** or **left** `Border` decoration is the vertical track; **bottom** or **top** is the horizontal track (e.g. `TextArea` with an integrated horizontal scrollbar inside a borderless framed panel).

---

## Grid

Explicit row/column tracks with `Length` (`Auto` / `Px` / `Percent` / `Flex`), independent
horizontal and vertical gaps, row-major auto-flow for `.child(…)`, and `.cell` /
`.cell_span` for explicit placement. `Auto` tracks size to their contents; use
`Flex` tracks when you want columns or rows to absorb remaining parent space.

| Prop | Type | Description |
|------|------|-------------|
| `columns` | `impl IntoIterator<Item = Length>` | Column track list (default one `Auto` column if omitted) |
| `rows` | `impl IntoIterator<Item = Length>` | Row track list (default one `Auto` row if omitted) |
| `gap` | `u16` | Sets both `gap_x` and `gap_y` |
| `gap_x` / `column_gap` | `u16` | Horizontal gap between columns |
| `gap_y` / `row_gap` | `u16` | Vertical gap between rows |
| `auto_fit` | `u16` | Minimum column width for equal, responsive tracks |
| `uniform_columns(n)` | `usize` | Shorthand for `n`× `Length::Auto` columns |
| `padding` | `Padding` | Inner padding |
| `align` / `justify` | `Align` / `Justify` | Child alignment within each cell |
| `width` / `height` | `Length` | Requested size |
| `border` / `border_style` | … | Optional border |

```rust
Grid::new()
    .columns([Length::Px(20), Length::Flex(1), Length::Auto])
    .rows([Length::Auto, Length::Flex(1)])
    .gap_x(1)
    .gap_y(0)
    .cell_span(0, 0, 1, 3, Text::new("span"))
    .cell(1, 2, Text::new("explicit"))
    .child(Text::new("auto-placed"));

// Builder order for span on the last auto-placed child:
Grid::new()
    .child(Text::new("wide"))
    .span(2, 1)
```

Use `Grid::new().auto_fit(16).gap_x(2).height(Length::Auto)` for a card grid.
With 52 inner cells, three 16-cell cards and two gaps fit. At 51 cells there
are two columns. Border and padding come out before fitting. Remaining cells
are shared left to right. With fewer cards, columns collapse to the requested
placements and spans. The minimum is at least one cell. Below that requested
width a single track shrinks to fit. Without a width budget the grid measures
one column at the minimum. The last call to `auto_fit`, `columns` or
`uniform_columns` determines the column policy.

Items claim cells in declaration order. A conflicting or out-of-range explicit
placement falls back to the first free row-major position that fits its span.
Column spans clamp to the column count. Place reserved cells first to keep
auto-placed items from occupying them. Extra rows use `Length::Auto`.

See `examples/grid_basic.rs` and `examples/canvas_anchors.rs`.

---

## ScrollView

Scrollable container with optional scrollbar.

| Prop | Type | Description |
|------|------|-------------|
| `offset` | `usize` | Controlled scroll offset |
| `scroll_state_key` | `impl Into<Key>` | Persist the scroll anchor across remounts |
| `reveal_horizontal_range` | `(usize, usize)` | Minimally pan to reveal a half-open horizontal content range; reapplies when the range or viewport width changes |
| `scroll_request` | `ScrollRequest` | One-shot relative scroll request (`lines`, page fractions, top, bottom) |
| `scroll_to` | `ScrollTarget` | Semantic target (`Top`, `Bottom`, `Key`, or `KeyOffset`) resolved each layout |
| `reveal_key` | `impl Into<Key>` | Reveal a keyed child with minimal scrolling; already visible children stay in place |
| `reveal_margin` | `usize` | Rows of context `reveal_key` keeps beside the child, at most, like a List cursor: none in viewports of two rows or fewer, one up to six (default `0`) |
| `scroll_to_key` | `impl Into<Key>` | Convenience wrapper for `ScrollTarget::Key` |
| `scroll_to_key_offset` | `(impl Into<Key>, usize)` | Convenience wrapper for `ScrollTarget::KeyOffset`, useful for landing inside large keyed rows |
| `scroll_to_top` / `scroll_to_bottom` | - | Convenience wrappers for edge targets that do not need sentinel children |
| `scroll_behavior` | `ScrollBehavior` | `Instant` by default; opt into smooth target movement |
| `scroll_transition` | `TransitionConfig` | Shortcut for smooth target movement with a transition config |
| `scroll_keys` | `ScrollKeymap` | Configure keyboard scroll keys; Ctrl, Alt, and Super chords never scroll |
| `scroll_wheel` | `bool` | Enable mouse wheel scrolling |
| `scroll_wheel_multiplier` | `u16` | Override the app-wide wheel line multiplier for this ScrollView |
| `scroll_wheel_behavior` | `ScrollWheelBehavior` | `Immediate` by default; opt into inertial wheel movement |
| `drag_drop_autoscroll` | `DragDropAutoscroll` | Edge autoscroll policy during active drag-and-drop gestures: `Auto` (default; only scroll when the active `DragSource` or currently hovered compatible `DropTarget` lives inside this view), `Enabled`, or `Disabled`. Text-selection drag autoscroll is unaffected |
| `smooth_wheel_scroll` | `bool` | Convenience toggle for default inertial wheel physics |
| `scroll_acceleration` | `f32` | Convenience setter that enables smooth wheel scrolling and changes the wheel impulse |
| `ambient_page_scroll` | `bool` | Opt this ScrollView into PageUp/PageDown fallback routing when no focused handler or `on_key` scope handles the key |
| `lazy_children` | `(usize, impl Fn(usize) -> Key + 'static, impl Fn(usize) -> Element + 'static)` | Build keyed rows near the viewport. Replaces eager children. |
| `lazy_children_indexed` | `(usize, impl Fn(usize) -> Key + 'static, impl Fn(&Key) -> Option<usize> + 'static, impl Fn(usize) -> Element + 'static)` | Build rows on demand and resolve offscreen keys through a supplied index. |
| `virtualize` | `bool` | Lazily measure and mount visible children, default `true`. Use `false` for small forms that need offscreen controls in their focus ring. Painting remains clipped; root popovers are suppressed while their triggers are fully clipped, retaining their open state and nodes. |
| `focusable` | `bool` | Whether ScrollView is focusable |
| `tab_stop` | `bool` | Whether a focusable ScrollView participates in next/previous traversal (default `true`) |
| `scrollbar` | `bool` | Show vertical scrollbar |
| `scrollbar_config` | `ScrollbarConfig` | Full vertical scrollbar configuration (variant, gap, thumb, thumb styles) |
| `axis` | `ScrollAxis` | Scroll axes: `Vertical` (default), `Horizontal`, or `Both` |
| `h_scrollbar` | `bool` | Show horizontal scrollbar when axis includes horizontal scrolling |
| `h_scrollbar_config` | `ScrollbarConfig` | Horizontal scrollbar styling (same type as `scrollbar_config`) |
| `h_scroll_wheel_multiplier` | `u16` | Horizontal wheel step (columns); falls back to `scroll_wheel_multiplier`, then the app default |
| `show_scroll_indicators` | `bool` | Show top/bottom overflow indicators |
| `scroll_indicator_style` | `Style` | Overflow indicator style |
| `estimated_child_height` | `u16` | Cold-start fallback height for unmeasured off-screen children (default `3`) |
| `on_focus` / `on_blur` | `Callback<()>` | Keyboard focus gained or lost |
| `on_scroll` | `Callback<ScrollEvent>` | Scroll event (includes metrics) |
| `on_scroll_to` | `Callback<usize>` | Target offset |
| `on_viewport_change` | `Callback<ScrollViewportEvent>` | Fires when the visible immediate-child snapshot changes after layout/reconcile |
| `width` | `Length` | Width |
| `height` | `Length` | Height |

**`scrollbar_config`**: Use `ScrollbarConfig` to configure scrollbar appearance beyond the on/off toggle. It has its own builder methods:

```rust
ScrollView::new()
    .scrollbar(true)
    .scrollbar_config(
        ScrollbarConfig::new()
            .variant(ScrollbarVariant::Integrated)
            .thumb('▐')
            .thumb_style(Style::new().fg(Color::DarkGray))
            .thumb_focus_style(Style::new().fg(Color::Cyan))
            .gap(1)
    )
```

The same `ScrollbarConfig` type is used on all scrollable widgets (`List`, `Table`, `TextArea`, `DocumentView`, etc.).

### Building rows on demand

Ordinary `children` constructs every element up front. Use `lazy_children` for
a long feed when building those elements dominates a redraw. This example
opens a search hit in a 100,000-row log.

```rust
use tui_lipan::prelude::*;

fn log_at(hit: usize) -> ScrollView {
    ScrollView::new()
        .estimated_child_height(1)
        .lazy_children(
            100_000,
            |i| format!("line-{i}").into(),
            |i| Text::new(format!("Line {i}")).into(),
        )
        .scroll_to_key(format!("line-{hit}"))
}
```

- Both closures receive an absolute, zero-based index. Use unique, stable keys
  from your data when rows can move. The key replaces the row root's own key.
  A jump can scan all keys, so keep that closure cheap. Only the nearby rows
  run the element builder. Viewport events report indices in the full source.
- Search the backing data. Pass the matching row key to `scroll_to_key` or
  `scroll_to_key_offset`. For keyboard navigation use
  [`ctx.request_focus`](../focus.md) with the row key and return `Update::render()`.
  Nested controls can receive focus after their row mounts.
- Set `estimated_child_height` to a typical row height excluding the gap.
  Scrollbar position and line offsets can adjust as rows are measured. Jumps
  across unbuilt rows are instant. Rows may contain components, but leaving
  the built range can unmount them. Keep durable edits in the backing model.
- Calling `child` or `children` switches back to eager construction.
  `virtualize(false)` builds and mounts every row, useful for small forms
  where all controls should participate in Tab traversal.

For frequent jumps in a large collection, use `lazy_children_indexed`. The
extra closure between the key function and the row builder gives the current
position of a key. Here the key encodes its position in an append-only log.

```rust
use tui_lipan::prelude::*;

let view = ScrollView::new()
    .estimated_child_height(1)
    .lazy_children_indexed(
        1_000_000,
        |i| format!("line-{i}").into(),
        |key| key.as_ref().strip_prefix("line-")?.parse().ok(),
        |i| Text::new(format!("Line {i}")).into(),
    )
    .scroll_to_key("line-900000");
```

For rows that move, keep a map from stable keys to positions alongside your
data. Update the map when the order changes. Jumps, focus requests and scroll
restoration check a known position first, then consult your lookup. An absent,
out-of-range or mismatched answer is a miss. There is no full scan on a miss.

### Clipping and scrolling

**Clipping**: Children are automatically clipped to ScrollView's inner viewport.

**Horizontal scrolling**: Use `.axis(ScrollAxis::Both)` (or `ScrollAxis::Horizontal`) with
`.h_scrollbar(true)` when content is wider than the viewport. Children measure to their
natural width instead of stretching to the viewport width. Arrow Left/Right and
shift+mouse wheel pan horizontally; Up/Down and the vertical wheel remain on the vertical
axis when both are enabled.

With `ScrollAxis::Horizontal` the plain mouse wheel also pans horizontally, since there is
no vertical axis to disambiguate against. Once the view reaches the relevant edge the tick
is left unhandled and bubbles to an ancestor, so a horizontal strip nested inside a
vertical `ScrollView` does not trap the wheel. Shift+wheel keeps working as the explicit
horizontal override on every axis configuration.

```rust
use tui_lipan::ScrollAxis;

ScrollView::new()
    .axis(ScrollAxis::Both)
    .scrollbar(true)
    .h_scrollbar(true)
    .child(Text::new("Large log\nSecond line"))
```

See `examples/scroll_view_both_axes.rs` for a combined vertical + horizontal demo.

**Horizontal range reveal**: Use `.reveal_horizontal_range(start, end)` to keep
a half-open content-column range visible without controlling the horizontal
offset directly. The view pans only far enough to expose the range and leaves
an already-visible range in place. The request is reevaluated when the range or
viewport width changes; user wheel, key, or scrollbar movement remains
authoritative while both values stay unchanged.

```rust
use tui_lipan::ScrollAxis;

ScrollView::new()
    .axis(ScrollAxis::Horizontal)
    .reveal_horizontal_range(8, 14)
    .child(Text::new("Search: result"))
```

**Viewport visibility**: `.on_viewport_change(...)` reports which immediate
`ScrollView` children are visible, entered, or exited. It fires after
layout/reconcile when that snapshot changes, including resize, wrapping, content
changes, and insertion/removal - not only user scroll. Put stable keys on the
immediate row children for reliable diffs across insertion/removal; descendants
are not tracked individually. Reported `content_rect`, `viewport_rect`, and
`visible_rect` values are framework `Rect`s: content-relative before offset,
effective-viewport-relative after offset/indicator rows, and clipped visible
portion respectively.

Performance note: `on_viewport_change` can fire during fast wheel scrolling or
scrollbar dragging. If the callback only mirrors `event.offset` into parent
state, return `Update::none()` from your component update handler. Use
`Update::render()` when visible-child metadata changes the emitting component's
view or mounted subtree, such as a sticky header. Use `Update::full()` only when
the change affects other scopes or root-level composition.

**One-shot scroll requests**: Use `.scroll_request(...)` for command-driven moves without permanently controlling the settled offset.

```rust
use tui_lipan::ScrollRequest;

ScrollView::new()
    .scroll_request(ScrollRequest::half_page_down())
```

For custom fractions, use `ScrollRequest::viewport_fraction(numerator, denominator)`. Positive values move down; negative values move up.

**Vertical request priority** follows this order on each layout.

1. A fresh `scroll_request` wins, including over a simultaneous key target.
   Relative requests start from the live offset, or the initial `offset` on
   first mount. Omit the request for a layout before repeating the same value.
   A zero-height viewport defers consumption.
2. A new controlled `offset` on an existing view takes priority over a target.
   Acknowledging the current position normally preserves resize anchoring.
   Asserting a controlled offset during smooth target movement interrupts it.
3. An active `scroll_to` or `reveal_key` target takes priority over the initial
   offset. These setters share one target, so the last setter wins. A new
   request, explicit offset change or manual scroll suppresses that target
   until it changes or is cleared and reissued.
4. Otherwise the view keeps its live position, using anchors on resize and the
   initial offset on first mount. Horizontal range reveal is independent.

**Smooth target scrolling**: `.scroll_behavior(ScrollBehavior::smooth_default())`,
`.scroll_behavior(ScrollBehavior::smooth_adaptive())`, or `.scroll_transition(config)`
animates semantic targets from `scroll_to(...)`, `scroll_to_key(...)`,
`scroll_to_key_offset(...)`, `scroll_to_top()`, and `scroll_to_bottom()`.
Adaptive timing derives the transition duration from the resolved row distance
and caps long jumps.
Controlled `.offset(...)`, `scroll_request(...)`, key scrolling, scrollbar drag,
and default mouse wheel scrolling remain immediate. User input cancels any active
smooth target animation.

**Smooth wheel scrolling**: `.smooth_wheel_scroll(true)` opts mouse wheel input
into inertial row movement. The default remains immediate for compatibility.
Use `.scroll_wheel_behavior(ScrollWheelBehavior::smooth(config))` for full
physics control or `.scroll_acceleration(value)` for the common acceleration
tweak.

```rust
ScrollView::new()
    .smooth_wheel_scroll(true)
    .scroll_acceleration(56.0)
```

Terminal backends expose discrete wheel up/down events rather than pixel-level
trackpad deltas. Smooth wheel scrolling treats those line events as velocity
impulses, so it can move farther than immediate mode for the same wheel input,
especially when events are repeated or coalesced. Use the default immediate mode
when each wheel step must map to an exact row delta.

Use `.scroll_wheel_multiplier(lines)` when one `ScrollView` should scroll a
different number of lines per wheel tick than the app-wide
`App::scroll_wheel_multiplier(...)` setting.

For scroll-to-edge flows, prefer built-in edge targets over invisible sentinel
children:

```rust
use tui_lipan::ScrollBehavior;

ScrollView::new()
    .scroll_to_bottom()
    .scroll_behavior(ScrollBehavior::smooth_adaptive())
```

Edge targets resolve against the actual content extent on each layout pass, so
they continue following top/bottom as content height changes and do not affect
layout or `gap(...)` spacing.

For precise message-list jumps, place the `Key` on the immediate `ScrollView`
child representing the message. Nested keys still use the existing behavior:
the view scrolls to the containing top-level child, not the exact descendant row.
Use `scroll_to_key_offset(key, rows)` when a large keyed row contains an
auto-height child and navigation should land inside that row. For example, a
timeline can render one auto-height `DiffView` per file, key each file card, and
scroll to `file_card_top + hunk_logical_row` for global hunk navigation.

**Ambient page scroll fallback**: Use `.ambient_page_scroll(true)` when you want `PageUp` / `PageDown` to target one explicit `ScrollView` even if it is not focused. This fallback runs only after normal focused-widget dispatch, ancestor scroll bubbling, and component `on_key` bubbling all decline the key. To avoid ambiguity, ambient page scroll activates only when exactly one mounted `ScrollView` has the flag set.

**Controlled tail alignment**: If you keep passing a tail-style controlled offset (for example `usize::MAX` or another value that stays at/beyond the current max offset), `ScrollView` stays bottom-pinned even when content grows from fully fitting the viewport to becoming scrollable on a later layout pass. If you want growth to keep the viewport at the top instead, do not pass a tail-aligned offset for those frames.

**Stable `key` + tail**: When the same logical timeline may be reparented (e.g. full-width vs `HStack` + sidebar), give the `ScrollView` a stable key as the **last** builder step (`.key("…")` on the `IntoElement` chain). The runtime records whether that key was at the scroll bottom last frame and restores tail-pinch after node-id churn, without width probes.

---

## Scrollbar

Place a detached track anywhere in the tree. Link it with the target element's
`.key(...)`. A ScrollView's `scroll_state_key` preserves an anchor across remounts
and an `automation_id` identifies a scripted target. Neither is used for linking.

| Target | Axes and range |
|---|---|
| `ScrollView` | Enabled axes, using the content and viewport extents |
| `List` | Vertical item offsets, including multiline items and scroll indicators |
| `Table` | Vertical data rows, excluding the header and its gap |
| `TextArea`, `DocumentView` | Vertical visual lines and, with `wrap(false)`, horizontal content columns after gutters |

The target supplies the viewport size even when the track is shorter or longer.
The target also owns keyboard input and focus. Disable the corresponding built-in
`scrollbar` or `h_scrollbar` to avoid reserving an extra column or row.

```rust
HStack::new()
    .child(Element::from(ScrollView::new().child(Text::new("Log"))).key("log"))
    .child(Scrollbar::new("log"))
```

Leave the view's own `scrollbar` off. Its content then keeps the same width whether or not it
overflows, so it stays aligned with its neighbours. Dragging the thumb, clicking the track and
scrolling the wheel over it move the view along the scrollbar's axis.

It keeps its place in the layout but paints nothing and lets pointer input through while the view
is missing, fits, or does not scroll along that axis. While it does scroll, its semantic node has a
`range` from 0 to the last offset, with the first visible row, item or column as the value.

Where several views share a key, the nearest one is used: the search widens one ancestor of the
scrollbar at a time and takes the shallowest match, so a repeated component can reuse one key.

| Prop | Type | Description |
|------|------|-------------|
| `target` | `impl Into<Key>` | **Constructor** - element key of the scrollable widget |
| `orientation` | `Orientation` | Scrolled axis (default `Vertical`). Also sizes the scrollbar to one cell across that axis. `Horizontal` needs a view that scrolls horizontally |
| `config` | `ScrollbarConfig` | Thumb and track appearance. `thumb_focus_style` applies while the view has focus; `variant` and `gap` have no effect |
| `width` | `Length` | Width (default `Px(1)`) |
| `height` | `Length` | Height (default `Flex(1)`) |

---

## PanView

Single-child two-dimensional viewport for wide/tall content such as diagrams.

| Prop | Type | Description |
|------|------|-------------|
| `child` | `impl Into<Element>` | Content rendered at its natural size |
| `fill_content` | `bool` | Give the child at least the viewport width and height (default `false`) |
| `fit_content` | `bool` | Give the child exactly the viewport width and height, so the view only clips and offsets it (default `false`) |
| `offset` | `(i32, i32)` | Controlled `(x, y)` pan offset; negative offsets are allowed when unclamped |
| `reveal_rect` | `Rect` | Reveal a child-local cell rectangle during layout, after applying the supplied or remembered offset |
| `on_pan` | `Callback<PanEvent>` | Fires on input-driven movement, including diagram navigation |
| `clamp` | `bool` | Clamp offsets to content bounds (default `true`) |
| `center_content` | `bool` | Start uncontrolled views centered until input or remembered state takes over (default `false`) |
| `free_pan_margin` | `u16` | With `clamp(false)`, limit movement so at least this many cells of content remain reachable |
| `free_pan_margins` | `(u16, u16)` | Independent horizontal/vertical free-pan margins |
| `drag_to_pan` | `bool` | Enable left-button drag panning (default `true`) |
| `wheel_to_pan` | `bool` | Enable mouse-wheel panning (default `true`) |
| `keymap` / `pan_keys` | `PanKeymap` | Keyboard pan keys (`ARROWS`, `VIM`, default both) |
| `key_step` | `(u16, u16)` | Keyboard pan step as `(horizontal, vertical)` cells (default `(4, 2)`) |
| `focusable` | `bool` | Whether PanView can receive focus (default `false`; interaction callbacks can opt it in) |
| `tab_stop` | `bool` | Include in sequential Tab traversal (default: `true`) |
| `on_focus` / `on_blur` | `Callback<()>` | Focus gained / lost |
| `pan_state_key` | `impl Into<Key>` | Stable key for uncontrolled offset persistence |
| `width` | `Length` | Viewport width |
| `height` | `Length` | Viewport height |

```rust
PanView::new()
    .child(Graph::new().root(GraphNode::new("Entry")))
    .width(Length::Flex(1))
    .height(Length::Px(20))
    .clamp(false)
    .center_content(true)
    .free_pan_margin(2)
    .key_step((4, 2))
    .pan_state_key("diagram-preview")
```

Dragging right/down decreases the offset; dragging left/up increases it. Keyboard panning defaults to a wider horizontal step than vertical step because terminal cells are taller than they are wide.

Use `.reveal_rect(Rect { x: 18, y: 7, w: 6, h: 2 })` to bring a target into view.
The view leaves one cell of context where it fits, aligns oversized targets at
the leading edge, ignores empty rectangles and honors clamp or free-pan limits.
The prop applies on each layout without emitting `on_pan`. Omit it on later renders
to resume manual panning. For controlled views, `PanMetrics::reveal_offset((x, y), rect)`
returns the signed target before bounds are applied. [Diagram keyboard navigation](diagrams.md#keyboard-navigation)
automatically pans only the nearest enclosing view.

**Wheel panning**: the mouse wheel pans vertically and shift+wheel horizontally, each tick moving one `key_step` in that axis, so wheel and keyboard panning share one step size and the horizontal step stays wider for the same reason. With the default `clamp(true)`, a tick that cannot move the viewport is left unhandled and bubbles to an ancestor, so a `PanView` sitting inside a scrolling page releases the wheel once it reaches its edge. Scripts can `scroll` it by ID while the wheel can move it. An unclamped free canvas has no edge and therefore keeps consuming the wheel, which is what an infinite surface should do; bound it with `.free_pan_margin(...)` if you want it to release. Set `.wheel_to_pan(false)` to opt out entirely. With the default `clamp(true)`, offsets stay within `0..=max` for each axis. Use `.clamp(false)` for free-canvas previews where the child can be pulled past the viewport edges; add `.free_pan_margin(...)` when you want that free movement bounded instead of infinite. The child rect is translated by the negative offset and clipped to the viewport, so child hit-testing stays aligned with visible content.

When the `image` feature is enabled, input-driven PanView movement temporarily renders image children as lightweight placeholder frames while movement stabilizes. This mirrors image handling during layout changes and keeps pan interaction responsive for expensive image protocols.

---

## Center

Centers a single child both horizontally and vertically within the available area. The child is sized to its natural (minimum) dimensions; it does not expand to fill the container.

> **Note**: `Center` remains useful because it is more semantic and concise than the equivalent `VStack::new().align(Align::Center).justify(Justify::Center)` pattern, and it guarantees the child is sized naturally rather than proportionally.

```rust
Center::new().child(Text::new("Ready"))
```

| Prop | Type | Description |
|------|------|-------------|
| `style` | `Style` | Container style |
| `width` | `Size` | Override centered width (`Auto`, `Fixed`, `Percent`) |
| `height` | `Size` | Override centered height |

---

## CenterPin

Pins one child to the true center of the container. The remaining space is split equally above and below, and given to `top` and `bottom` children respectively. Those zones are **collision-aware**: they never overlap the pinned child regardless of how their content changes.

This is the right widget when you need one element always at the exact middle of the screen while other content (headers, status bars, navigation, etc.) can be added or removed dynamically.

```rust
CenterPin::new()
    .top(VStack::new().child(Text::new("Header")).child(Text::new("Menu")))
    .center(TextArea::new(""))
    .bottom(StatusBar::new())
```

| Prop | Type | Description |
|------|------|-------------|
| `top` | `impl Into<Element>` | Element placed in the zone above the center child |
| `center` | `impl Into<Element>` | Element always pinned to the true center |
| `bottom` | `impl Into<Element>` | Element placed in the zone below the center child |
| `style` | `Style` | Container style (e.g. background) |

**Sizing**: defaults to `Flex(1)` on both axes - it fills its parent.

**Layout algorithm**:
1. Measure the `center` child to determine its height.
2. Place the center child at `(total_h − center_h) / 2` from the top.
3. Give everything above that position to `top`, everything below to `bottom`.

The center uses its natural size clamped to both available dimensions and is
centered horizontally too. The side zones each get the full width. An odd spare
row goes to the bottom. For example, a three-row center in ten rows leaves
three above and four below. An absent zone stays empty. Both zones can shrink
to zero when the center fills the height.

---

## MouseRegion

Wraps any subtree to handle pointer movement, clicks, and hover visuals. The region takes its
child's size and layout constraints, so wrapping a widget leaves its layout unchanged.

| Prop | Type | Description |
|------|------|-------------|
| `wheel_passthrough` | `bool` | Skip this region and its children for wheel input so a lower layer can scroll; clicks and hover still use the guard. Default `false` |
| `on_click` | `Callback<MouseRegionEvent>` | Left-button release after a press on the same region; `kind` is `MouseKind::Up(Left)` |
| `on_mouse_down` / `on_mouse_up` | `Callback<MouseRegionEvent>` | Left-button press / release over the region |
| `on_middle_click` | `Callback<MouseRegionEvent>` | Middle-button press; nearest accepting region owns drag/release before built-in tab closing, terminal forwarding or clipboard paste, without moving focus |
| `on_context_menu` | `Callback<MouseRegionEvent>` | Right-button press; nearest accepting handler owns the gesture through drag/release before clipboard/ancestor drag behavior, without moving focus |
| `on_mouse_move` | `Callback<MouseMoveEvent>` | Emits on pointer movement |
| `on_drag_start` / `on_drag` / `on_drag_end` | `Callback<MouseDragEvent>` | Left-button drag lifecycle after threshold; a started drag continues until release even if a re-render removes the region |
| `drag_requires_mods` | `KeyMods` | Require modifiers before left-button drag callbacks can start |
| `drag_threshold` | `u16, u16` | Pointer travel in cells before drag callbacks start; default `(3, 1)` |
| `on_right_drag_start` / `on_right_drag` / `on_right_drag_end` | `Callback<MouseDragEvent>` | Right-button drag lifecycle after threshold |
| `right_drag_requires_mods` | `KeyMods` | Require modifiers at right-button press, allowing extras; an ineligible drag-only region lets lower right-button targets through passthrough layers/overlays. Does not gate its own context-menu callback |
| `bubble_mouse_down` | `bool` | Also emit `on_mouse_down` for descendant presses without consuming them |
| `capture_click` | `bool` | If `true`, captures left-clicks before interactive children |
| `click_through` | `bool` | If `true`, left presses that never cross `drag_threshold` pass through to whatever lies below (with normal focus, `on_mouse_down`, and `on_click`), while drags stay with this region. Own `on_click`/`on_mouse_down`/`on_mouse_up` do not fire; secondary buttons and hover also pass through unless this region defines handlers/visuals for them. Default `false` |
| `capture_requires_mods` | `KeyMods` | Capture pointer handling over descendants while modifiers are held |
| `hover_style` | `Style` | Pre-paint style applied while hovered; best for backgrounds and modifiers (also `extend_hover_style` / `inherit_hover_style` / `hover_style_slot`) |
| `hover_effect` | `VisualEffect` | Append a post-processing effect. Repeat to combine effects in order |
| `disabled` | `bool` | Disable pointer callbacks and hover behavior for this region |

```rust
// Fragment. See examples/mouse_region_click.rs.
MouseRegion::new()
    .on_click(ctx.link().callback(|e: MouseRegionEvent| Msg::Click(e.local_x, e.local_y)))
    .capture_click(true)
    .on_mouse_move(ctx.link().callback(|e: MouseMoveEvent| {
        Msg::Hover { x: e.local_x, y: e.local_y }
    }))
    .hover_style(Style::new().bg(Color::indexed(236)))
    .child(my_widget)
```

For nested regions, the deepest interactive child normally receives the click.
Walking outward from that hit, the nearest enabled capturing region whose
hit test and modifier requirements match can take the click. A parent can
observe a press with `bubble_mouse_down(true)` without also firing its own
click. Hover can remain active on both the parent and child. For example,
wrap a row in a region to highlight it and leave its inner button clickable.

Use `bubble_mouse_down(true)` for container focus policies where the container
must learn about descendant presses but the child should still receive its click.
Without capture, `on_click` handles presses that land on non-interactive content
such as `Text`, `HStack`, or `VStack`. An interactive descendant such as `Button`,
`List`, or `Input` keeps the click. Set `capture_click(true)` only when the wrapper
should take that click instead.

Hover belongs to the whole region subtree. `on_hover_change`, `hover_style`, and
`hover_effect` remain active while the pointer moves across interactive
descendants, and only leave when it exits the region, fails its custom
`hit_test`, leaves an inline viewport, or the host window loses focus. Click capture follows that same custom hit-test boundary.

Use `drag_requires_mods(KeyMods::ALT)` or
`right_drag_requires_mods(KeyMods::ALT)` for compositor-style gestures that
should only start while Alt is held.
A drag starts once the pointer travels `DEFAULT_DRAG_THRESHOLD` — 3 columns or 1
row — from the press, which keeps a jittery click from selecting text or picking
up a list item. Columns are looser because a cell is about twice as tall as it is
wide. A region with no click gesture to disambiguate from — a resize handle, a
split divider, a slider thumb — should set `drag_threshold(1, 1)` so the pointer
is tracked from its first step; otherwise a horizontal gesture stalls for two
cells and then arrives three cells out in one jump.
Add `click_through(true)` when a drag-only overlay (such as a split resize strip
laid over a pane titlebar) or a `capture_click(true)` drag wrapper must let
non-drag clicks reach whatever sits beneath it, including focus, `on_mouse_down`,
and `on_click`. Wheel routing stays orthogonal and is still controlled by
`wheel_passthrough(true)`.
Pair those with `capture_requires_mods(KeyMods::ALT)` when the wrapped child is a
terminal or text widget, so Alt-click/Alt-drag is fully consumed by the wrapper.

`hover_style` and `hover_effect` are intentionally different layers. `hover_style` paints before the wrapped child subtree renders, so it works well for hover backgrounds and modifiers but may not recolor child text foregrounds that the child paints afterward. To recolor rendered text, use `hover_effect` with a foreground-only transform:

```rust
MouseRegion::new()
    .disabled(false)
    .hover_effect(VisualEffect::dim(0.15))
    .hover_effect(VisualEffect::transform_fg(ColorTransform::tint(Color::Cyan, 1.0)))
    .child(Text::new("Hover here"))
```

To tint the foreground and background together, pass `VisualEffect::tint(color, alpha)` to `hover_effect`. At `alpha = 1.0`, both channels become that color.

`MouseMoveEvent` fields: `x`, `y` (terminal-space), `local_x`, `local_y` (relative to MouseRegion rect), `target_w`, `target_h`, `mods`.
`MouseRegionEvent` carries the same fields plus `kind` (the button and press/release).

> Mouse motion processing is only active when at least one move listener is present in the tree.

> `capture_click(true)` only reroutes left-button handling when this region has a left-click,
> left-down/up, or left-drag callback. Right-drag callbacks are resolved through the
> target's ancestor chain and do not require `capture_click`.
> With `capture_requires_mods(...)`, the nearest region that accepts the press
> position and modifiers owns the right press. Its right-drag callbacks run if
> the drag requirements are met. Outside its hit area, context menus and other
> right-drag handlers follow normal routing. A terminal that receives a right
> press keeps the gesture through release. Outside right-button gestures,
> matching modifiers suppress terminal mouse forwarding throughout the wrapper.

---

## EffectScope

[Motion preference](../components.md#motion-preference) freezes continuous effects in reduced
and off modes. Custom effects should use the supplied phase and elapsed time.

Wraps any subtree and post-processes the rendered cells inside its bounds.

Use it when you want to dim an inactive pane, tint a whole section, quantize a subtree to a retro palette, or animate a composed `ZStack` after it has already rendered.

| Prop | Type | Description |
|------|------|-------------|
| `dim_by` | `impl Into<EffectAmount>` | Dim the rendered subtree; an `f32` or a late-bound amount (see below) |
| `lighten_by` | `impl Into<EffectAmount>` | Lighten the rendered subtree |
| `tint_by` | `Color, impl Into<EffectAmount>` | Blend the rendered subtree toward a color |
| `transform_fg` / `transform_bg` | `ColorTransform` | Relative transform of one channel |
| `contrast_policy` | `ContrastPolicy` | Contrast adjustment after compositing |
| `effect` | `VisualEffect` | Append one declarative post-processing effect |
| `effects` | `IntoIterator<Item = VisualEffect>` | Append multiple effects in declaration order |

```rust
use tui_lipan::EffectAxis;

EffectScope::new()
    .dim_by(0.35)
    .child(Text::new("Sidebar"));

EffectScope::new()
    .effect(VisualEffect::Monochrome { strength: 0.8 })
    .effect(VisualEffect::Scanlines {
        strength: 0.25,
        spacing: 2,
    })
    .effect(VisualEffect::RainbowWave {
        blend: 0.5,
        frequency: 1.3,
        speed: 1.0,
        axis: EffectAxis::Diagonal,
    })
    .child(Text::new("Preview"))
```

### Edge fade

`VisualEffect::edge_fade` blends foregrounds near the selected edges of its
scope. Set the same width on all edges with `width`, or configure individual
widths with `left`, `right`, `top`, and `bottom`. The curve uses `Easing`, and
`strength` accepts a fixed or animated `EffectAmount`.

```rust
use tui_lipan::{EdgeFade, Edges};

EffectScope::new()
    .effect(VisualEffect::edge_fade(
        EdgeFade::new()
            .edges(Edges::VERTICAL)
            .width(2)
            .curve(Easing::EaseInOutSine),
    ))
    .child(Text::new("Preview"))
```

The target defaults to the displayed cell background, with the terminal background
as a fallback when known. For reversed cells the fade follows the displayed
foreground and preserves the reverse modifier. A `foreground_only()` restriction
allows the fade on both ordinary and reversed cells. A `background_only()`
restriction skips it. Use `FadeTarget::Color` for a fixed blend target. When a color
is unknown, the fade uses the terminal's dim attribute and keeps the glyph.

A label using `LabelPresentation::overflow_effect` supplies the horizontal edges
that hide content. Custom effects can read `label_overflow` in both
`EffectPrepareContext` and `EffectContext` for the hidden columns and transition
amounts. For unit tests, construct the metadata with `LabelOverflow::new` and
pass it to either context's `with_label_overflow` builder.

### Animating the strength

The strength of `EffectScope::dim_by`, `lighten_by`, `tint_by`, and of any `ColorTransform` is an
[`EffectAmount`](../enums.md#effectamount). Besides a plain `f32`, it can be late-bound — resolved
by the renderer while it paints — so the element tree stays identical while the amount moves and
the runtime advances it with repaints, never `view()` passes:

```rust
use std::time::Duration;
use tui_lipan::EffectPulse;

fn alert<C: Component>(ctx: &Context<C>, alerting: bool) -> EffectScope {
    let alpha = ctx.animated_amount(
        "pane-alert-tint",
        if alerting { 0.2 } else { 0.0 },
        TransitionConfig::default(),
    );
    EffectScope::new().tint_by(Color::Red, alpha).child(Text::new("Alert"))
}

fn activity<C: Component>(ctx: &Context<C>) -> EffectScope {
    let alpha = ctx.pulsing_amount(
        "pane-alert",
        EffectPulse::new(0.08, 0.20)
            .period(Duration::from_millis(1400))
            .easing(Easing::EaseInOutSine)
            .frame_rate(10),
    );
    EffectScope::new().tint_by(Color::Red, alpha).child(Text::new("Active"))
}
```

A pulse starts at `from` when its key first appears, and the animation registry samples it at the
pulse's own `frame_rate` (default 30 fps). Every paint between two samples sees the same value, so
a partial repaint of a live terminal pane never tints some rows a step ahead of the rest.

Images under the scope follow a deliberate policy rather than every frame: a transition recolors
the image once, at its target, and a pulse leaves image pixels untouched. Either way an image is
never re-encoded per animation frame.

Effects are applied in insertion order. Nested `EffectScope`s compose naturally: the inner scope post-processes first, then the outer scope applies its own pass over the already-composed result.

A custom effect can implement `CellEffect::image_mask` with `terminal-images` enabled to reveal or dissolve pictures with its
text. Return a scope-local `CellMask` whose set bits keep the corresponding child image cells.
The mask is sampled before child images draw, using the same clock as `CellEffect::prepare`.
Kitty images use clipped source placements or placeholder spans, so changing the mask does not
re-encode their pixels. Captures use the same visibility mask. Rectangular and cell-mask effect
clips limit where it applies, nested masks combine, and `cells_only` leaves images unchanged.
Other host image protocols retain their existing rendering behavior.

Root-portal descendants, including default `Modal` overlays, inherit ancestor `EffectScope`s.
You can wrap the portal element itself or a container that contains it; the overlay content is
post-processed at its rendered portal bounds. If the wrapped child is just a component shell around
portal content, only the rendered portal content is affected, not the declaration-site backdrop area.

`EffectScope` affects the final rendered subtree, so explicit child colors are still transformed. Direct replacement colors like `.fg(...)` and `.bg(...)` are not used to repaint the subtree.

Built-in `VisualEffect` variants:

| Effect | Description |
|--------|-------------|
| `ColorTransform { fg, bg }` | Relative `ColorTransform` per channel; `VisualEffect::dim`, `lighten`, and `tint` build it for both channels |
| `Monochrome { strength }` | Desaturate toward grayscale |
| `PaletteQuantize { palette }` | Snap colors to a small palette |
| `Scanlines { strength, spacing }` | Dim every Nth row |
| `RainbowWave { blend, frequency, speed, axis }` | Animated per-cell color wave |
| `Ripple { origin, radius, ring_width, tint, strength }` | Aspect-correct radial ring; `radius: RippleRadius` is `Fixed` or `Animated(RippleAnimation)` (`RippleRadius::looping` / `once` / `collapse` cover the common shockwaves), and `origin` can be explicit cells (`EffectOrigin::cell`) or aligned from current scope bounds (`EffectOrigin::aligned`) |
| `Gradient { gradient, blend, frequency, speed, axis }` | Sine-eased mirrored `ColorGradient` sampled along `axis`; nested scopes remap independently |
| `RetroCrt { preset, flicker, scanline_strength }` | Preset built from simpler primitives |
| `Clipped { bounds, mask, inner }` | Clip / mask an inner effect (see [effects.md](effects.md)) |

`EffectPalette` presets: `Cga`, `Gameboy`, `Amber`, `Green`, `Custom(Vec<Color>)`.

`RetroPreset` presets: `Amber`, `Green`, `Cga`, `Gameboy`, `VaultTec`.

---

## Spacer

Flexible empty space. Expands to fill available space in a stack.

```rust
HStack::new()
    .child(Text::new("Left"))
    .child(Spacer::new())   // Pushes right_content to the end
    .child(Text::new("Right"))
```

---

## Divider

Visual separator line. Perpendicular dividers using the standard light or heavy
line glyphs automatically compose junctions where they meet, including corners,
T-junctions, and crossings. Custom `ch` glyphs keep last-write-wins rendering.

| Prop | Type | Description |
|------|------|-------------|
| `orientation` | `Orientation` | **Constructor** - `Horizontal` or `Vertical` |
| `style` | `Style` | Divider style |
| `ch` | `char` | Line glyph character |
| `label` | `Element` | Label (horizontal only) |
| `label_alignment` | `Align` | Label position along divider |
| `label_padding` / `label_padding_axes` | `u16` / `(u16, u16)` | Left/right inset of a horizontal label (default `1`). Inset cells still show the divider character - only the label itself clears the line - so a left inset of `1` yields `─title` rather than a blank. Use `label_padding_axes` when the sides should differ. |
| `join_frame` | `bool` | Draw junction caps when inside a bordered Frame |

---

## Splitter

Resizable container with draggable handles between panes.

Use `.focusable(true)` to add one Tab stop for all handles. The focused handle uses
the active style with reverse video. For side-by-side panes, Left and Right resize
while Up and Down select the previous or next handle. For stacked panes, Up and
Down resize while Left and Right select. Hold Shift to resize ten cells instead
of one. The same shared and per-pane limits apply to dragging and keys.

Home resets all panes to their initial proportions, or the latest explicit
`weights_nonce` replacement. Feeding live weights back without increasing the
nonce preserves that reset point. Each change emits `on_resize_live` followed
by `on_resize`. A blocked step emits neither. The focused separator reports its
handle number and both adjacent sizes in rows or columns to accessibility clients.
Give it a stable key and `.semantic_name(...)` when there are multiple splitters.
Run `cargo run --example splitter` to try nested horizontal and vertical handles.

| Prop | Type | Description |
|------|------|-------------|
| `orientation` | - | Use `Splitter::horizontal()` (top/bottom) or `Splitter::vertical()` (left/right) |
| `weights` | `Vec<f32>` | Initial weight for each pane |
| `weights_nonce` | `u32` | Increase to apply programmatic weights to an existing split |
| `focusable` | `bool` | Enable keyboard resize (default false) |
| `tab_stop` | `bool` | Include the focusable splitter in Tab traversal (default true) |
| `on_focus` / `on_blur` | `Callback<()>` | Focus gained or lost |
| `split_id` | `impl Into<Arc<str>>` | Optional resize event identifier and default accessible name |
| `on_resize_live` | `Callback<SplitterResizeEvent>` | Receive normalized weights as the handle moves |
| `on_resize` | `Callback<SplitterResizeEvent>` | Receive normalized weights at the end of a drag or after each keyboard change |
| `min_size` | `u16` | Minimum size in cells, shared by every pane |
| `pane_limits` | `Vec<SplitterPaneLimits>` | Per-pane size bounds, indexed like the children |
| `handle_size` | `u16` | Handle gutter width/height |
| `handle_symbol` | `char` | Handle character |
| `handle_style` | `Style` | Handle idle style |
| `handle_hover_style` | `Style` | Handle hover style |
| `handle_active_style` | `Style` | Handle drag style |
| `handle_pointer_shape` | `PointerShape` | Opt-in handle cursor, retained during a drag; excludes child content |
| `handle_active_pointer_shape` | `PointerShape` | Override the cursor during a captured handle drag; defaults to the hover shape |
| `handle_mode` | `SplitterHandleMode` | `Gutter` (default) or `Border` (ride the pane border seam) |
| `width` | `Length` | Width |
| `height` | `Length` | Height |

```rust
Splitter::vertical()   // Left/Right split
    .focusable(true)
    .weights(vec![30.0, 70.0])
    .min_size(10)
    .child(Text::new("Sidebar"))
    .child(Text::new("Content"))
```

**Pane breakpoints.** A divider can move while the viewport stays the same size.
Call `splitter.pane_rects(bounds, pane_count)` before building the children to get
one `Rect` per pane in child order. Supply the space assigned to the splitter,
including its origin. Use `ctx.viewport()` when the splitter fills the viewport.
For nested splits use the outer pane's rectangle after any padding or borders.
The calculation accounts for handle gutters, rounding, weights and pane limits.

```rust
use tui_lipan::{Breakpoint, SplitterResizeEvent};

fn workspace(area: Rect, resizing: Callback<SplitterResizeEvent>) -> Splitter {
    let split = Splitter::vertical()
        .weights(vec![30.0, 70.0])
        .on_resize_live(resizing);
    let main = split.pane_rects(area, 2)[1];
    let heading = match Breakpoint::for_width(main.w, 40, 80) {
        Breakpoint::Small => "Log",
        Breakpoint::Medium => "Build log",
        Breakpoint::Large => "Build log and diagnostics",
    };
    split.child(Text::new("Files")).child(Text::new(heading))
}
```

The calculation reads the builder. To follow a drag, store `event.weights` in
`Msg::Resizing(event)` and return `Update::full()`. If the app supplies new
weights independently, for example to keep a sidebar at a fixed width after a
viewport resize, increase `weights_nonce` so they replace the retained split.
An active drag takes precedence until release. Keep the requested weights and
increased nonce on the builder through release. The first layout after release
applies the override once, so the next drag can move the divider normally.

**Handle pointers** are opt-in and independent of the pane contents. Use `EwResize` for a vertical
handle and `NsResize` for a horizontal handle. The chosen shape remains active while dragging,
even when the pointer moves over another child. Set an active shape when the drag should look
different from the hover:

```rust
use tui_lipan::PointerShape;

Splitter::vertical()
    .handle_pointer_shape(PointerShape::EwResize)
    .handle_active_pointer_shape(PointerShape::Grabbing)
    .child(Text::new("Sidebar"))
    .child(Text::new("Content"))
```

Without either setting, the splitter leaves the pointer at the host default, and a drag holds it
there while crossing panes with pointers of their own. An active-only setting changes the cursor
only while dragging. Release, cancellation, and removing the splitter return pointer
control to the hovered content. `Element::pointer_shape(...)` remains a separate, explicit override
for the entire subtree.

**Pane limits**: `min_size` is one floor shared by every pane. A pane with bounds of its own -
a sidebar that stops widening at 80 columns, a preview that must never swallow the window -
declares them with `pane_limits`:

```rust
use tui_lipan::SplitterPaneLimits;

Splitter::vertical()
    .pane_limits(vec![
        SplitterPaneLimits::range(16, 80),   // the sidebar
        SplitterPaneLimits::UNBOUNDED,       // the content pane takes the rest
    ])
    .child(Text::new("Sidebar"))
    .child(Text::new("Content"))
```

Also available as `SplitterPaneLimits::min_size(n)` and `::max_size(n)`. Bounds hold for a drag
and for a programmatic weight change alike: the handle stops where the two panes it separates run
out of room, and a pane held at its ceiling hands the cells it cannot use to the panes that can
still take them, so the split always covers the splitter. Without them a drag past the size the
app will draw leaves the pane in an oversized allocation with a gap beside it. Panes past the last
entry, and a splitter given no entries, are bounded only by `min_size`.

**Handle mode**: `handle_mode(SplitterHandleMode::Border)` drops the gutter and rides the pane
border seam instead of drawing its own handle glyph. Thickness follows the borders actually
present, so this is **independent** of whether the neighboring `Frame`s merge their borders:

- panes whose `Frame::join_frame(true)` borders merge share one wall → a 1-cell handle on it,
- panes that keep **separate** borders expose two adjacent walls → a 2-cell handle grabbing both,
- borderless panes fall back to a synthetic 1-cell handle on the seam.

Note `Frame::join_frame` (border merging) is a separate, still-current visual choice owned by the frames.

**Corner drag**: when a vertical and a horizontal splitter handle meet (nested splitters),
clicking on or next to the junction grabs both handles at once - dragging moves the seam on
both axes simultaneously, like a tiling window manager corner. This is automatic; no opt-in.

---

## Animated

[Motion preference](../components.md#motion-preference) controls transitions across the app.
Reduced motion keeps short color and opacity changes. Both reduced and off apply geometry
immediately and release departing content without retaining it for a later tick.

Wrapper for opacity, fg/bg color, height, and opt-in x/y position transitions. `height` sets the **animation target**; stacks measure that value for layout and gap math.

| Prop | Type | Description |
|------|------|-------------|
| `opacity` | `f32` | Target opacity (`0.0`…`1.0`) |
| `opacity_target` | `Option<Color>` | When `Some`, opacity blends fg (and bg unless `opacity_fg_only`) toward this color instead of the terminal/theme backdrop; target changes snap (not animated) |
| `opacity_fg_only` | `bool` | When `true`, opacity post-pass affects **foreground** only (backgrounds stay solid; use behind fixed panel fills) |
| `fg` | `Option<Color>` | Target foreground color; lerps to the target using `transition` timing |
| `bg` | `Option<Color>` | Target background color; lerps to the target using `transition` timing |
| `height` | `Length` | Target height (`Auto`, `Px`, …) |
| `layout_height` | `Option<Length>` | When `Some`, used for **stack measurement** instead of `height` (keep `Some(Length::Auto)` while collapsing so `gap` stays stable, then `None` after `on_height_transition_end`) |
| `position_transition` | `bool` | Animates changes to the layout origin of a keyed `Animated` node, including moves during content-driven inline viewport changes. A terminal resize or a zero-duration transition settles the move immediately. |
| `size_transition` | `bool` | Animates visual width/height changes when the same keyed `Animated` node resizes. Descendant `Terminal` panes defer `on_resize` until motion settles. A terminal resize or a zero-duration transition settles it immediately. |
| `motion_from` | `Option<Rect>` | Where a newly mounted wrapper starts its position and size transitions, for one that replaces a wrapper elsewhere in the tree. Ignored once mounted. |
| `surface_see_through` | `bool` | On multi-surface hosts, lets what lies beneath show through the cells the subtree leaves unpainted while it is promoted to its own surface, instead of filling them with the inherited background. |
| `caret_rest_offset` | `(i16, i16)` | Cells the subtree still has to travel, for one the app moves itself frame by frame. A cursor trail aims at where a caret inside will come to rest instead of chasing it. |
| `on_opacity_transition_end` | `Callback<()>` | Fires once when an opacity transition reaches its target (including zero-duration jumps) |
| `on_height_transition_end` | `Callback<()>` | Fires once when a height transition reaches its target (including zero-duration jumps) |
| `on_position_transition_end` | `Callback<()>` | Fires once when a position transition reaches its final layout position (including zero-duration jumps) |
| `transition` | `TransitionConfig` | Duration and easing |
| `opacity_transition` | `TransitionConfig` | Times `opacity` changes on their own; without it they use `transition` |
| `exit` | `(bool, u64)` | Sets opacity, animated height, and duration for an app-driven appear/disappear |
| `on_exit_complete` | `Callback<()>` | Shares the height callback slot and fires on collapse to zero, including an immediate exit |
| `auto_exit` | `impl Into<ExitAnimation>` | Animates out and drops the element automatically when a keyed child is removed from its container. A bare `u64` means "fade over this many ms" |

`opacity` applies a post-pass alpha transform. Without `opacity_target` it composites over whatever was rendered beneath the wrapper: backgrounds blend, and glyphs crossfade. Each side keeps its share of ink, so text beneath shows through the wrapper's blank cells and fades as the wrapper fades in. Where both sides draw a glyph, the stronger one is shown, so they trade places at half opacity. With `opacity_fg_only` the wrapper's backgrounds stay opaque and hide the glyphs beneath. At `opacity(0.0)`, the wrapper restores the cells that were already rendered underneath it, so fully faded content does not leave invisible glyphs or blank cells blocking lower `ZStack`/overlay layers. With `opacity_target`, fades go to a chosen color (fade-to-black, flash-to-accent) instead of the host backdrop. `fg` and `bg` are explicit color targets that lerp with the same transition timing. You can combine them (for example, fade + tint) in one `Animated` wrapper.

To crossfade between two screens, put the incoming one in a `ZStack` over the outgoing one. Hold the outgoing one whole with `auto_exit(ExitAnimation::new(ms).keep_opacity())`, and fade the incoming one in from `0.0`. `animated_sequential_swap` (lane 5) shows the recipe.

For correct opacity blending when backgrounds use `Color::Reset`, set `App::host_background_hint(query_host_colors().map(|c| c.bg))` before `run()` - see **quick-start.md** (`host_background_hint` / `query_host_colors`).

### Controlled visibility

Keep an `Animated` wrapper mounted and use `.visibility(visible, VisibilityAnimation)` to let the
framework own entry, retained exit, and interruption. Initially hidden nested components are not
created or expanded. Closing disposes their component scopes immediately (including subscriptions
and scope-owned tasks); only their inert NodeTree visuals survive until exit finishes. Reopening mounts fresh
component scopes while reversing the visual transition at its current visibility. The recipe accepts
independent entry/exit timing and a custom `VisualEffect` factory, just like Modal and Popover.

Use `.collapse_visibility(true)` to reflow vertical stack space with visibility progress. The child
keeps its natural height while the wrapper clips it, so text and borders do not relayout on every
shrinking row. Accordion uses this mechanism internally. Without collapse, the wrapper reserves its
its last mounted layout space. Preserve the wrapper's key when toggling visibility.

```rust
Animated::new(Text::new("Details"))
    .visibility(true, VisibilityAnimation::new())
    .collapse_visibility(true)
    .key("details")
```

### Exit transitions

There are two ways to animate an element out. Prefer `auto_exit` unless the
application genuinely needs to own the lifecycle.

#### Automatic (`auto_exit`)

Add `.auto_exit(..)` and a key to an `Animated` wrapper sitting directly in a
`VStack`, `HStack`, `ZStack`, or `Canvas`. Removing the element from your state
is then all you have to do: the container keeps the already-rendered subtree,
animates it out, and drops it. There is no `removed` flag and no completion
callback to wire up.

```rust
// Fragment. See examples/auto_exit.rs.
VStack::new().children(
    ctx.state.rows.iter().map(|row| {
        Animated::new(render_row(row)).auto_exit(180).key(row.id)
    }),
)
```

The key is what tells the container that a specific child left rather than that
the list reordered, so it is required. Nothing is cloned: the container keeps
the existing node it already reconciled.

##### Saying what leaving looks like

`auto_exit` takes anything that converts into an `ExitAnimation`. A bare duration
is the shorthand for a plain fade; the full type describes the exit:

```rust
// Fragment. See examples/auto_exit.rs.
use tui_lipan::ExitAnimation;

// A toast: slide up a row, fade, and let the toasts below close the gap.
Animated::new(toast)
    .auto_exit(ExitAnimation::slide(180, 0, -1).with_collapse(true))
    .key(id)

// Flash before going.
Animated::new(row)
    .auto_exit(ExitAnimation::new(220).bg(theme.status.error))
    .key(id)

// Carried entirely by movement.
Animated::new(chip)
    .auto_exit(ExitAnimation::slide(140, 8, 0).keep_opacity())
    .key(id)
```

| Method | Effect |
|--------|--------|
| `ExitAnimation::new(ms)` | Fade to transparent |
| `ExitAnimation::slide(ms, dx, dy)` | Fade while translating `dx` columns, `dy` rows |
| `ExitAnimation::collapse(ms)` | Fade while collapsing to zero height |
| `.opacity(v)` / `.keep_opacity()` | Fade to `v`, or leave opacity alone. An exit with nothing to animate holds the element as it was for its duration |
| `.fg(c)` / `.bg(c)` | Animate colors on the way out |
| `.offset(dx, dy)` | Translate while leaving |
| `.easing(e)` | Override the widget's own transition easing |
| `.with_collapse(bool)` | Collapse height as well |

Unset properties are left alone. `auto_exit` never changes how the element looks
or lays out while it is alive: the exit carries its own duration and easing, so
setting one does not disturb the widget's `transition`.

`offset` is **relative to the position the element occupied when it was removed**,
not to its layout rectangle. If a movement transition was still in flight at that
moment, the exit starts from wherever the element had actually reached and
absorbs the remainder, so a row removed mid-reorder slides on from where it was
rather than snapping back first.

##### What the container decides

Everything visual comes from the `ExitAnimation`. The one thing it does not
control is whether height collapses, because that is a layout question the parent
owns.

A `VStack` or `HStack` **always** collapses on its main axis, whatever the exit
says. The container substitutes a spacer of the collapsing height (`VStack`) or
width (`HStack`) at the child's former index, so siblings reflow exactly as they
would if you had kept describing the element. The collapse starts from the size
the child actually occupied on screen, not from any layout prop you set.

A `Canvas` or `ZStack` collapses **only** if the exit asked for it with
`.with_collapse(true)`. These children carry their own rectangle and nothing
reflows around them, so there is no space to reclaim and the collapse is a pure
effect. It often reads better anyway, an element that recedes is easier to follow
than one that dissolves in place, but see the ceiling below before reaching for
it on a bordered box.

The two positioned containers differ in depth. A `ZStack` is explicit layering,
so an exiting layer keeps the depth it had and fades over whatever is beneath it.
A `Canvas` places children in space, where overlap is incidental and a ghost
covering live content is always wrong, so **exiting children are drawn beneath
every live one**. That is what stops a closing pane from covering the neighbour
expanding into its space.

##### The ceiling

The retained subtree is **frozen**. The container keeps the node it already
reconciled and nothing is cloned, re-derived, or re-laid out, which is what makes
retention nearly free. It is a hard boundary, not a missing feature.

So an exit can change how the already-rendered cells *look*: alpha, color,
where they are painted, and how much of the element is visible. It can never
change where the element's **children** sit. There is no scale, no reflow, no
re-wrap. A collapsing bordered box does not squash to fit: it is clipped, and the
bottom border is cut away on the first frame rather than travelling up with it.

The rule for choosing:

- Does the exit only change how already-rendered cells look? Use `auto_exit`.
- Does it change where the element's children sit? Keep describing the element
  yourself, with `Animated::exit` and `ExitQueue`.

##### Lifecycle and disposal

A retained subtree is a **snapshot**, not a living element. The element stopped
being described, so on that same frame its component state, hooks, command
registrations, and scroll state were all disposed by the ordinary sweep. Only the
resolved node data survives, which is exactly enough to keep painting it.

The framework enforces what follows, so an exit cannot reach into a dropped
scope:

- The subtree is **inert**: skipped for hit-testing, focus, and key routing. It
  cannot be clicked, cannot take focus, and receives no keys.
- Transition-end callbacks (`on_opacity_transition_end` and friends) do **not**
  fire during an automatic exit.
- Nothing re-runs `view()`, so no effect, command, or state read happens on its
  behalf.

Release waits on the transitions **the exit itself started**, not on "nothing is
animating". Unrelated animation still settling when the element was removed keeps
ticking and keeps painting, but does not extend retention past the exit it has
nothing to do with. Retention also ends on a deadline derived from the exit
duration, so a container that stops being rendered part-way through cannot hold
the subtree forever. Re-adding the same key before the exit finishes cancels it
and hands the live element back.

##### Unsupported containers

`Grid`, `Flow`, and `ScrollView` have no automatic retention, and what a collapse
should mean there is genuinely ambiguous: whether a grid re-packs around the
hole, whether a wrapping flow should re-wrap on every frame of the animation, and
how a scroll offset should be anchored while content height changes. Rather than
guess, `auto_exit` under an unsupported container logs a debug-build warning and
behaves as if it were not set; use `Animated::exit` with `ExitQueue` there.

#### Manual (`exit` + `ExitQueue`)

Use this when the application must own the lifecycle, for example when an item
migrates between two collections while leaving, or when removal has to wait on
work of its own.

Use `Animated::exit` to fade and collapse an item that is still present in
component state. `Animated::on_exit_complete` fires after the height reaches
zero, which is the safe point to remove that item from state:

```rust
// Fragment. See examples/exit_animation.rs.
    Animated::new(row)
        .exit(false, 180)
        // Keep a non-zero parent allocation while the wrapper collapses.
        .layout_height(Some(Length::Auto))
        .on_exit_complete(ctx.link().callback(move |_| Msg::ExitComplete(id)))
```

For lists, keep an `ExitQueue<Key, Row>` field in component state and synchronize
it with the live rows. Render each `iter()` entry, using the boolean to choose
between the live and exiting presentation. Handle `ExitComplete(id)` with
`finish(&id)`. Re-adding an id before completion automatically resurrects its
existing entry instead of inserting a duplicate. This state-owned recipe keeps
keyed identity stable without runtime zombie keep-alive:

```rust
// Fragment. See examples/exit_animation.rs.
// State: `items: Vec<Row>`, `exiting: ExitQueue<Id, Row>`
ctx.state.exiting.sync(
    ctx.state.items.iter().map(|row| (row.id, row.clone())),
);
for (id, row, visible) in ctx.state.exiting.iter() {
    let leaving = !visible;
    render_row(id, row, leaving);
}
// In Msg::ExitComplete(id):
ctx.state.exiting.finish(&id);
```

Keep a stable key for each exiting row and render the queued row with
`.exit(false, duration)` until its completion callback arrives.

Exit animations only advance while their host is rendered, so a queue living in
a hidden tab or an inactive workspace never receives its completion callback.
Construct it with `ExitQueue::with_exit_timeout(duration)` so those entries are
released anyway; set the timeout slightly longer than the animation. Repeated
`sync` calls do not push an existing deadline forward.

When an item moves between collections mid-exit, hand it over with
`transfer_out` / `adopt` rather than re-inserting it, which would restart its
exit:

```rust
use tui_lipan::ExitQueue;

fn move_row(from: &mut ExitQueue<u64, String>, to: &mut ExitQueue<u64, String>, id: u64) {
    if let Some(moved) = from.transfer_out(&id) {
        to.adopt(moved);
    }
}
```

### Position transitions

Enable `.position_transition(true)` to animate a wrapper from its previous screen position to its new layout position when layout changes:

```rust
Animated::new(Text::new("Card"))
    .position_transition(true)
    .transition(TransitionConfig::default())
    .key("card-42")
```

Position transitions use FLIP semantics: reconciliation computes the new final layout immediately, then rendering applies a temporary visual offset that eases back to zero. This is **visual-only** and paint-only; it does not progressively mutate layout, measurement, focus order, scroll math, or pointer geometry.

The `Animated` wrapper must keep a stable `.key(...)` across reorders or reparenting within the same reconciled branch. Without a stable key, the runtime treats the moved item as a new node and the first mount snaps to its final position instead of animating. This is not a global shared-element system: it animates the same keyed `Animated` node's own rect changes, not unmount/remount matches across unrelated branches.

Hit testing, hover, drag/drop local coordinates, scrollbar zones, and focus traversal use the final `node.rect` for the whole transition. A card may be visibly between two positions, but clicks are recognized at the destination layout position, not at the temporary visual offset.

Clipping remains anchored in parent layout space. A moving child inside a `ScrollView` or `Frame` is still clipped to that parent viewport, while the `Animated` wrapper's own child clip follows the moving visual box. Opacity and color post-passes use the same visual rect as the moved subtree, so fades/tints continue to cover the rendered cells during motion.
