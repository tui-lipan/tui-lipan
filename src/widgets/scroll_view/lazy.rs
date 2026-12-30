//! Build a bounded range in a nested scope. Layout can move this range
//! during a scroll-only frame without asking the application to rebuild.
use std::{cell::RefCell, ops::Range, rc::Rc};

use super::{Element, ElementKind, Key, ScrollRequest, ScrollTarget, ScrollView};
use crate::layout::stack::ScrollContentLayout;
use crate::runtime::FocusRequest;
use crate::{Component, Context, Update};

pub(super) type KeyIndex = Box<dyn Fn(&Key) -> Option<usize>>;

pub(crate) struct Source {
    // Let the linker discard the component implementation in applications
    // that only construct ordinary ScrollViews.
    pub(crate) expand: fn(Rc<Source>, Element) -> Element,
    count: usize,
    key: Box<dyn Fn(usize) -> Key>,
    index_of: Option<KeyIndex>,
    build: Box<dyn Fn(usize) -> Element>,
}

impl Source {
    pub(super) fn new(
        count: usize,
        key: impl Fn(usize) -> Key + 'static,
        index_of: Option<KeyIndex>,
        build: impl Fn(usize) -> Element + 'static,
    ) -> Rc<Self> {
        Rc::new(Self {
            expand: Self::component,
            count,
            key: Box::new(key),
            index_of,
            build: Box::new(build),
        })
    }

    fn component(self: Rc<Self>, template: Element) -> Element {
        crate::child(
            || LazyRows,
            Props {
                template: Rc::new(template),
                source: self,
            },
        )
    }

    pub(super) fn matches(&self, index: usize, key: &Key) -> bool {
        index < self.count && (self.key)(index) == *key
    }

    pub(super) fn find(&self, key: &Key, hint: usize) -> Option<usize> {
        if self.matches(hint, key) {
            return Some(hint);
        }
        if let Some(index_of) = &self.index_of {
            let index = index_of(key)?;
            return self.matches(index, key).then_some(index);
        }
        (0..self.count).find(|&i| (self.key)(i) == *key)
    }
}

#[derive(Clone)]
struct Props {
    template: Rc<Element>,
    source: Rc<Source>,
}

impl PartialEq for Props {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.template, &other.template)
    }
}

#[derive(Default)]
struct Position {
    range: Range<usize>,
    anchor: Option<(usize, Key)>,
    target: Option<ScrollTarget>,
    request: Option<ScrollRequest>,
    offset: Option<usize>,
    tail: bool,
    live_offset: usize,
    next: Option<Seek>,
    request_pending: bool,
    restore: Option<(usize, super::RememberedScrollAnchor)>,
}

#[derive(Clone, Copy)]
struct Seek {
    index: usize,
    delta: isize,
    tail: bool,
    above: bool,
    below: bool,
}

impl Position {
    fn navigation(&self, sv: &ScrollView, source: &Source, stride: usize) -> Option<usize> {
        if sv.scroll_request != self.request {
            match sv.scroll_request {
                Some(ScrollRequest::Top) => return Some(0),
                Some(ScrollRequest::Bottom) => return Some(source.count),
                _ => {}
            }
        }
        if let Some(offset) = sv.offset
            && sv.offset != self.offset
            && offset != self.live_offset
            && (!self.range.is_empty() || sv.scroll_target.is_none())
        {
            return Some(offset / stride);
        }
        if sv.scroll_target == self.target && !self.range.is_empty() {
            return None;
        }
        match sv.scroll_target.as_ref()? {
            ScrollTarget::Top => Some(0),
            ScrollTarget::Bottom => Some(source.count),
            ScrollTarget::Key(k) | ScrollTarget::KeyOffset { key: k, .. } => {
                source.find(k, self.range.start)
            }
        }
    }
}

struct LazyRows;

impl Component for LazyRows {
    type Properties = Props;
    type State = Rc<RefCell<Position>>;
    type Message = std::convert::Infallible;

    fn create_state(&self, _: &Props) -> Self::State {
        Default::default()
    }

    fn update(&mut self, msg: Self::Message, _: &mut Context<Self>) -> Update {
        match msg {}
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let mut element = (*ctx.props.template).clone();
        let ElementKind::ScrollView(sv) = &mut element.kind else {
            unreachable!()
        };
        let source = &ctx.props.source;
        let stride = usize::from(sv.estimated_child_height.max(1)) + usize::from(sv.props.gap);
        let mut position = ctx.state.borrow_mut();
        let focus = match &*ctx.env().focus_request.borrow() {
            Some(FocusRequest::Key(key)) => source
                .find(key, position.range.start)
                .map(|i| (i, key.clone())),
            _ => None,
        };
        let count = source.count;
        let height = usize::from(ctx.viewport().h.max(1));
        let resume = position.next.take();
        let jump = resume
            .map(|seek| seek.index)
            .or_else(|| position.restore.as_ref().map(|(index, _)| *index))
            .or_else(|| focus.as_ref().map(|(i, _)| *i))
            .or_else(|| position.navigation(sv, source, stride));
        let anchor = jump
            .unwrap_or_else(|| {
                if position.tail {
                    return count;
                }
                position
                    .anchor
                    .as_ref()
                    .and_then(|(i, k)| source.find(k, *i))
                    .unwrap_or(position.range.start)
            })
            .min(count.saturating_sub(1));
        let mut range = position.range.clone();
        if !sv.virtualize {
            range = 0..count;
        } else if jump.is_some()
            || !range.contains(&anchor)
            || range.len() < height.min(count)
            || (position.tail && range.end != count)
            || range.end > count
        {
            range = anchor.saturating_sub(height)..anchor.saturating_add(height * 2).min(count);
        }
        // Zero-height rows can consume the whole overscan. Each refill
        // must reach fresh indices on the missing side, even at Home/End.
        if let Some(seek) = resume {
            let previous = &position.range;
            if seek.above && range.start >= previous.start {
                range.start = previous.start.saturating_sub(previous.len());
            }
            if seek.below && range.end <= previous.end {
                range.end = previous.end.saturating_add(previous.len()).min(count);
            }
        }
        if jump.is_some() && !position.range.contains(&anchor) {
            // An unmeasured gap has no intermediate controls to animate.
            sv.scroll_behavior = super::ScrollBehavior::Instant;
        }
        if let Some((_, key)) = focus {
            sv.scroll_target = Some(ScrollTarget::Key(key));
            sv.reveal_target = true;
        }
        // An outstanding key can become available when a page loads.
        // Only remember a target once we have actually built its row.
        let target = sv.scroll_target.clone();
        let previous = position.target.take();
        position.request = sv.scroll_request;
        position.offset = sv.offset;
        position.range = range.clone();
        drop(position);

        sv.children = range
            .clone()
            .map(|index| (source.build)(index).key((source.key)(index)))
            .collect();
        ctx.state.borrow_mut().target = target.filter(|target| {
            if Some(target) == previous.as_ref() {
                return true;
            }
            match target {
                ScrollTarget::Key(k) | ScrollTarget::KeyOffset { key: k, .. } => sv
                    .children
                    .iter()
                    .any(|child| child.key.as_ref() == Some(k)),
                _ => true,
            }
        });
        sv.window = Some(Rc::new(Window {
            source: source.clone(),
            resume: std::cell::Cell::new(resume),
            range,
            count,
            stride,
            position: ctx.state.clone(),
            scope: ctx.link().scope,
        }));
        element
    }
}

pub(crate) struct Window {
    pub(super) source: Rc<Source>,
    resume: std::cell::Cell<Option<Seek>>,
    pub(super) range: Range<usize>,
    pub(super) count: usize,
    stride: usize,
    position: Rc<RefCell<Position>>,
    pub(super) scope: crate::callback::ScopeId,
}

impl Window {
    pub(super) fn seek_row(&self, index: usize) {
        self.position.borrow_mut().next = Some(Seek {
            index,
            delta: 0,
            tail: false,
            above: false,
            below: false,
        });
    }

    /// On reparenting, the remembered row can be far from the estimated
    /// offset. Rebuild around its identity before applying the normal anchor.
    pub(super) fn restore(&self, anchor: &super::RememberedScrollAnchor) -> bool {
        if let Some(key) = &anchor.center_child_key
            && let Some(index) = self.source.find(key, anchor.center_child_index)
            && !self.range.contains(&index)
        {
            self.position.borrow_mut().restore = Some((index, anchor.clone()));
            return true;
        }
        false
    }

    pub(super) fn take_restore(&self) -> Option<super::RememberedScrollAnchor> {
        self.position
            .borrow_mut()
            .restore
            .take()
            .map(|(_, anchor)| anchor)
    }

    /// A one-shot request is consumed during the first pass. Report it
    /// exactly once, with the final metrics after any necessary refills.
    pub(super) fn request_moved(&self, moved: bool, settled: bool) -> bool {
        let mut position = self.position.borrow_mut();
        let notify = position.request_pending || moved;
        position.request_pending = notify && !settled;
        notify && settled
    }

    fn start(&self) -> usize {
        self.range.start.saturating_mul(self.stride)
    }

    pub(super) fn extend(&self, layout: &mut ScrollContentLayout) {
        let before = self.start();
        let after = (self.count - self.range.end).saturating_mul(self.stride);
        for rect in &mut layout.rects {
            rect.y = rect.y.saturating_add(before);
        }
        layout.content_height = layout
            .content_height
            .saturating_add(before)
            .saturating_add(after);
    }

    /// When a page crosses the boundary, line estimates become real heights.
    /// Keep the distance to the shared row instead of reusing a stale offset.
    pub(super) fn resume_offset(&self, layout: &ScrollContentLayout, max: usize) -> Option<usize> {
        let seek = self.resume.take()?;
        if seek.tail {
            return Some(max);
        }
        let row = layout
            .rects
            .get(seek.index.checked_sub(self.range.start)?)?;
        Some(row.y.saturating_add_signed(seek.delta).min(max))
    }

    /// Recenter only when the viewport is about to leave the built rows.
    /// The runtime refreshes this scope before presenting the frame.
    pub(super) fn observe(
        &self,
        sv: &ScrollView,
        layout: &ScrollContentLayout,
        offset: usize,
        height: usize,
        max: usize,
        group: bool,
    ) -> bool {
        if height == 0 || self.range.is_empty() {
            return true;
        }
        let mut pos = self.position.borrow_mut();
        pos.live_offset = offset;
        pos.tail = offset == max && max > 0;
        let first = layout
            .rects
            .iter()
            .position(|r| r.y.saturating_add(usize::from(r.h)) > offset);
        pos.anchor = first.and_then(|i| Some((self.range.start + i, sv.children[i].key.clone()?)));
        let start = self.start();
        let end = layout
            .content_height
            .saturating_sub((self.count - self.range.end).saturating_mul(self.stride));
        let bottom = offset.saturating_add(height);
        let above = self.range.start > 0 && offset < start;
        let below = self.range.end < self.count && bottom > end;
        // A group also navigates the viewport immediately before and after
        // this one. Recenter on the same visible anchor, without scrolling.
        let refill = group
            && ((self.range.start > 0 && offset.saturating_sub(height) < start)
                || (self.range.end < self.count && bottom.saturating_add(height) > end));
        if !above && !below && !refill {
            return true;
        }
        let (index, delta) = if offset == 0 {
            (0, 0)
        } else if pos.tail && (above || below || first.is_none()) {
            (self.count - 1, 0)
        } else if above && start - offset <= height {
            (self.range.start, -((start - offset) as isize))
        } else if above {
            (offset / self.stride, (offset % self.stride) as isize)
        } else if let Some(i) = first {
            (
                self.range.start + i,
                offset
                    .checked_signed_diff(layout.rects[i].y)
                    .unwrap_or_default(),
            )
        } else {
            let from_end = offset.saturating_sub(end);
            (
                self.range.end.saturating_add(from_end / self.stride),
                (from_end % self.stride) as isize,
            )
        };
        pos.next = Some(Seek {
            index: index.min(self.count - 1),
            delta,
            tail: pos.tail,
            above,
            below,
        });

        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Button, Callback, IntoElement, KeyCode, KeyEvent, KeyMods, Length, Rect,
        ScrollViewportEvent, TestBackend, Text,
    };
    use std::cell::Cell;

    #[derive(Default)]
    struct Feed {
        built: Rc<Cell<usize>>,
        last: Rc<RefCell<Option<ScrollViewportEvent>>>,
        target: Option<ScrollTarget>,
        start: usize,
        count: usize,
        estimate: Option<u16>,
        request: Option<ScrollRequest>,
        offsets: Rc<RefCell<Vec<usize>>>,
        reparent: bool,
        smooth: bool,
    }

    fn key(i: usize) -> Key {
        format!("item-{i}").into()
    }

    impl Component for Feed {
        type Properties = ();
        type State = ();
        type Message = usize;
        fn create_state(&self, _: &()) {}
        fn update(&mut self, i: usize, ctx: &mut Context<Self>) -> Update {
            ctx.request_focus(key(i));
            Update::render()
        }

        fn view(&self, _: &Context<Self>) -> Element {
            let built = self.built.clone();
            let last = self.last.clone();
            let start = self.start;
            let offsets = self.offsets.clone();
            let mut view = ScrollView::new()
                .focusable(true)
                .scrollbar(true)
                .estimated_child_height(self.estimate.unwrap_or(2))
                .smooth_wheel_scroll(self.smooth)
                .scroll_state_key("feed-history")
                .on_scroll(Callback::new(move |ev: crate::ScrollEvent| {
                    offsets.borrow_mut().push(ev.offset)
                }))
                .on_viewport_change(Callback::new(move |ev| *last.borrow_mut() = Some(ev)))
                .lazy_children(
                    self.count,
                    move |i| key(start + i),
                    move |i| {
                        built.set(built.get() + 1);
                        let id = i + start;
                        Button::new(format!("row {id}"))
                            .height(Length::Px(if id.is_multiple_of(2) { 3 } else { 1 }))
                            .into()
                    },
                );
            if let Some(request) = self.request {
                view = view.scroll_request(request);
            }
            if let Some(target) = self.target.clone() {
                view = view.scroll_to(target);
            }
            view.key(if self.reparent { "new-feed" } else { "feed" })
        }
    }

    #[test]
    fn lazy_rows_seek_by_identity_and_focus_without_building_the_prefix() {
        let app = Feed {
            count: 100_000,
            start: 5,
            target: Some(ScrollTarget::Key(key(80_000))),
            ..Feed::default()
        };
        let mut backend = TestBackend::new_with_viewport(
            app,
            Rect {
                x: 0,
                y: 0,
                w: 36,
                h: 9,
            },
        );
        let built = backend.component().built.clone();
        let event = backend.component().last.clone();
        assert_eq!(backend.rect_of_key(&key(80_000)).unwrap().y, 0);
        assert!(backend.capture_frame().plain_text().contains("row 80000"));
        assert!(built.get() <= 60);
        let ev = event.borrow().clone().unwrap();
        assert_eq!(ev.first_visible_index, Some(79_995));
        assert_eq!(ev.children_len, 100_000);
        backend.component_mut().target = None;
        backend.component_mut().start = 0;
        backend.component_mut().count += 5;
        backend.render();
        assert_eq!(backend.rect_of_key(&key(80_000)).unwrap().y, 0);
        backend.dispatch(20_000).unwrap();
        assert_eq!(backend.focused_key(), Some(&key(20_000)));
        assert!(backend.capture_frame().plain_text().contains("row 20000"));
        assert!(backend.focus_key(&key(93_111)));
        assert_eq!(backend.focused_key(), Some(&key(93_111)));
        assert!(!backend.focus_key(&key(150_000)));
        assert_eq!(backend.focused_key(), Some(&key(93_111)));
        assert!(built.get() < 200);
    }

    #[test]
    fn lazy_rows_indexed_lookup_bounds_queries_and_keeps_identity_after_reordering() {
        #[derive(Default)]
        struct Records {
            count: usize,
            first: usize,
            reverse: bool,
            probes: Rc<Cell<usize>>,
            jump: Option<usize>,
            stale: Option<usize>,
        }
        impl Component for Records {
            type Properties = ();
            type State = ();
            type Message = ();
            fn create_state(&self, _: &()) {}
            fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
                Update::none()
            }
            fn view(&self, _: &Context<Self>) -> Element {
                let Self {
                    count,
                    first,
                    reverse,
                    stale,
                    ..
                } = *self;
                let id = move |i| first + if reverse { count - 1 - i } else { i };
                let probes = self.probes.clone();
                let mut view = ScrollView::new()
                    .estimated_child_height(1)
                    .lazy_children_indexed(
                        count,
                        move |i| {
                            assert!(i < count);
                            probes.set(probes.get() + 1);
                            key(id(i))
                        },
                        move |key| {
                            if stale.is_some() {
                                return stale;
                            }
                            let id = key.as_ref().strip_prefix("item-")?.parse::<usize>().ok()?;
                            let relative = id.checked_sub(first)?;
                            (relative < count).then(|| {
                                if reverse {
                                    count - 1 - relative
                                } else {
                                    relative
                                }
                            })
                        },
                        move |i| {
                            Button::new(format!("row {}", id(i)))
                                .height(Length::Px(1))
                                .into()
                        },
                    );
                if let Some(target) = self.jump {
                    view = view.scroll_to_key(key(target));
                }
                view.key("records")
            }
        }
        let mut backend = TestBackend::new_with_viewport(
            Records {
                count: 1_000_000,
                first: 300,
                jump: Some(900_000),
                ..Records::default()
            },
            Rect {
                x: 0,
                y: 0,
                w: 36,
                h: 9,
            },
        );
        let probes = backend.component().probes.clone();
        let check_anchor = |backend: &TestBackend<Records>| {
            assert_eq!(backend.rect_of_key(&key(900_000)).unwrap().y, 0);
            assert!(probes.replace(0) < 100);
        };
        check_anchor(&backend);
        backend.component_mut().jump = None;
        backend.component_mut().first = 0;
        backend.component_mut().count += 300;
        backend.render();
        check_anchor(&backend);
        backend.component_mut().count += 100;
        backend.component_mut().reverse = true;
        backend.render();
        check_anchor(&backend);
        assert!(backend.focus_key(&key(23_123)));
        assert_eq!(backend.focused_key(), Some(&key(23_123)));
        assert!(probes.replace(0) < 100);
        assert!(!backend.focus_key(&key(1_200_000)));
        assert!(probes.replace(0) < 10);
        // An invalid index or one pointing at another record must not
        // change focus or trigger a linear fallback.
        for stale in [usize::MAX, 34] {
            backend.component_mut().stale = Some(stale);
            backend.render();
            assert!(!backend.focus_key(&key(222_222)));
            assert_eq!(backend.focused_key(), Some(&key(23_123)));
            assert!(probes.replace(0) < 100);
        }
        backend.component_mut().stale = None;
        backend.component_mut().first = 100_000;
        backend.component_mut().count -= 100_000;
        backend.render();
        assert!(!backend.focus_key(&key(23_123)));
        assert!(backend.rect_of_key(&key(23_123)).is_none());
        assert!(probes.get() < 100);
    }

    #[test]
    fn lazy_rows_retry_search_after_loading_older_messages() {
        let mut backend = TestBackend::new_with_viewport(
            Feed {
                start: 99_900,
                count: 100,
                target: Some(ScrollTarget::Key(key(12_343))),
                ..Feed::default()
            },
            Rect {
                x: 0,
                y: 0,
                w: 36,
                h: 9,
            },
        );
        backend.component_mut().start = 0;
        backend.component_mut().count = 100_000;
        backend.render();
        assert_eq!(backend.rect_of_key(&key(12_343)).unwrap().y, 0);
    }

    #[test]
    fn lazy_rows_reach_both_ends_and_scroll_across_windows() {
        for estimate in [1, 2, 9] {
            check_paging(estimate);
        }
    }

    #[test]
    fn lazy_rows_report_each_one_shot_request_after_refill() {
        let mut backend = TestBackend::new_with_viewport(
            Feed {
                count: 100_000,
                target: Some(ScrollTarget::Bottom),
                ..Feed::default()
            },
            Rect {
                x: 0,
                y: 0,
                w: 36,
                h: 9,
            },
        );
        backend.component_mut().target = None;
        let offsets = backend.component().offsets.clone();
        let last = backend.component().last.clone();
        for _ in 0..15 {
            backend.component_mut().request = Some(ScrollRequest::page_up());
            backend.render();
            assert_eq!(offsets.take(), vec![last.borrow().as_ref().unwrap().offset]);
            backend.component_mut().request = None;
            backend.render();
        }
    }

    #[test]
    fn lazy_rows_remount_at_the_remembered_key_with_inexact_estimates() {
        let mut backend = TestBackend::new_with_viewport(
            Feed {
                count: 100_000,
                estimate: Some(7),
                target: Some(ScrollTarget::Key(key(70_000))),
                ..Feed::default()
            },
            Rect {
                x: 0,
                y: 0,
                w: 36,
                h: 9,
            },
        );
        backend.component_mut().target = None;
        backend.component_mut().reparent = true;
        backend.render();
        assert_eq!(backend.rect_of_key(&key(70_000)).unwrap().y, 0);
    }

    #[test]
    fn lazy_rows_keep_wheel_momentum_when_estimates_change() {
        let mut backend = TestBackend::new_with_viewport(
            Feed {
                count: 100_000,
                estimate: Some(8),
                smooth: true,
                ..Feed::default()
            },
            Rect {
                x: 0,
                y: 0,
                w: 36,
                h: 9,
            },
        );
        let event = backend.component().last.clone();
        let mut previous = 0;
        for _ in 0..24 {
            backend
                .send_mouse(crate::MouseEvent {
                    x: 2,
                    y: 2,
                    kind: crate::core::event::MouseKind::ScrollDown,
                    mods: KeyMods::NONE,
                })
                .unwrap();
            backend.advance_frame(std::time::Duration::from_millis(16));
            let current = event
                .borrow()
                .as_ref()
                .unwrap()
                .first_visible_index
                .unwrap();
            assert!(
                current >= previous,
                "jumped backwards from {previous} to {current}"
            );
            previous = current;
        }
        assert!(previous > 20);
    }

    fn check_paging(estimate: u16) {
        let mut backend = TestBackend::new_with_viewport(
            Feed {
                count: 100_000,
                estimate: Some(estimate),
                ..Feed::default()
            },
            Rect {
                x: 0,
                y: 0,
                w: 36,
                h: 9,
            },
        );
        assert!(backend.focus_key(&"feed".into()));
        let event = backend.component().last.clone();
        for _ in 0..15 {
            let before = event.borrow().clone().unwrap();
            backend
                .send_key(KeyEvent::new(KeyCode::PageDown, KeyMods::NONE))
                .unwrap();
            let after = event.borrow().clone().unwrap();
            assert!(
                after.first_visible_index > before.first_visible_index,
                "{before:?} -> {after:?}"
            );
            assert!(after.first_visible_index.unwrap() <= before.last_visible_index.unwrap() + 1);
        }
        for _ in 0..12 {
            let before = event.borrow().clone().unwrap();
            backend
                .send_key(KeyEvent::new(KeyCode::PageUp, KeyMods::NONE))
                .unwrap();
            let after = event.borrow().clone().unwrap();
            assert!(
                after.first_visible_index < before.first_visible_index,
                "estimate {estimate} {before:?} -> {after:?}"
            );
            assert!(
                after.last_visible_index.unwrap() + 1 >= before.first_visible_index.unwrap(),
                "gap going up at estimate {estimate}"
            );
        }
        backend
            .send_key(KeyEvent::new(KeyCode::End, KeyMods::NONE))
            .unwrap();
        assert_eq!(
            event.borrow().as_ref().unwrap().last_visible_index,
            Some(99_999)
        );
        assert!(
            event
                .borrow()
                .as_ref()
                .unwrap()
                .exited
                .iter()
                .all(|e| e.direction == crate::ScrollChildExitDirection::Above)
        );
        backend.set_viewport(Rect {
            x: 0,
            y: 0,
            w: 31,
            h: 14,
        });
        backend.render();
        assert_eq!(
            event.borrow().as_ref().unwrap().last_visible_index,
            Some(99_999)
        );
        backend
            .send_key(KeyEvent::new(KeyCode::Home, KeyMods::NONE))
            .unwrap();
        assert_eq!(
            event.borrow().as_ref().unwrap().first_visible_index,
            Some(0)
        );
        assert!(
            event
                .borrow()
                .as_ref()
                .unwrap()
                .exited
                .iter()
                .all(|e| e.direction == crate::ScrollChildExitDirection::Below)
        );
    }

    #[test]
    fn lazy_rows_cross_hidden_prefix_and_suffix() {
        struct Hidden;
        impl Component for Hidden {
            type Properties = ();
            type State = ();
            type Message = ();
            fn create_state(&self, _: &()) {}
            fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
                Update::none()
            }
            fn view(&self, _: &Context<Self>) -> Element {
                ScrollView::new()
                    .focusable(true)
                    .lazy_children(200, key, |i| {
                        let h = u16::from((60..140).contains(&i));
                        Text::new(format!("item {i}")).height(Length::Px(h)).into()
                    })
                    .key("hidden")
            }
        }
        let mut backend = TestBackend::new_with_viewport(
            Hidden,
            Rect {
                x: 0,
                y: 0,
                w: 25,
                h: 10,
            },
        );
        assert!(backend.capture_frame().plain_text().contains("item 60"));
        assert!(backend.focus_key(&"hidden".into()));
        backend
            .send_key(KeyEvent::new(KeyCode::End, KeyMods::NONE))
            .unwrap();
        assert!(backend.capture_frame().plain_text().contains("item 139"));
    }

    struct Nested(Rc<Cell<usize>>);
    impl Component for Nested {
        type Properties = usize;
        type State = ();
        type Message = ();
        fn create_state(&self, _: &usize) {
            self.0.set(self.0.get() + 1);
        }
        fn unmount(&mut self, _: &mut Context<Self>) {
            self.0.set(self.0.get() - 1);
        }
        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            Update::none()
        }
        fn view(&self, ctx: &Context<Self>) -> Element {
            Text::new(format!("entry {}", ctx.props)).into()
        }
    }

    #[test]
    fn lazy_rows_expand_nested_components_and_follow_the_tail() {
        struct Root(Rc<Cell<usize>>);
        impl Component for Root {
            type Properties = ();
            type State = usize;
            type Message = ();
            fn create_state(&self, _: &()) -> usize {
                50_000
            }
            fn update(&mut self, _: (), ctx: &mut Context<Self>) -> Update {
                ctx.state += 1;
                Update::render()
            }
            fn view(&self, ctx: &Context<Self>) -> Element {
                let active = self.0.clone();
                ScrollView::new()
                    .focusable(true)
                    .lazy_children(ctx.state, key, move |i| {
                        let counter = active.clone();
                        crate::child(move || Nested(counter.clone()), i)
                    })
                    .scroll_to_bottom()
                    .key("nested-feed")
            }
        }
        let active = Rc::new(Cell::new(0));
        let mut backend = TestBackend::new_with_viewport(
            Root(active.clone()),
            Rect {
                x: 0,
                y: 0,
                w: 32,
                h: 8,
            },
        );
        assert!(backend.capture_frame().plain_text().contains("entry 49999"));
        backend.dispatch(()).unwrap();
        assert!(backend.capture_frame().plain_text().contains("entry 50000"));
        assert!(backend.focus_key(&"nested-feed".into()));
        for _ in 0..18 {
            backend
                .send_key(KeyEvent::new(KeyCode::PageUp, KeyMods::NONE))
                .unwrap();
        }
        assert!(!backend.capture_frame().plain_text().contains("entry 50000"));
        assert!(
            active.get() <= 24,
            "retained {} mounted components",
            active.get()
        );
    }
}
