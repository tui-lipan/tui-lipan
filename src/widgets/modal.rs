//! Modal widget.

use crate::animation::VisibilityAnimation;
use crate::callback::Callback;
use crate::core::element::{Element, ElementKind, Key};
use crate::core::event::MouseRegionEvent;
use crate::overlay::{
    DismissPolicy, OverlayLayer, OverlayPlacement, OverlayScope, PointerCapture, Portal,
};
use crate::style::{
    Align, BorderStyle, Color, Length, OverlayChrome, Padding, RichText, Size, Style, StyleSlot,
};
use crate::widgets::{
    BorderLabels, BorderMergeMode, Center, Frame, FrameLabel, MouseRegion, Spacer, ZStack,
};

/// A modal dialog with optional title and child content.
#[derive(Clone)]
pub struct Modal {
    title: Option<RichText>,
    child: Element,
    on_close: Option<Callback<()>>,
    scope: OverlayScope,
    width: Length,
    height: Length,
    max_height: Option<Length>,
    reserve_height: Option<Length>,
    backdrop_style: Style,
    backdrop_spotlight: Vec<Key>,
    frame_style: Style,
    focus_style: StyleSlot,
    auto_focus: bool,
    border: bool,
    border_style: BorderStyle,
    padding: Padding,
    title_style: Style,
    title_alignment: Align,
    dismiss_on_escape: bool,
    dismiss_on_click_outside: bool,
    animation: Option<VisibilityAnimation>,
    chrome: Option<OverlayChrome>,
}

impl Modal {
    /// Create a new modal.
    pub fn new() -> Self {
        Self {
            title: None,
            child: Spacer::new().into(),
            on_close: None,
            scope: OverlayScope::RootPortal,
            width: Length::Px(60),
            height: Length::Auto,
            max_height: None,
            reserve_height: None,
            backdrop_style: Style::default(),
            backdrop_spotlight: Vec::new(),
            frame_style: Style::default(),
            focus_style: StyleSlot::Inherit,
            auto_focus: true,
            border: true,
            border_style: BorderStyle::Plain,
            padding: 1.into(),
            title_style: Style::default(),
            title_alignment: Align::Start,
            dismiss_on_escape: true,
            dismiss_on_click_outside: true,
            animation: None,
            chrome: None,
        }
    }

    /// Set title.
    pub fn title(mut self, title: impl Into<RichText>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Set modal child content.
    pub fn child(mut self, child: impl Into<Element>) -> Self {
        self.child = child.into();
        self
    }

    /// Animate the complete root-portal frame on entry and removal.
    ///
    /// Key the resulting element and place it directly in a retention-capable container.
    /// Local modals do not use root-overlay lifecycle animation.
    pub fn animation(mut self, animation: impl Into<Option<VisibilityAnimation>>) -> Self {
        self.animation = animation.into();
        self
    }

    /// Opt in to host-drawn rounded corners and/or a soft drop shadow for this modal.
    ///
    /// Defaults to `None` (inherit `Theme::overlay_chrome.modal`, which itself defaults to
    /// `None`). Pass `Some(OverlayChrome::NONE)` to force square corners and no shadow even when
    /// the theme opts in. Ignored by terminal frontends.
    pub fn chrome(mut self, chrome: impl Into<Option<OverlayChrome>>) -> Self {
        self.chrome = chrome.into();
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

    /// Cap the modal height. Pair with `height(Length::Auto)` so the modal hugs its content
    /// but never exceeds this cap; the inner content scrolls when it overflows.
    pub fn max_height(mut self, max_height: Length) -> Self {
        self.max_height = Some(max_height);
        self
    }

    /// Center a `RootPortal` modal vertically as if it were this tall, then top-align the modal
    /// within that reserved band. Its top edge stays fixed at `(viewport - reserve_height) / 2`
    /// as its content grows and shrinks, instead of the whole modal drifting toward the vertical
    /// center. Content taller than the band keeps that same top edge and extends past the band's
    /// bottom, so pair this with [`max_height`](Self::max_height) to bound it. Has no effect in
    /// `OverlayScope::Local`.
    pub fn reserve_height(mut self, reserve_height: Length) -> Self {
        self.reserve_height = Some(reserve_height);
        self
    }

    /// Set on-close callback (fired when background is clicked).
    pub fn on_close(mut self, cb: Callback<()>) -> Self {
        self.on_close = Some(cb);
        self
    }

    /// Allow a click on the backdrop to request closure (default true).
    /// Disabling dismissal keeps the backdrop in place in both scopes.
    pub fn dismiss_on_click_outside(mut self, dismiss: bool) -> Self {
        self.dismiss_on_click_outside = dismiss;
        self
    }

    /// Control whether Escape triggers the close callback in root scope.
    pub fn dismiss_on_escape(mut self, dismiss_on_escape: bool) -> Self {
        self.dismiss_on_escape = dismiss_on_escape;
        self
    }

    /// Set overlay scope (portal vs local rendering).
    pub fn scope(mut self, scope: OverlayScope) -> Self {
        self.scope = scope;
        self
    }

    /// Control whether a root-portal modal focuses its first focusable descendant.
    ///
    /// Disabling this keeps keyboard and pointer capture active while focus is suspended.
    pub fn auto_focus(mut self, auto_focus: bool) -> Self {
        self.auto_focus = auto_focus;
        self
    }

    /// Set backdrop style.
    pub fn backdrop_style(mut self, style: Style) -> Self {
        self.backdrop_style = style;
        self
    }

    /// Exclude widgets matching `keys` in the tree beneath this modal from `backdrop_style`.
    ///
    /// Each matched widget's laid-out rectangle, clipped to the viewport, renders untouched by the
    /// backdrop (colours, images, and effects). The modal's own frame still paints over spotlit
    /// areas where they overlap. Unmatched keys are ignored, and an empty list leaves the whole
    /// viewport covered by `backdrop_style`. Applies to `OverlayScope::RootPortal` modals.
    pub fn spotlight(mut self, keys: impl IntoIterator<Item = impl Into<Key>>) -> Self {
        self.backdrop_spotlight = keys.into_iter().map(Into::into).collect();
        self
    }

    /// Set modal frame style.
    pub fn frame_style(mut self, style: Style) -> Self {
        self.frame_style = style;
        self
    }

    /// Set the frame style used while the modal (or a descendant input) holds focus. Root-portal
    /// modals capture focus as soon as they open, so without this the frame falls back to the theme
    /// focus role, which overrides a deliberate `frame_style` border color. Set both to keep an
    /// intentional accent (e.g. an error border) visible on a focused dialog.
    pub fn focus_style(mut self, style: Style) -> Self {
        self.focus_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the themed focus style for the modal frame.
    pub fn extend_focus_style(mut self, style: Style) -> Self {
        self.focus_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit the themed focus style for the modal frame.
    pub fn inherit_focus_style(mut self) -> Self {
        self.focus_style = StyleSlot::Inherit;
        self
    }

    /// Set the modal frame focus style slot directly.
    pub fn focus_style_slot(mut self, slot: StyleSlot) -> Self {
        self.focus_style = slot;
        self
    }

    /// Enable or disable border decoration.
    pub fn border(mut self, border: bool) -> Self {
        self.border = border;
        self
    }

    /// Set border style.
    pub fn border_style(mut self, border_style: BorderStyle) -> Self {
        self.border_style = border_style;
        self
    }

    /// Set padding.
    pub fn padding(mut self, padding: impl Into<Padding>) -> Self {
        self.padding = padding.into();
        self
    }

    /// Set title style.
    pub fn title_style(mut self, style: Style) -> Self {
        self.title_style = style;
        self
    }

    /// Set title alignment.
    pub fn title_alignment(mut self, align: Align) -> Self {
        self.title_alignment = align;
        self
    }
}

impl Default for Modal {
    fn default() -> Self {
        Self::new()
    }
}

fn root_dismiss_policy(modal: &Modal) -> DismissPolicy {
    let close = modal.on_close.is_some();
    match (
        close && modal.dismiss_on_click_outside,
        modal.dismiss_on_escape,
    ) {
        (true, true) => DismissPolicy::ClickOutsideOrEscape,
        (true, false) => DismissPolicy::ClickOutsidePassthroughEscape,
        (false, true) if close => DismissPolicy::Escape,
        (false, true) => DismissPolicy::None,
        (false, false) => DismissPolicy::PassthroughEscape,
    }
}

impl From<Modal> for Element {
    fn from(modal: Modal) -> Self {
        let dismiss_policy = root_dismiss_policy(&modal);
        let semantic_name = modal.title.clone();
        // Default to the terminal background in both scopes: `Backdrop` would keep the colors
        // beneath the dialog and put its text on them.
        let frame_style = if modal.frame_style.bg.is_none() {
            modal.frame_style.bg(Color::Reset)
        } else {
            modal.frame_style
        };

        let mut base_frame = Frame::new()
            .border(modal.border)
            .border_style(modal.border_style)
            .border_merge_mode(BorderMergeMode::Replace)
            .padding(modal.padding)
            .child(modal.child)
            .style(frame_style)
            .focus_style_slot(modal.focus_style);
        if let Some(title) = modal.title {
            let label = FrameLabel::new(title).style(modal.title_style);
            let header = match modal.title_alignment {
                Align::Center => BorderLabels::new().center(label),
                Align::End => BorderLabels::new().right(label),
                Align::Start | Align::Stretch => BorderLabels::new().left(label),
            };
            base_frame = base_frame.titles(header);
        }

        let element = match modal.scope {
            OverlayScope::Local => {
                let mut backdrop = MouseRegion::new().capture_click(true);

                if !modal.backdrop_style.is_empty() {
                    backdrop = backdrop.child(
                        Center::new()
                            .width(Size::Percent(100))
                            .height(Size::Percent(100))
                            .style(modal.backdrop_style),
                    );
                }

                if modal.dismiss_on_click_outside
                    && let Some(on_close) = modal.on_close
                {
                    backdrop = backdrop
                        .on_click(Callback::new(move |_: MouseRegionEvent| on_close.emit(())));
                } else {
                    backdrop = backdrop.disabled(true);
                }

                let local_width = match modal.width {
                    Length::Auto => Size::Auto,
                    Length::Px(px) => Size::Fixed(px),
                    Length::Percent(percent) => Size::Percent(percent),
                    Length::Flex(_) => Size::Percent(100),
                };
                let local_height = match modal.height {
                    Length::Auto => Size::Auto,
                    Length::Px(px) => Size::Fixed(px),
                    Length::Percent(percent) => Size::Percent(percent),
                    Length::Flex(_) => Size::Percent(100),
                };

                let local_frame_width = if matches!(modal.width, Length::Auto) {
                    Length::Auto
                } else {
                    Length::Flex(1)
                };
                let local_frame_height = if matches!(modal.height, Length::Auto) {
                    Length::Auto
                } else {
                    Length::Flex(1)
                };

                let frame = base_frame
                    .clone()
                    .width(local_frame_width)
                    .height(local_frame_height);

                let mut content = Center::new()
                    .width(local_width)
                    .height(local_height)
                    .child(frame);
                content.fit_child = true;
                let content: Element = match modal.max_height {
                    Some(max_height) => Element::from(content).max_height(max_height),
                    None => content.into(),
                };
                ZStack::new().child(backdrop).child(content).into()
            }
            OverlayScope::RootPortal => {
                let frame = base_frame.width(modal.width).height(modal.height);
                let portal = Portal {
                    layer: OverlayLayer::Modal,
                    content: Box::new(frame.into()),
                    placement: OverlayPlacement::Center {
                        reserve_height: modal.reserve_height,
                    },
                    dismiss_policy,
                    on_close: modal.on_close,
                    backdrop: Some(modal.backdrop_style),
                    backdrop_spotlight: modal.backdrop_spotlight,
                    chrome: modal.chrome,
                    captures_focus: true,
                    auto_focus: modal.auto_focus,
                    captures_pointer: PointerCapture::BackdropFullScreen,
                    animation: modal.animation,
                };
                let element = Element::new(ElementKind::Portal(portal));
                match modal.max_height {
                    Some(max_height) => element.max_height(max_height),
                    None => element,
                }
            }
        };
        let element = element.semantic_role(crate::automation::SemanticRole::Dialog);
        match semantic_name {
            Some(name) => element.semantic_name(name.plain_content().into_owned()),
            None => element,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::Color;

    #[test]
    fn local_scope_percent_size_is_resolved_by_center_layer() {
        let element: Element = Modal::new()
            .title("Local Percent")
            .scope(OverlayScope::Local)
            .width(Length::Percent(70))
            .height(Length::Percent(50))
            .child(Spacer::new())
            .into();

        let ElementKind::ZStack(zstack) = element.kind else {
            panic!("modal local scope must render as zstack");
        };
        assert_eq!(zstack.children.len(), 2);

        let ElementKind::Center(center) = &zstack.children[1].kind else {
            panic!("modal content layer must be centered");
        };
        assert_eq!(center.width, Size::Percent(70));
        assert_eq!(center.height, Size::Percent(50));

        let frame = center
            .child
            .as_deref()
            .expect("center must contain modal frame");
        let ElementKind::Frame(frame) = &frame.kind else {
            panic!("center child must be frame");
        };
        assert_eq!(frame.props.width, Length::Flex(1));
        assert_eq!(frame.props.height, Length::Flex(1));
        assert_eq!(frame.props.style.bg, Some(Color::Reset.into()));
    }

    #[test]
    fn explicit_transparent_frame_style_bg_is_preserved() {
        let element: Element = Modal::new()
            .scope(OverlayScope::Local)
            .frame_style(Style::new().bg(Color::Transparent))
            .child(Spacer::new())
            .into();

        let ElementKind::ZStack(zstack) = element.kind else {
            panic!("modal local scope must render as zstack");
        };

        let ElementKind::Center(center) = &zstack.children[1].kind else {
            panic!("modal content layer must be centered");
        };
        let frame = center
            .child
            .as_deref()
            .expect("center must contain modal frame");
        let ElementKind::Frame(frame) = &frame.kind else {
            panic!("center child must be frame");
        };
        assert_eq!(frame.props.style.bg, Some(Color::Transparent.into()));
    }

    #[test]
    fn focus_style_is_forwarded_to_frame() {
        let focus_style = Style::new().fg(Color::Red);
        let element: Element = Modal::new()
            .scope(OverlayScope::Local)
            .focus_style(focus_style)
            .child(Spacer::new())
            .into();

        let ElementKind::ZStack(zstack) = element.kind else {
            panic!("modal local scope must render as zstack");
        };
        let ElementKind::Center(center) = &zstack.children[1].kind else {
            panic!("modal content layer must be centered");
        };
        let frame = center
            .child
            .as_deref()
            .expect("center must contain modal frame");
        let ElementKind::Frame(frame) = &frame.kind else {
            panic!("center child must be frame");
        };
        assert_eq!(frame.props.focus_style(), Some(focus_style));
    }

    #[test]
    fn local_scope_backdrop_uses_mouse_region_layer() {
        let element: Element = Modal::new()
            .title("Local Backdrop")
            .scope(OverlayScope::Local)
            .backdrop_style(Style::new().dim_by(0.5))
            .child(Spacer::new())
            .into();

        let ElementKind::ZStack(zstack) = element.kind else {
            panic!("modal local scope must render as zstack");
        };
        assert_eq!(zstack.children.len(), 2);

        let ElementKind::MouseRegion(backdrop) = &zstack.children[0].kind else {
            panic!("first local layer must be mouse region backdrop");
        };
        let backdrop_child = backdrop
            .child
            .as_deref()
            .expect("non-empty backdrop style must attach backdrop child");
        let ElementKind::Center(backdrop_layer) = &backdrop_child.kind else {
            panic!("backdrop child must be center layer");
        };
        assert_eq!(backdrop_layer.style.dim_amount, Some(0.5));
    }

    #[test]
    fn dismiss_on_escape_false_passthroughs_escape() {
        let element: Element = Modal::new()
            .on_close(crate::callback::Callback::new(|_| {}))
            .dismiss_on_escape(false)
            .child(Spacer::new())
            .into();
        let ElementKind::Portal(portal) = element.kind else {
            panic!("root modal is a portal");
        };
        assert_eq!(
            portal.dismiss_policy,
            crate::overlay::DismissPolicy::ClickOutsidePassthroughEscape
        );
        assert!(!portal.dismiss_policy.dismiss_on_escape());
        assert!(portal.dismiss_policy.escape_passthrough());
    }

    #[test]
    fn dismiss_on_escape_default_closes_on_escape() {
        let element: Element = Modal::new()
            .on_close(crate::callback::Callback::new(|_| {}))
            .child(Spacer::new())
            .into();
        let ElementKind::Portal(portal) = element.kind else {
            panic!("root modal is a portal");
        };
        assert_eq!(
            portal.dismiss_policy,
            crate::overlay::DismissPolicy::ClickOutsideOrEscape
        );
        assert!(portal.dismiss_policy.dismiss_on_escape());
        assert!(!portal.dismiss_policy.escape_passthrough());
    }

    #[test]
    fn dismiss_on_escape_false_without_on_close_passthroughs_escape() {
        let element: Element = Modal::new()
            .dismiss_on_escape(false)
            .child(Spacer::new())
            .into();
        let ElementKind::Portal(portal) = element.kind else {
            panic!("root modal is a portal");
        };
        assert_eq!(
            portal.dismiss_policy,
            crate::overlay::DismissPolicy::PassthroughEscape
        );
        assert!(!portal.dismiss_policy.dismiss_on_escape());
        assert!(portal.dismiss_policy.escape_passthrough());
    }

    #[test]
    fn dismiss_on_escape_default_without_on_close_traps_escape() {
        let element: Element = Modal::new().child(Spacer::new()).into();
        let ElementKind::Portal(portal) = element.kind else {
            panic!("root modal is a portal");
        };
        assert_eq!(portal.dismiss_policy, crate::overlay::DismissPolicy::None);
        assert!(!portal.dismiss_policy.dismiss_on_escape());
        assert!(!portal.dismiss_policy.escape_passthrough());
    }
}
