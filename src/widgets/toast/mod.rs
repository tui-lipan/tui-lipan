//! Toast widget.

use crate::animation::{TransitionConfig, VisibilityAnimation};
use crate::callback::Callback;
use std::sync::Arc;

use unicode_width::UnicodeWidthStr;

use crate::core::element::Element;
use crate::style::{
    Align, BorderStyle, Length, OverlayChrome, Padding, Paint, Rect, RichText, Span, Style,
};
use crate::widgets::frame::EdgeDecoration;
use crate::widgets::text::Overflow;
use crate::widgets::{BorderLabels, Frame, FrameLabel, Text};

pub(crate) const COPY_GLYPH: &str = "⧉";

pub(crate) fn copy_zone_with_right_padding(rect: Rect, right_padding: u16) -> Rect {
    let glyph_width = UnicodeWidthStr::width(COPY_GLYPH).max(1) as u16;
    if rect.w <= glyph_width + 1 + right_padding || rect.h == 0 {
        return Rect {
            x: rect.x,
            y: rect.y,
            w: 0,
            h: 0,
        };
    }

    Rect {
        x: rect.x + rect.w.saturating_sub(glyph_width + 1 + right_padding) as i16,
        y: rect.y,
        w: glyph_width,
        h: 1,
    }
}

/// A transient notification message.
#[derive(Clone)]
pub struct Toast {
    pub(crate) animation: VisibilityAnimation,
    pub(crate) chrome: Option<OverlayChrome>,
    pub(crate) restack: Option<TransitionConfig>,
    /// Message content. For a toast built with [`Self::rich`], the plain text of its spans.
    pub message: Arc<str>,
    /// Styled message spans, shown instead of [`Self::message`] when set.
    pub(crate) rich_message: Option<RichText>,
    /// Duration in seconds.
    pub duration: f64,
    /// Dismiss when clicked on.
    pub dismiss_on_click: bool,
    /// Action to run when the toast is clicked with the left mouse button.
    pub on_click: Option<Callback<()>>,
    /// Allow copying the message, or the text supplied by [`Self::copy_text`].
    pub copyable: bool,
    /// Text copied instead of the displayed message, when copying is enabled.
    pub(crate) copy_text: Option<Arc<str>>,
    /// Optional visual affordance for copyable toasts.
    pub copy_affordance: ToastCopyAffordance,
    pub(crate) title: Option<Arc<str>>,
    pub(crate) title_prefix: Option<RichText>,
    pub(crate) title_suffix: Option<RichText>,
    pub(crate) title_alignment: Align,
    pub(crate) title_style: Style,
    pub(crate) message_style: Style,
    pub(crate) frame_style: Style,
    pub(crate) border: bool,
    pub(crate) border_style: BorderStyle,
    pub(crate) header_padding: Padding,
    pub(crate) padding: Padding,
    pub(crate) decorations: Vec<EdgeDecoration>,
    pub(crate) width: Length,
    pub(crate) height: Length,
    pub(crate) min_width: Option<Length>,
    pub(crate) max_width: Option<Length>,
    pub(crate) wrap: bool,
}

/// Visual affordance used for copyable toasts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ToastCopyAffordance {
    /// Do not render an explicit copy control. The toast can still be copied by right-clicking it.
    None,
    /// Render the copy glyph in the top border when the toast has a border.
    BorderGlyph,
}

impl Toast {
    /// Configure entry, dismissal, and hover reversal timing and custom frame effects.
    pub fn animation(mut self, animation: VisibilityAnimation) -> Self {
        self.animation = animation;
        self
    }

    /// Opt in to host-drawn rounded corners and/or a soft drop shadow for this toast.
    ///
    /// Defaults to `None` (inherit `Theme::overlay_chrome.toast`, which itself defaults to
    /// `None`). Pass `Some(OverlayChrome::NONE)` to force square corners and no shadow even when
    /// the theme opts in. Ignored by terminal frontends.
    pub fn chrome(mut self, chrome: impl Into<Option<OverlayChrome>>) -> Self {
        self.chrome = chrome.into();
        self
    }

    /// Glide to a new place in the stack instead of jumping there.
    ///
    /// Toasts stack in arrival order, so one arriving or leaving moves the others. With this set,
    /// the toast travels from where it was painted to its new place over `transition`. A zero
    /// duration, like the default, moves it at once. Painting only: hit-testing uses the new place.
    pub fn restack(mut self, transition: TransitionConfig) -> Self {
        self.restack = (!transition.duration.is_zero()).then_some(transition);
        self
    }

    /// Create a new toast with the given message.
    pub fn new(message: impl Into<Arc<str>>) -> Self {
        Self {
            message: message.into(),
            rich_message: None,
            duration: 3.0,
            animation: VisibilityAnimation::new(),
            chrome: None,
            restack: None,
            dismiss_on_click: true,
            on_click: None,
            copyable: false,
            copy_text: None,
            copy_affordance: ToastCopyAffordance::BorderGlyph,
            title: None,
            title_prefix: None,
            title_suffix: None,
            title_alignment: Align::Start,
            title_style: Style::default(),
            message_style: Style::default(),
            frame_style: Style::default(),
            border: true,
            border_style: BorderStyle::Rounded,
            header_padding: Padding::default(),
            padding: Padding::default(),
            decorations: Vec::new(),
            width: Length::Auto,
            height: Length::Auto,
            min_width: None,
            max_width: None,
            wrap: true,
        }
    }

    /// Create a toast whose message mixes styles, such as a bold name or a dimmed hint line.
    ///
    /// Each span's style is laid over [`Self::message_style`], so a span sets only what differs
    /// from the rest of the message. The plain text of the spans becomes [`Self::message`]: it is
    /// what a copy takes when no [`Self::copy_text`] is set, and the toast's accessible name.
    pub fn rich(message: impl Into<RichText>) -> Self {
        let message = message.into();
        let mut toast = Self::new(message.plain_content().into_owned());
        toast.rich_message = Some(message);
        toast
    }

    /// Set duration in seconds.
    pub fn duration(mut self, secs: f64) -> Self {
        self.duration = secs;
        self
    }

    /// Set title.
    pub fn title(mut self, title: Option<impl Into<Arc<str>>>) -> Self {
        self.title = title.map(Into::into);
        self
    }

    /// Set an optional prefix rendered before the title.
    pub fn title_prefix(mut self, prefix: impl Into<RichText>) -> Self {
        self.title_prefix = Some(prefix.into());
        self
    }

    /// Set an optional suffix rendered after the title.
    pub fn title_suffix(mut self, suffix: impl Into<RichText>) -> Self {
        self.title_suffix = Some(suffix.into());
        self
    }

    /// Set the title alignment in the top border.
    pub fn title_alignment(mut self, align: Align) -> Self {
        self.title_alignment = align;
        self
    }

    /// Set title style.
    pub fn title_style(mut self, style: Style) -> Self {
        self.title_style = style;
        self
    }

    /// Set message style.
    pub fn message_style(mut self, style: Style) -> Self {
        self.message_style = style;
        self
    }

    /// Set frame style.
    pub fn frame_style(mut self, style: Style) -> Self {
        self.frame_style = style;
        self
    }

    /// Draw a border.
    pub fn border(mut self, border: bool) -> Self {
        self.border = border;
        self
    }

    /// Set border style.
    pub fn border_style(mut self, border_style: BorderStyle) -> Self {
        self.border_style = border_style;
        self
    }

    /// Set padding for the header (title). Top/bottom are ignored.
    pub fn header_padding(mut self, padding: impl Into<Padding>) -> Self {
        self.header_padding = padding.into();
        self
    }

    /// Set padding.
    pub fn padding(mut self, padding: impl Into<Padding>) -> Self {
        self.padding = padding.into();
        self
    }

    /// Add an edge decoration.
    pub fn decoration(mut self, decoration: EdgeDecoration) -> Self {
        self.decorations.push(decoration);
        self
    }

    /// Replace all edge decorations.
    pub fn decorations(mut self, decorations: Vec<EdgeDecoration>) -> Self {
        self.decorations = decorations;
        self
    }

    /// Set width.
    pub fn width(mut self, width: Length) -> Self {
        self.width = width;
        self
    }

    /// Set height.
    pub fn height(mut self, height: Length) -> Self {
        self.height = height;
        self
    }

    /// Set minimum width.
    pub fn min_width(mut self, width: Length) -> Self {
        self.min_width = Some(width);
        self
    }

    /// Set maximum width (wraps content when exceeded).
    pub fn max_width(mut self, width: Length) -> Self {
        self.max_width = Some(width);
        self
    }

    /// Set whether clicking on the toast dismisses it.
    pub fn dismiss_on_click(mut self, dismiss: bool) -> Self {
        self.dismiss_on_click = dismiss;
        self
    }

    /// Set the action invoked by a left click or [keyboard activation](crate::ToastHandle::activate).
    /// Both honor [`Self::dismiss_on_click`].
    pub fn on_click(mut self, callback: Callback<()>) -> Self {
        self.on_click = Some(callback);
        self
    }

    /// Set whether the toast can copy text.
    ///
    /// Copyable toasts copy their message, or the text set by [`Self::copy_text`], when
    /// right-clicked. When the toast has a border and
    /// [`ToastCopyAffordance::BorderGlyph`] is enabled, they also show a copy glyph that can be
    /// clicked with the left mouse button.
    pub fn copyable(mut self, copyable: bool) -> Self {
        self.copyable = copyable;
        self
    }

    /// Copy `text` instead of the displayed message, and enable copying.
    ///
    /// Use this when the display abbreviates a path or another value. Right-clicking copies the
    /// supplied text; the optional copy glyph does the same.
    pub fn copy_text(mut self, text: impl Into<Arc<str>>) -> Self {
        self.copy_text = Some(text.into());
        self.copyable = true;
        self
    }

    /// Set the optional visual copy affordance for copyable toasts.
    pub fn copy_affordance(mut self, affordance: ToastCopyAffordance) -> Self {
        self.copy_affordance = affordance;
        self
    }

    /// Set whether message text should wrap.
    pub fn wrap(mut self, wrap: bool) -> Self {
        self.wrap = wrap;
        self
    }

    /// Convert to element.
    pub fn into_element(self) -> Element {
        let min_width = self.min_width;
        let max_width = self.max_width;

        // Give the message the frame's background so it reads as one surface - but never a
        // translucent one. The frame has already composited that paint against what it covers;
        // handing the same paint to the text would composite it a second time, over the result,
        // leaving a darker patch behind the words. Left unset, the text simply keeps the surface
        // the frame painted.
        let mut message_style = self.message_style;
        if message_style.bg.is_none()
            && !self
                .frame_style
                .bg
                .is_some_and(|bg| matches!(bg, Paint::Alpha { alpha, .. } if alpha < 255))
        {
            message_style.bg = self.frame_style.bg;
        }

        let overflow = if self.wrap {
            Overflow::Wrap
        } else {
            Overflow::Auto
        };

        let text = match self.rich_message {
            Some(rich) => Text::from_spans(rich.spans),
            None => Text::new(self.message.clone()),
        };
        let render_copy_affordance = self.copyable
            && self.border
            && matches!(self.copy_affordance, ToastCopyAffordance::BorderGlyph);
        let mut frame = Frame::new()
            .border(self.border)
            .border_style(self.border_style)
            .padding(self.padding)
            .style(self.frame_style)
            .child(text.style(message_style).overflow(overflow))
            .width(self.width)
            .height(self.height);

        let title_suffix = if render_copy_affordance {
            let mut suffix = self.title_suffix.clone().unwrap_or_default();
            if !suffix.is_empty() {
                suffix.spans.push(Span::new(" "));
            }
            suffix.spans.push(Span::new(COPY_GLYPH));
            Some(suffix)
        } else {
            self.title_suffix.clone()
        };
        let mut header = BorderLabels::new()
            .padding(self.header_padding)
            .style(self.title_style);
        let mut title = RichText::new();
        if let Some(prefix) = self.title_prefix {
            title.spans.extend(prefix.spans);
        }
        if let Some(title_text) = self.title {
            if !title.is_empty() {
                title.spans.push(Span::new("─"));
            }
            title.spans.push(Span::new(title_text));
        }
        if let Some(suffix) = title_suffix {
            if !title.is_empty() {
                title.spans.push(Span::new("─"));
            }
            title.spans.extend(suffix.spans);
        }
        if !title.is_empty() {
            let label = FrameLabel::new(title);
            header = match self.title_alignment {
                Align::Center => header.center(label),
                Align::End => header.right(label),
                Align::Start | Align::Stretch => header.left(label),
            };
        }
        if render_copy_affordance {
            header = header.right(FrameLabel::new(COPY_GLYPH));
        }
        frame = frame.titles(header);
        if !self.decorations.is_empty() {
            frame = frame.decorations(self.decorations.clone());
        }

        let mut element: Element = frame.into();
        // A frame floors its width at its unwrapped content, and a floor beats a cap. A
        // percentage cap cannot lower that floor before layout, so a capped toast drops it.
        let min_width = min_width.or(max_width.map(|_| Length::Px(0)));
        if let Some(min_width) = min_width {
            element = element.min_width(min_width);
        }
        if let Some(max_width) = max_width {
            element = element.max_width(max_width);
        }
        element
            .semantic_role(crate::automation::SemanticRole::Alert)
            .semantic_name(self.message)
    }
}

impl From<Toast> for Element {
    fn from(toast: Toast) -> Self {
        toast.into_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::element::ElementKind;

    #[test]
    fn copyable_defaults_to_false() {
        let toast = Toast::new("message");

        assert!(!toast.copyable);
        assert_eq!(toast.copy_affordance, ToastCopyAffordance::BorderGlyph);
    }

    #[test]
    fn copy_zone_tracks_top_right_header_label_cell() {
        let zone = copy_zone_with_right_padding(
            Rect {
                x: 10,
                y: 5,
                w: 20,
                h: 3,
            },
            0,
        );

        assert_eq!(zone.x, 28);
        assert_eq!(zone.y, 5);
        assert_eq!(zone.w, 1);
        assert_eq!(zone.h, 1);
        assert!(zone.contains(28, 5));
        assert!(!zone.contains(29, 5));
        assert!(!zone.contains(28, 6));
    }

    #[test]
    fn copy_zone_accounts_for_header_right_padding() {
        let zone = copy_zone_with_right_padding(
            Rect {
                x: 10,
                y: 5,
                w: 20,
                h: 3,
            },
            2,
        );

        assert_eq!(zone.x, 26);
        assert_eq!(zone.y, 5);
        assert_eq!(zone.w, 1);
        assert_eq!(zone.h, 1);
    }

    #[test]
    fn rich_toast_keeps_the_plain_text_as_its_message() {
        let toast = Toast::rich(vec![
            Span::new("`"),
            Span::new("vim").style(Style::new().bold()),
            Span::new("` is not available"),
        ]);

        assert_eq!(&*toast.message, "`vim` is not available");
    }

    #[test]
    fn copyable_borderless_toast_does_not_render_hidden_copy_suffix() {
        let element = Toast::new("message")
            .copyable(true)
            .border(false)
            .into_element();

        let ElementKind::Frame(frame) = element.kind else {
            panic!("toast should lower to a frame");
        };
        assert!(!frame.props.header.has_labels());
    }

    #[test]
    fn copy_affordance_none_does_not_render_copy_suffix() {
        let element = Toast::new("message")
            .copyable(true)
            .copy_affordance(ToastCopyAffordance::None)
            .into_element();

        let ElementKind::Frame(frame) = element.kind else {
            panic!("toast should lower to a frame");
        };
        assert!(!frame.props.header.has_labels());
    }
}
