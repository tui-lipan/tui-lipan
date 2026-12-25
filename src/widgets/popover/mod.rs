use crate::animation::VisibilityAnimation;
pub(crate) mod layout;
pub(crate) mod node;
pub(crate) mod reconcile;

pub use node::PopoverNode;
pub(crate) use reconcile::*;

use crate::callback::Callback;
use crate::core::element::{Element, ElementKind, IntoElement};
use crate::overlay::OverlayScope;
use crate::style::{Length, OverlayChrome};

/// Popover placement relative to the trigger.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum PopoverPlacement {
    /// Below the trigger, left-aligned.
    #[default]
    BelowStart,
    /// Below the trigger, centered.
    BelowCenter,
    /// Below the trigger, right-aligned.
    BelowEnd,
    /// Above the trigger, left-aligned.
    AboveStart,
    /// Above the trigger, centered.
    AboveCenter,
    /// Above the trigger, right-aligned.
    AboveEnd,
    /// Right of the trigger, top-aligned.
    RightStart,
    /// Right of the trigger, centered.
    RightCenter,
    /// Right of the trigger, bottom-aligned.
    RightEnd,
    /// Left of the trigger, top-aligned.
    LeftStart,
    /// Left of the trigger, centered.
    LeftCenter,
    /// Left of the trigger, bottom-aligned.
    LeftEnd,
}

/// Signed offset applied to the popover position.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PopoverOffset {
    /// Horizontal offset in cells.
    pub x: i16,
    /// Vertical offset in cells.
    pub y: i16,
}

impl PopoverOffset {
    /// Zero offset.
    pub const ZERO: Self = Self { x: 0, y: 0 };
}

impl From<(i16, i16)> for PopoverOffset {
    fn from(value: (i16, i16)) -> Self {
        Self {
            x: value.0,
            y: value.1,
        }
    }
}

/// What an overlay tells assistive tools about the control that opens it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum TriggerSemantics {
    /// The trigger reports whether the content is open.
    #[default]
    Expands,
    /// The text of the content describes the trigger, open or closed.
    Describes,
    /// The popover is one control, such as a select. It speaks for the trigger and names the list
    /// it opens.
    Picker,
    /// The content belongs to a part of the trigger, such as a word or a row.
    Unrelated,
}

/// A popover widget.
#[derive(Clone)]
pub struct Popover {
    pub(crate) trigger: Box<Element>,
    pub(crate) content: Box<Element>,
    pub(crate) on_close: Option<Callback<()>>,
    pub(crate) open: bool,
    pub(crate) animation: Option<VisibilityAnimation>,
    pub(crate) chrome: Option<OverlayChrome>,
    /// Controlled value and availability, independent of the popup cursor.
    pub(crate) committed: Option<(std::sync::Arc<str>, bool)>,
    pub(crate) trigger_semantics: TriggerSemantics,
    pub(crate) scope: OverlayScope,
    pub(crate) placement: PopoverPlacement,
    pub(crate) offset: PopoverOffset,
    pub(crate) clamp: bool,
    pub(crate) auto_flip: bool,
    pub(crate) min_trigger_width: bool,
    pub(crate) fit_trigger_width: bool,
    pub(crate) max_width: Option<Length>,
    pub(crate) anchor: Option<(u16, u16)>,
    pub(crate) anchor_area: Option<crate::style::Rect>,
    pub(crate) anchor_table_cursor: bool,
    pub(crate) anchor_list_item: Option<usize>,
    pub(crate) on_anchor_hidden: Option<Callback<()>>,
    pub(crate) capture_focus: bool,
    pub(crate) capture_pointer: bool,
    pub(crate) auto_focus: bool,
    pub(crate) close_on_escape: bool,
    pub(crate) preserve_selection: bool,
    /// Submenus in local scope may clamp over their parent menu instead of hiding
    /// or shrinking into a tiny side strip.
    pub(crate) allow_cover_trigger: bool,
}

impl Default for Popover {
    fn default() -> Self {
        Self::new()
    }
}

impl Popover {
    /// Animate popup content using shared visibility timing and effects.
    /// Root-portal scope only; the trigger remains active while content closes.
    pub fn animation(mut self, animation: impl Into<Option<VisibilityAnimation>>) -> Self {
        self.animation = animation.into();
        self
    }

    /// Opt in to host-drawn rounded corners and/or a soft drop shadow for this popover.
    ///
    /// Defaults to `None` (inherit `Theme::overlay_chrome.popover`, which itself defaults to
    /// `None`). Pass `Some(OverlayChrome::NONE)` to force square corners and no shadow even when
    /// the theme opts in. Ignored by terminal frontends and local-scope popovers.
    pub fn chrome(mut self, chrome: impl Into<Option<OverlayChrome>>) -> Self {
        self.chrome = chrome.into();
        self
    }

    /// Create a new popover.
    pub fn new() -> Self {
        Self {
            trigger: Box::new(crate::widgets::Spacer::new().into()),
            content: Box::new(crate::widgets::Spacer::new().into()),
            on_close: None,
            open: false,
            animation: None,
            chrome: None,
            committed: None,
            trigger_semantics: TriggerSemantics::default(),
            scope: OverlayScope::RootPortal,
            placement: PopoverPlacement::default(),
            offset: PopoverOffset::ZERO,
            clamp: true,
            auto_flip: true,
            min_trigger_width: true,
            fit_trigger_width: false,
            max_width: None,
            anchor: None,
            anchor_area: None,
            anchor_table_cursor: false,
            anchor_list_item: None,
            on_anchor_hidden: None,
            capture_focus: true,
            capture_pointer: true,
            auto_focus: true,
            close_on_escape: true,
            preserve_selection: false,
            allow_cover_trigger: false,
        }
    }

    pub(crate) fn allow_cover_trigger(mut self, allow: bool) -> Self {
        self.allow_cover_trigger = allow;
        self
    }

    /// Set the trigger element.
    pub fn trigger(mut self, trigger: impl IntoElement) -> Self {
        self.trigger = Box::new(trigger.into());
        self
    }

    /// Set the content element.
    pub fn content(mut self, content: impl IntoElement) -> Self {
        self.content = Box::new(content.into());
        self
    }

    /// Set open state.
    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    /// Set overlay scope (portal vs local rendering).
    pub fn scope(mut self, scope: OverlayScope) -> Self {
        self.scope = scope;
        self
    }

    /// Control whether an open root-portal popover captures and traps focus.
    ///
    /// Disable this for passive overlays such as autocomplete suggestions that
    /// must render through the root portal while their trigger retains keyboard focus.
    /// This has no effect on local popovers.
    pub fn capture_focus(mut self, capture_focus: bool) -> Self {
        self.capture_focus = capture_focus;
        self
    }

    /// Whether unhandled pointer events inside root-portal content are blocked.
    ///
    /// Disable for passive popup content that may overlap its trigger after clamping.
    /// Interactive descendants still receive events. Focus capture and outside-click
    /// dismissal are controlled separately. Has no effect on local popovers.
    pub fn capture_pointer(mut self, capture_pointer: bool) -> Self {
        self.capture_pointer = capture_pointer;
        self
    }

    /// Control whether an open root-portal popover focuses its first focusable descendant.
    ///
    /// Disabling this keeps keyboard and pointer capture active while focus is suspended.
    pub fn auto_focus(mut self, auto_focus: bool) -> Self {
        self.auto_focus = auto_focus;
        self
    }

    /// Set popover placement relative to the trigger.
    pub fn placement(mut self, placement: PopoverPlacement) -> Self {
        self.placement = placement;
        self
    }

    /// Set popover offset.
    pub fn offset(mut self, offset: impl Into<PopoverOffset>) -> Self {
        self.offset = offset.into();
        self
    }

    /// Clamp the popover to the viewport bounds.
    pub fn clamp(mut self, clamp: bool) -> Self {
        self.clamp = clamp;
        self
    }

    /// Automatically flip placement when it overflows the viewport.
    pub fn auto_flip(mut self, auto_flip: bool) -> Self {
        self.auto_flip = auto_flip;
        self
    }

    /// Ensure the popover is at least as wide as the trigger.
    ///
    /// This is enabled by default. The popover may still grow wider when content
    /// requires more space, unless capped by [`Self::max_width`] or forced by
    /// [`Self::fit_trigger_width`].
    pub fn min_trigger_width(mut self, min_trigger_width: bool) -> Self {
        self.min_trigger_width = min_trigger_width;
        self
    }

    /// Force popover width to exactly match trigger width.
    pub fn fit_trigger_width(mut self, fit_trigger_width: bool) -> Self {
        self.fit_trigger_width = fit_trigger_width;
        self
    }

    /// Cap the resolved popover width.
    ///
    /// Percent values resolve against the active overlay bounds. The cap applies
    /// after trigger-width fitting/minimums, so it can intentionally make the
    /// popover narrower than its trigger.
    pub fn max_width(mut self, max_width: Length) -> Self {
        self.max_width = Some(max_width);
        self
    }

    /// Anchor the popover to an absolute position (content coordinates). With
    /// [`clamp`](Self::clamp) on, a popover too tall for either side of the point keeps its height
    /// and slides over the point to stay in bounds, as a context menu does.
    pub fn anchor(mut self, anchor: Option<(u16, u16)>) -> Self {
        self.anchor = anchor;
        self
    }

    /// Place the popover against an area inside the trigger instead of the whole trigger, such
    /// as one word of a document. The area is relative to the trigger's top-left corner and
    /// follows the trigger when it moves. [`anchor`](Self::anchor) takes precedence.
    pub fn anchor_area(mut self, area: impl Into<Option<crate::style::Rect>>) -> Self {
        self.anchor_area = area.into();
        self
    }

    /// Place the popup against the current cell of a direct [`Table`](crate::Table) trigger.
    /// This follows the table across scrolling, column resizing and row sorting. A missing,
    /// disabled or fully clipped cell suppresses the popup and requests [`Self::on_close`].
    /// Use [`Self::fit_trigger_width`] to size an editor to the visible cell.
    pub fn anchor_table_cursor(mut self, enabled: bool) -> Self {
        self.anchor_table_cursor = enabled;
        self
    }

    pub(crate) fn trigger_semantics(mut self, semantics: TriggerSemantics) -> Self {
        self.trigger_semantics = semantics;
        self
    }

    /// Anchor against a reconciled item row in a descendant [`List`](crate::widgets::List) of the
    /// trigger, using the list's actual width and scroll offset. If that row is scrolled out of
    /// view, the popover stays closed and invokes [`on_anchor_hidden`](Self::on_anchor_hidden).
    pub(crate) fn anchor_list_item(mut self, index: Option<usize>) -> Self {
        self.anchor_list_item = index;
        self
    }

    /// Notify when [`anchor_list_item`](Self::anchor_list_item) is scrolled out of view while
    /// open.
    pub(crate) fn on_anchor_hidden(mut self, cb: Callback<()>) -> Self {
        self.on_anchor_hidden = Some(cb);
        self
    }

    /// Control whether `Esc` dismisses this root-portal popover directly (default `true`).
    ///
    /// When `false`, `Esc` is passed through to the focused widget inside the popover so
    /// layered content (such as cascading menus) can handle `Esc` itself while outside clicks
    /// still dismiss the popover.
    pub fn close_on_escape(mut self, close_on_escape: bool) -> Self {
        self.close_on_escape = close_on_escape;
        self
    }

    /// Preserve active text selections in underlying widgets when clicking inside popup content
    /// (default `false`).
    ///
    /// Context menus enable this so clicking actions such as Cut or Copy does not clear the
    /// selection before the menu action handler runs.
    pub fn preserve_selection(mut self, preserve_selection: bool) -> Self {
        self.preserve_selection = preserve_selection;
        self
    }

    /// Set on-close callback.
    pub fn on_close(mut self, cb: Callback<()>) -> Self {
        self.on_close = Some(cb);
        self
    }
}

impl From<Popover> for Element {
    fn from(popover: Popover) -> Self {
        Element::new(ElementKind::Popover(popover)).with_layout(crate::style::LayoutConstraints {
            min_w: crate::style::Length::Px(0),
            min_h: crate::style::Length::Px(0),
            ..Default::default()
        })
    }
}

impl crate::layout::hash::LayoutHash for Popover {
    fn layout_hash(
        &self,
        hasher: &mut impl std::hash::Hasher,
        recurse: &dyn Fn(&Element) -> Option<u64>,
    ) -> Option<()> {
        use std::hash::Hash;
        self.open.hash(hasher);
        self.scope.hash(hasher);
        self.placement.hash(hasher);
        self.offset.hash(hasher);
        self.min_trigger_width.hash(hasher);
        self.fit_trigger_width.hash(hasher);
        self.max_width.hash(hasher);
        self.anchor.hash(hasher);
        self.anchor_area.hash(hasher);
        self.anchor_table_cursor.hash(hasher);
        self.anchor_list_item.hash(hasher);
        self.capture_focus.hash(hasher);
        self.capture_pointer.hash(hasher);
        self.auto_focus.hash(hasher);
        self.close_on_escape.hash(hasher);
        self.preserve_selection.hash(hasher);
        recurse(self.trigger.as_ref())?.hash(hasher);
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::element::ElementKind;

    #[test]
    fn popover_defaults_to_root_portal_scope() {
        let element: Element = Popover::new().into();

        let ElementKind::Popover(popover) = element.kind else {
            panic!("expected popover element");
        };

        assert_eq!(popover.scope, OverlayScope::RootPortal);
        assert!(popover.capture_focus);
        assert!(popover.capture_pointer);
    }

    #[test]
    fn popover_scope_builder_updates_scope() {
        let element: Element = Popover::new().scope(OverlayScope::Local).into();

        let ElementKind::Popover(popover) = element.kind else {
            panic!("expected popover element");
        };

        assert_eq!(popover.scope, OverlayScope::Local);
    }

    #[test]
    fn popover_capture_focus_builder_updates_capture() {
        let element: Element = Popover::new().capture_focus(false).into();

        let ElementKind::Popover(popover) = element.kind else {
            panic!("expected popover element");
        };

        assert!(!popover.capture_focus);
    }

    #[test]
    fn local_popover_flips_and_clamps_within_local_host_without_affecting_root_portal() {
        use crate::core::component::{Component, Context, Update};
        use crate::core::element::Key;
        use crate::style::Rect;
        use crate::test_backend::TestBackend;
        use crate::widgets::{Button, Frame, HStack, Spacer, Text, VStack};

        #[derive(Clone, Copy, PartialEq, Eq)]
        struct HostProps {
            scope: OverlayScope,
            bottom_right: bool,
        }

        struct LocalHostDemo;

        impl Component for LocalHostDemo {
            type Properties = HostProps;
            type State = ();
            type Message = ();

            fn create_state(&self, _: &HostProps) {}
            fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
                Update::none()
            }

            fn view(&self, ctx: &Context<Self>) -> Element {
                let popover = Popover::new()
                    .scope(ctx.props.scope)
                    .open(true)
                    .placement(PopoverPlacement::BelowStart)
                    .trigger(Button::new("Go").key("trigger"))
                    .content(
                        Frame::new()
                            .border(true)
                            .child(Text::new("PopupCard"))
                            .key("popup-card"),
                    );
                let host_body: Element = if ctx.props.bottom_right {
                    HStack::new()
                        .align(crate::style::Align::End)
                        .child(Spacer::new())
                        .child(popover)
                        .into()
                } else {
                    popover.into()
                };
                // Place a 24×8 bordered host at (10, 4) inside an 80×24 viewport.
                VStack::new()
                    .child(Spacer::new().height(Length::Px(4)))
                    .child(
                        HStack::new()
                            .height(Length::Px(8))
                            .child(Spacer::new().width(Length::Px(10)))
                            .child(
                                Frame::new()
                                    .border(true)
                                    .width(Length::Px(24))
                                    .height(Length::Px(8))
                                    .child(host_body)
                                    .key("local-host"),
                            )
                            .child(Spacer::new()),
                    )
                    .child(Spacer::new())
                    .into()
            }
        }

        let viewport = Rect {
            x: 0,
            y: 0,
            w: 80,
            h: 24,
        };

        // 1. Trigger at bottom-right of the 24×8 host (inner rect x=11..33, y=5..11):
        //    Local popover must flip above the trigger and clamp horizontally inside the host.
        let mut local_br = TestBackend::new_with_props(
            LocalHostDemo,
            HostProps {
                scope: OverlayScope::Local,
                bottom_right: true,
            },
        );
        local_br.set_viewport(viewport);
        local_br.render();
        let host_rect = local_br.rect_of_key(&Key::from("local-host")).unwrap();
        let trigger_rect = local_br.rect_of_key(&Key::from("trigger")).unwrap();
        let card_rect = local_br.rect_of_key(&Key::from("popup-card")).unwrap();
        assert!(
            card_rect.y + card_rect.h as i16 <= trigger_rect.y,
            "local popover should flip above bottom-edge trigger inside host: card={card_rect:?}, trigger={trigger_rect:?}, host={host_rect:?}"
        );
        assert!(
            card_rect.x > host_rect.x
                && i32::from(card_rect.x) + i32::from(card_rect.w)
                    < i32::from(host_rect.x) + i32::from(host_rect.w)
                && card_rect.y > host_rect.y
                && i32::from(card_rect.y) + i32::from(card_rect.h)
                    < i32::from(host_rect.y) + i32::from(host_rect.h),
            "local popover must stay inside host inner rect: card={card_rect:?}, host={host_rect:?}"
        );
        assert!(
            local_br.capture_frame().plain_text().contains("PopupCard"),
            "flipped local popover content must be visible:\n{}",
            local_br.capture_frame().plain_text()
        );

        // 2. When content already fits the host (top-left trigger), Local keeps the exact same rect.
        let mut local_tl = TestBackend::new_with_props(
            LocalHostDemo,
            HostProps {
                scope: OverlayScope::Local,
                bottom_right: false,
            },
        );
        local_tl.set_viewport(viewport);
        local_tl.render();
        let tl_trigger = local_tl.rect_of_key(&Key::from("trigger")).unwrap();
        let tl_card = local_tl.rect_of_key(&Key::from("popup-card")).unwrap();
        assert_eq!(
            (tl_card.x, tl_card.y),
            (tl_trigger.x, tl_trigger.y + tl_trigger.h as i16)
        );

        // 3. RootPortal (default) still resolves against the root viewport and opens below the host.
        let mut portal_br = TestBackend::new_with_props(
            LocalHostDemo,
            HostProps {
                scope: OverlayScope::RootPortal,
                bottom_right: true,
            },
        );
        portal_br.set_viewport(viewport);
        portal_br.render();
        let portal_trigger = portal_br.rect_of_key(&Key::from("trigger")).unwrap();
        let portal_card = portal_br.rect_of_key(&Key::from("popup-card")).unwrap();
        assert_eq!(
            portal_card.y,
            portal_trigger.y + portal_trigger.h as i16,
            "RootPortal must stay below trigger in root viewport: card={portal_card:?}, trigger={portal_trigger:?}"
        );
    }

    #[test]
    fn local_popover_in_root_portal_dialog_works_on_first_frame_and_reopen() {
        use crate::core::component::{Component, Context, Update};
        use crate::core::element::Key;
        use crate::style::Rect;
        use crate::test_backend::TestBackend;
        use crate::widgets::{Button, Frame, HStack, Modal, Spacer, Text, VStack};

        #[derive(Clone, Copy, PartialEq, Eq)]
        enum DialogKind {
            ModalWithPopover,
            RootPopoverWithPopover,
        }

        #[derive(Clone, Copy, PartialEq, Eq)]
        struct Props {
            kind: DialogKind,
        }

        struct State {
            dialog_open: bool,
        }

        #[derive(Clone, Copy)]
        enum Msg {
            SetOpen(bool),
        }

        struct DialogDemo;

        impl Component for DialogDemo {
            type Properties = Props;
            type State = State;
            type Message = Msg;

            fn create_state(&self, _: &Props) -> State {
                State { dialog_open: true }
            }

            fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
                match msg {
                    Msg::SetOpen(open) => {
                        ctx.state.dialog_open = open;
                        Update::render()
                    }
                }
            }

            fn view(&self, ctx: &Context<Self>) -> Element {
                let local_pop = Popover::new()
                    .scope(OverlayScope::Local)
                    .open(true)
                    .placement(PopoverPlacement::BelowStart)
                    .trigger(Button::new("Go").key("local-trigger"))
                    .content(
                        Frame::new()
                            .border(true)
                            .child(Text::new("InDialog"))
                            .key("local-card"),
                    );
                let inner_body: Element = HStack::new()
                    .align(crate::style::Align::End)
                    .child(Spacer::new())
                    .child(local_pop)
                    .into();

                let overlay: Element = if !ctx.state.dialog_open {
                    Spacer::new().into()
                } else {
                    match ctx.props.kind {
                        DialogKind::RootPopoverWithPopover => Popover::new()
                            .scope(OverlayScope::RootPortal)
                            .open(true)
                            .anchor(Some((24, 6)))
                            .trigger(Text::new("Anchor"))
                            .content(
                                Frame::new()
                                    .border(true)
                                    .width(Length::Px(32))
                                    .height(Length::Px(10))
                                    .child(inner_body)
                                    .key("dialog-host"),
                            )
                            .into(),
                        DialogKind::ModalWithPopover => Modal::new()
                            .width(Length::Px(32))
                            .height(Length::Px(10))
                            .padding(0)
                            .child(
                                Frame::new()
                                    .border(false)
                                    .child(inner_body)
                                    .key("dialog-host"),
                            )
                            .into(),
                    }
                };

                // Mount the dialog from inside a small 14×4 Frame at (0, 0), completely
                // disjoint from the centered 32×10 dialog around (24, 7).
                VStack::new()
                    .child(
                        HStack::new()
                            .height(Length::Px(4))
                            .child(
                                Frame::new()
                                    .border(true)
                                    .width(Length::Px(14))
                                    .height(Length::Px(4))
                                    .child(overlay)
                                    .key("behind-frame"),
                            )
                            .child(Spacer::new()),
                    )
                    .child(Spacer::new())
                    .into()
            }
        }

        let viewport = Rect {
            x: 0,
            y: 0,
            w: 80,
            h: 24,
        };

        // 1. Modal & RootPortal Popover with a Local Popover open from frame 1, frame 2, and reopen.
        for kind in [
            DialogKind::ModalWithPopover,
            DialogKind::RootPopoverWithPopover,
        ] {
            let mut backend = TestBackend::new_with_props(DialogDemo, Props { kind });
            backend.set_viewport(viewport);

            // Very first frame: must resolve inside the dialog, NOT clipped by behind-frame.
            backend.render();
            let dialog_rect = backend.rect_of_key(&Key::from("dialog-host")).unwrap();
            let trigger_rect = backend.rect_of_key(&Key::from("local-trigger")).unwrap();
            let card_f1 = backend
                .rect_of_key(&Key::from("local-card"))
                .expect("local card must mount on first frame");
            assert!(
                !card_f1.is_empty() && dialog_rect.contains_rect(&card_f1),
                "frame 1 card must lie inside dialog: card={card_f1:?}, dialog={dialog_rect:?}"
            );
            assert!(
                card_f1.y + card_f1.h as i16 <= trigger_rect.y,
                "frame 1 card must flip above bottom-right trigger inside dialog: card={card_f1:?}, trigger={trigger_rect:?}"
            );
            assert!(
                backend.capture_frame().plain_text().contains("InDialog"),
                "frame 1 must paint local popover content inside dialog:\n{}",
                backend.capture_frame().plain_text()
            );

            // Second frame: exact same rect.
            backend.render();
            let card_f2 = backend.rect_of_key(&Key::from("local-card")).unwrap();
            assert_eq!(card_f1, card_f2, "frame 1 and frame 2 rects must match");

            // Close and reopen dialog: first frame after reopen must match frame 1.
            backend.dispatch(Msg::SetOpen(false)).unwrap();
            backend.render();
            assert!(backend.rect_of_key(&Key::from("local-card")).is_none());

            backend.dispatch(Msg::SetOpen(true)).unwrap();
            backend.render();
            let card_reopen = backend
                .rect_of_key(&Key::from("local-card"))
                .expect("local card must mount on reopen frame 1");
            assert_eq!(
                card_f1, card_reopen,
                "reopen frame 1 rect must match initial frame 1"
            );
            assert!(
                backend.capture_frame().plain_text().contains("InDialog"),
                "reopen frame 1 must paint local popover content"
            );
        }
    }

    #[test]
    fn local_popover_in_tight_host_never_covers_trigger_and_trigger_remains_clickable() {
        use std::cell::Cell;
        use std::rc::Rc;

        use crate::callback::Callback;
        use crate::core::component::{Component, Context, Update};
        use crate::core::element::Key;
        use crate::core::event::{KeyMods, MouseButton, MouseEvent, MouseKind};
        use crate::style::Rect;
        use crate::test_backend::TestBackend;
        use crate::widgets::{Button, HStack, Spacer, StatusBar, Text, VStack};

        #[derive(Clone, Copy, PartialEq, Eq)]
        enum TightKind {
            OneRowHStackBelow,
            StatusBarBelow,
            TightHorizontalHStackRight,
            RoomyHorizontalHStackRight,
        }

        #[derive(Clone, PartialEq)]
        struct Props {
            kind: TightKind,
            popup_clicks: Rc<Cell<usize>>,
        }

        struct State {
            open: bool,
        }

        enum Msg {
            Toggle,
        }

        struct TightDemo;

        impl Component for TightDemo {
            type Properties = Props;
            type State = State;
            type Message = Msg;

            fn create_state(&self, _: &Props) -> State {
                State { open: true }
            }

            fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
                match msg {
                    Msg::Toggle => {
                        ctx.state.open = !ctx.state.open;
                        Update::render()
                    }
                }
            }

            fn view(&self, ctx: &Context<Self>) -> Element {
                let clicks = Rc::clone(&ctx.props.popup_clicks);
                let trigger_label = match ctx.props.kind {
                    TightKind::RoomyHorizontalHStackRight => "Go",
                    _ => "Toggle",
                };
                let trigger = Button::new(trigger_label)
                    .on_click(ctx.link().callback(|_| Msg::Toggle))
                    .key("tight-trigger");
                let placement = match ctx.props.kind {
                    TightKind::OneRowHStackBelow | TightKind::StatusBarBelow => {
                        PopoverPlacement::BelowStart
                    }
                    TightKind::TightHorizontalHStackRight
                    | TightKind::RoomyHorizontalHStackRight => PopoverPlacement::RightStart,
                };
                let content_label = match ctx.props.kind {
                    TightKind::RoomyHorizontalHStackRight => "FitsRightSidePanel",
                    _ => "CoverMe",
                };
                let pop = Popover::new()
                    .scope(OverlayScope::Local)
                    .open(ctx.state.open)
                    .placement(placement)
                    .trigger(trigger)
                    .content(
                        Button::new(content_label)
                            .on_click(Callback::new(move |_| clicks.set(clicks.get() + 1)))
                            .key("tight-popup"),
                    );

                let host: Element = match ctx.props.kind {
                    TightKind::OneRowHStackBelow => HStack::new()
                        .height(Length::Px(1))
                        .child(pop)
                        .child(Spacer::new())
                        .key("tight-host"),
                    TightKind::StatusBarBelow => StatusBar::new()
                        .height(Length::Px(1))
                        .left(pop)
                        .right(Text::new("OK"))
                        .key("tight-host"),
                    TightKind::TightHorizontalHStackRight => HStack::new()
                        .width(Length::Px(10))
                        .height(Length::Px(1))
                        .child(pop)
                        .key("tight-host"),
                    TightKind::RoomyHorizontalHStackRight => HStack::new()
                        .width(Length::Px(22))
                        .height(Length::Px(1))
                        .child(pop)
                        .child(Spacer::new())
                        .key("tight-host"),
                };

                VStack::new()
                    .child(Spacer::new().height(Length::Px(3)))
                    .child(host)
                    .child(Spacer::new())
                    .into()
            }
        }

        let viewport = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 12,
        };

        // Cases where there is zero room beside the trigger: popup must NOT cover the
        // trigger, and clicking the trigger must toggle the popover closed (0 popup clicks).
        for kind in [
            TightKind::OneRowHStackBelow,
            TightKind::StatusBarBelow,
            TightKind::TightHorizontalHStackRight,
        ] {
            let popup_clicks = Rc::new(Cell::new(0));
            let mut backend = TestBackend::new_with_props(
                TightDemo,
                Props {
                    kind,
                    popup_clicks: Rc::clone(&popup_clicks),
                },
            );
            backend.set_viewport(viewport);
            backend.render();

            let trigger_rect = backend.rect_of_key(&Key::from("tight-trigger")).unwrap();
            let popup_rect = backend
                .rect_of_key(&Key::from("tight-popup"))
                .expect("tight host popup must stay mounted with an empty rect");
            assert!(
                popup_rect.is_empty(),
                "tight host popup with no side room must stay empty and not cover trigger: popup={popup_rect:?}, trigger={trigger_rect:?}"
            );
            let frame = backend.capture_frame().plain_text();
            assert!(
                frame.contains("Toggle"),
                "trigger must stay visible in tight host:\n{frame}"
            );

            let click_x = (trigger_rect.x + 2) as u16;
            let click_y = trigger_rect.y as u16;
            backend
                .send_mouse(MouseEvent {
                    x: click_x,
                    y: click_y,
                    kind: MouseKind::Down(MouseButton::Left),
                    mods: KeyMods::NONE,
                })
                .unwrap();
            backend
                .send_mouse(MouseEvent {
                    x: click_x,
                    y: click_y,
                    kind: MouseKind::Up(MouseButton::Left),
                    mods: KeyMods::NONE,
                })
                .unwrap();
            backend.render();

            assert_eq!(
                popup_clicks.get(),
                0,
                "clicking trigger must not be stolen by clamped popup"
            );
            assert!(
                !backend.state().open,
                "clicking trigger in tight host must still close the popover"
            );
        }

        // Case with room to the right of the trigger (16 cols available, content wants >16):
        // popup shrinks to fit beside the trigger without covering it.
        let popup_clicks = Rc::new(Cell::new(0));
        let mut roomy = TestBackend::new_with_props(
            TightDemo,
            Props {
                kind: TightKind::RoomyHorizontalHStackRight,
                popup_clicks: Rc::clone(&popup_clicks),
            },
        );
        roomy.set_viewport(viewport);
        roomy.render();
        let host_rect = roomy.rect_of_key(&Key::from("tight-host")).unwrap();
        let trigger_rect = roomy.rect_of_key(&Key::from("tight-trigger")).unwrap();
        let popup_rect = roomy
            .rect_of_key(&Key::from("tight-popup"))
            .expect("popup should shrink into available side space");
        assert!(
            !popup_rect.is_empty()
                && host_rect.contains_rect(&popup_rect)
                && popup_rect.intersection(&trigger_rect).is_empty(),
            "side popup must stay inside host without covering trigger: popup={popup_rect:?}, trigger={trigger_rect:?}, host={host_rect:?}"
        );
    }

    #[test]
    fn local_popover_handles_empty_scrolled_out_partly_scrolled_and_negative_coord_hosts() {
        use std::cell::Cell;
        use std::rc::Rc;

        use crate::callback::Callback;
        use crate::core::component::{Component, Context, Update};
        use crate::core::element::Key;
        use crate::core::event::{KeyMods, MouseButton, MouseEvent, MouseKind};
        use crate::style::Rect;
        use crate::test_backend::TestBackend;
        use crate::widgets::{Button, Frame, ScrollView, Spacer, Text, VStack};

        // 1. Trigger scrolled completely out (negative y) or partly scrolled in non-virtualized ScrollView.
        #[derive(Clone, PartialEq)]
        struct ScrollProps {
            offset: usize,
            trigger_h: u16,
            placement: PopoverPlacement,
            auto_flip: bool,
            clicks: Rc<Cell<usize>>,
        }

        struct ScrollDemo;

        impl Component for ScrollDemo {
            type Properties = ScrollProps;
            type State = ();
            type Message = ();

            fn create_state(&self, _: &ScrollProps) {}
            fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
                Update::none()
            }

            fn view(&self, ctx: &Context<Self>) -> Element {
                let clicks = Rc::clone(&ctx.props.clicks);
                let pop = Popover::new()
                    .scope(OverlayScope::Local)
                    .open(true)
                    .placement(ctx.props.placement)
                    .auto_flip(ctx.props.auto_flip)
                    .trigger(
                        Button::new("Trig")
                            .height(Length::Px(ctx.props.trigger_h))
                            .key("sv-trigger"),
                    )
                    .content(
                        Button::new("GhostPop")
                            .on_click(Callback::new(move |_| clicks.set(clicks.get() + 1)))
                            .key("sv-popup"),
                    );
                // Put the rows inside a single VStack child so the Popover remains mounted
                // with negative coordinates when scrolled above the ScrollView viewport.
                let mut rows = VStack::new().child(Text::new("Row 0")).child(pop);
                for i in 1..12 {
                    rows = rows.child(Text::new(format!("Row {i}")));
                }
                let sv = ScrollView::new()
                    .virtualize(false)
                    .border(true)
                    .width(Length::Px(24))
                    .height(Length::Px(7))
                    .offset(ctx.props.offset)
                    .child(rows);
                VStack::new()
                    .child(Spacer::new().height(Length::Px(2)))
                    .child(sv.key("sv-host"))
                    .child(Spacer::new())
                    .into()
            }
        }

        let viewport = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 16,
        };

        // 1a. Scrolled completely out above viewport (trigger y < 0): no panic, no stray paint, no hit.
        let clicks = Rc::new(Cell::new(0));
        let mut scrolled_out = TestBackend::new_with_props(
            ScrollDemo,
            ScrollProps {
                offset: 6,
                trigger_h: 1,
                placement: PopoverPlacement::BelowStart,
                auto_flip: true,
                clicks: Rc::clone(&clicks),
            },
        );
        scrolled_out.set_viewport(viewport);
        scrolled_out.render();
        let frame = scrolled_out.capture_frame().plain_text();
        assert!(
            !frame.contains("GhostPop"),
            "scrolled-out trigger must not paint ghost popover:\n{frame}"
        );
        let sv_rect = scrolled_out.rect_of_key(&Key::from("sv-host")).unwrap();
        for y in 0..viewport.h {
            for x in [2u16, (sv_rect.x + 2) as u16] {
                for kind in [
                    MouseKind::Down(MouseButton::Left),
                    MouseKind::Up(MouseButton::Left),
                ] {
                    scrolled_out
                        .send_mouse(MouseEvent {
                            x,
                            y,
                            kind,
                            mods: KeyMods::NONE,
                        })
                        .unwrap();
                }
            }
        }
        assert_eq!(
            clicks.get(),
            0,
            "scrolled-out popover must leave no hit target inside or outside host"
        );

        // 1b. Partly scrolled trigger (3-row trigger at content row 1..4, offset=2 -> top row clipped
        //     above ScrollView top edge, bottom 2 rows visible): AboveStart with auto_flip=false
        //     has 0 rows above (trigger_top < bounds_top must NOT wrap to u16::MAX!), so it must
        //     not cover the trigger; with auto_flip=true it flips cleanly below inside the viewport.
        let clicks_noflip = Rc::new(Cell::new(0));
        let mut partly_noflip = TestBackend::new_with_props(
            ScrollDemo,
            ScrollProps {
                offset: 2,
                trigger_h: 3,
                placement: PopoverPlacement::AboveStart,
                auto_flip: false,
                clicks: Rc::clone(&clicks_noflip),
            },
        );
        partly_noflip.set_viewport(viewport);
        partly_noflip.render();
        let trig_nf = partly_noflip.rect_of_key(&Key::from("sv-trigger")).unwrap();
        if let Some(pop_nf) = partly_noflip.rect_of_key(&Key::from("sv-popup")) {
            assert!(
                pop_nf.is_empty() || pop_nf.intersection(&trig_nf).is_empty(),
                "partly-scrolled AboveStart without flip must not wrap height or cover trigger: pop={pop_nf:?}, trig={trig_nf:?}"
            );
        }

        let clicks_part = Rc::new(Cell::new(0));
        let mut partly = TestBackend::new_with_props(
            ScrollDemo,
            ScrollProps {
                offset: 2,
                trigger_h: 3,
                placement: PopoverPlacement::AboveStart,
                auto_flip: true,
                clicks: Rc::clone(&clicks_part),
            },
        );
        partly.set_viewport(viewport);
        partly.render();
        let sv_rect = partly.rect_of_key(&Key::from("sv-host")).unwrap();
        let sv_inner = sv_rect.inner(true, crate::style::Padding::default());
        let trig_rect = partly.rect_of_key(&Key::from("sv-trigger")).unwrap();
        let pop_rect = partly
            .rect_of_key(&Key::from("sv-popup"))
            .expect("partly-visible trigger should still show local popup in remaining space");
        assert!(
            sv_inner.contains_rect(&pop_rect),
            "partly-scrolled popup must stay inside ScrollView viewport: pop={pop_rect:?}, sv_inner={sv_inner:?}"
        );
        assert!(
            pop_rect.intersection(&trig_rect).is_empty(),
            "partly-scrolled popup must not cover trigger: pop={pop_rect:?}, trig={trig_rect:?}"
        );

        // 2. Zero-size hosts (0x0 Frame and 2-row bordered Frame with 0-row inner rect).
        #[derive(Clone, PartialEq)]
        struct ZeroProps {
            border: bool,
            w: u16,
            h: u16,
            clicks: Rc<Cell<usize>>,
        }
        struct ZeroDemo;
        impl Component for ZeroDemo {
            type Properties = ZeroProps;
            type State = ();
            type Message = ();
            fn create_state(&self, _: &ZeroProps) {}
            fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
                Update::none()
            }
            fn view(&self, ctx: &Context<Self>) -> Element {
                let clicks = Rc::clone(&ctx.props.clicks);
                Frame::new()
                    .border(ctx.props.border)
                    .width(Length::Px(ctx.props.w))
                    .height(Length::Px(ctx.props.h))
                    .child(
                        Popover::new()
                            .scope(OverlayScope::Local)
                            .open(true)
                            .trigger(Button::new("Z"))
                            .content(
                                Button::new("ZeroPop")
                                    .on_click(Callback::new(move |_| clicks.set(clicks.get() + 1)))
                                    .key("zero-popup"),
                            ),
                    )
                    .into()
            }
        }

        for (border, w, h) in [(false, 0, 0), (true, 10, 2)] {
            let zclicks = Rc::new(Cell::new(0));
            let mut zero = TestBackend::new_with_props(
                ZeroDemo,
                ZeroProps {
                    border,
                    w,
                    h,
                    clicks: Rc::clone(&zclicks),
                },
            );
            zero.set_viewport(viewport);
            zero.render();
            let frame = zero.capture_frame().plain_text();
            assert!(
                !frame.contains("ZeroPop"),
                "zero-size host must not paint popup:\n{frame}"
            );
            for y in 0..4u16 {
                for x in 0..10u16 {
                    zero.send_mouse(MouseEvent {
                        x,
                        y,
                        kind: MouseKind::Down(MouseButton::Left),
                        mods: KeyMods::NONE,
                    })
                    .unwrap();
                }
            }
            assert_eq!(
                zclicks.get(),
                0,
                "zero-size host must leave no hit target for popup"
            );
        }
    }

    #[test]
    fn local_popover_bounds_follow_host_resize_and_scroll_with_memoized_subtrees() {
        use crate::core::component::{Component, Context, Update};
        use crate::core::element::Key;
        use crate::core::memo::Memo;
        use crate::style::Rect;
        use crate::test_backend::TestBackend;
        use crate::widgets::{Button, Frame, HStack, ScrollView, Spacer, Text, VStack};

        // 1. Resizing host Frame around a Memo-cached Local Popover updates its bounds and flip.
        struct ResizeState {
            host_w: u16,
            host_h: u16,
        }
        enum ResizeMsg {
            Resize(u16, u16),
        }
        struct MemoResizeDemo;

        impl Component for MemoResizeDemo {
            type Properties = ();
            type State = ResizeState;
            type Message = ResizeMsg;

            fn create_state(&self, _: &()) -> ResizeState {
                ResizeState {
                    host_w: 30,
                    host_h: 10,
                }
            }
            fn update(&mut self, msg: ResizeMsg, ctx: &mut Context<Self>) -> Update {
                match msg {
                    ResizeMsg::Resize(w, h) => {
                        ctx.state.host_w = w;
                        ctx.state.host_h = h;
                        Update::render()
                    }
                }
            }
            fn view(&self, ctx: &Context<Self>) -> Element {
                // Constant deps hash: the popover Element subtree is never rebuilt.
                let memo_popover = Memo::new(42).build(|| {
                    VStack::new()
                        .child(Spacer::new().height(Length::Px(4)))
                        .child(
                            Popover::new()
                                .scope(OverlayScope::Local)
                                .open(true)
                                .placement(PopoverPlacement::BelowStart)
                                .trigger(Button::new("Go").key("memo-trigger"))
                                .content(
                                    Frame::new()
                                        .border(true)
                                        .child(Text::new("MemoCard"))
                                        .key("memo-card"),
                                ),
                        )
                        .child(Spacer::new())
                });
                VStack::new()
                    .child(
                        HStack::new()
                            .height(Length::Px(ctx.state.host_h))
                            .child(
                                Frame::new()
                                    .border(true)
                                    .width(Length::Px(ctx.state.host_w))
                                    .height(Length::Px(ctx.state.host_h))
                                    .child(memo_popover)
                                    .key("memo-host"),
                            )
                            .child(Spacer::new()),
                    )
                    .child(Spacer::new())
                    .into()
            }
        }

        let mut resized = TestBackend::new(MemoResizeDemo);
        resized.set_viewport(Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 16,
        });
        resized.render();
        let trig1 = resized.rect_of_key(&Key::from("memo-trigger")).unwrap();
        let card1 = resized.rect_of_key(&Key::from("memo-card")).unwrap();
        assert!(
            !card1.is_empty() && card1.y == trig1.y + trig1.h as i16,
            "tall host should place memoized popover below trigger: card={card1:?}, trig={trig1:?}"
        );

        // Shrink host height from 10 to 7 (inner height 5 -> trigger at row 4 has 0 rows below, 4 above)
        // and width from 30 to 14 (inner width 12 -> card must clamp horizontally too).
        resized.dispatch(ResizeMsg::Resize(14, 7)).unwrap();
        resized.render();
        let host2 = resized
            .rect_of_key(&Key::from("memo-host"))
            .unwrap()
            .inner(true, crate::style::Padding::default());
        let trig2 = resized.rect_of_key(&Key::from("memo-trigger")).unwrap();
        let card2 = resized.rect_of_key(&Key::from("memo-card")).unwrap();
        assert!(
            !card2.is_empty() && card2.y + card2.h as i16 <= trig2.y && host2.contains_rect(&card2),
            "shrunk host must flip and clamp memoized popover: card={card2:?}, trig={trig2:?}, host={host2:?}"
        );

        // 2. Scrolling a ScrollView around a Memo-cached Local Popover updates its flip & visibility.
        struct ScrollState {
            offset: usize,
        }
        enum ScrollMsg {
            Scroll(usize),
        }
        struct MemoScrollDemo;

        impl Component for MemoScrollDemo {
            type Properties = ();
            type State = ScrollState;
            type Message = ScrollMsg;

            fn create_state(&self, _: &()) -> ScrollState {
                ScrollState { offset: 0 }
            }
            fn update(&mut self, msg: ScrollMsg, ctx: &mut Context<Self>) -> Update {
                match msg {
                    ScrollMsg::Scroll(offset) => {
                        ctx.state.offset = offset;
                        Update::render()
                    }
                }
            }
            fn view(&self, ctx: &Context<Self>) -> Element {
                let memo_item = Memo::new(99).build(|| {
                    Popover::new()
                        .scope(OverlayScope::Local)
                        .open(true)
                        .placement(PopoverPlacement::BelowStart)
                        .trigger(Button::new("Item").key("ms-trigger"))
                        .content(
                            Frame::new()
                                .border(true)
                                .child(Text::new("ScrollTip"))
                                .key("ms-card"),
                        )
                });
                let rows = VStack::new()
                    .child(Text::new("Top 0"))
                    .child(Text::new("Top 1"))
                    .child(Text::new("Top 2"))
                    .child(Text::new("Top 3"))
                    .child(memo_item)
                    .child(Text::new("Bot 0"))
                    .child(Text::new("Bot 1"))
                    .child(Text::new("Bot 2"))
                    .child(Text::new("Bot 3"))
                    .child(Text::new("Bot 4"));
                let sv = ScrollView::new()
                    .virtualize(false)
                    .border(true)
                    .width(Length::Px(24))
                    .height(Length::Px(7))
                    .offset(ctx.state.offset)
                    .child(rows)
                    .key("ms-host");
                VStack::new()
                    .child(
                        HStack::new()
                            .height(Length::Px(7))
                            .child(sv)
                            .child(Spacer::new()),
                    )
                    .child(Spacer::new())
                    .into()
            }
        }

        let mut scrolled = TestBackend::new(MemoScrollDemo);
        scrolled.set_viewport(Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 12,
        });
        scrolled.render();
        let sv_inner = scrolled
            .rect_of_key(&Key::from("ms-host"))
            .unwrap()
            .inner(true, crate::style::Padding::default());
        let t0 = scrolled.rect_of_key(&Key::from("ms-trigger")).unwrap();
        let c0 = scrolled.rect_of_key(&Key::from("ms-card")).unwrap();
        assert!(
            c0.y + c0.h as i16 <= t0.y && sv_inner.contains_rect(&c0),
            "at offset 0 trigger is on bottom row, memoized popover must flip above: card={c0:?}, trig={t0:?}, sv={sv_inner:?}"
        );

        // Scroll to offset 4: trigger moves to top row of ScrollView -> popover must flip below.
        scrolled.dispatch(ScrollMsg::Scroll(4)).unwrap();
        scrolled.render();
        let t1 = scrolled.rect_of_key(&Key::from("ms-trigger")).unwrap();
        let c1 = scrolled.rect_of_key(&Key::from("ms-card")).unwrap();
        assert!(
            c1.y >= t1.y + t1.h as i16 && sv_inner.contains_rect(&c1),
            "at offset 4 trigger is on top row, memoized popover must flip below: card={c1:?}, trig={t1:?}, sv={sv_inner:?}"
        );

        // Scroll to offset 6: trigger leaves viewport -> popover hides cleanly.
        scrolled.dispatch(ScrollMsg::Scroll(6)).unwrap();
        scrolled.render();
        assert!(
            !scrolled.capture_frame().plain_text().contains("ScrollTip"),
            "when memoized trigger scrolls out of view, popover must hide"
        );
    }

    #[test]
    fn root_portal_tall_context_menu_overhanging_viewport_remains_visible() {
        use crate::core::component::{Component, Context, Update};
        use crate::style::Rect;
        use crate::test_backend::TestBackend;
        use crate::widgets::{ContextMenu, ScrollView, Text, VStack};

        struct TallMenuDemo;

        impl Component for TallMenuDemo {
            type Properties = ();
            type State = ();
            type Message = ();

            fn create_state(&self, _: &()) {}
            fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
                Update::none()
            }
            fn view(&self, _: &Context<Self>) -> Element {
                let body = (0..40)
                    .map(|i| format!("Line {i}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                ScrollView::new()
                    .virtualize(false)
                    .offset(3)
                    .child(
                        VStack::new().child(
                            ContextMenu::new(Text::new(body))
                                .items(["Copy", "Paste"])
                                .open(true),
                        ),
                    )
                    .into()
            }
        }

        let mut backend = TestBackend::new(TallMenuDemo);
        backend.set_viewport(Rect {
            x: 0,
            y: 0,
            w: 30,
            h: 10,
        });
        backend.render();
        let frame = backend.capture_frame().plain_text();
        assert!(
            frame.contains("Copy") && frame.contains("Paste"),
            "RootPortal ContextMenu on tall overhanging trigger must stay visible:\n{frame}"
        );
    }

    #[test]
    fn local_popover_in_zstack_and_frame_title_content_remains_visible() {
        use crate::core::component::{Component, Context, Update};
        use crate::core::element::Key;
        use crate::style::Rect;
        use crate::test_backend::TestBackend;
        use crate::widgets::{Button, Canvas, Frame, PanView, Text, ZStack};

        // 1. ZStack inside Canvas (renderer does not clip ZStack).
        struct CanvasZStackDemo;
        impl Component for CanvasZStackDemo {
            type Properties = ();
            type State = ();
            type Message = ();
            fn create_state(&self, _: &()) {}
            fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
                Update::none()
            }
            fn view(&self, _: &Context<Self>) -> Element {
                Canvas::new()
                    .child_at(
                        Rect {
                            x: 2,
                            y: 1,
                            w: 8,
                            h: 1,
                        },
                        ZStack::new().child(
                            Popover::new()
                                .scope(OverlayScope::Local)
                                .open(true)
                                .placement(PopoverPlacement::BelowStart)
                                .trigger(Button::new("Btn"))
                                .content(Text::new("ZPop").key("z-pop")),
                        ),
                    )
                    .into()
            }
        }

        let mut z_backend = TestBackend::new(CanvasZStackDemo);
        z_backend.set_viewport(Rect {
            x: 0,
            y: 0,
            w: 30,
            h: 8,
        });
        z_backend.render();
        let z_rect = z_backend.rect_of_key(&Key::from("z-pop")).unwrap();
        assert!(
            !z_rect.is_empty() && z_rect.y == 2,
            "ZStack must not clip local popover: rect={z_rect:?}"
        );
        assert!(
            z_backend.capture_frame().plain_text().contains("ZPop"),
            "ZStack local popover must render visibly:\n{}",
            z_backend.capture_frame().plain_text()
        );

        // 2. ZStack inside PanView.
        struct PanZStackDemo;
        impl Component for PanZStackDemo {
            type Properties = ();
            type State = ();
            type Message = ();
            fn create_state(&self, _: &()) {}
            fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
                Update::none()
            }
            fn view(&self, _: &Context<Self>) -> Element {
                PanView::new()
                    .child(
                        ZStack::new().child(
                            Popover::new()
                                .scope(OverlayScope::Local)
                                .open(true)
                                .placement(PopoverPlacement::BelowStart)
                                .trigger(Button::new("PanBtn"))
                                .content(Text::new("PanZPop").key("pan-z-pop")),
                        ),
                    )
                    .into()
            }
        }

        let mut p_backend = TestBackend::new(PanZStackDemo);
        p_backend.set_viewport(Rect {
            x: 0,
            y: 0,
            w: 30,
            h: 8,
        });
        p_backend.render();
        assert!(
            p_backend.capture_frame().plain_text().contains("PanZPop"),
            "PanView + ZStack local popover must render visibly:\n{}",
            p_backend.capture_frame().plain_text()
        );

        // 3. Frame::title_content (renderer clips to union of header and content).
        struct TitleContentDemo;
        impl Component for TitleContentDemo {
            type Properties = ();
            type State = ();
            type Message = ();
            fn create_state(&self, _: &()) {}
            fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
                Update::none()
            }
            fn view(&self, _: &Context<Self>) -> Element {
                Frame::new()
                    .border(true)
                    .title_content(
                        Popover::new()
                            .scope(OverlayScope::Local)
                            .open(true)
                            .placement(PopoverPlacement::BelowStart)
                            .trigger(Button::new("Menu"))
                            .content(Text::new("TitlePop").key("title-pop")),
                    )
                    .into()
            }
        }

        let mut t_backend = TestBackend::new(TitleContentDemo);
        t_backend.set_viewport(Rect {
            x: 0,
            y: 0,
            w: 30,
            h: 8,
        });
        t_backend.render();
        let t_rect = t_backend.rect_of_key(&Key::from("title-pop")).unwrap();
        assert!(
            !t_rect.is_empty(),
            "Frame::title_content local popover must have non-empty rect: {t_rect:?}"
        );
        assert!(
            t_backend.capture_frame().plain_text().contains("TitlePop"),
            "Frame::title_content local popover must render visibly:\n{}",
            t_backend.capture_frame().plain_text()
        );
    }

    #[test]
    fn local_popover_zero_size_trigger_and_caret_anchor_area_open_inside_host() {
        use crate::core::component::{Component, Context, Update};
        use crate::core::element::Key;
        use crate::style::Rect;
        use crate::test_backend::TestBackend;
        use crate::widgets::{Frame, Spacer, Text};

        #[derive(Clone, Copy, PartialEq, Eq)]
        enum ZeroTriggerKind {
            ZeroByOne,
            FourByZero,
            ZeroByZero,
            CaretAnchorArea,
        }

        #[derive(Clone, Copy, PartialEq, Eq)]
        struct Props {
            kind: ZeroTriggerKind,
        }

        struct ZeroTriggerDemo;

        impl Component for ZeroTriggerDemo {
            type Properties = Props;
            type State = ();
            type Message = ();

            fn create_state(&self, _: &Props) {}
            fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
                Update::none()
            }
            fn view(&self, ctx: &Context<Self>) -> Element {
                let mut pop = Popover::new()
                    .scope(OverlayScope::Local)
                    .open(true)
                    .min_trigger_width(false)
                    .placement(PopoverPlacement::BelowStart)
                    .content(Text::new("ZeroOk").key("zero-pop"));
                let trig_rect = match ctx.props.kind {
                    ZeroTriggerKind::ZeroByOne => {
                        pop = pop.trigger(Spacer::new());
                        Rect {
                            x: 2,
                            y: 1,
                            w: 0,
                            h: 1,
                        }
                    }
                    ZeroTriggerKind::FourByZero => {
                        pop = pop.trigger(Spacer::new());
                        Rect {
                            x: 2,
                            y: 1,
                            w: 4,
                            h: 0,
                        }
                    }
                    ZeroTriggerKind::ZeroByZero => {
                        pop = pop.trigger(Spacer::new());
                        Rect {
                            x: 2,
                            y: 1,
                            w: 0,
                            h: 0,
                        }
                    }
                    ZeroTriggerKind::CaretAnchorArea => {
                        pop = pop.trigger(Text::new("Hello world")).anchor_area(Rect {
                            x: 5,
                            y: 0,
                            w: 0,
                            h: 1,
                        });
                        Rect {
                            x: 2,
                            y: 1,
                            w: 11,
                            h: 1,
                        }
                    }
                };
                Frame::new()
                    .border(true)
                    .child(crate::widgets::Canvas::new().child_at(trig_rect, pop))
                    .into()
            }
        }

        for kind in [
            ZeroTriggerKind::ZeroByOne,
            ZeroTriggerKind::FourByZero,
            ZeroTriggerKind::ZeroByZero,
            ZeroTriggerKind::CaretAnchorArea,
        ] {
            let mut backend = TestBackend::new_with_props(ZeroTriggerDemo, Props { kind });
            backend.set_viewport(Rect {
                x: 0,
                y: 0,
                w: 30,
                h: 8,
            });
            backend.render();
            let rect = backend.rect_of_key(&Key::from("zero-pop")).unwrap();
            assert!(
                !rect.is_empty(),
                "zero-size trigger must still open inside host: rect={rect:?}"
            );
            assert!(
                backend.capture_frame().plain_text().contains("ZeroOk"),
                "zero-size trigger popup must render visibly:\n{}",
                backend.capture_frame().plain_text()
            );
        }
    }

    #[test]
    fn local_popover_scrolled_out_keeps_mounted_input_and_focus_while_clipping_hits() {
        use crate::core::component::{Component, Context, Update};
        use crate::core::element::Key;
        use crate::core::event::{KeyCode, KeyEvent, KeyMods};
        use crate::style::Rect;
        use crate::test_backend::TestBackend;
        use crate::widgets::{Button, Input, InputEvent, ScrollView, Text, VStack};

        struct State {
            offset: usize,
            draft: String,
        }
        enum Msg {
            Scroll(usize),
            Draft(String),
        }
        struct ScrolledInputDemo;

        impl Component for ScrolledInputDemo {
            type Properties = ();
            type State = State;
            type Message = Msg;

            fn create_state(&self, _: &()) -> State {
                State {
                    offset: 0,
                    draft: String::new(),
                }
            }
            fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
                match msg {
                    Msg::Scroll(offset) => ctx.state.offset = offset,
                    Msg::Draft(value) => ctx.state.draft = value,
                }
                Update::render()
            }
            fn view(&self, ctx: &Context<Self>) -> Element {
                let pop = Popover::new()
                    .scope(OverlayScope::Local)
                    .open(true)
                    .placement(PopoverPlacement::BelowStart)
                    .trigger(Button::new("Edit").key("edit-trig"))
                    .content(
                        Input::new(ctx.state.draft.clone())
                            .width(Length::Px(16))
                            .on_change(
                                ctx.link()
                                    .callback(|ev: InputEvent| Msg::Draft(ev.value.to_string())),
                            )
                            .key("draft"),
                    );
                // Spacers below the trigger paint nothing so the local Input popup is visible
                // below the trigger while giving the ScrollView content to scroll through.
                let mut rows = VStack::new()
                    .child(Text::new("Header"))
                    .child(pop)
                    .child(crate::widgets::Spacer::new().height(Length::Px(4)));
                for i in 0..10 {
                    rows = rows.child(Text::new(format!("Row {i}")));
                }
                ScrollView::new()
                    .virtualize(false)
                    .border(true)
                    .offset(ctx.state.offset)
                    .child(rows)
                    .into()
            }
        }

        let mut backend = TestBackend::new(ScrolledInputDemo);
        backend.set_viewport(Rect {
            x: 0,
            y: 0,
            w: 30,
            h: 8,
        });
        backend.render();

        assert!(backend.focus_key(&Key::from("draft")));
        backend.render();
        for ch in "hello".chars() {
            backend
                .send_key(KeyEvent::new(KeyCode::Char(ch), KeyMods::NONE))
                .unwrap();
            backend.render();
        }
        assert_eq!(backend.state().draft, "hello");
        assert!(backend.capture_frame().plain_text().contains("hello"));

        // Scroll by 2 so only the trigger leaves the top of the ScrollView.
        backend.dispatch(Msg::Scroll(2)).unwrap();
        backend.render();
        assert!(
            backend.focused().is_some(),
            "scrolling trigger out must keep focused input mounted"
        );
        assert_eq!(backend.focused_key(), Some(&Key::from("draft")));
        for ch in "XY".chars() {
            backend
                .send_key(KeyEvent::new(KeyCode::Char(ch), KeyMods::NONE))
                .unwrap();
            backend.render();
        }
        assert_eq!(backend.state().draft, "helloXY");

        // Scroll back to 0: value must be "helloXY".
        backend.dispatch(Msg::Scroll(0)).unwrap();
        backend.render();
        let frame = backend.capture_frame().plain_text();
        assert!(
            frame.contains("helloXY"),
            "typing while trigger was scrolled out must survive:\n{frame}"
        );
    }

    #[test]
    fn local_popover_clips_to_animated_effect_scope_drag_source_and_drop_target() {
        use crate::core::component::{Component, Context, Update};
        use crate::core::element::Key;
        use crate::style::Rect;
        use crate::test_backend::TestBackend;
        use crate::widgets::{Animated, Button, Canvas, DragSource, DropTarget, EffectScope, Text};

        #[derive(Clone, Copy, PartialEq, Eq)]
        enum WrapperKind {
            Animated,
            EffectScope,
            DragSource,
            DropTarget,
        }

        #[derive(Clone, Copy, PartialEq, Eq)]
        struct Props {
            kind: WrapperKind,
        }

        struct WrapperDemo;

        impl Component for WrapperDemo {
            type Properties = Props;
            type State = ();
            type Message = ();

            fn create_state(&self, _: &Props) {}
            fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
                Update::none()
            }
            fn view(&self, ctx: &Context<Self>) -> Element {
                // Placed at y=2..7 inside a 30×10 Canvas with NO inner clipping container.
                // Without the wrapper's own clip, AboveStart places WrapPop at y=1 (clipped
                // away by the wrapper). With the clip, it flips below to y=3 and shows.
                let pop: Element = Popover::new()
                    .scope(OverlayScope::Local)
                    .open(true)
                    .placement(PopoverPlacement::AboveStart)
                    .trigger(Button::new("Go").key("w-trig"))
                    .content(Text::new("WrapPop").key("w-pop"))
                    .into();
                let wrapped: Element = match ctx.props.kind {
                    WrapperKind::Animated => Animated::new(pop).key("w-host"),
                    WrapperKind::EffectScope => EffectScope::new().child(pop).key("w-host"),
                    WrapperKind::DragSource => DragSource::new().child(pop).key("w-host"),
                    WrapperKind::DropTarget => DropTarget::new().child(pop).key("w-host"),
                };
                Canvas::new()
                    .child_at(
                        Rect {
                            x: 0,
                            y: 2,
                            w: 20,
                            h: 5,
                        },
                        wrapped,
                    )
                    .into()
            }
        }

        for kind in [
            WrapperKind::Animated,
            WrapperKind::EffectScope,
            WrapperKind::DragSource,
            WrapperKind::DropTarget,
        ] {
            let mut backend = TestBackend::new_with_props(WrapperDemo, Props { kind });
            backend.set_viewport(Rect {
                x: 0,
                y: 0,
                w: 30,
                h: 10,
            });
            backend.render();
            let host = backend.rect_of_key(&Key::from("w-host")).unwrap();
            let trig = backend.rect_of_key(&Key::from("w-trig")).unwrap();
            let pop = backend.rect_of_key(&Key::from("w-pop")).unwrap();
            assert!(
                !pop.is_empty() && host.contains_rect(&pop) && pop.y >= trig.y + trig.h as i16,
                "local popover must flip inside clipping wrapper: pop={pop:?}, trig={trig:?}, host={host:?}"
            );
            assert!(
                backend.capture_frame().plain_text().contains("WrapPop"),
                "wrapped local popover must render visibly:\n{}",
                backend.capture_frame().plain_text()
            );
        }
    }

    #[test]
    fn local_popover_beside_full_width_list_and_input_matches_main_placement() {
        use crate::core::component::{Component, Context, Update};
        use crate::core::element::Key;
        use crate::style::Rect;
        use crate::test_backend::TestBackend;
        use crate::widgets::{Button, Frame, Input, List, ListItem, Spacer, Text, VStack};

        #[derive(Clone, Copy, PartialEq, Eq)]
        enum TriggerKind {
            List,
            Input,
        }

        #[derive(Clone, Copy, PartialEq, Eq)]
        struct Props {
            trigger: TriggerKind,
            placement: PopoverPlacement,
        }

        struct FullWidthTriggerDemo;

        impl Component for FullWidthTriggerDemo {
            type Properties = Props;
            type State = ();
            type Message = ();

            fn create_state(&self, _: &Props) {}
            fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
                Update::none()
            }

            fn view(&self, ctx: &Context<Self>) -> Element {
                let trigger: Element = match ctx.props.trigger {
                    TriggerKind::List => List::new()
                        .items(["item 0", "item 1", "item 2", "item 3"].map(ListItem::new))
                        .height(Length::Px(4))
                        .into(),
                    TriggerKind::Input => Input::new("draft").into(),
                };
                let pop = Popover::new()
                    .scope(OverlayScope::Local)
                    .open(true)
                    .min_trigger_width(false)
                    .placement(ctx.props.placement)
                    .trigger(trigger)
                    .content(
                        Frame::new()
                            .border(true)
                            .width(Length::Px(14))
                            .height(Length::Px(4))
                            .child(Button::new("Apply"))
                            .key("side-pop"),
                    );
                VStack::new()
                    .child(Text::new("Title"))
                    .child(pop)
                    .child(Spacer::new())
                    .into()
            }
        }

        // Expected rects match da5b3b71 on a 34×10 viewport:
        // RightStart flips to LeftStart and clamps to x=0; LeftStart flips to RightStart and clamps to x=20.
        let cases = [
            (
                TriggerKind::List,
                PopoverPlacement::RightStart,
                Rect {
                    x: 0,
                    y: 1,
                    w: 14,
                    h: 4,
                },
            ),
            (
                TriggerKind::List,
                PopoverPlacement::LeftStart,
                Rect {
                    x: 20,
                    y: 1,
                    w: 14,
                    h: 4,
                },
            ),
            (
                TriggerKind::Input,
                PopoverPlacement::RightStart,
                Rect {
                    x: 0,
                    y: 1,
                    w: 14,
                    h: 4,
                },
            ),
            (
                TriggerKind::Input,
                PopoverPlacement::LeftStart,
                Rect {
                    x: 20,
                    y: 1,
                    w: 14,
                    h: 4,
                },
            ),
        ];

        for (trigger, placement, expected) in cases {
            let mut backend =
                TestBackend::new_with_props(FullWidthTriggerDemo, Props { trigger, placement });
            backend.set_viewport(Rect {
                x: 0,
                y: 0,
                w: 34,
                h: 10,
            });
            backend.render();
            let actual = backend.rect_of_key(&Key::from("side-pop")).unwrap();
            assert_eq!(
                actual, expected,
                "full-width trigger {placement:?} must match da5b3b71"
            );
            let frame = backend.capture_frame().plain_text();
            assert!(
                frame.contains("Apply"),
                "full-width trigger {placement:?} popup must render visibly:\n{frame}"
            );
        }
    }

    #[test]
    fn nested_local_popover_inside_hidden_local_popover_stays_hidden_and_never_steals_clicks() {
        use std::cell::Cell;
        use std::rc::Rc;

        use crate::callback::Callback;
        use crate::core::component::{Component, Context, Update};
        use crate::core::element::Key;
        use crate::core::event::{KeyMods, MouseButton, MouseEvent, MouseKind};
        use crate::style::Rect;
        use crate::test_backend::TestBackend;
        use crate::widgets::{Button, HStack, Spacer, VStack};

        #[derive(Clone, PartialEq)]
        struct Props {
            toggle_clicks: Rc<Cell<usize>>,
            nested_clicks: Rc<Cell<usize>>,
        }

        struct NestedHiddenDemo;

        impl Component for NestedHiddenDemo {
            type Properties = Props;
            type State = ();
            type Message = ();

            fn create_state(&self, _: &Props) {}
            fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
                Update::none()
            }

            fn view(&self, ctx: &Context<Self>) -> Element {
                let toggle_clicks = Rc::clone(&ctx.props.toggle_clicks);
                let nested_clicks = Rc::clone(&ctx.props.nested_clicks);
                let inner = Popover::new()
                    .scope(OverlayScope::Local)
                    .open(true)
                    .placement(PopoverPlacement::BelowStart)
                    .trigger(Button::new("Inner"))
                    .content(
                        Button::new("NESTED")
                            .on_click(Callback::new(move |_| {
                                nested_clicks.set(nested_clicks.get() + 1);
                            }))
                            .key("nested-pop"),
                    );
                let outer = Popover::new()
                    .scope(OverlayScope::Local)
                    .open(true)
                    .placement(PopoverPlacement::RightStart)
                    .trigger(
                        Button::new("Toggle")
                            .on_click(Callback::new(move |_| {
                                toggle_clicks.set(toggle_clicks.get() + 1);
                            }))
                            .key("outer-trigger"),
                    )
                    .content(inner);
                VStack::new()
                    .child(
                        HStack::new()
                            .width(Length::Px(10))
                            .height(Length::Px(1))
                            .child(outer),
                    )
                    .child(Spacer::new())
                    .into()
            }
        }

        let toggle_clicks = Rc::new(Cell::new(0));
        let nested_clicks = Rc::new(Cell::new(0));
        let mut backend = TestBackend::new_with_props(
            NestedHiddenDemo,
            Props {
                toggle_clicks: Rc::clone(&toggle_clicks),
                nested_clicks: Rc::clone(&nested_clicks),
            },
        );
        backend.set_viewport(Rect {
            x: 0,
            y: 0,
            w: 30,
            h: 8,
        });
        backend.render();

        let trig = backend.rect_of_key(&Key::from("outer-trigger")).unwrap();
        assert_eq!(
            trig.w, 10,
            "outer trigger should fill all 10 cells: {trig:?}"
        );
        let frame = backend.capture_frame().plain_text();
        assert!(
            frame.contains("Toggle") && !frame.contains("NESTED"),
            "nested popup inside hidden outer popup must not paint over trigger:\n{frame}"
        );

        // Click every single one of the 10 trigger cells (first press focuses Toggle;
        // subsequent presses fire its click callback, or focus it first so all 10 fire).
        assert!(backend.focus_key(&Key::from("outer-trigger")));
        backend.render();
        for dx in 0..10u16 {
            let x = (trig.x as u16) + dx;
            let y = trig.y as u16;
            backend
                .send_mouse(MouseEvent {
                    x,
                    y,
                    kind: MouseKind::Down(MouseButton::Left),
                    mods: KeyMods::NONE,
                })
                .unwrap();
            backend
                .send_mouse(MouseEvent {
                    x,
                    y,
                    kind: MouseKind::Up(MouseButton::Left),
                    mods: KeyMods::NONE,
                })
                .unwrap();
            backend.render();
        }
        assert_eq!(
            nested_clicks.get(),
            0,
            "nested hidden button must get 0 clicks"
        );
        assert_eq!(
            toggle_clicks.get(),
            10,
            "all 10 trigger cells must click Toggle"
        );
    }

    #[test]
    fn tab_skips_hidden_local_popover_content_unless_focus_is_already_inside() {
        use std::cell::Cell;
        use std::rc::Rc;

        use crate::callback::Callback;
        use crate::core::component::{Component, Context, Update};
        use crate::core::element::Key;
        use crate::core::event::{KeyCode, KeyEvent, KeyMods};
        use crate::style::Rect;
        use crate::test_backend::TestBackend;
        use crate::widgets::{Button, HStack, Spacer, VStack};

        #[derive(Clone, PartialEq)]
        struct Props {
            hidden_clicks: Rc<Cell<usize>>,
        }

        struct TabHiddenDemo;

        impl Component for TabHiddenDemo {
            type Properties = Props;
            type State = ();
            type Message = ();

            fn create_state(&self, _: &Props) {}
            fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
                Update::none()
            }

            fn view(&self, ctx: &Context<Self>) -> Element {
                let hidden_clicks = Rc::clone(&ctx.props.hidden_clicks);
                let pop = Popover::new()
                    .scope(OverlayScope::Local)
                    .open(true)
                    .placement(PopoverPlacement::BelowStart)
                    .trigger(Button::new("Trigger").key("tab-trigger"))
                    .content(
                        Button::new("HiddenAction")
                            .on_click(Callback::new(move |_| {
                                hidden_clicks.set(hidden_clicks.get() + 1);
                            }))
                            .key("hidden-btn"),
                    );
                VStack::new()
                    .child(HStack::new().height(Length::Px(1)).child(pop))
                    .child(Button::new("Next").key("tab-next"))
                    .child(Spacer::new())
                    .into()
            }
        }

        let hidden_clicks = Rc::new(Cell::new(0));
        let mut backend = TestBackend::new_with_props(
            TabHiddenDemo,
            Props {
                hidden_clicks: Rc::clone(&hidden_clicks),
            },
        );
        backend.set_viewport(Rect {
            x: 0,
            y: 0,
            w: 30,
            h: 8,
        });
        backend.render();

        // Tab from trigger skips hidden local popover content and lands on Next.
        assert!(backend.focus_key(&Key::from("tab-trigger")));
        backend.render();
        backend
            .send_key(KeyEvent::new(KeyCode::Tab, KeyMods::NONE))
            .unwrap();
        backend.render();
        assert_eq!(
            backend.focused_key(),
            Some(&Key::from("tab-next")),
            "Tab must skip empty-rect local popover content"
        );
        // Pressing Enter runs Next, never the hidden button.
        backend
            .send_key(KeyEvent::new(KeyCode::Enter, KeyMods::NONE))
            .unwrap();
        backend.render();
        assert_eq!(hidden_clicks.get(), 0);

        // Shift+Tab from Next goes directly back to trigger.
        backend
            .send_key(KeyEvent::new(KeyCode::BackTab, KeyMods::SHIFT))
            .unwrap();
        backend.render();
        assert_eq!(
            backend.focused_key(),
            Some(&Key::from("tab-trigger")),
            "BackTab must also skip empty-rect local popover content"
        );

        // If focus is already inside the hidden content, it is preserved and Tab leaves cleanly.
        assert!(backend.focus_key(&Key::from("hidden-btn")));
        backend.render();
        assert_eq!(backend.focused_key(), Some(&Key::from("hidden-btn")));
        backend
            .send_key(KeyEvent::new(KeyCode::Tab, KeyMods::NONE))
            .unwrap();
        backend.render();
        assert_eq!(
            backend.focused_key(),
            Some(&Key::from("tab-next")),
            "Tab from already-focused hidden content should advance to the next control"
        );
    }

    #[test]
    fn local_popover_on_trigger_overhanging_both_top_and_bottom_stays_visible() {
        use super::layout::resolve_popover_rect;
        use crate::core::component::{Component, Context, Update};
        use crate::core::element::Key;
        use crate::style::Rect;
        use crate::test_backend::TestBackend;
        use crate::widgets::{Frame, ScrollView, Text};

        struct TallTriggerDemo;

        impl Component for TallTriggerDemo {
            type Properties = PopoverPlacement;
            type State = ();
            type Message = ();

            fn create_state(&self, _: &PopoverPlacement) {}
            fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
                Update::none()
            }

            fn view(&self, ctx: &Context<Self>) -> Element {
                let trigger_text = (0..30)
                    .map(|i| format!("line {i:02}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                let pop = Popover::new()
                    .scope(OverlayScope::Local)
                    .open(true)
                    .placement(ctx.props)
                    .trigger(Text::new(trigger_text).key("tall-trigger"))
                    .content(Frame::new().child(Text::new("Popup")).key("tall-popup"));
                ScrollView::new().offset(3).child(pop).into()
            }
        }

        // Exact da5b3b71 reference rects for the same 30-line trigger at y=-3 in a 29x8 host
        // (ScrollView content_rect on a 30x8 viewport reserves 1 col for its scrollbar).
        let host = Rect {
            x: 0,
            y: 0,
            w: 29,
            h: 8,
        };
        let trigger = Rect {
            x: 0,
            y: -3,
            w: 7,
            h: 30,
        };
        let content_el: Element = Frame::new().child(Text::new("Popup")).into();
        let main_below = resolve_popover_rect(
            &Popover::new()
                .placement(PopoverPlacement::BelowStart)
                .content(content_el.clone()),
            trigger,
            host,
        );
        let main_above = resolve_popover_rect(
            &Popover::new()
                .placement(PopoverPlacement::AboveStart)
                .content(content_el),
            trigger,
            host,
        );
        assert_eq!(
            main_below,
            Rect {
                x: 0,
                y: 0,
                w: 7,
                h: 3,
            }
        );
        assert_eq!(
            main_above,
            Rect {
                x: 0,
                y: 0,
                w: 7,
                h: 3,
            }
        );

        // Local scope floors side spaces at 0 so BelowStart/BelowEnd stay below (clamped to
        // the bottom edge, y = 8 - 3 = 5) while AboveStart stays at the top edge (y = 0,
        // identical to da5b3b71). None of them may shrink to height 0 and disappear.
        for (placement, expected) in [
            (
                PopoverPlacement::BelowStart,
                Rect {
                    x: 0,
                    y: 5,
                    w: 7,
                    h: 3,
                },
            ),
            (
                PopoverPlacement::AboveStart,
                Rect {
                    x: 0,
                    y: 0,
                    w: 7,
                    h: 3,
                },
            ),
            (
                PopoverPlacement::BelowEnd,
                Rect {
                    x: 0,
                    y: 5,
                    w: 7,
                    h: 3,
                },
            ),
        ] {
            let mut backend = TestBackend::new_with_props(TallTriggerDemo, placement);
            backend.set_viewport(Rect {
                x: 0,
                y: 0,
                w: 30,
                h: 8,
            });
            backend.render();

            let rect = backend
                .rect_of_key(&Key::from("tall-popup"))
                .unwrap_or_else(|| panic!("popup missing for {placement:?}"));
            assert_eq!(
                rect, expected,
                "overhanging tall trigger must keep {placement:?} popup visible"
            );
            let frame = backend.capture_frame().plain_text();
            assert!(
                frame.contains("Popup"),
                "popup text must paint for {placement:?}:\n{frame}"
            );
        }
    }

    #[test]
    fn auto_focus_skips_hidden_local_popover_content() {
        use std::cell::Cell;
        use std::rc::Rc;

        use crate::app::{App, FocusPolicy};
        use crate::callback::Callback;
        use crate::core::component::{Component, Context, Update};
        use crate::core::element::Key;
        use crate::core::event::{KeyCode, KeyEvent, KeyMods};
        use crate::style::Rect;
        use crate::test_backend::TestBackend;
        use crate::widgets::{Button, HStack, Spacer, Text, VStack};

        #[derive(Clone, PartialEq)]
        struct Props {
            tab_stop: bool,
            clicks: Rc<Cell<usize>>,
        }

        struct AutoFocusHiddenDemo;

        impl Component for AutoFocusHiddenDemo {
            type Properties = Props;
            type State = u16;
            type Message = u16;

            fn create_state(&self, _: &Props) -> u16 {
                1
            }
            fn update(&mut self, height: u16, ctx: &mut Context<Self>) -> Update {
                ctx.state = height;
                Update::full()
            }

            fn view(&self, ctx: &Context<Self>) -> Element {
                let clicks = Rc::clone(&ctx.props.clicks);
                let pop = Popover::new()
                    .scope(OverlayScope::Local)
                    .open(true)
                    .placement(PopoverPlacement::BelowStart)
                    .trigger(Text::new("Trigger"))
                    .content(
                        Button::new("HiddenAuto")
                            .tab_stop(ctx.props.tab_stop)
                            .on_click(Callback::new(move |_| {
                                clicks.set(clicks.get() + 1);
                            }))
                            .key("hidden-auto"),
                    );
                VStack::new()
                    .child(HStack::new().height(Length::Px(ctx.state)).child(pop))
                    .child(Spacer::new())
                    .into()
            }
        }

        for tab_stop in [true, false] {
            let clicks = Rc::new(Cell::new(0));
            let mut backend = TestBackend::new_with_app_and_viewport(
                App::new().focus_policy(FocusPolicy::Auto),
                AutoFocusHiddenDemo,
                Props {
                    tab_stop,
                    clicks: Rc::clone(&clicks),
                },
                Rect {
                    x: 0,
                    y: 0,
                    w: 30,
                    h: 8,
                },
            );
            backend.render();

            assert_eq!(
                backend.focused_key(),
                None,
                "FocusPolicy::Auto must not focus hidden local popover content (tab_stop={tab_stop})"
            );
            backend
                .send_key(KeyEvent::new(KeyCode::Enter, KeyMods::NONE))
                .unwrap();
            backend.render();
            assert_eq!(
                clicks.get(),
                0,
                "Enter must not activate hidden local popover content (tab_stop={tab_stop})"
            );

            // Once the host has room and the popup is visible, Auto focus picks it up.
            backend.dispatch(5).unwrap();
            backend.render();
            assert_eq!(
                backend.focused_key(),
                Some(&Key::from("hidden-auto")),
                "visible local popover content should receive Auto focus (tab_stop={tab_stop})"
            );
            backend
                .send_key(KeyEvent::new(KeyCode::Enter, KeyMods::NONE))
                .unwrap();
            backend.render();
            assert_eq!(clicks.get(), 1);
        }
    }
}
