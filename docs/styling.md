# Styling

## Style Struct

`Style` defines visual appearance. All fields are optional. Rendered color channels (`fg`, `bg`, and `underline_color`) store `Paint`, so they accept both opaque `Color` values and alpha-aware paints. Background paint (`bg`) inherits from parent containers when unset; other fields use widget or theme defaults.

```rust
Style::new()
    .fg(Color::Blue)
    .bg(Color::indexed(235))
    .bold()
    .italic()
    .underline()
    .dim()
    .reverse()
```

| Method | Effect |
|--------|--------|
| `.fg(impl Into<Paint>)` | Foreground paint (`Color` works directly) |
| `.bg(impl Into<Paint>)` | Background paint (`Color` works directly) |
| `.fg_alpha(Color, f32)` | Foreground paint with normalized alpha |
| `.bg_alpha(Color, f32)` | Background paint with normalized alpha |
| `.bold()` | Bold text |
| `.not_bold()` | Explicitly disable bold (suppresses renderer fallbacks) |
| `.dim()` | Dimmed/faint text |
| `.dim_by(f32)` | Dim resolved `fg`/`bg` and cell backdrop |
| `.tint_by(Color, f32)` | Blend this style's colors toward a color, and tint rendered cells beneath in backdrop paths |
| `.lighten_by(f32)` | Lighten resolved `fg`/`bg` colors |
| `.elevate_by(f32)` | Elevate resolved `fg`/`bg` colors off their background — luminance-aware, so prefer it over `.lighten_by(...)` on hover/focus state styles |
| `.transform_fg(ColorTransform)` | Transform the resolved foreground color |
| `.transform_bg(ColorTransform)` | Transform the resolved background color |
| `.contrast_policy(ContrastPolicy)` | Override contrast adjustment for this style |
| `.italic()` | Italic text |
| `.underline()` | Underline |
| `.reverse()` | Swap fg/bg |

`Style` also exposes a `tint` field (`Option<(Color, f32)>`) for advanced/manual construction, but normal usage should prefer `.tint_by(color, alpha)`.

### Translucent Surfaces

Use alpha-aware background paint when a panel, toast, popover, or other surface
should blend its chosen color over the content beneath it. `Paint::rgba` takes
red, green, blue, and an integer alpha in `0..=255`:

```rust
use tui_lipan::{Color, Paint, Style, Toast};

let toast = Toast::new("Saved")
    .frame_style(Style::new().bg(Paint::rgba(16, 16, 21, 204)));

// Equivalent normalized-alpha form (0.0..=1.0):
let surface = Style::new().bg_alpha(Color::rgb(16, 16, 21), 0.8);
```

`Paint::hex("#101015CC")` expresses the same RGBA paint in hexadecimal. Alpha
backgrounds are source-over composited with the existing cell background, so
they are the usual choice for a visibly distinct surface that still reflects
what is underneath.

On an overlay - a toast, popover, or modal - the surface blends against the
content the overlay covers, cell by cell. Rows of different colours beneath it
stay different, each shifted toward the surface colour, rather than collapsing
into one flat wash.

This differs from `Color::Transparent`, which does not paint the background at
all, and `Color::Backdrop`, which preserves the existing background while
allowing a surface to clear underlying text. It also differs from
`Style::tint_by`, which blends colors rather than painting a surface: on an
ordinary widget it shifts that widget's own `fg`/`bg`, and only in backdrop
paths (`EffectScope`, overlay backdrops) does it re-color the cells underneath.
For a surface that lets content show through, reach for an alpha background.

#### Contrast on a translucent surface

`Style::contrast_policy` is resolved while the style is, before anything is
drawn. It flattens an alpha background against the only backdrop it can name -
this style's `bg`, else the containing style's, else the terminal's - and judges
the foreground against that.

For a surface floating over unrelated content, that guess is wrong. A toast
above live output covers whatever cells happen to be there, and no style-time
pass can know them, so the policy approves a pairing that renders unreadable:

```rust
// Judged against the terminal background, not the pane this toast will cover.
let text = Style::new()
    .fg(Color::rgb(171, 178, 191))
    .contrast_policy(ContrastPolicy::Wcag);
```

Correct that per cell, after compositing, with `EffectScope`:

```rust
EffectScope::new()
    .child(toast_body)
    .contrast_policy(ContrastPolicy::Wcag)
```

The trade is that the correction now depends on what is behind, so the same
text shifts color as content scrolls under it. An opaque background avoids the
question entirely and is the better default for anything that must stay
readable; use the translucent form when the effect is worth the variance.

Relative transforms are resolved after style patching, so they work well with theme-provided or inherited style values:

```rust
let disabled = Style::new().transform_fg(ColorTransform::dim(0.5));
let warning_surface = Style::new().transform_bg(ColorTransform::tint(Color::Yellow, 0.25));
let washed_out = Style::new().transform_fg(ColorTransform::opacity(0.6));
let forced_readable = Style::new().contrast_policy(ContrastPolicy::Apca);
```

> Note: `Style`'s color transforms are explicit-amount only — `.lighten_by(...)`, `.elevate_by(...)`,
> and `.tint_by(...)` have no no-argument forms. `.dim()` is unrelated: it sets the SGR dim
> *attribute*, not a default-amount `.dim_by(...)`.
>
> On a state layer (hover, focus, active), prefer `.elevate_by(...)` over `.lighten_by(...)`:
> elevation lifts a dark surface and dims a light one, so it keeps working on light themes,
> and being a transform it composes with a color the element already carries instead of
> replacing it the way an explicit `.bg(...)` would.

## Style Inheritance

**Only background color (`bg`) automatically inherits** from parent containers. Foreground color (`fg`) and text modifiers (bold, italic, etc.) do **not** inherit - each widget resolves its own `fg` independently.

### How Background Inheritance Works

When a container (VStack, HStack, Frame, etc.) has `bg` set, the framework fills its entire rectangular area with that background color before rendering children. Children that don't set their own `bg` naturally show the parent's background through the terminal buffer.

```rust
// ✅ GOOD: Set bg once on the parent container - children see it automatically
VStack::new()
    .style(Style::new().bg(Color::indexed(235)))
    .child(Text::new("Shows bg from VStack"))
    .child(Text::new("Also shows bg from VStack"))
    .child(Button::new("Also shows bg from VStack"))

// ❌ BAD: Setting bg on every single widget - all of these are redundant
VStack::new()
    .style(Style::new().bg(Color::indexed(235)))
    .child(Text::new("A").style(Style::new().bg(Color::indexed(235))))     // redundant!
    .child(Text::new("B").style(Style::new().bg(Color::indexed(235))))     // redundant!
    .child(Button::new("C").style(Style::new().bg(Color::indexed(235))))   // redundant!
```

> **Note**: `fg` does NOT work this way. Each widget must set its own `fg` if you want a specific text color. Setting `.fg(Color::White)` on a parent VStack does **not** make children's text white.

### Sub-Style Inheritance

Don't repeat the parent's bg on every sub-style variant either - only set bg when you want a **different** background for that state:

```rust
// ❌ BAD: Repeating bg on every style variant
Input::new(query.clone())
    .style(Style::new().fg(Color::White).bg(Color::indexed(235)))
    .focus_style(Style::new().fg(Color::White).bg(Color::indexed(235)).bold())

// ✅ GOOD: bg is inherited from the parent container; only set fg and modifiers
Input::new(query.clone())
    .style(Style::new().fg(Color::White))
    .focus_style(Style::new().fg(Color::White).bold())
```

### Style Precedence

| Priority | Source |
|----------|--------|
| Highest | Explicit widget style (set directly on the widget) |
| | ThemeProvider (applied to the subtree) |
| | Parent container bg (painted in the terminal buffer) |
| Lowest | App-level theme default |

`ThemeProvider` is a scoped provider, not a tree-rewrite pass. Widgets keep
their explicit `Style` / `StyleSlot` values and combine them with the active
theme while rendering. That means changing or nesting themes updates the next
frame without permanently baking the old theme into widget fields.

Base widget `.style(...)` fields remain partial overlays: foregrounds and text
modifiers fall through to the active theme, while theme backgrounds are not
inherited automatically. State slots use the explicit Replace/Extend/Inherit
model below.

### State Style Slots

State-overlay setters (`selection_style`, `hover_style`, `focus_style`,
`active_style`, and prefixed variants such as `list_selection_style`) use
`StyleSlot` semantics. This makes the slot's relationship to the active theme
role explicit:

| Mode | Builder pattern | Behavior |
|------|-----------------|----------|
| Replace | `selection_style(style)` | Use `style` as the complete state overlay and ignore the theme role. This is the default for state-style setters. |
| Extend | `extend_selection_style(style)` | Start from the scoped theme role, then patch `style` over it. Use this when you want to keep theme backgrounds/fg/modifiers and customize a few fields. |
| Inherit | `inherit_selection_style()` | Use the scoped theme role directly. Use this to undo an explicit override or delegate the slot entirely to the theme. |

The same naming applies to other state slots: `extend_hover_style`,
`inherit_focus_style`, `extend_active_style`, and prefixed forwarding setters
such as `extend_list_selection_style` / `inherit_list_selection_style` where a
composite exposes an inner widget's slot.

Selection slots resolve against the role that matches the widget semantics:
row/current-item selections use `theme.selection`, while text/range selections
in `Input`, `TextArea`, `DocumentView`, `Terminal`, and `HexArea` use
`theme.text_selection`.

For List rows that are both active and selected, selection takes precedence
over active styling on the channels it specifies. Selection modifiers or a
foreground override retain an active background transform; a selection background
override retains an active foreground transform. Active symbols retain their own priority.

Active row/tab slots inherit the selection theme role by default. This keeps
active-row and active-tab overlays visually aligned with selected items unless
you replace or extend the active slot.

When multiple state overlays are active at once, concrete fields keep the
durable-state precedence used by the renderer: hover is lower priority than
focus/selection/active, so a focused or selected background still beats a hover
background. Hover color transforms and compositor effects (`transform_fg`,
`transform_bg`, `dim_by`, `tint_by`) are treated as transient effects and apply
after durable concrete colors. This lets patterns such as “lighten on hover”
remain visible on focused or selected rows without making concrete hover colors
override focused or selected colors. Text modifier flags (`bold`, `italic`,
`underline`, `reverse`, `strikethrough`) follow durable-state precedence.
Widgets with specialized interaction semantics may still suppress hover for a
more specific state; for example, draggable tab bars keep active-tab hover
suppression during drag/reorder interactions.

```rust
// Replace: exact selected-row overlay, independent of theme.selection.
List::new().selection_style(Style::new().fg(Color::Black).bg(Color::Cyan))

// Extend: keep theme.selection and add bold text.
List::new().extend_selection_style(Style::new().bold())

// Inherit: selected rows follow the scoped ThemeProvider/App theme.
List::new().inherit_selection_style()
```

## Colors and Paint

`Color` is an opaque terminal color. It models ANSI/named colors, indexed
colors, RGB colors, and semantic sentinels. `Color::hex` accepts only opaque
`RGB` and `RRGGBB` hex forms; alpha hex belongs to `Paint`.

```rust
Color::Red           // Named ANSI color
Color::indexed(235)  // 256-color palette (u8)
Color::rgb(30, 40, 50)  // True color
Color::hex("#1E2832")   // Opaque hex string; invalid input falls back to Color::Reset
Color::Backdrop         // Clear fg but preserve the background already underneath
Color::Transparent      // Skip painting fg/bg - show whatever is already in the buffer / parent
```

`Paint` is the style-channel value. Use it when a foreground/background needs an
alpha channel:

```rust
Paint::solid(Color::Blue)
Paint::rgb(30, 40, 50)
Paint::rgba(30, 40, 50, 192)
Paint::hex("#1E2832CC")

Style::new().bg(Paint::hex("#101015CC"))
Style::new().fg_alpha(Color::White, 0.75)
Style::new().bg_alpha(Color::rgb(16, 16, 21), 0.8)
```

Alpha paint is source-over composited before terminal output. Background paint
blends over the existing cell background (or `App::host_background_hint()` when the cell
uses terminal reset and a host background hint is configured). Foreground paint
blends over the resolved cell background; when no RGB backdrop is available the
renderer falls back to the source pigment so text remains visible. `alpha = 0`
preserves the backdrop for that channel but is not the same as
`Color::Transparent`: widgets may still draw symbols or clear cells according to
their normal rendering behavior.

`Color::Transparent` leaves the destination channel untouched so lower layers stay visible. `Color::Reset` selects the host's default for that channel. In `Style::patch`, a transparent overlay leaves the resolved base color for that channel unchanged.

`Color::Backdrop` is intended for surface/background fills. It preserves the background color already in the buffer while still allowing the surface to clear text/foreground content above it.

Use the sentinel helpers when code needs a concrete fallback without duplicating
the sentinel match:

| Method | Effect |
|--------|--------|
| `Color::is_sentinel()` | Returns `true` for `Reset`, `Backdrop`, and `Transparent` |
| `Color::resolve(fallback)` | Replaces a sentinel with `fallback`; concrete colors are unchanged |
| `Color::to_rgb_or(fallback)` | Returns RGB or resolves against the supplied fallback `Color` |
| `Style::resolved_fg()` / `Style::resolved_bg()` | Extracts an optional channel color without compositing alpha |
| `Theme::concretize_backdrop(host_bg)` | Preserves a concrete backdrop, otherwise prefers the host background and then the panel surface |
| `Theme::scrim(host_bg)` | Color to fade content toward behind a modal: the backdrop on dark themes, a darkened backdrop on light ones |

Named colors: `Black`, `Red`, `Green`, `Yellow`, `Blue`, `Magenta`, `Cyan`, `White`, `Gray`, `DarkGray`, `LightRed`, `LightGreen`, `LightYellow`, `LightBlue`, `LightMagenta`, `LightCyan`.

> **Tip**: Prefer `Color::rgb(...)` for interactive/selection styles when exact contrast matters. Named ANSI colors vary by terminal palette.

Because named and indexed colors resolve against the terminal's palette, blending effects
(`dim_by`, `tint_by`, `transform_fg`/`transform_bg`, backdrop and fade opacity) need that
palette's RGB to blend them exactly:

- **Palette queried** (`App::live_host_terminal_colors(true)` or `App::system_theme()`):
  each of the 16 ANSI colors (named colors and `Color::indexed(0..16)`) that the terminal
  reported blends from that RGB, so a dimmed or tinted theme color keeps its hue at the
  requested strength. This includes colors a transform names, such as the target of
  `ColorTransform::tint(Color::Blue, _)`.
- **Palette unknown** (not queried, or a slot the terminal left out of its OSC 4 reply):
  blending would fall back to the standard ANSI RGB and show the wrong hue, so a colored palette
  entry keeps its palette color and gains the terminal's `DIM` attribute instead. Grey palette
  entries are blended from the standard values.

`Color::rgb(...)` colors always blend exactly.

## Span line editing

`tui_lipan::utils::spans` is the public facade for editing styled lines without
flattening them. Rendered-grid APIs use **display columns** (wide characters
consume two columns); text APIs use UTF-8 byte offsets, with character columns
only as a presentation adapter.

```rust
use tui_lipan::utils::spans;

let line = vec![Span::new("state: "), Span::new("ready").fg(Color::Green)];
let marked = spans::restyle_columns(&line, &[(7..12, Style::new().bold())]);
let labelled = spans::insert_at_column(&marked, 7, Span::new("[ok] "));
let visible = spans::slice_columns(&labelled, 0, 20);
```

Use `line_width` and `line_text` for aggregate values. Use
`char_col_to_display_col` / `display_col_to_char_col` when bridging a
text-facing character cursor to rendered-grid coordinates. Column cuts never
split a wide or combining grapheme, and unchanged whole spans retain their
shared `Arc<str>` storage where possible.

## Displaying untrusted text

`Text::new` treats input as trusted display text and does not scan every string
on the hot construction path. The renderer ignores control characters so
unsanitized data cannot overrun its measured layout, but callers should strip
terminal control sequences before displaying logs, filenames, or remote data:

```rust
use tui_lipan::utils::sanitize_display_text;

Text::new(sanitize_display_text(untrusted).into_owned())
```

`sanitize_display_span` and `sanitize_display_spans` preserve styles while
removing ESC/CSI/OSC/DCS/SOS/PM/APC sequences and bare C0/C1 controls. They do
not trim surrounding whitespace. Use `Text::from_ansi` only when ANSI is
trusted and should be **interpreted** rather than stripped.

### Palette (Tailwind-style colors)

`tui_lipan::style::palette` provides a comprehensive color palette based on Tailwind CSS. Use it for consistent, designer-friendly colors across your app.

**Top-level 500-series constants** (quick access):

`SLATE`, `GRAY`, `ZINC`, `NEUTRAL`, `STONE`, `RED`, `ORANGE`, `AMBER`, `YELLOW`, `LIME`, `GREEN`, `EMERALD`, `TEAL`, `CYAN`, `SKY`, `BLUE`, `INDIGO`, `VIOLET`, `PURPLE`, `FUCHSIA`, `PINK`, `ROSE`

**Color family modules** with shades `B50`–`B950` (light to dark):

`slate`, `gray`, `zinc`, `neutral`, `stone`, `red`, `orange`, `amber`, `yellow`, `lime`, `green`, `emerald`, `teal`, `cyan`, `sky`, `blue`, `indigo`, `violet`, `purple`, `fuchsia`, `pink`, `rose`

```rust
use tui_lipan::style::{palette, Style};

// Top-level 500-series
Style::new().fg(palette::BLUE)

// Shades (e.g. red::B500, slate::B200)
Style::new().fg(palette::red::B500).bg(palette::slate::B900)
```

### Color Transform Helpers

Use these for direct color manipulation:

| Method | Effect |
|--------|--------|
| `Color::dim()` | Dim by default amount (`0.35`) |
| `Color::dim_by(f32)` | Dim by explicit amount `0.0..=1.0` |
| `Color::lighten()` | Lighten by default amount (`0.35`) |
| `Color::lighten_by(f32)` | Lighten by explicit amount `0.0..=1.0` |
| `Color::elevate()` | Elevate by the default step (`0.08`) — one surface step, deliberately smaller than the `dim`/`lighten` defaults |
| `Color::elevate_by(f32)` | Move perceptual lightness away from the backdrop while preserving hue/relative chroma in gamut |
| `Color::blend_toward(Color, f32)` | Blend toward target color by alpha |

```rust
let dialog_backdrop = Style::new().tint_by(Color::rgb(10, 20, 60), 0.55);
let boosted_text = Style::new().fg(Color::Blue.lighten());
let softer_text = Style::new().fg(Color::Blue.lighten_by(0.20));
let inherited_dim = Style::new().transform_fg(ColorTransform::dim(0.5));
let inherited_opacity = Style::new().transform_fg(ColorTransform::opacity(0.6));
```

> **Note**: `ColorTransform::Opacity` composes with paint alpha. For opaque colors it behaves like an alpha paint over the resolved cell background. To make opacity work predictably through terminal-default/reset backgrounds, supply the terminal's default background color with `App::host_background_hint(...)` for static apps, or enable `App::system_theme()` / `App::live_host_terminal_colors(true)` so the runner updates the resolved background after startup, focus-gained, or manual host color refreshes. To actually paint a solid backdrop behind the whole UI tree instead of letting the host terminal show through, use `App::background(ScreenBackground::Theme)` or `App::background(color)`.

## Visual Effects

See [Custom effects](widgets/effects.md#custom-effects) for the painted cell API
and migration examples for `EffectCell`.

`VisualEffect` is a value-based post-processing model for `EffectScope`. Unlike `Style`, these effects do not describe widget-local text styling; they mutate the already-rendered cells inside an `EffectScope` rect.

```rust
use tui_lipan::EffectPalette;

EffectScope::new()
    .effect(VisualEffect::PaletteQuantize {
        palette: EffectPalette::Gameboy,
    })
    .effect(VisualEffect::Scanlines {
        strength: 0.18,
        spacing: 2,
    })
    .child(content)
```

Common variants:

| Type | Purpose |
|------|---------|
| `VisualEffect::ColorTransform` | Apply relative color transforms (Dim, Lighten, Elevate, Opacity, Tint) to fg/bg of each cell. Constructors: `dim`, `lighten`, `tint`, `transform_fg`, `transform_bg` |
| `VisualEffect::ContrastPolicy` | Apply `ContrastPolicy` to ensure text legibility, judged per cell after compositing (see [Contrast on a translucent surface](#contrast-on-a-translucent-surface)) |
| `VisualEffect::Monochrome` | Desaturation / grayscale conversion |
| `VisualEffect::PaletteQuantize` | Reduce colors to a preset or custom palette |
| `VisualEffect::Scanlines` | Static row-based dimming mask |
| `VisualEffect::RainbowWave` | Animated color cycling by position and frame phase, blended back into the subtree |
| `VisualEffect::Ripple` | Aspect-correct radial tint ring from an `EffectOrigin`; `RippleRadius::Fixed` is static, while `RippleRadius::Animated(RippleAnimation)` animates from the renderer phase |
| `VisualEffect::Shimmer` | Smooth raised-cosine highlight band sweeping along an `EffectAxis` on the runtime clock (`ShimmerEffect`); pair with `.background_only()` for working tabs or loading rows |
| `VisualEffect::Gradient` | Sine-eased mirrored `ColorGradient` wash sampled in scope-local coordinates; optional animation via `speed` / frame `phase` |
| `VisualEffect::RetroCrt` | Retro preset built from palette, scanline, and flicker primitives |
| `VisualEffect::Clipped` | Bounds and/or `CellMask` to restrict another effect - see [widgets/effects.md](widgets/effects.md) |

Supporting enums:

| Enum | Variants |
|------|----------|
| `EffectAxis` | `Horizontal`, `Vertical`, `Diagonal` |
| `EffectPalette` | `Cga`, `Gameboy`, `Amber`, `Green`, `Custom(Vec<Color>)` (non-exhaustive) |
| `RetroPreset` | `Amber`, `Green`, `Cga`, `Gameboy`, `VaultTec` (non-exhaustive) |
| `RippleRadius` | `Fixed(f32)`, `Animated(RippleAnimation)`; shorthands `looping`, `once`, `collapse` (non-exhaustive) |
| `RippleRepeat` | `Once`, `Loop`, `PingPong` (non-exhaustive) |
| `ShimmerEffect` | Configurable sweep (`color`, `strength`, `band_width`, `tail_width`, `period`, `pause`, `axis`, `reverse`, `frame_rate`; non-exhaustive) |

`VisualEffect` is non-exhaustive too, so give any `match` on it a wildcard arm.

Use `Style` when you need inherited colors, focus/hover patches, or per-widget presentation. Use `VisualEffect` when you want to transform the final composed output of an entire subtree (`EffectScope`) or an individual data-driven item (`DraggableTab`, `Tab`, `ListItem`, `TreeNode`, `TableRow` via `.effect(...)`, `.custom_effect(...)`, or `.effects(...)`).

For widgets like `MouseRegion`, these form two distinct layers:
- `hover_style(...)` paints the hovered region before child content is rendered. It is best for hover backgrounds and modifiers; child text commonly paints its own foreground afterward, so `hover_style(Style::new().fg(...))` may not recolor that text.
- `hover_effect(...)` applies a visual post-processing transformation to the rendered child content. Use it when you need to change colors that children already painted, such as text foreground.
- `hover_tint(color, alpha)` is a symmetric tint shorthand: it blends both foreground and background toward `color`. At `alpha = 1.0`, both channels become `color`; use `hover_effect(VisualEffect::transform_fg(ColorTransform::tint(color, 1.0)))` when you only want to recolor text.

## Layout Primitives

### Length

| Value | Meaning |
|-------|---------|
| `Length::Auto` | Size to content |
| `Length::Px(u16)` | Fixed cell count |
| `Length::Percent(u16)` | Percentage of available space (clamped to `0..=100`) |
| `Length::Flex(u16)` | Proportional share of remaining space |

Containers (`VStack`, `HStack`, `Frame`, `ScrollView`) and fill widgets (inputs, editors, lists, tables, trees, progress bars, sliders) default to `Flex(1)` on their main axes, while content-sized widgets (`Text`, `Button`, `Checkbox`, `Badge`, `Spinner`, …) default to `Auto`. See [`widget-defaults.md`](widget-defaults.md) for every widget's exact defaults.

Measurement and reconcile both honor explicit `Px` / `Percent` on a widget's
`.width` / `.height`, so an `Auto` or `Center` parent can shrink-wrap to
`Input::new(...).width(Length::Px(40))`. `Flex` still measures as content so it
does not inflate Auto parents; the flex share is assigned when the parent has a
concrete size. `Percent` falls back to content while the parent size is still
unknown.

### Layout Constraints

`LayoutConstraints` and `Element::{min_width,min_height,max_width,max_height}` use `Length`:

- `Px(n)` is absolute.
- `Percent(p)` resolves against the parent-allocated size.
- `Auto` / `Flex(_)` mean no minimum (min) or no cap (max).
- Percent constraints are ignored when the parent size is unknown during measurement.
- Hard `min_*`/`max_*` constraints are separate from intrinsic min/max-content sizing; widgets that wrap can mark `LayoutConstraints::reflows(true)` / `Element::reflows(true)` and use `ShrinkPriority::First` to yield before normal siblings.

### Padding

```rust
// Uniform (all sides)
.padding(1)                 // 1 cell on all sides
// or: Padding::from(1u16)

// Vertical + Horizontal
.padding((2, 1))            // top/bottom=2, left/right=1
// or: Padding::from((2u16, 1u16))

// Full control (top, right, bottom, left)
.padding((1, 2, 1, 2))
// or: Padding::from((1u16, 2u16, 1u16, 2u16))
```

`Padding` methods: `.horizontal()` → left+right sum, `.vertical()` → top+bottom sum.

### Align

Cross-axis alignment for stacks and containers:

| Value | Effect |
|-------|--------|
| `Align::Start` | Top/left **(default)** |
| `Align::Center` | Centered |
| `Align::End` | Bottom/right |
| `Align::Stretch` | Fill available space |

### Justify

Main-axis alignment for stacks:

| Value | Effect |
|-------|--------|
| `Justify::Start` | Pack children toward start **(default)** |
| `Justify::Center` | Center in available space |
| `Justify::End` | Pack toward end |
| `Justify::SpaceBetween` | Even space between children (none at edges) |
| `Justify::SpaceAround` | Even space around each child |
| `Justify::SpaceEvenly` | Equal space between and around children |

### BorderStyle

For `Select` and `ComboBox`, `list_border_style` chooses the glyphs. The edge uses
the active theme’s border foreground independently of the option text. Override
it with `list_border_color` or remove the edge with `list_border(false)`.

| Value | Appearance |
|-------|-----------|
| `BorderStyle::Plain` | `─ │ ┌ ┐ └ ┘` |
| `BorderStyle::Rounded` | `─ │ ╭ ╮ ╰ ╯` |
| `BorderStyle::Double` | `═ ║ ╔ ╗ ╚ ╝` |
| `BorderStyle::Thick` | `━ ┃ ┏ ┓ ┗ ┛` |
| `BorderStyle::LightDoubleDashed` | Dashed light border |
| `BorderStyle::HeavyDoubleDashed` | Dashed heavy border |
| `BorderStyle::LightTripleDashed` | Triple-dashed light |
| `BorderStyle::HeavyTripleDashed` | Triple-dashed heavy |
| `BorderStyle::LightQuadrupleDashed` | Quadruple-dashed light |
| `BorderStyle::HeavyQuadrupleDashed` | Quadruple-dashed heavy |

### BorderEdges

`BorderEdges` controls frame border geometry separately from `BorderStyle` glyphs.

| Value | Effect |
|-------|--------|
| `BorderEdges::All` | Full box border (default) |
| `BorderEdges::HorizontalCaps` | Top/bottom rows with corner caps; no left/right content inset |

### BorderMergeMode

`BorderMergeMode` controls how adjacent or overlapping frame border symbols are merged at their seams.

| Value | Effect |
|-------|--------|
| `BorderMergeMode::Replace` | Last write wins; no symbol merging (clean overlap override) |
| `BorderMergeMode::Exact` | Merge only when an exact box-drawing intersection symbol exists (default) |
| `BorderMergeMode::Fuzzy` | Merge using the closest matching symbol when an exact merge symbol is unavailable |

Fuzzy and Exact only compose box-drawing glyphs. A later overlapping border will not replace a
neighbor's border-title text (or spaces that sit next to that text) when the seam already carries
that neighbor's box-drawing. Ordinary underlay content is still replaced. Plain backdrop spaces
still accept a border. Use `Replace` when an occluding frame should wipe what is underneath.

## Theme System

### App-Wide Theme

```rust
App::new()
    .theme(Theme::one_dark())
    .mount(Root)
    .run()
```

If omitted, `Theme::default()` applies automatically.

### ThemeProvider Widget

Scopes a theme to a subtree:

```rust
ThemeProvider::new(Theme::dracula())
    .child(my_sidebar_element)
```

Style precedence: **explicit widget style/slot > ThemeProvider theme > widget defaults**.

> Note: state slots are resolved at render/reconcile time by widgets that read
> theme roles, so partial state overrides retain their slot-level intent. Base
> style defaults and formatter palettes are still populated during expansion, and
> base-style background is not auto-injected into every descendant.

### Named Presets

Dark:

```rust
Theme::default()
Theme::one_dark()
Theme::dracula()
Theme::nord()
Theme::gruvbox_dark()
Theme::catppuccin_mocha()
Theme::catppuccin_frappe()
Theme::catppuccin_macchiato()
Theme::tokyo_night()
Theme::solarized_dark()
Theme::monokai()
Theme::rose_pine()
Theme::rose_pine_moon()
Theme::kanagawa()
Theme::everforest()
Theme::ayu_dark()
Theme::ayu_mirage()
Theme::nightfox()
Theme::nordfox()
Theme::night_owl()
Theme::material_palenight()
Theme::oxocarbon()
Theme::zenburn()
Theme::lipan()
Theme::ansi()   // the terminal's own 16 colors
```

Light:

```rust
Theme::solarized_light()
Theme::gruvbox_light()
Theme::tokyo_night_day()
Theme::catppuccin_latte()
Theme::rose_pine_dawn()
Theme::ayu_light()
```

Every preset above also resolves through `preset_by_name`, which is
case-insensitive and ignores `-`, `_`, and spaces, so `"rose pine dawn"`,
`"rose-pine-dawn"`, and `"RosePineDawn"` are equivalent.

`tui_lipan::style::presets::PRESET_NAMES` lists every preset name, dark ones before light ones,
for theme pickers and config validation messages.

The pre-0.2 names `catppuccin` and `gruvbox` still resolve through
`preset_by_name`, so theme TOML and config files written against 0.1 keep
working after the constructors were renamed to `Theme::catppuccin_mocha` and
`Theme::gruvbox_dark`.

A bare preset name means the theme has one canonical scheme (`dracula`,
`nord`), or that the bare name is what upstream calls that variant
(`tokyo_night`, `rose_pine`). Families whose variants all carry names spell the
variant out (`solarized_dark`/`solarized_light`, `ayu_dark`/`ayu_mirage`).

`Theme::ayu_light()` substitutes Ayu's blue for its upstream orange accent:
the orange does not hold up on the near-white background for borders and focus
rings.

### System Theme

`App::system_theme()` opts the whole app into a theme derived from the host
terminal palette. For app-owned variants, build one explicitly with
`Theme::from_host_colors(HostTerminalColors)` after reading live host colors.

`HostTerminalColors::ansi` always holds 16 usable RGB values. A slot the terminal did not report
holds the value from an earlier query, or the standard ANSI color. `ansi_reported` is a bitmask
of the slots that really came from the terminal (bit `i` for slot `i`), and
`reported_ansi(slot)` returns a slot only when it was reported. Code that builds
`HostTerminalColors` itself sets `ansi_reported`, usually to
`HostTerminalColors::ALL_ANSI_REPORTED` when every slot is meant to be authoritative.
`cursor` is the terminal's cursor color from OSC 12, or `None` when it did not report one; a later
query that gets no answer keeps the last one reported.

`preset_by_name("system")` is intentionally unsupported: preset lookup stays
pure and non-blocking, while host color probing remains an opt-in app/runner
operation.

### Switching Themes at Runtime

`ctx.set_theme(theme)` replaces the app-wide theme immediately for `ctx.theme()` /
`ctx.theme_ref()` in any component inheriting the app-wide theme (subtrees inside their own
`ThemeProvider` keep their scoped provider theme) and applies across the whole app — toasts,
portals, and every subtree without its own `ThemeProvider` — before the next render (including
frame 0 when called from root or nested `init()`). It stops an app started with
`App::system_theme()` from following the host palette; `ctx.follow_system_theme()` goes back,
using the last probed host colors. Host colors are only probed when the app enabled
`App::system_theme()` or `App::live_host_terminal_colors(true)` at startup.

Apps that derive a custom theme from host colors or light/dark reports (rather than using the
default `Theme::from_host_colors` directly) can implement `Component::on_host_theme_changed` on
the root component to react to changes immediately and call `ctx.set_theme(...)` instead of polling
`ctx.host_terminal_color_generation()` in `view()`.

```rust
match choice {
    Some(name) => ctx.set_theme(preset_by_name(name).unwrap_or_default()),
    None => ctx.follow_system_theme(),
}
```

### Builder API for Custom Themes

```rust
use tui_lipan::{
    CaretPalette, CaretShape, DocumentViewPalette, FileIconPalette, GitStatusPalette,
    InputPalette, ScrollbarPalette, TextAreaPalette, ThemePalette,
};

// Fast path: define a theme from foreground, background, and accent
let my_theme = Theme::custom(
    Color::rgb(0xE0, 0xE0, 0xE0),
    Color::rgb(0x10, 0x10, 0x15),
    Color::rgb(0xFF, 0x80, 0x00),
);

// Start from a preset, override only what you need
let my_theme = Theme::one_dark()
    .focus_decoration(false)
    .primary(Style::new().fg(Color::rgb(0xE0, 0xE0, 0xE0)).bg(Color::rgb(0x10, 0x10, 0x15)))
    .accent(Style::new().fg(Color::rgb(0xFF, 0x80, 0x00)))
    .selection(Style::new().bg(Color::rgb(0x24, 0x1A, 0x0C)))
    .text_selection(Style::new().fg(Color::White).bg(Color::rgb(0x3A, 0x2A, 0x12)))
    .hover(Style::new().bg(Color::rgb(0x18, 0x18, 0x22)));

// Minimal palette path: override item and text selection colors separately
let palette_theme = ThemePalette::new(
    Color::rgb(0xE0, 0xE0, 0xE0),
    Color::rgb(0x10, 0x10, 0x15),
    Color::rgb(0xFF, 0x80, 0x00),
)
.selection(Color::rgb(0xFF, 0x80, 0x00))
.text_selection(Color::rgb(0x66, 0x99, 0xFF))
.caret_shape(CaretShape::Bar)
.caret_color(Color::rgb(0xFF, 0xC0, 0x66))
.into_theme();

// Opt in to focused text recoloring on specific text surfaces
let my_theme = Theme::one_dark()
    .input(InputPalette {
        focus: Style::new().fg(Color::rgb(0xFF, 0xC0, 0x66)).bold(),
    })
    .text_area(TextAreaPalette {
        focus: Style::new().fg(Color::rgb(0xC3, 0xE8, 0x8D)),
    })
    .document_view(DocumentViewPalette {
        focus: Style::new().fg(Color::rgb(0x8B, 0xD5, 0xFF)),
    });

// Full control over all sub-palettes
let full_custom = Theme::default()
    .primary(Style::new().fg(Color::White).bg(Color::Black))
    .accent(Style::new().fg(Color::Cyan))
    .caret(CaretPalette::new(CaretShape::Bar, Some(Color::Cyan)))
    .selection(Style::new().fg(Color::Black).bg(Color::Cyan))
    .text_selection(Style::new().fg(Color::White).bg(Color::Blue))
    .hover(Style::new().bg(Color::indexed(236)))
    .scrollbar(ScrollbarPalette {
        track: None,
        thumb: Color::DarkGray,
        thumb_focus: Some(Color::White),
    })
    .splitter(SplitterPalette { hover: Color::Blue, active: Color::Cyan })
    .file_icons(FileIconPalette { /* ... */ })
    .git_status(GitStatusPalette { /* ... */ });
```

### Overlay Chrome (Native Hosts Only)

Use rounded corners and shadows to show that a modal, popover or toast
floats above the current view. Inline surfaces keep the terminal's square
edges. A background, accent stripe or half-block footer on a composer or
message adds no rounding. Filled buttons keep their cell backgrounds,
including inside dialogs. Only the outer surface uses overlay chrome.

For a visible curved border on an inline frame, choose `BorderStyle::Rounded`.
This also lets an application offer a pane border preference. The pane can
have rounded corners while the controls inside it stay square.

`Theme::overlay_chrome` (`OverlayChromePalette`) lets a theme opt in to host-drawn rounded corners
and soft drop shadows for overlay surfaces (`modal`, `popover`, `toast`). All three slots default
to `None` (off: square corners, no shadow), and terminal frontends ignore `OverlayChrome` and
`OverlayShadow` completely.

- `OverlayChrome::NONE` — square corners and no shadow (also lets a widget opt out over a theme).
- `OverlayChrome::rounded(radius)` — rounded clip radius in cell-width units, no shadow.
- `OverlayChrome::soft()` / `OverlayChrome::subtle()` — rounded corners paired with
  `OverlayShadow::soft()` / `OverlayShadow::subtle()` (offset, blur, spread in cell-width units;
  color and peak opacity).
- Per-widget `.chrome(...)` on `Modal`, `CommandPalette`, `Popover`, and `Toast` overrides the
  theme slot.

With [native drawing](hosting.md#native-drawing-in-a-window), a plain, rounded,
thick or double border around the whole overlay follows the outer edge and
uses the current border color, including focus changes. Plain (the default
for `Frame` and `Modal`), thick and double borders keep square corners even
with soft shadows. To round a bordered modal, set
`.border_style(BorderStyle::Rounded)` and use a positive chrome radius.
Borderless overlays follow their chrome. Partial, tabbed and gradient borders
and unsupported custom decorations keep their cell rendering.

Chrome needs an overlay that paints a background in every cell. A cell left on the default
background shows what is beneath it, so the host draws the overlay with the screen instead,
square and unshadowed. Give the frame a `bg`, such as
`Modal::frame_style(Style::new().bg(color))`, or `Color::Reset` to keep the terminal's own.

```rust
use tui_lipan::style::{OverlayChrome, OverlayChromePalette, OverlayShadow};

let theme = Theme::one_dark().overlay_chrome(OverlayChromePalette {
    modal: Some(OverlayChrome::soft()),
    popover: Some(OverlayChrome::subtle()),
    toast: Some(OverlayChrome::rounded(0.7).shadow(OverlayShadow::subtle())),
});
```

### Theme Hot Reload (feature: `theme-reload`)

Watch TOML theme files on disk and reload them at runtime so theme authors
and app users can tweak colors without restarting the app.

Enable the feature and run the example:

```bash
cargo run --example theme_hot_reload --features theme-reload
```

Example TOML theme file with `extends` plus style/color overrides:

```toml
extends = "one_dark"
focus_decoration = false

[primary]
fg = "#E0E0E0"
bg = "#101015"

[accent]
fg = "#FF8000"

[caret]
shape = "bar"
color = "#FFC066"
blinking = true
```

Instead of `extends`, a theme file can derive its base theme from a raw terminal `[palette]` table (mutually exclusive with `extends`), then layer any semantic overrides on top:

```toml
[palette]
background = "#1e1e2e"
foreground = "#cdd6f4"
accent = "#89b4fa"
cursor = "#f5e0dc"
selection = "#45475a"
ansi = [
    "#45475a", "#f38ba8", "#a6e3a1", "#f9e2af",
    "#89b4fa", "#f5c2e7", "#94e2d5", "#bac2de",
    "#585b70", "#f38ba8", "#a6e3a1", "#f9e2af",
    "#89b4fa", "#f5c2e7", "#94e2d5", "#a6adc8",
]

[surface]
panel = "#181825"
```

`[palette]` requires `background` and `foreground`, derives light or dark surfaces and contrast-safe selection text automatically, and preserves all 16 `ansi` slots verbatim (with `[terminal.ansi]` still overriding individual slots). Optional fields are `accent`, `cursor`, `selection`, `selection_foreground`, `border`, `muted`, and `ansi`.

Theme files support TOML 1.1 syntax, including multiline inline tables with
trailing commas:

```toml
primary = {
    fg = "#E0E0E0",
    bg = "#101015",
    bold = true,
}
```

Style fields (`fg`, `bg`, and `underline_color` on style tables such as
`[primary]`, `[selection]`, `[text_selection]`, `[document.heading_style]`, etc.) are
paint-capable. They accept opaque color formats plus alpha hex and `rgba(...)`:

```toml
[primary]
bg = "#101015CC"

[selection]
fg = "rgba(250, 240, 230, 0.5)" # float alpha 0.0..=1.0
bg = "rgba(30, 40, 50, 192)"    # integer alpha 0..=255

[text_selection]
fg = "#FFFFFF"
bg = "#334155CC"
```

Bare palette fields such as `[status]`, `[git_status]`, `[scrollbar]`,
`[splitter]`, and `[surface]` are still color-only and reject alpha. They keep
using opaque hex, ANSI names, `indexed(n)`, or `rgb(r,g,b)` until those render
paths are intentionally migrated to paint.

Use `[colors]` to reuse named color literals across roles. A reference starts with `$`.
Unknown keys and undefined color names are reported as theme errors.

```toml
[colors]
ink = "#205EA6"

[accent]
fg = "$ink"

[terminal.ansi]
"4" = "$ink"
"12" = "#174D8A"
```

`[terminal.ansi]` accepts keys `"0"` through `"15"`. Omitted slots inherit explicit
preset colors or use the semantic fallback. For host-derived themes, reported slots
keep their host colors. Explicit overrides replace unreported slots, and unset
slots keep their host fallbacks. Rust callers can attach
`style::TerminalAnsiPalette` with `Theme::with_extension`.

The built-in catalog includes `flexoki-dark`, `flexoki-light`, and
`everforest-light-hard`.

Watcher wiring in the example is intentionally simple:

- `ThemeWatcher` monitors the theme file for on-disk updates, including atomic renames, symlink target swaps, parent directory replacements, and a symlinked ancestor directory being replaced. A theme file that is itself a symlink still records those ancestor links. Bursts are debounced, and the last valid theme is kept during incomplete writes.
- `load_theme_from_toml` rebuilds a `Theme` from the current TOML file.
- A periodic app message drives polling; when a change is detected, the app reloads and applies the new theme.

Applications that load their own theme keys can use `expand_theme_colors` and `resolve_theme_table` from `tui_lipan::style`, then pass the same loader to `ThemeWatcher::with_loader`.

### Typed Theme Extensions

When your app has semantic theme tokens that do not fit the framework's core palettes, store them inside `Theme` rather than a parallel global cache.

```rust
use tui_lipan::prelude::*;

#[derive(Clone, Debug, PartialEq)]
struct BrandTheme {
    shell_badge: Style,
}

let theme = Theme::one_dark().with_extension(BrandTheme {
    shell_badge: Style::new().fg(Color::rgb(0x7D, 0xCF, 0xFF)),
});
```

Read them from components with `ctx.theme_extension::<T>()`:

```rust
let brand = ctx.theme_extension::<BrandTheme>().expect("brand theme installed");
Text::new("shell").style(brand.shell_badge)
```

This keeps app-specific tokens inside the same `ThemeProvider` tree as the framework palettes, so theme switching and invalidation remain centralized.

### Theme Fields

| Field | Type | Purpose |
|-------|------|---------|
| `primary` | `Style` | Base text and background |
| `accent` | `Style` | Interactive emphasis for hover/cursors/controls |
| `caret` | `CaretPalette` | Global shape, blink, and hardware color for editable text-entry carets |
| `selection` | `Style` | Selected/current state |
| `focus` | `Style` | Focused widget chrome and focus affordances |
| `focus_decoration` | `bool` | Enable theme-sourced focus roles, focused-content palettes, automatic frame focus chrome, and focused scrollbar thumbs (default: `true`) |
| `hover` | `Style` | Optional row/surface hover state |
| `border` | `Style` | Frame and divider color |
| `muted` | `Style` | Placeholders, disabled text, indicators |
| `diff` | `DiffPalette` | DiffView line/word/marker/separator/patch-header styles |
| `document` | `DocumentPalette` | DocumentView/markdown heading/link/code/table/diagram styles |
| `syntax` | `SyntaxPalette` | Token styles for `LipanSyntax` and `SyntectStrategy` |
| `input` | `InputPalette` | Explicit focused-content styling for `Input` and input-backed composites |
| `text_area` | `TextAreaPalette` | Explicit focused-content styling for `TextArea` |
| `document_view` | `DocumentViewPalette` | Explicit focused-content styling for `DocumentView` |
| `hex_area` | `HexAreaPalette` | Explicit focused-content/cursor styling for `HexArea` |
| `terminal` | `TerminalPalette` | Explicit focused-content styling for `Terminal` |
| `scrollbar` | `ScrollbarPalette` | Scrollbar track/thumb colors |
| `splitter` | `SplitterPalette` | Splitter handle colors |
| `file_icons` | `FileIconPalette` | File icon colors |
| `git_status` | `GitStatusPalette` | Git status badge colors |

Notes:

- `Theme::custom(fg, bg, accent)` derives `accent`, `selection`, `focus`, `border`, `muted`, `diff`, `document`, `syntax`, `scrollbar`, and `splitter` defaults from those three colors.
- Generic `hover` is disabled by default. Opt in with `Theme::hover(...)` when you want row/surface hover feedback.
- [Focus visibility](focus.md#focus-visibility) determines when a pressed control paints its focus style, including an explicit style. Selection and pane borders follow actual focus.
- `Theme::focus_decoration(false)` is the complete theme-level focus-decoration kill switch. It suppresses inherited and extended `theme.focus`, per-widget focus palettes, automatic frame focus chrome, and `scrollbar.thumb_focus`. Explicit widget focus styles still render.
- `Theme::focus(Style::default())` only empties the generic focus role; use it when per-widget focus palettes should remain active.
- `Input`, `TextArea`, and embedded `SearchPalette` query inputs inherit `theme.caret`; their explicit caret setters override the inherited shape, blink, or color. `ThemePalette` defaults to a steady block caret colored with its accent.
- `Terminal` keeps the cursor shape requested by its child process; terminal output is not rewritten by the global text-entry caret palette.

### Caret shape and blink

`CaretShape` picks the hardware caret the terminal draws for the focused editable
widget. Concrete shapes blink in software when `blinking` is enabled; the framework
sends the steady hardware shape and hides it during the off phase. This keeps blinking
consistent even when application output resets the host terminal's hardware blink timer:

| Shape | Steady | Blinking |
| --- | --- | --- |
| `CaretShape::Block` | `CSI 2 q` | `CSI 2 q`, software blink |
| `CaretShape::Underline` | `CSI 4 q` | `CSI 4 q`, software blink |
| `CaretShape::Bar` | `CSI 6 q` | `CSI 6 q`, software blink |
| `CaretShape::TerminalDefault` | `CSI 0 q` | `CSI 0 q` |

`CaretShape::TerminalDefault` deliberately declines to choose: it emits `CSI 0 q`
so the caret keeps whatever the user configured in their terminal emulator. Blink
is part of that configuration, so `blinking` is ignored while it is active - both
at the theme level and per widget.

```rust
use tui_lipan::CaretShape;

// Blinking bar for one widget, overriding the theme.
TextArea::new(text)
    .caret_shape(CaretShape::Bar)
    .caret_blinking(true)

// Leave the user's terminal cursor alone everywhere.
Theme::default().caret_shape(CaretShape::TerminalDefault)
```

Blink is unset by default on both `Input` and `TextArea`, so a widget inherits
`theme.caret.blinking` until it calls `.caret_blinking(..)`. `SearchPalette`
forwards its own override through `.input_caret_blinking(..)`.
Static editable carets stay placed in both framework blink phases and do not schedule
blink repaints. Blinking editable carets use the framework timer. `TerminalDefault`
keeps the host-controlled blink behavior described above.

`TextArea::vim_motions` swaps a **`Block`** caret to `Bar` in insert mode. That
swap keys off an explicit `Block`, so `Bar`, `Underline`, and `TerminalDefault`
pass through modes unchanged, and the blink preference is preserved across the
swap.
- Buttons and other control-emphasis states use `accent`, not `selection`, so selection styling stays independent from interactive styling.
- Text-oriented widgets keep their normal text color on focus by default. Theme `focus` applies to focus chrome (borders, focus affordances), while `input.focus`, `text_area.focus`, `document_view.focus`, `hex_area.focus`, and `terminal.focus` opt into focused content styling.
- Widget APIs follow the same split: use `.focus_style(...)` for focus chrome and `.focus_content_style(...)` when you want focused text/content to change.
- Focus precedence is explicit widget focus style > `focus_decoration(false)` suppressing theme sources > `theme.focus` and per-widget palette defaults. Selection and `UnfocusedSelection` are selection styling, not focus decoration, and remain active.
- `DiffView` now uses `theme.diff` by default unless you explicitly override `diff_style(...)`.
- `DocumentView::markdown()` now uses `theme.document` by default unless you explicitly override formatter/document styles. Mermaid diagram blocks use `diagram_node_fill_style`, `diagram_node_border_style`, `diagram_node_label_style`, and `diagram_edge_style` on top of `code_block`; Gantt task bars derive foreground-only status shades from the diagram border/primary color, and explicit Mermaid flowchart `style` directives still win for node fill/border/label colors.
- [`LipanSyntax`](text-editing.md#syntax-highlighting) uses `theme.syntax` directly. An explicit `LipanSyntax::palette(...)` takes precedence.
- `SyntectStrategy` accepts a theme-native `syntax` palette as a hybrid recoloring layer on top of the selected syntect theme.
- `SyntaxPalette` includes separate `constant`, `builtin`, and `parameter` styles so syntect can distinguish booleans/null-like values, stdlib names, and function parameters from numbers or regular identifiers.

`DocumentPalette`, `SyntaxPalette`, and `DiffPalette` are role-keyed style tables
rather than per-widget `StyleSlot`s. Document rendering maps semantic roles
(headings, links, inline code, syntax tokens, diff additions/removals, line
numbers) across generated spans and formatter caches before the normal widget
renderer sees them, so these palettes act as theme tokens for content roles
instead of state slots such as hover/focus/selected. As a result,
`MarkdownView`, `DiffView`, and syntax-highlighted document content are currently
theme-only unless the specific widget or formatter exposes an explicit override
such as `diff_style(...)`, document styles, or syntax/document palette overrides.

## Diagram styling

[Diagram themes](widgets/diagrams.md#classdiagram-statediagram-and-erdiagram)
control visibility glyphs, pseudo-state symbols and key labels. Use
`emphasize_state`, `emphasize_entity` and `emphasize_attribute` for persistent
styles. The keyboard cursor adds its focus overlay only while the widget owns focus.

## Color Contrast

Available in `tui_lipan::utils::color_contrast`:

```rust
use tui_lipan::utils::color_contrast;

// Pick a readable foreground for a given background.
// Tries: preferred → lightness-adjusted preferred → black or white.
let fg = color_contrast::readable_text_color(preferred_fg, bg);

// Simply pick black or white (Material Design / Apple HIG approach)
let fg = color_contrast::black_or_white(bg);

// Adjust a color's lightness to meet a contrast target (preserves hue)
let fg = color_contrast::adjust_for_contrast(fg, bg, 4.5);

// WCAG 2.1 metrics
let ratio = color_contrast::contrast_ratio(fg, bg);
let lum = color_contrast::relative_luminance(color);

// Color transforms (general-purpose, not used in readability logic)
let comp = color_contrast::complementary_color(color);
let inv = color_contrast::inverse_color(color);
```

**App-level contrast policy:**

```rust
App::new()
    .contrast_policy(ContrastPolicy::Wcag)          // default: WCAG 2.1 auto-adjust
    // or:
    .contrast_policy(ContrastPolicy::BlackOrWhite)  // keep readable fg, else snap to black/white
    // or:
    .contrast_policy(ContrastPolicy::Apca)          // APCA perceptual contrast
    // or:
    .contrast_policy(ContrastPolicy::Off)           // preserve explicit colors exactly
```

Per-widget override via `.contrast_policy(...)` on: `Button`, `Checkbox`, `Input`, `TextArea`, `List`, `Table`, `Tabs`, `DraggableTabBar`, `ProgressBar`.

You can also force contrast on a specific style after patching/theme resolution:

```rust
let label_style = Style::new()
    .transform_fg(ColorTransform::dim(0.35))
    .contrast_policy(ContrastPolicy::BlackOrWhite);
```

## Color Gradients

```rust
use tui_lipan::prelude::*; // re-exports ColorGradient, GradientDirection (GradientRange is at the crate root)

let gradient = ColorGradient::new(vec![
    (0.0, Color::rgb(0, 128, 255)),
    (0.5, Color::rgb(128, 0, 255)),
    (1.0, Color::rgb(255, 0, 128)),
]);

// Use in Sparkline, ProgressBar, Table heatmaps, etc.
ProgressBar::new(0.7).filled_gradient(gradient)
```

## Mouse pointer shapes

The framework requests a text pointer over the text of an `Input` or `TextArea` that takes mouse
presses (one with `on_change`, or `read_only`) and over terminals that do not report mouse input,
a pointing hand over modifier-hovered terminal links, and each terminal application's requested
pointer over its own pane. Borders, prefixes, suffixes, line-number gutters and scrollbars do not
show the text pointer. In the default `PointerMode::Explicit`, click handlers do not change the
pointer automatically.
Opt in with `.pointer_shape(PointerShape::Pointer)` on a clickable control, or
`Tab::pointer_shape(...)` on individual tabs. Tab pointers exclude dividers and unused strip space.
These shapes require a host terminal with OSC 22 support. Unsupported terminals keep their usual
pointer.

Override a region with the `IntoElement` method at the end of a builder chain:

```rust
use tui_lipan::PointerShape;
use tui_lipan::prelude::*;

let handle = Text::new("Drag here").pointer_shape(PointerShape::Grab);
```

An explicit shape applies to descendants unless a descendant declares its own override.
Setting a shape does not make an element clickable or focusable. Use `EwResize` or `NsResize`
for resize handles, `AllScroll` for a handle that drags along both axes, and `Grabbing` during a
move gesture. Pointer changes do not require repainting
terminal cells. Leaving the application, suspending it, or handing the terminal to another program
resets the pointer.


Choose the runtime policy with `ctx.set_pointer_mode(...)`, including when applying user settings:

| `PointerMode` | Feedback |
| --- | --- |
| `Disabled` | Normal host pointer; mouse input remains enabled. |
| `Terminal` | Only live OSC 22 requests inside terminal content; no UI overrides, links, or text fallbacks. |
| `Explicit` | Explicit overrides and intrinsic text/terminal feedback. This is the default. |
| `Interactive` | Also infer semantic feedback for actionable controls and captured drags. |

`Interactive` uses hands over actionable buttons, checkboxes, click regions, list/table rows,
and tab labels or controls. List-backed pickers and file trees inherit the same policy. Headings,
spacers, disabled controls, dividers, and unused tab strip space stay neutral. Sliders and splitters
use resize pointers. Captured tab and drag-source gestures use `Grabbing` until release or
cancellation. Explicit element overrides take precedence. `ListItem::pointer_shape(...)` can
customize an individual row's Interactive feedback; use `Default` for a selectable row whose
action is unavailable. Read the policy with `ctx.pointer_mode()`.

A held gesture owns the pointer until release or cancellation, in `Explicit` and `Interactive`:
crossing another widget never shows that widget's pointer. This covers splitter handles, sliders,
draggable progress bars, scrollbars, started tab, drag-source and `MouseRegion` drags, and text
selection. The gesture shows its widget's explicit shape, then its intrinsic one (`Text` for a text
selection), then its `Interactive` inference, and otherwise the host default.

Pointer policies leave ordinary hover effects and mouse-move callbacks enabled; these retain their
own motion-reporting requirements. Changing policy takes effect without rebuilding widget
properties. The terminal emulator controls
which shapes it can display, including whether it supports shape changes during a held drag.
