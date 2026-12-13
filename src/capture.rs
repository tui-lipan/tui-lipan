//! Public frame-capture types for snapshot and visual tests.

use std::fmt::Write;
#[cfg(feature = "ui-snapshot-png")]
use std::path::PathBuf;
#[cfg(feature = "ui-snapshot-png")]
use std::sync::Arc;

use unicode_width::UnicodeWidthStr;

use crate::style::ansi::{write_bg_sgr, write_cell_style_sgr, write_fg_sgr};
use crate::style::{Color, Rect, Style};

mod cast;
mod image_layer;
mod paint_observer;
#[cfg(feature = "ui-snapshot-png")]
mod png;

pub use cast::CastRecording;
pub use image_layer::CapturedImage;
#[cfg(feature = "image")]
pub(crate) use image_layer::fitted_pixel_size;
pub(crate) use paint_observer::PaintObservers;
pub use paint_observer::{PaintSubscription, PaintedFrame};

/// Captured terminal cell data converted to crate-owned style primitives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CapturedCell {
    /// Rendered symbol at this cell.
    pub symbol: String,
    /// Foreground color.
    pub fg: Color,
    /// Background color.
    pub bg: Color,
    /// Underline color.
    pub underline_color: Color,
    /// Text modifiers active on this cell.
    pub modifiers: CellModifiers,
}

/// Adjacent cells in one row of a [`CapturedFrame`] that share a style, from
/// [`CapturedFrame::row_runs`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct CellRun {
    /// First column the run covers.
    pub x: u16,
    /// Columns the run covers, a wide glyph counting two.
    pub width: u16,
    /// The cells' symbols, joined.
    pub text: String,
    /// Foreground color.
    pub fg: Color,
    /// Background color.
    pub bg: Color,
    /// Underline color.
    pub underline_color: Color,
    /// Text modifiers.
    pub modifiers: CellModifiers,
}

impl CellRun {
    fn style_matches(&self, cell: &CapturedCell) -> bool {
        self.fg == cell.fg
            && self.bg == cell.bg
            && self.underline_color == cell.underline_color
            && self.modifiers == cell.modifiers
    }
}

/// Boolean modifier flags extracted from a rendered terminal cell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CellModifiers {
    /// Bold text.
    pub bold: bool,
    /// Dim text.
    pub dim: bool,
    /// Italic text.
    pub italic: bool,
    /// Underline shape, or `None` when the text is not underlined.
    pub underline: Option<UnderlineStyle>,
    /// Reverse-video text.
    pub reverse: bool,
    /// Strikethrough text.
    pub strikethrough: bool,
    /// Text that is not to be shown. A capture reports its cells as spaces.
    pub hidden: bool,
}

impl CellModifiers {
    #[inline]
    fn matches(&self, other: &Self) -> bool {
        // Compare the flags together, avoiding a branch for every modifier.
        let Self {
            bold,
            dim,
            italic,
            reverse,
            strikethrough,
            hidden,
            underline,
        } = *self;
        (bold == other.bold)
            & (dim == other.dim)
            & (italic == other.italic)
            & (reverse == other.reverse)
            & (strikethrough == other.strikethrough)
            & (hidden == other.hidden)
            & (underline == other.underline)
    }
}

/// Shape of an underline, as `SGR 4:n` selects it.
///
/// Widgets draw [`Self::Single`]; a terminal pane keeps what its program asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UnderlineStyle {
    /// One straight line (`SGR 4`).
    Single,
    /// Two straight lines (`SGR 4:2`).
    Double,
    /// A wavy line (`SGR 4:3`).
    Curly,
    /// A dotted line (`SGR 4:4`).
    Dotted,
    /// A dashed line (`SGR 4:5`).
    Dashed,
}

impl UnderlineStyle {
    /// The `SGR 4:n` sub-parameter, or `None` for plain `SGR 4`.
    fn sgr_subparam(self) -> Option<u8> {
        match self {
            Self::Single => None,
            Self::Double => Some(2),
            Self::Curly => Some(3),
            Self::Dotted => Some(4),
            Self::Dashed => Some(5),
        }
    }
}

/// Shape of a captured cursor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CursorShape {
    /// A filled cell (`DECSCUSR` 1 and 2). The default when the shape is unknown.
    #[default]
    Block,
    /// An outlined cell, as terminals draw the cursor of an unfocused window.
    HollowBlock,
    /// A line under the cell (`DECSCUSR` 3 and 4).
    Underline,
    /// A vertical line at the cell's left edge (`DECSCUSR` 5 and 6).
    Bar,
}

/// Cursor metadata captured from a rendered frame.
///
/// Build one with [`Self::new`] and the setters; the struct is `#[non_exhaustive]` so later
/// fields are not breaking changes.
///
/// A terminal capture takes the shape and blink from the program's `DECSCUSR` request, falling
/// back to the screen's configured default, and the color from `OSC 12`. A UI capture takes
/// them from the focused widget's caret settings and its theme. What neither source knows stays
/// at the default: a steady [`CursorShape::Block`] with no color of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct CursorState {
    /// Cursor column.
    pub x: u16,
    /// Cursor row.
    pub y: u16,
    /// Whether the cursor should be shown.
    pub visible: bool,
    /// Cursor shape.
    pub shape: CursorShape,
    /// The cursor's own color, or `None` to draw it in the color of the text under it, as
    /// terminals do by default.
    pub color: Option<Color>,
    /// Whether the cursor blinks. A capture is a single moment, so a blinking cursor is still
    /// reported, and drawn, as lit.
    pub blinking: bool,
}

impl CursorState {
    /// A visible, steady block cursor at column `x`, row `y`, with no color of its own.
    pub fn new(x: u16, y: u16) -> Self {
        Self {
            x,
            y,
            visible: true,
            shape: CursorShape::Block,
            color: None,
            blinking: false,
        }
    }

    /// Set whether the cursor is shown.
    pub fn visible(mut self, visible: bool) -> Self {
        self.visible = visible;
        self
    }

    /// Set the cursor shape.
    pub fn shape(mut self, shape: CursorShape) -> Self {
        self.shape = shape;
        self
    }

    /// Set the cursor's own color.
    pub fn color(mut self, color: impl Into<Option<Color>>) -> Self {
        self.color = color.into();
        self
    }

    /// Set whether the cursor blinks.
    pub fn blinking(mut self, blinking: bool) -> Self {
        self.blinking = blinking;
        self
    }
}

/// Complete frame snapshot produced by [`crate::TestBackend::capture_frame`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CapturedFrame {
    /// Viewport used for render/layout.
    pub viewport: Rect,
    /// Captured frame width.
    pub width: u16,
    /// Captured frame height.
    pub height: u16,
    /// Flattened row-major cell buffer (`width * height`).
    pub cells: Vec<CapturedCell>,
    /// Cursor state, when a widget requested cursor placement.
    pub cursor: Option<CursorState>,
    /// Images drawn over the cells, back to front, such as those a program in a terminal pane
    /// displayed. The cells under a visible image hold a half-block approximation of it; only
    /// With `ui-snapshot-png`, `to_png` draws the pixels.
    pub images: Vec<CapturedImage>,
}

/// Options for rendering a [`CapturedFrame`] as PNG bytes.
#[cfg(feature = "ui-snapshot-png")]
#[derive(Clone, Debug)]
pub struct PngOptions {
    /// Base width of each terminal cell before applying [`Self::scale`].
    ///
    /// Defaults to `8`; zero is clamped to `1` while rendering.
    pub cell_width: u16,
    /// Base height of each terminal cell before applying [`Self::scale`].
    ///
    /// Defaults to `16`; zero is clamped to `1` while rendering.
    pub cell_height: u16,
    /// Multiplier applied to cell dimensions while rendering.
    ///
    /// Defaults to `2`; zero is clamped to `1` while rendering.
    pub scale: u16,
    /// Foreground color used when a cell foreground resolves to reset or transparent.
    pub default_fg: Color,
    /// Background color used when a cell background resolves to reset, transparent, or backdrop.
    pub default_bg: Color,
    /// Colors for the 16 ANSI slots: black, red, green, yellow, blue, magenta, cyan, white, then
    /// their bright forms.
    ///
    /// A named color such as [`Color::Red`] and its indexed form `Color::Indexed(1)` both paint
    /// with slot 1. Defaults to the xterm values [`Color::to_rgb`] gives the named colors. A
    /// terminal capture keeps these colors symbolic, so this is where a screenshot takes its
    /// theme.
    pub ansi_palette: [Color; 16],
    /// Whether to draw the cursor when the captured frame contains a visible one.
    ///
    /// The cursor takes its [`CursorState::shape`] and, when set, its [`CursorState::color`];
    /// otherwise it is drawn in the foreground color of the cell under it. A block cursor redraws
    /// that cell's text in the cell's background color, as terminals do.
    ///
    /// Defaults to `true`.
    pub render_cursor: bool,
    /// Text renderer used for non-box/block glyphs.
    ///
    /// Defaults to [`PngTextRenderer::Auto`], which tries a system font and falls back to bitmap.
    pub text_renderer: PngTextRenderer,
    /// Preferred system font family for font-backed rendering.
    pub font_family: Option<Arc<str>>,
    /// Explicit font file path for font-backed rendering.
    pub font_path: Option<PathBuf>,
}

/// Text renderer used when converting a captured frame to PNG bytes.
#[cfg(feature = "ui-snapshot-png")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PngTextRenderer {
    /// Try font-backed rendering and fall back to bitmap rendering when no font is available.
    #[default]
    Auto,
    /// Try font-backed rendering and fall back to bitmap rendering when loading or glyph lookup fails.
    Font,
    /// Always use the built-in bitmap font renderer.
    Bitmap,
}

#[cfg(feature = "ui-snapshot-png")]
impl Default for PngOptions {
    fn default() -> Self {
        Self {
            cell_width: 8,
            cell_height: 16,
            scale: 2,
            default_fg: Color::White,
            default_bg: Color::Black,
            ansi_palette: [
                Color::Black,
                Color::Red,
                Color::Green,
                Color::Yellow,
                Color::Blue,
                Color::Magenta,
                Color::Cyan,
                Color::Gray,
                Color::DarkGray,
                Color::LightRed,
                Color::LightGreen,
                Color::LightYellow,
                Color::LightBlue,
                Color::LightMagenta,
                Color::LightCyan,
                Color::White,
            ],
            render_cursor: true,
            text_renderer: PngTextRenderer::Auto,
            font_family: None,
            font_path: None,
        }
    }
}

impl CapturedCell {
    fn style(&self) -> Style {
        Style {
            fg: Some(self.fg.into()),
            bg: Some(self.bg.into()),
            fg_transform: None,
            bg_transform: None,
            contrast_policy: None,
            bold: Some(self.modifiers.bold),
            dim: Some(self.modifiers.dim),
            italic: Some(self.modifiers.italic),
            underline: Some(self.modifiers.underline.is_some()),
            reverse: Some(self.modifiers.reverse),
            strikethrough: Some(self.modifiers.strikethrough),
            underline_color: Some(self.underline_color.into()),
            dim_amount: None,
            tint: None,
        }
    }

    /// Write ANSI SGR sequences for this cell's style into `out`.
    pub fn write_ansi_style(&self, out: &mut String) {
        let m = &self.modifiers;
        write_cell_style_sgr(
            out,
            crate::style::ansi::CellStyleSgr {
                fg: self.fg,
                bg: self.bg,
                underline_color: self.underline_color,
                bold: m.bold,
                dim: m.dim,
                italic: m.italic,
                underline: m.underline == Some(UnderlineStyle::Single),
                reverse: m.reverse,
                strikethrough: m.strikethrough,
            },
        );
        if let Some(n) = m.underline.and_then(UnderlineStyle::sgr_subparam) {
            let _ = write!(out, "\x1b[4:{n}m");
        }
    }

    // A color ramp changes one or both channels on each cell. Preserve the
    // other channels and decorations until a full style reset is needed.
    fn write_style_change(&self, out: &mut String, previous: Option<&Self>) {
        let Some(old) = previous.filter(|old| {
            old.modifiers.matches(&self.modifiers) && old.underline_color == self.underline_color
        }) else {
            self.write_ansi_style(out);
            return;
        };
        if old.fg != self.fg {
            match self.fg {
                Color::Reset | Color::Backdrop | Color::Transparent => out.push_str("\x1b[39m"),
                fg => write_fg_sgr(out, fg),
            }
        }
        if old.bg != self.bg {
            match self.bg {
                Color::Reset | Color::Backdrop | Color::Transparent => out.push_str("\x1b[49m"),
                bg => write_bg_sgr(out, bg),
            }
        }
    }

    /// Returns true when this cell's visual style matches `other`.
    #[inline]
    pub fn ansi_style_matches(&self, other: &CapturedCell) -> bool {
        self.fg == other.fg
            && self.bg == other.bg
            && self.underline_color == other.underline_color
            && self.modifiers.matches(&other.modifiers)
    }

    #[inline]
    fn matches_cell(&self, other: &Self) -> bool {
        let same_symbol = match (self.symbol.as_bytes(), other.symbol.as_bytes()) {
            ([a], [b]) => a == b,
            (a, b) => a == b,
        };
        same_symbol && self.ansi_style_matches(other)
    }

    /// An empty placeholder on its own or a wide glyph clipped by the right
    /// edge occupies one blank column. A continuation is skipped by the caller.
    /// The last flag permits writing the following glyph without reanchoring.
    #[inline]
    fn ansi_glyph(&self, x: u16, width: u16) -> (&str, u16, bool) {
        let glyph = self.symbol.as_str();
        if glyph.is_empty() {
            return (" ", 1, true);
        }
        let cjk = crate::style::ansi::is_cjk_double_width(glyph);
        if cjk || self.is_wide() {
            return if x + 1 == width {
                (" ", 1, true)
            } else {
                (glyph, 2, cjk)
            };
        }
        (glyph, 1, true)
    }

    #[inline]
    fn is_wide(&self) -> bool {
        self.symbol.len() > 1 && UnicodeWidthStr::width(self.symbol.as_str()) >= 2
    }

    /// Columns this cell covers at column `x` of a `frame_width`-wide row.
    ///
    /// A wide glyph covers the next column too, whatever placeholder that cell holds: an empty
    /// symbol from a terminal capture, or a space from a rendered UI. At the last column there is
    /// nothing left to cover.
    pub(crate) fn span_at(&self, x: u16, frame_width: u16) -> u16 {
        if x + 1 < frame_width && self.is_wide() {
            2
        } else {
            1
        }
    }
}

impl CapturedFrame {
    /// Original image cells needed to preserve PNG rendering, one row-major array per image.
    ///
    /// Omit text hidden by opaque cell-filling image planes. Glyph spans, private-use icon room,
    /// and the final cursor layer use the PNG renderer's own layout rules. Non-block cursors keep
    /// original styles and anonymous whitespace of the same span when the text itself is hidden.
    /// Aspect-fitted images conservatively retain underlays because capture fonts can change
    /// their coverage. Pixel buffers are unchanged; this is not pixel-content redaction.
    #[cfg(feature = "ui-snapshot-png")]
    pub fn visible_image_underlays(&self) -> Vec<Vec<Option<CapturedCell>>> {
        png::visible_image_underlays(self)
    }

    /// Encode this frame as a PNG byte buffer.
    ///
    /// With [`PngTextRenderer::Auto`], text is rendered with a discovered system
    /// font when available and falls back to the built-in bitmap renderer.
    #[cfg(feature = "ui-snapshot-png")]
    pub fn to_png(&self, options: &PngOptions) -> crate::Result<Vec<u8>> {
        png::encode_frame(self, options)
            .map_err(|err| std::io::Error::other(err.to_string()).into())
    }

    /// Returns captured text as newline-joined rows with trailing spaces trimmed.
    pub fn plain_text(&self) -> String {
        self.to_lines().join("\n")
    }

    /// Returns captured rows at full viewport width without trimming trailing spaces.
    pub fn to_fixed_grid(&self) -> String {
        self.to_fixed_grid_lines().join("\n")
    }

    /// Returns captured rows at full viewport width without trimming trailing spaces.
    pub fn to_fixed_grid_lines(&self) -> Vec<String> {
        (0..self.height)
            .map(|y| {
                let mut line = String::new();
                for cell in self.row(y) {
                    line.push_str(&cell.symbol);
                }
                line
            })
            .collect()
    }

    /// Returns the frame rendered as a static ANSI string (full terminal repaint prelude).
    pub fn to_ansi(&self) -> String {
        self.to_ansi_diff(None)
    }

    /// Returns the frame as a static ANSI-styled document.
    ///
    /// Unlike [`Self::to_ansi`], this is text to print or save, not a repaint stream: it holds
    /// SGR sequences only, with no screen clearing, cursor movement, or cursor visibility, and it
    /// does not draw the cursor. Every row keeps the frame's full width, styled blank cells
    /// included, and ends with a style reset and a newline. A wide glyph takes its display width
    /// and the column it covers is skipped, so neither a terminal capture's empty placeholder nor
    /// a rendered UI's space shifts the row.
    pub fn to_ansi_text(&self) -> String {
        let mut out =
            String::with_capacity(usize::from(self.width) * usize::from(self.height) * 4 + 64);
        for y in 0..self.height {
            let row = self.row(y);
            let mut styled: Option<&CapturedCell> = None;
            let mut x = 0;
            while x < self.width {
                let cell = &row[usize::from(x)];
                if !styled.is_some_and(|prev| prev.ansi_style_matches(cell)) {
                    cell.write_style_change(&mut out, styled);
                    styled = Some(cell);
                }
                let (glyph, span, _) = cell.ansi_glyph(x, self.width);
                out.push_str(glyph);
                x += span;
            }
            out.push_str("\x1b[0m\n");
        }
        out
    }

    /// Returns an ANSI string updating `prev` to this frame.
    ///
    /// When `prev` is `None` or dimensions differ, emits a full clear + home cursor prelude
    /// suitable for terminal backends (including xterm.js).
    pub fn to_ansi_diff(&self, prev: Option<&CapturedFrame>) -> String {
        self.ansi_rows(prev, self.changed_rows(prev))
    }

    // Compare each unchanged edge row once. A recording can also use these
    // bounds to update its baseline without copying the entire screen.
    fn changed_rows(&self, prev: Option<&Self>) -> std::ops::Range<u16> {
        let Some(old) = prev.filter(|p| p.width == self.width && p.height == self.height) else {
            return 0..self.height;
        };
        let changed = |&y: &u16| {
            self.row(y)
                .iter()
                .zip(old.row(y))
                .any(|(a, b)| !a.matches_cell(b))
        };
        let mut rows = 0..self.height;
        let Some(start) = rows.find(changed) else {
            return 0..0;
        };
        start..rows.rfind(changed).unwrap_or(start) + 1
    }

    fn ansi_rows(&self, prev: Option<&Self>, rows: std::ops::Range<u16>) -> String {
        let full_repaint = prev
            .map(|p| p.width != self.width || p.height != self.height)
            .unwrap_or(true);
        let mut out = String::with_capacity(if full_repaint {
            (usize::from(self.width) + 32) * usize::from(self.height) + 64
        } else {
            usize::from(self.width) + 64
        });

        if full_repaint {
            out.push_str("\x1b[2J\x1b[3J\x1b[H\x1b[?25l");
        }

        let previous = prev.filter(|_| !full_repaint);
        for y in rows {
            let row = self.row(y);
            let old = previous.map(|frame| frame.row(y));
            let mut last_styled_cell: Option<&CapturedCell> = None;
            let mut contiguous = false;
            let mut x = 0;
            while x < self.width {
                let idx = usize::from(x);
                let cell = &row[idx];
                // Repaint an exposed continuation even when the new blank happens
                // to equal the old placeholder. The former lead owned its style.
                if let Some(old) = old
                    && old[idx].matches_cell(cell)
                    && (x == 0 || !old[idx - 1].is_wide())
                {
                    contiguous = false;
                    x += cell.span_at(x, self.width);
                    continue;
                }
                if !contiguous {
                    let _ = write!(out, "\x1b[{};{}H", y + 1, x + 1);
                }
                if !last_styled_cell.is_some_and(|old| old.ansi_style_matches(cell)) {
                    cell.write_style_change(&mut out, last_styled_cell);
                    last_styled_cell = Some(cell);
                }
                if cell.symbol.len() == 1 {
                    out.push_str(&cell.symbol);
                    contiguous = true;
                    x += 1;
                } else {
                    let (glyph, span, can_chain) = cell.ansi_glyph(x, self.width);
                    out.push_str(glyph);
                    contiguous = can_chain;
                    x += span;
                }
            }
        }
        if let Some(c) = self.cursor.as_ref().filter(|c| c.visible) {
            let _ = write!(out, "\x1b[{};{}H\x1b[?25h", c.y + 1, c.x + 1);
        } else {
            out.push_str("\x1b[?25l");
        }
        out
    }

    /// Returns captured rows with trailing spaces trimmed per row.
    pub fn to_lines(&self) -> Vec<String> {
        (0..self.height)
            .map(|y| {
                let mut line = String::new();
                for cell in self.row(y) {
                    line.push_str(&cell.symbol);
                }
                line.trim_end_matches(' ').to_owned()
            })
            .collect()
    }

    /// Returns all cells for row `y`.
    ///
    /// Panics if `y >= self.height`.
    pub fn row(&self, y: u16) -> &[CapturedCell] {
        assert!(y < self.height, "row y out of bounds");
        let start = usize::from(y) * usize::from(self.width);
        let end = start + usize::from(self.width);
        &self.cells[start..end]
    }

    /// Returns a single cell at `(x, y)`.
    ///
    /// Panics if `x >= self.width` or `y >= self.height`.
    pub fn cell(&self, x: u16, y: u16) -> &CapturedCell {
        assert!(x < self.width, "cell x out of bounds");
        &self.row(y)[usize::from(x)]
    }

    /// Returns row `y` as runs of adjacent cells with identical style, left to right.
    ///
    /// The runs tile the row: each starts where the previous one ended, and together they cover
    /// all [`Self::width`] columns. A wide glyph belongs to the run of its own cell and counts
    /// two columns there; the column it covers contributes nothing, whatever placeholder or style
    /// that cell holds. As in [`Self::to_ansi_text`], a cell that would change the row's width -
    /// an empty symbol nothing covers, or a wide glyph in the last column - becomes a space, so a
    /// run's text normally has a display width equal to [`CellRun::width`].
    ///
    /// Unlike [`Self::styled_lines`], runs keep the underline shape and underline color, and
    /// compare cells the way [`CapturedCell::ansi_style_matches`] does.
    ///
    /// Panics if `y >= self.height`.
    pub fn row_runs(&self, y: u16) -> Vec<CellRun> {
        let row = self.row(y);
        let mut runs: Vec<CellRun> = Vec::new();
        let mut x = 0;
        while x < self.width {
            let cell = &row[usize::from(x)];
            let span = cell.span_at(x, self.width);
            let text = if cell.symbol.is_empty()
                || (span == 1 && UnicodeWidthStr::width(cell.symbol.as_str()) > 1)
            {
                " "
            } else {
                cell.symbol.as_str()
            };
            match runs.last_mut() {
                Some(run) if run.style_matches(cell) => {
                    run.text.push_str(text);
                    run.width += span;
                }
                _ => runs.push(CellRun {
                    x,
                    width: span,
                    text: text.to_owned(),
                    fg: cell.fg,
                    bg: cell.bg,
                    underline_color: cell.underline_color,
                    modifiers: cell.modifiers,
                }),
            }
            x += span;
        }
        runs
    }

    /// Returns every row as [`Self::row_runs`] gives it, top to bottom.
    pub fn runs(&self) -> Vec<Vec<CellRun>> {
        (0..self.height).map(|y| self.row_runs(y)).collect()
    }

    /// Returns each row grouped into contiguous `(text, style)` runs.
    pub fn styled_lines(&self) -> Vec<Vec<(String, Style)>> {
        (0..self.height)
            .map(|y| {
                let mut runs: Vec<(String, Style)> = Vec::new();

                for cell in self.row(y) {
                    let style = cell.style();
                    if let Some((text, run_style)) = runs.last_mut()
                        && *run_style == style
                    {
                        text.push_str(&cell.symbol);
                    } else {
                        runs.push((cell.symbol.clone(), style));
                    }
                }

                runs
            })
            .collect()
    }
}
