//! Spinner widget.

mod layout;
mod node;
mod reconcile;

pub use layout::measure_spinner;
pub use node::SpinnerNode;
pub use reconcile::reconcile_spinner;

use std::sync::Arc;

use crate::core::element::{Element, ElementKind};
use crate::style::{Length, Style};

/// Animation style for a [`Spinner`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SpinnerStyle {
    /// Dot spinner: `⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏`
    #[default]
    Dots,
    /// Line spinner: `|/-\`
    Line,
    /// Circle spinner: `◐◓◑◒`
    Circle,
    /// Arc spinner: `◜◠◝◞◡◟`
    Arc,
    /// Braille spinner: `⣾⣽⣻⢿⡿⣟⣯⣷`
    Braille,
    /// Moon spinner: `🌑🌒🌓🌔🌕🌖🌗🌘`
    Moon,
    /// Box spinner: `▖▘▝▗`
    Box,
    /// Vertical bar spinner: ` ▂▃▄▅▆▇█▇▆▅▄▃▂ `
    Bar,
    /// Arrow spinner: `←↖↑↗→↘↓↙`
    Arrow,
    /// Fading pulse spinner: `█▓▒░▒▓█`
    Fade,
    /// Moving trail spinner: `█▓▒░   `
    Trail,
    /// Earth spinner: `🌍🌎🌏`
    Earth,
    /// Claude-style mirrored star spinner: `·✢✳✶✻*✻✶✳✢`
    Claude,
    /// OpenCode spinner: `⬝⬝⬝■■■⬝⬝`
    OpenCode,
    /// Three dot moving: `∙∙∙` -> `●∙∙`
    ThreeDot,
    /// Three dot with trail: `∙∙∙` -> `●∙∙` -> `•●∙`
    ThreeDotFade,
    /// Square gradient: `▱▱▱` -> `▰▱▱`
    SquareFade,
    /// Lightsaber: `⁌==⁍════════════` with ignition and retraction
    Lightsaber,
}

/// Animation speed for a [`Spinner`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SpinnerSpeed {
    /// Slow speed (approx 200ms per frame).
    Slow,
    /// Normal speed (approx 100ms per frame).
    #[default]
    Normal,
    /// Fast speed (approx 50ms per frame).
    Fast,
    /// Custom speed, in milliseconds per frame.
    Custom {
        /// Milliseconds to hold each spinner frame.
        frame_ms: u16,
    },
}

impl SpinnerStyle {
    /// Get the animation frames for this style.
    pub fn frames(self) -> &'static [&'static str] {
        match self {
            Self::Dots => &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"],
            Self::Line => &["|", "/", "-", "\\"],
            Self::Circle => &["◐", "◓", "◑", "◒"],
            Self::Arc => &["◜", "◠", "◝", "◞", "◡", "◟"],
            Self::Braille => &["⣾", "⣽", "⣻", "⢿", "⡿", "⣟", "⣯", "⣷"],
            Self::Moon => &["🌑", "🌒", "🌓", "🌔", "🌕", "🌖", "🌗", "🌘"],
            Self::Box => &["▖", "▘", "▝", "▗"],
            Self::Bar => &[
                " ", "▂", "▃", "▄", "▅", "▆", "▇", "█", "▇", "▆", "▅", "▄", "▃", "▂",
            ],
            Self::Arrow => &["←", "↖", "↑", "↗", "→", "↘", "↓", "↙"],
            Self::Fade => &["█", "▓", "▒", "░", "▒", "▓"],
            Self::Trail => &[
                "█    ",
                "▓█   ",
                "▒▓█  ",
                "░▒▓█ ",
                " ░▒▓█",
                "  ░▒▓",
                "   ░▒",
                "    ░",
            ],
            Self::Earth => &["🌍", "🌎", "🌏"],
            Self::Claude => &["·", "✢", "✳", "✶", "✻", "*", "✻", "✶", "✳", "✢"],
            // The frames for OpenCode are handled by a custom renderer with 30-frame cycle,
            // this array is a fallback for frame count queries.
            Self::OpenCode => &[
                "⬝", "⬝", "⬝", "⬝", "⬝", "⬝", "⬝", "⬝", "⬝", "⬝", "⬝", "⬝", "⬝", "⬝", "⬝", "⬝",
                "⬝", "⬝", "⬝", "⬝", "⬝", "⬝", "⬝", "⬝", "⬝", "⬝", "⬝", "⬝", "⬝", "⬝",
            ],
            Self::ThreeDot => &["∙∙∙", "●∙∙", "∙●∙", "∙∙●"],
            Self::ThreeDotFade => &["∙∙∙", "●∙∙", "•●∙", "∙•●", "∙∙•"],
            Self::SquareFade => &["▱▱▱", "▰▱▱", "▰▰▱", "▰▰▰", "▰▰▱", "▰▱▱", "▱▱▱"],
            Self::Lightsaber => &[
                "═", "═", "═", "═", "═", "═", "═", "═", "═", "═", "═", "═", "═", "═", "═", "═",
                "═", "═", "═", "═", "═", "═", "═", "═", "═", "═", "═", "═", "═", "═", "═", "═",
                "═", "═", "═", "═", "═", "═", "═", "═", "═", "═", "═", "═", "═", "═", "═", "═",
                "═", "═", "═", "═", "═", "═", "═", "═", "═", "═", "═", "═", "═", "═", "═", "═",
                "═", "═", "═", "═", "═", "═", "═", "═", "═", "═", "═", "═", "═", "═",
            ],
        }
    }

    /// Get the width of each frame (in cells).
    pub fn width(self) -> u16 {
        match self {
            Self::Moon | Self::Earth => 2,
            Self::Trail => 5,
            Self::OpenCode => 8,
            Self::Lightsaber => 16,
            Self::ThreeDot | Self::ThreeDotFade | Self::SquareFade => 3,
            _ => 1,
        }
    }
}

/// A shared frame sequence returned by [`Spinner::frames`].
/// Its width is computed once, even when many rows share the same spinner.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SpinnerFrames {
    pub(crate) preset: SpinnerStyle,
    custom: Option<Arc<CustomFrames>>,
}

#[derive(Debug, PartialEq, Eq, Hash)]
struct CustomFrames {
    frames: Vec<Arc<str>>,
    width: u16,
    animated: bool,
}

impl From<SpinnerStyle> for SpinnerFrames {
    fn from(preset: SpinnerStyle) -> Self {
        Self {
            preset,
            custom: None,
        }
    }
}

impl SpinnerFrames {
    /// Build a sequence of single-line frames. An empty sequence uses the default dots.
    pub fn new(frames: impl IntoIterator<Item = impl AsRef<str>>) -> Self {
        use unicode_width::UnicodeWidthStr;
        let frames: Vec<Arc<str>> = frames
            .into_iter()
            .map(|s| {
                let frame = s.as_ref();
                if frame.chars().any(char::is_control) {
                    Arc::from(frame.replace(char::is_control, " "))
                } else {
                    Arc::from(frame)
                }
            })
            .collect();
        let Some(first) = frames.first() else {
            return SpinnerStyle::Dots.into();
        };
        let width = frames
            .iter()
            .map(|s| s.width())
            .max()
            .unwrap_or(0)
            .min(u16::MAX as usize) as u16;
        let animated = frames.iter().any(|frame| frame != first);
        Self {
            preset: SpinnerStyle::Dots,
            custom: Some(Arc::new(CustomFrames {
                frames,
                width,
                animated,
            })),
        }
    }

    /// Maximum frame width in terminal cells.
    pub fn width(&self) -> u16 {
        self.custom
            .as_ref()
            .map_or_else(|| self.preset.width(), |c| c.width)
    }

    // Tabs render the preset's plain fallback glyph, even for procedural styles.
    pub(crate) fn inline_padding(&self, frame: &str) -> usize {
        self.custom.as_ref().map_or(0, |c| {
            usize::from(c.width).saturating_sub(unicode_width::UnicodeWidthStr::width(frame))
        })
    }

    pub(crate) fn animated(&self) -> bool {
        self.custom.as_ref().is_none_or(|c| c.animated)
    }

    pub(crate) fn count(&self) -> usize {
        self.custom
            .as_ref()
            .map_or_else(|| self.preset.frames().len(), |c| c.frames.len())
    }

    /// Get a frame, wrapping the index at the end of the sequence.
    pub fn at(&self, index: usize) -> &str {
        let index = index % self.count();
        match &self.custom {
            Some(c) => &c.frames[index],
            None => self.preset.frames()[index],
        }
    }
}

/// An animated spinner widget. The default type uses a built-in [`SpinnerStyle`].
/// [`Spinner::frames`] selects an owned sequence without changing the preset enum.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Spinner<S = SpinnerStyle> {
    /// Animation style.
    pub spinner_style: S,
    /// Animation speed.
    pub speed: SpinnerSpeed,
    /// Current animation frame (0-indexed).
    pub frame: Option<usize>,
    /// Optional label displayed next to the spinner.
    pub label: Option<Arc<str>>,
    /// Gap between spinner and label.
    pub gap: u16,
    /// Style for the spinner.
    pub style: Style,
    /// Style for the label.
    pub label_style: Style,
    /// Requested width.
    /// Default: `Length::Auto`.
    pub width: Length,
    /// Requested height.
    /// Default: `Length::Auto`.
    pub height: Length,
}

impl Default for Spinner {
    fn default() -> Self {
        Self {
            spinner_style: SpinnerStyle::Dots,
            speed: SpinnerSpeed::Normal,
            frame: None,
            label: None,
            gap: 1,
            style: Style::default(),
            label_style: Style::default(),
            width: Length::Auto,
            height: Length::Auto,
        }
    }
}

impl Spinner {
    /// Create a new spinner.
    pub fn new() -> Self {
        Self::default()
    }
}

// Keep Spinner::current_frame callable as a function returning &'static str for
// presets. Only frames from an owned sequence need to borrow the spinner.
#[doc(hidden)]
pub trait FrameSource: 'static {
    type Frame<'a>;
    fn frame_at(&self, index: usize) -> Self::Frame<'_>;
}

impl FrameSource for SpinnerStyle {
    type Frame<'a> = &'static str;

    fn frame_at(&self, index: usize) -> &'static str {
        let frames = self.frames();
        frames[index % frames.len()]
    }
}

impl FrameSource for SpinnerFrames {
    type Frame<'a> = &'a str;

    fn frame_at(&self, index: usize) -> &str {
        self.at(index)
    }
}

impl<S: FrameSource> Spinner<S> {
    /// Get the current frame as a string slice. Presets return a static slice.
    pub fn current_frame(&self) -> S::Frame<'_> {
        self.spinner_style.frame_at(self.frame.unwrap_or(0))
    }
}

impl<S: Into<SpinnerFrames>> Spinner<S> {
    fn map_style<T>(self, map: impl FnOnce(S) -> T) -> Spinner<T> {
        Spinner {
            spinner_style: map(self.spinner_style),
            speed: self.speed,
            frame: self.frame,
            label: self.label,
            gap: self.gap,
            style: self.style,
            label_style: self.label_style,
            width: self.width,
            height: self.height,
        }
    }

    /// Select a built-in style, replacing any custom frames.
    pub fn spinner_style(self, style: SpinnerStyle) -> Spinner {
        self.map_style(|_| style)
    }

    /// Set single-line frames. Shorter frames reserve the widest frame's cells before the label.
    /// Empty sequences use dots. Control characters become spaces.
    ///
    /// ```
    /// use tui_lipan::Spinner;
    /// let mut spinner = Spinner::new().frames([".", "界", "..."]).label("Loading");
    /// spinner.tick();
    /// assert_eq!(spinner.current_frame(), "界");
    /// ```
    pub fn frames(
        self,
        frames: impl IntoIterator<Item = impl AsRef<str>>,
    ) -> Spinner<SpinnerFrames> {
        self.map_style(|_| SpinnerFrames::new(frames))
    }

    /// Advance to the next frame and switch to manual playback.
    pub fn tick(&mut self)
    where
        S: Clone,
    {
        let count = self.spinner_style.clone().into().count();
        self.frame = Some((self.frame.unwrap_or(0) % count + 1) % count);
    }

    /// Set the animation speed.
    pub fn speed(mut self, speed: SpinnerSpeed) -> Self {
        self.speed = speed;
        self
    }

    /// Set the current animation frame.
    pub fn frame(mut self, frame: usize) -> Self {
        self.frame = Some(frame);
        self
    }

    /// Set the label.
    pub fn label(mut self, label: impl Into<Arc<str>>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// Set the gap between spinner and label.
    pub fn gap(mut self, gap: u16) -> Self {
        self.gap = gap;
        self
    }

    /// Set spinner style.
    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    /// Set label style.
    pub fn label_style(mut self, style: Style) -> Self {
        self.label_style = style;
        self
    }

    /// Set requested width.
    pub fn width(mut self, width: Length) -> Self {
        self.width = width;
        self
    }

    /// Set requested height.
    pub fn height(mut self, height: Length) -> Self {
        self.height = height;
        self
    }
}

impl<S: Into<SpinnerFrames>> From<Spinner<S>> for Element {
    fn from(value: Spinner<S>) -> Self {
        Element::new(ElementKind::Spinner(value.map_style(Into::into)))
    }
}

impl crate::layout::hash::LayoutHash for Spinner<SpinnerFrames> {
    fn layout_hash(
        &self,
        hasher: &mut impl std::hash::Hasher,
        _recurse: &dyn Fn(&Element) -> Option<u64>,
    ) -> Option<()> {
        use std::hash::Hash;
        self.width.hash(hasher);
        self.height.hash(hasher);
        self.spinner_style.width().hash(hasher);
        self.gap.hash(hasher);
        self.label.hash(hasher);
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Spinner, SpinnerStyle};

    #[test]
    fn custom_spinner_wraps_manual_frames_and_keeps_each_on_one_line() {
        let mut spinner = Spinner::new().frames(["界界", "a\nb"]).frame(usize::MAX);
        assert_eq!(spinner.current_frame(), "a b");
        assert_eq!(spinner.spinner_style.width(), 4);
        spinner.tick();
        assert_eq!(spinner.current_frame(), "界界");
        let empty = Spinner::new().frames(std::iter::empty::<String>());
        assert_eq!(empty.current_frame(), Spinner::new().current_frame());
    }

    #[test]
    fn claude_spinner_uses_requested_mirrored_sequence() {
        assert_eq!(
            SpinnerStyle::Claude.frames(),
            &["·", "✢", "✳", "✶", "✻", "*", "✻", "✶", "✳", "✢"],
        );
    }

    #[test]
    fn claude_spinner_tick_wraps_after_one_cycle() {
        let mut spinner = Spinner::new().spinner_style(SpinnerStyle::Claude);
        for _ in 0..SpinnerStyle::Claude.frames().len() {
            spinner.tick();
        }
        let frame: &'static str = Spinner::current_frame(&spinner);
        assert_eq!(frame, "·");
    }
}
