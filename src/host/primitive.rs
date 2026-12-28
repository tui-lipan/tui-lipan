//! Pixel geometry shared by the app and its host. The owning surface supplies
//! origin, opacity and outer clip. Hosts keep the cell grid as a complete fallback.
use crate::style::Color;

/// Floating-point rectangle in physical pixels local to a presentation surface.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[cfg_attr(feature = "native-pane", derive(serde::Serialize, serde::Deserialize))]
pub struct NativeRect {
    /// Left edge.
    pub x: f32,
    /// Top edge.
    pub y: f32,
    /// Horizontal extent.
    pub width: f32,
    /// Vertical extent.
    pub height: f32,
}

impl NativeRect {
    /// A box starting at `(x, y)`, with the given extents.
    pub fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
    /// Inset both sides of each axis, clamping an exhausted extent to zero.
    pub fn inset(self, x: f32, y: f32) -> Self {
        Self::new(
            self.x + x,
            self.y + y,
            (self.width - 2.0 * x).max(0.0),
            (self.height - 2.0 * y).max(0.0),
        )
    }
    /// The common area, with zero extent along disjoint axes.
    pub fn intersection(self, b: Self) -> Self {
        let x = self.x.max(b.x);
        let y = self.y.max(b.y);
        Self::new(
            x,
            y,
            ((self.x + self.width).min(b.x + b.width) - x).max(0.0),
            ((self.y + self.height).min(b.y + b.height) - y).max(0.0),
        )
    }

    #[cfg(feature = "native-pane")]
    fn valid(self) -> bool {
        const MAX: f32 = 1048576.0;
        self.x.abs() <= MAX
            && self.y.abs() <= MAX
            && (0.0..=MAX).contains(&self.width)
            && (0.0..=MAX).contains(&self.height)
    }
}

/// Generic family to resolve against the host's available fonts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "native-pane", derive(serde::Serialize, serde::Deserialize))]
pub enum NativeFont {
    /// Proportionally spaced UI and prose.
    Sans,
    /// Aligned text and source code.
    Mono,
}

/// Horizontal alignment of a single shaped line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "native-pane", derive(serde::Serialize, serde::Deserialize))]
pub enum NativeAlign {
    /// Align to the leading edge of the rectangle.
    Left,
    /// Center the line.
    Center,
    /// Align to the trailing edge.
    Right,
}

/// A change of appearance within a shaped line. Runs share a single baseline.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "native-pane", derive(serde::Serialize, serde::Deserialize))]
pub struct NativeSpan {
    /// UTF-8 byte offset at which this appearance begins.
    pub start: u32,
    /// Text color.
    pub color: Color,
    /// Optional highlight following the shaped glyphs, starting at this byte.
    pub background: Option<Color>,
    /// Use a bold face.
    pub bold: bool,
    /// Use an italic face.
    pub italic: bool,
    /// Family for this run.
    pub font: NativeFont,
}

/// A drawing operation inside one surface, in back-to-front order.
///
/// `replace` names the corresponding fallback glyphs to suppress when drawing
/// this primitive. It also locates the original input targets of shaped text.
/// Keep cell backgrounds except where explicitly cleared by a mask.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "native-pane", derive(serde::Serialize, serde::Deserialize))]
pub enum NativePrimitive {
    /// A filled or outlined rounded rectangle.
    Box {
        /// Outer bounds.
        rect: NativeRect,
        /// Visible subset of the surface.
        clip: NativeRect,
        /// Interior color.
        fill: Color,
        /// Optional outline and its thickness in pixels.
        stroke: Option<(Color, f32)>,
        /// Corner radius in pixels.
        radius: f32,
        /// Corresponding glyph bounds.
        replace: Option<NativeRect>,
    },
    /// A line of shaped text vertically centered in its allocated rectangle.
    Text {
        /// Space reserved by the containing widget.
        rect: NativeRect,
        /// Visible subset of the surface.
        clip: NativeRect,
        /// Single line without terminal control characters.
        text: String,
        /// Background beneath shaped highlights, covering the old cell highlights.
        backdrop: Option<Color>,
        /// Default ink.
        color: Color,
        /// Default family.
        font: NativeFont,
        /// Font size in physical pixels.
        size: f32,
        /// Use a bold face.
        bold: bool,
        /// Use an italic face.
        italic: bool,
        /// Position within the line box.
        align: NativeAlign,
        /// Additional runs in ascending byte offset order.
        spans: Vec<NativeSpan>,
        /// Corresponding glyph bounds.
        replace: Option<NativeRect>,
    },
    /// Use this silhouette for the outer surface background, shadow and rounded
    /// clip. Labels and accents can extend beyond it within the surface clip.
    Contour {
        /// Bounds of the visible panel, using the surface's corner radius.
        rect: NativeRect,
        /// Original allocation of the surface.
        clip: NativeRect,
    },
    /// Clear cell backgrounds before drawing a replacement.
    Mask {
        /// Affected cell bounds.
        rect: NativeRect,
        /// Visible subset of the surface.
        clip: NativeRect,
        /// Also suppress the original glyphs.
        glyphs: bool,
    },
    /// Lift an embedded border label out of the rounded clip. Reuse its
    /// original glyphs, styles and positions, including any clickable spans.
    Label {
        /// Source cells.
        rect: NativeRect,
        /// Room for an outline around the glyphs inside the border gap.
        clip: NativeRect,
        /// Horizontal shift in pixels after selecting the source cells. Zero
        /// for interactive labels so hit targets stay aligned.
        offset_x: f32,
        /// Panel color for contrast protection.
        background: Color,
        /// The exposed side is below the label when true, above otherwise.
        footer: bool,
        /// The label crosses an overlay's outer contour.
        overlay: bool,
    },
    /// A rounded accent that can straddle the surface contour.
    Accent {
        /// Outer bounds.
        rect: NativeRect,
        /// Visible subset of the surface.
        clip: NativeRect,
        /// Accent color.
        fill: Color,
        /// Corner radius in pixels.
        radius: f32,
    },
}

#[cfg(feature = "native-pane")]
impl NativePrimitive {
    /// Whether this operation can be safely shaped and drawn by another process.
    pub(super) fn valid(&self) -> bool {
        let (r, c, repl) = match self {
            Self::Contour { rect, clip } | Self::Mask { rect, clip, .. } => {
                return rect.valid() && clip.valid();
            }
            Self::Label {
                rect,
                clip,
                offset_x,
                ..
            } => return rect.valid() && clip.valid() && offset_x.abs() <= 1048576.0,
            Self::Accent {
                rect, clip, radius, ..
            } => return rect.valid() && clip.valid() && (0.0..=4096.0).contains(radius),
            Self::Box {
                rect,
                clip,
                replace,
                radius,
                stroke,
                ..
            } => {
                if !(0.0..=4096.0).contains(radius)
                    || stroke.is_some_and(|(_, w)| !(0.0..=512.0).contains(&w))
                {
                    return false;
                }
                (rect, clip, replace)
            }
            Self::Text {
                rect,
                clip,
                replace,
                size,
                text,
                spans,
                ..
            } => {
                if !(1.0..=512.0).contains(size)
                    || text.len() > 16384
                    || text.is_empty()
                    || text.chars().any(char::is_control)
                    || spans.len() > 256
                    || spans.iter().any(|s| {
                        s.start as usize >= text.len() || !text.is_char_boundary(s.start as usize)
                    })
                    || spans.windows(2).any(|s| s[0].start >= s[1].start)
                {
                    return false;
                }
                (rect, clip, replace)
            }
        };
        r.valid() && c.valid() && repl.is_none_or(NativeRect::valid)
    }

    #[cfg(feature = "terminal")]
    pub(super) fn scale(&mut self, x: f32, y: f32) {
        let scale = |r: &mut NativeRect| {
            r.x *= x;
            r.width *= x;
            r.y *= y;
            r.height *= y;
        };
        let (rect, clip, replace) = match self {
            Self::Contour { rect, clip } | Self::Mask { rect, clip, .. } => {
                scale(rect);
                scale(clip);
                return;
            }
            Self::Label {
                rect,
                clip,
                offset_x,
                ..
            } => {
                scale(rect);
                scale(clip);
                *offset_x *= x;
                return;
            }
            Self::Accent {
                rect, clip, radius, ..
            } => {
                scale(rect);
                scale(clip);
                *radius *= x.min(y);
                return;
            }
            Self::Box {
                rect,
                clip,
                replace,
                radius,
                stroke,
                ..
            } => {
                *radius *= x.min(y);
                if let Some((_, w)) = stroke {
                    *w *= x.min(y);
                    // Neighboring stroke clips must meet on one pixel boundary
                    // during pane zoom. Preserve subpixel coverage at the outer
                    // contour, where the renderer antialiases the stroke.
                    if replace.is_none() && (x != 1. || y != 1.) {
                        let span = |start: f32, len: f32, origin: f32, size: f32, factor: f32| {
                            let snap = |p: f32| {
                                let scaled = p * factor;
                                if p > origin && p < origin + size {
                                    scaled.round()
                                } else {
                                    scaled
                                }
                            };
                            let from = snap(start);
                            (from, (snap(start + len) - from).max(0.))
                        };
                        (clip.x, clip.width) = span(clip.x, clip.width, rect.x, rect.width, x);
                        (clip.y, clip.height) = span(clip.y, clip.height, rect.y, rect.height, y);
                        scale(rect);
                        return;
                    }
                }
                (rect, clip, replace)
            }
            Self::Text {
                rect,
                clip,
                replace,
                size,
                ..
            } => {
                *size = (*size * y).clamp(1.0, 512.0);
                (rect, clip, replace)
            }
        };
        scale(rect);
        scale(clip);
        if let Some(r) = replace {
            scale(r);
        }
    }

    #[cfg(feature = "terminal")]
    pub(super) fn resolve_background(&mut self, background: Color) {
        let resolve = |color: &mut Color| {
            if *color == Color::Reset {
                *color = background;
            }
        };
        match self {
            Self::Contour { .. } | Self::Mask { .. } => {}
            Self::Label { background, .. } => resolve(background),
            Self::Accent { fill, .. } => resolve(fill),
            Self::Box { fill, stroke, .. } => {
                resolve(fill);
                if let Some((color, _)) = stroke {
                    resolve(color);
                }
            }
            // Spans inherit the line backdrop. Foreground resets still
            // refer to the palette's default ink.
            Self::Text {
                backdrop: Some(color),
                ..
            } => resolve(color),
            Self::Text { backdrop: None, .. } => {}
        }
    }

    #[cfg(feature = "terminal")]
    pub(super) fn transform(&mut self, transform: crate::style::ColorTransform, all: bool) {
        let apply = |c: &mut Color| {
            if !matches!(*c, Color::Transparent | Color::Reset | Color::Backdrop) {
                *c = transform.apply(*c);
            }
        };
        match self {
            Self::Contour { .. } | Self::Mask { .. } => {}
            Self::Label { background, .. } => apply(background),
            Self::Accent { fill, .. } => {
                if all {
                    apply(fill);
                }
            }
            Self::Box { fill, stroke, .. } => {
                apply(fill);
                if all && let Some((c, _)) = stroke {
                    apply(c);
                }
            }
            Self::Text {
                color,
                spans,
                backdrop,
                ..
            } => {
                if let Some(bg) = backdrop {
                    apply(bg);
                }
                if all {
                    apply(color);
                }
                for span in spans {
                    if all {
                        apply(&mut span.color);
                    }
                    if let Some(bg) = &mut span.background {
                        apply(bg);
                    }
                }
            }
        }
    }
}
