use std::cell::Cell as StdCell;
use std::thread_local;

use crate::render::style::Color as RColor;

use crate::app::ContrastPolicy;
use crate::style::resolve::{Durability, StateLayer, resolve_state_cascade};
use crate::style::{Color, Paint, Style};
use crate::utils::color_contrast::{
    readable_style, readable_style_apca, readable_style_black_or_white, readable_text_color,
    readable_text_color_apca, readable_text_color_black_or_white,
};

use super::colors::from_cell_color;

pub(crate) const DEFAULT_SCROLLBAR_THUMB: char = '█';

thread_local! {
    static RENDER_TERMINAL_BG: StdCell<Option<RColor>> = const { StdCell::new(None) };
}

pub(crate) struct TerminalBgScope(Option<RColor>);

impl Drop for TerminalBgScope {
    fn drop(&mut self) {
        RENDER_TERMINAL_BG.with(|slot| slot.set(self.0));
    }
}

pub(crate) fn push_render_terminal_bg(terminal_bg: Option<RColor>) -> TerminalBgScope {
    let prev = RENDER_TERMINAL_BG.with(|slot| {
        let prev = slot.get();
        slot.set(terminal_bg);
        prev
    });
    TerminalBgScope(prev)
}

pub(crate) fn current_render_terminal_bg() -> Option<RColor> {
    RENDER_TERMINAL_BG.with(|slot| slot.get())
}

thread_local! {
    static RENDER_HOST_PALETTE: StdCell<[Option<Color>; 16]> = const { StdCell::new([None; 16]) };
}

/// RAII guard restoring the previous host palette on drop.
pub(crate) struct HostPaletteScope([Option<Color>; 16]);

impl Drop for HostPaletteScope {
    fn drop(&mut self) {
        RENDER_HOST_PALETTE.with(|slot| slot.set(self.0));
    }
}

/// Install the ANSI colors the host terminal reported, for the current draw.
///
/// Blending effects resolve palette colors against it, so a dimmed or tinted theme color keeps
/// the hue the user sees. Only slots the terminal actually reported take part: a slot it did not
/// report (or colors never queried at all) stays on-palette instead; see
/// `preserve_palette_blend`. A standard-ANSI stand-in would bypass the user's theme.
pub(crate) fn push_render_host_palette(
    colors: Option<crate::style::HostTerminalColors>,
) -> HostPaletteScope {
    let palette = colors.map_or([None; 16], |colors| {
        std::array::from_fn(|slot| colors.reported_ansi(slot))
    });
    HostPaletteScope(RENDER_HOST_PALETTE.with(|slot| slot.replace(palette)))
}

/// `color` as the RGB the host terminal reported for its ANSI slot, when the palette is known.
/// Any other color, or any color while the palette is unknown, comes back unchanged.
pub(crate) fn resolve_host_palette_color(color: Color) -> Color {
    let Some(slot) = color.ansi_slot() else {
        return color;
    };
    RENDER_HOST_PALETTE
        .with(|palette| palette.get()[slot])
        .unwrap_or(color)
}

/// [`resolve_host_palette_color`] for a cell color.
pub(crate) fn resolve_host_palette_cell(color: RColor) -> RColor {
    let resolved = resolve_host_palette_color(from_cell_color(color));
    if matches!(resolved, Color::Rgb(..)) {
        super::colors::to_cell_color(resolved)
    } else {
        color
    }
}

thread_local! {
    static RENDER_SCREEN_BG: StdCell<Option<crate::render::style::Style>> = const { StdCell::new(None) };
}

/// RAII guard restoring the previous screen-background fill on drop.
pub(crate) struct ScreenBgScope(Option<crate::render::style::Style>);

impl Drop for ScreenBgScope {
    fn drop(&mut self) {
        RENDER_SCREEN_BG.with(|slot| slot.set(self.0));
    }
}

/// Install the resolved root viewport background fill for the current draw.
///
/// `None` leaves the terminal background untouched (the default). When set, the
/// render pass fills every otherwise-untouched cell with this style so the UI
/// reads as a designed surface instead of floating on the host terminal color.
pub(crate) fn push_render_screen_background(
    style: Option<crate::render::style::Style>,
) -> ScreenBgScope {
    let prev = RENDER_SCREEN_BG.with(|slot| {
        let prev = slot.get();
        slot.set(style);
        prev
    });
    ScreenBgScope(prev)
}

/// The resolved root viewport background fill for the current draw, if any.
pub(crate) fn current_render_screen_background() -> Option<crate::render::style::Style> {
    RENDER_SCREEN_BG.with(|slot| slot.get())
}

/// Terminal background as a [`Color`], or [`Color::Reset`] when unknown.
///
/// Used as the backdrop for flattening alpha paints before contrast resolution
/// so the contrast policy sees the rendered (post-blend) color rather than the
/// raw pigment.
fn render_terminal_bg_color() -> Color {
    current_render_terminal_bg()
        .map(from_cell_color)
        .unwrap_or(Color::Reset)
}

pub(crate) struct InteractiveStyleState {
    pub is_focused: bool,
    pub is_hovered: bool,
    pub is_disabled: bool,
    pub policy: ContrastPolicy,
}

/// Get scrollbar metrics, using the render context cache if available.
#[inline]
pub(crate) fn resolve_interactive_style(
    base: Style,
    focus_style: Style,
    hover_style: Style,
    disabled_style: Style,
    state: InteractiveStyleState,
) -> Style {
    finalize_style(
        resolve_interactive_style_raw(
            base,
            focus_style,
            hover_style,
            disabled_style,
            state.is_focused,
            state.is_hovered,
            state.is_disabled,
        ),
        None,
        state.policy,
    )
}

/// Resolve the raw interactive style from base + state-dependent patches.
///
/// Priority: disabled > (hover + focus).
/// When disabled, only `disabled_style` is applied so disabled remains terminal.
/// When not disabled, hover is transient and focus is durable: concrete fields
/// follow hover then focus precedence, while hover effects compose afterward.
pub(crate) fn resolve_interactive_style_raw(
    base: Style,
    focus_style: Style,
    hover_style: Style,
    disabled_style: Style,
    is_focused: bool,
    is_hovered: bool,
    is_disabled: bool,
) -> Style {
    if is_disabled {
        return resolve_state_cascade(
            base,
            &[StateLayer {
                style: &disabled_style,
                durability: Durability::Durable,
            }],
        );
    }

    match (is_hovered, is_focused) {
        (true, true) => resolve_state_cascade(
            base,
            &[
                StateLayer {
                    style: &hover_style,
                    durability: Durability::Transient,
                },
                StateLayer {
                    style: &focus_style,
                    durability: Durability::Durable,
                },
            ],
        ),
        (true, false) => resolve_state_cascade(
            base,
            &[StateLayer {
                style: &hover_style,
                durability: Durability::Transient,
            }],
        ),
        (false, true) => resolve_state_cascade(
            base,
            &[StateLayer {
                style: &focus_style,
                durability: Durability::Durable,
            }],
        ),
        (false, false) => base,
    }
}

/// Flatten `style.fg` / `style.bg` against the terminal backdrop so contrast
/// calculations operate on the rendered (post-blend) colors, not raw pigments.
///
/// Returns `(preferred_fg, resolved_bg)` ready to feed into the WCAG/APCA
/// pickers. The original `style.bg` is left untouched so the renderer still
/// performs the actual alpha blending downstream.
fn resolved_contrast_inputs(fg: Paint, bg: Paint) -> (Color, Color) {
    let terminal_bg = render_terminal_bg_color();
    let bg_resolved = bg.flatten_over(terminal_bg);
    let fg_resolved = fg.flatten_over(bg_resolved);
    (fg_resolved, bg_resolved)
}

fn readable_style_frame_memo(mut style: Style) -> Style {
    use crate::render::glyph_paint_cache::active_paint_memo;
    if let Some(rc) = active_paint_memo() {
        style = style.resolve_color_transforms();
        style.contrast_policy = None;
        if let (Some(fg), Some(bg)) = (style.fg, style.bg) {
            let (fg_resolved, bg_resolved) = resolved_contrast_inputs(fg, bg);
            let key = (Some(fg_resolved), bg_resolved);
            let resolved = {
                let mut m = rc.borrow_mut();
                *m.readable_wcag_fg
                    .entry(key)
                    .or_insert_with(|| readable_text_color(Some(fg_resolved), bg_resolved))
            };
            style.fg = Some(Paint::Solid(resolved));
        }
        style
    } else {
        readable_style(style)
    }
}

fn readable_style_black_or_white_frame_memo(mut style: Style) -> Style {
    use crate::render::glyph_paint_cache::active_paint_memo;
    if let Some(rc) = active_paint_memo() {
        style = style.resolve_color_transforms();
        style.contrast_policy = None;
        if let (Some(fg), Some(bg)) = (style.fg, style.bg) {
            let (fg_resolved, bg_resolved) = resolved_contrast_inputs(fg, bg);
            let key = (Some(fg_resolved), bg_resolved);
            let resolved = {
                let mut m = rc.borrow_mut();
                *m.readable_bw_fg.entry(key).or_insert_with(|| {
                    readable_text_color_black_or_white(Some(fg_resolved), bg_resolved)
                })
            };
            style.fg = Some(Paint::Solid(resolved));
        }
        style
    } else {
        readable_style_black_or_white(style)
    }
}

fn readable_style_apca_frame_memo(mut style: Style) -> Style {
    use crate::render::glyph_paint_cache::active_paint_memo;
    if let Some(rc) = active_paint_memo() {
        style = style.resolve_color_transforms();
        style.contrast_policy = None;
        if let (Some(fg), Some(bg)) = (style.fg, style.bg) {
            let (fg_resolved, bg_resolved) = resolved_contrast_inputs(fg, bg);
            let key = (Some(fg_resolved), bg_resolved);
            let resolved = {
                let mut m = rc.borrow_mut();
                *m.readable_apca_fg
                    .entry(key)
                    .or_insert_with(|| readable_text_color_apca(Some(fg_resolved), bg_resolved))
            };
            style.fg = Some(Paint::Solid(resolved));
        }
        style
    } else {
        readable_style_apca(style)
    }
}

pub(crate) fn finalize_style(raw: Style, backdrop: Option<Color>, policy: ContrastPolicy) -> Style {
    // Bind late-bound paints to the colour their transition currently holds before anything else
    // looks at them, so transforms, alpha flattening and contrast all see a concrete pigment. This is
    // the step that lets an animated colour reach the screen without `view()` running.
    let mut style = Style {
        contrast_policy: None,
        fg: raw.fg.map(Paint::resolved),
        bg: raw.bg.map(Paint::resolved),
        ..raw
    }
    .resolve_color_transforms();

    if matches!(style.fg, Some(Paint::Solid(Color::Transparent)))
        && let Some(resolved_backdrop) = backdrop
    {
        let backdrop_paint = Paint::Solid(resolved_backdrop);
        style.fg = if let Some(transform) = style.fg_transform {
            Some(transform.apply_paint_with_backdrop(backdrop_paint, style.bg))
        } else {
            Some(backdrop_paint)
        };
        style.fg_transform = None;
    }

    let policy = raw.contrast_policy.unwrap_or(policy);
    if matches!(policy, ContrastPolicy::Off) {
        return style;
    }

    // Flatten alpha paints against the supplied style backdrop before contrast
    // resolution. Fall back to the terminal backdrop when no containing style
    // background is known. The policy must evaluate against the colors that
    // will actually be rendered, not the raw pigments. The original `style.bg`
    // is preserved on the way out so the renderer still blends correctly.
    let original_bg = style.bg;
    let terminal_bg = render_terminal_bg_color();
    let style_backdrop = backdrop.unwrap_or(terminal_bg);
    let bg_resolved = style.bg.map(|bg| bg.flatten_over(style_backdrop));
    let fg_resolved = style.fg.map(|fg| {
        let backdrop_for_fg = bg_resolved.unwrap_or(style_backdrop);
        fg.flatten_over(backdrop_for_fg)
    });
    let contrast_input = Style {
        fg: fg_resolved.map(Paint::Solid),
        bg: bg_resolved.map(Paint::Solid),
        ..style
    };

    let mut resolved = match policy {
        ContrastPolicy::Off => unreachable!(),
        ContrastPolicy::Wcag => readable_style_frame_memo(contrast_input),
        ContrastPolicy::BlackOrWhite => readable_style_black_or_white_frame_memo(contrast_input),
        ContrastPolicy::Apca => readable_style_apca_frame_memo(contrast_input),
    };
    resolved.bg = original_bg;
    resolved
}

pub(crate) fn style_backdrop(style: Style) -> Option<Color> {
    style
        .bg
        .filter(|bg| !bg.is_transparent_paint() && !bg.is_backdrop_sentinel())
        .map(|bg| bg.flatten_over(render_terminal_bg_color()))
}

thread_local! {
    /// Inspector highlight rect for the current draw, if any.
    static RENDER_HIGHLIGHT: StdCell<Option<Highlight>> = const { StdCell::new(None) };
}

/// The outline an inspector draws around a widget.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Highlight {
    pub(crate) rect: crate::style::Rect,
    /// Leave the DevTools panel readable, for the outline of a widget it may cover.
    pub(crate) beneath_devtools: bool,
}

/// RAII guard restoring the previous inspector highlight on drop.
pub(crate) struct HighlightScope(Option<Highlight>);

impl Drop for HighlightScope {
    fn drop(&mut self) {
        RENDER_HIGHLIGHT.with(|slot| slot.set(self.0));
    }
}

/// Install the inspector highlight for the current draw.
///
/// Drawn as an outline over the finished frame, so it marks a widget whether or
/// not that widget styles itself for hover or focus. This is a debugging aid,
/// like a browser's element inspector, not part of any widget's own appearance.
pub(crate) fn push_render_highlight(highlight: Option<Highlight>) -> HighlightScope {
    let prev = RENDER_HIGHLIGHT.with(|slot| {
        let prev = slot.get();
        slot.set(highlight);
        prev
    });
    HighlightScope(prev)
}

/// The inspector highlight for the current draw, if any.
pub(crate) fn current_render_highlight() -> Option<Highlight> {
    RENDER_HIGHLIGHT.with(|slot| slot.get())
}
