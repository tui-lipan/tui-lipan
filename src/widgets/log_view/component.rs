use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use super::buffer::Source;
use super::matching::{FilterBatch, Row, filter_entries};
use super::ring::Ring;
use super::{LogViewEvent, LogViewProps};
use crate::callback::Callback;
use crate::core::component::{Component, Context, TaskPolicy, Update};
use crate::core::element::Element;
use crate::style::{Span, Style, StyleSlot, Theme, ThemeRole, resolve_slot};
use crate::utils::matcher::{CaseMatching, Matcher, Normalization};
use crate::widgets::list::{ListChunk, ListItems};
use crate::widgets::{List, ListEvent, ListItem};

/// Keep callbacks bound to the exact entries and row map that were painted, even if a
/// replacement or a command completion is queued before the application acts on them.
#[derive(Clone, Default)]
struct Displayed {
    source: Source,
    rows: Arc<Ring<Row>>,
}

impl Displayed {
    fn event(&self, visible_index: usize) -> Option<LogViewEvent> {
        let source_index = self.source.index(self.rows.get(visible_index)?.number)?;
        Some(LogViewEvent {
            visible_index,
            source_index,
            entry_id: self.source.id(source_index),
            entry: self.source.entries.get(source_index)?.clone(),
        })
    }

    fn callback(&self, cb: Option<Callback<LogViewEvent>>) -> Callback<ListEvent> {
        let displayed = self.clone();
        Callback::new(move |event: ListEvent| {
            if let Some(cb) = &cb
                && let Some(row) = displayed.event(event.index)
            {
                cb.emit(row);
            }
        })
    }
}

struct Pending {
    source: Source,
    /// The search covers only new entries, so matches still in the stream stay.
    appends: bool,
}

#[derive(Default)]
pub struct LogViewState {
    displayed: Displayed,
    pending: Option<Pending>,
    query_id: u64,
    cache: RefCell<RowCache>,
    #[cfg(test)]
    examined: usize,
}

pub struct LogViewMsg {
    query_id: u64,
    batch: FilterBatch,
}

pub struct LogViewComponent;

impl LogViewComponent {
    pub fn new() -> Self {
        Self
    }
}

impl Component for LogViewComponent {
    type Message = LogViewMsg;
    type Properties = LogViewProps;
    type State = LogViewState;

    fn create_state(&self, _props: &Self::Properties) -> Self::State {
        Self::State::default()
    }

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        start_filter(ctx, None, None)
    }

    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        if msg.query_id != ctx.state.query_id {
            return Update::none();
        }
        let Some(pending) = ctx.state.pending.take() else {
            return Update::none();
        };
        #[cfg(test)]
        {
            ctx.state.examined += msg.batch.examined;
        }
        ctx.state.install(pending, msg.batch.rows);
        // An advancing stream never cancels a useful in-flight search. Catch up with
        // just the retained part of the tail, even after multiple ring rollovers.
        if ctx.state.displayed.source != ctx.props.source {
            let tail = ctx.state.displayed.source.tail_in(&ctx.props.source);
            return start_filter(ctx, tail, None);
        }
        Update::render()
    }

    fn on_props_changed(&mut self, old: &Self::Properties, ctx: &mut Context<Self>) -> Update {
        let same_mode = old.filter_mode == ctx.props.filter_mode
            && old.case_sensitive == ctx.props.case_sensitive;
        let same_source = old.source == ctx.props.source;
        if same_mode && old.filter == ctx.props.filter {
            if same_source {
                return Update::render();
            }
            if let Some(tail) = old.source.tail_in(&ctx.props.source) {
                if ctx.state.pending.is_some() {
                    return Update::render();
                }
                return start_filter(ctx, Some(tail), None);
            }
        }
        let previous = (same_mode && same_source && ctx.state.pending.is_none())
            .then(|| old.filter.clone())
            .flatten()
            .filter(|query| !query.trim().is_empty());
        start_filter(ctx, None, previous)
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let displayed = &ctx.state.displayed;
        let items = ctx
            .state
            .cache
            .borrow_mut()
            .items(displayed, &ctx.props, &ctx.theme_ref());
        let following_live = ctx.props.auto_follow && !ctx.props.paused;
        let selected = if following_live {
            items.len().saturating_sub(1)
        } else {
            ctx.props.selected.min(items.len().saturating_sub(1))
        };
        let selection_style = if following_live {
            StyleSlot::Replace(Style::default())
        } else {
            ctx.props.selection_style
        };
        let unfocused_selection_style = if following_live {
            StyleSlot::Replace(Style::default())
        } else {
            ctx.props.unfocused_selection_style
        };

        let mut list = List::new()
            .shared_items(items)
            .selected(selected)
            .force_scroll_to_selected(following_live)
            .style(ctx.props.style)
            .hover_style_slot(ctx.props.hover_style)
            .item_hover_style_slot(ctx.props.item_hover_style)
            .border(ctx.props.border)
            .border_style(ctx.props.border_style)
            .padding(ctx.props.padding)
            .scrollbar(ctx.props.scrollbar)
            .scrollbar_config(ctx.props.scrollbar_config.clone())
            .show_scroll_indicators(ctx.props.show_scroll_indicators)
            .scroll_indicator_style(ctx.props.scroll_indicator_style)
            .width(ctx.props.width)
            .height(ctx.props.height)
            .activate_on_click(ctx.props.activate_on_click)
            .on_select(displayed.callback(ctx.props.on_select.clone()))
            .on_activate(displayed.callback(ctx.props.on_activate.clone()));
        if let Some(cb) = ctx.props.on_context_menu.clone() {
            let displayed = displayed.clone();
            list = list.on_context_menu(Callback::new(move |(event, mouse): (ListEvent, _)| {
                if let Some(row) = displayed.event(event.index) {
                    cb.emit((row, mouse));
                }
            }));
        }

        list = list
            .selection_style_slot(selection_style)
            .unfocused_selection_style_slot(unfocused_selection_style);

        if let Some(empty_text) = ctx.props.empty_text.clone() {
            list = list
                .empty_text(empty_text)
                .empty_text_style(ctx.props.empty_text_style);
        }

        list.into()
    }
}

impl LogViewState {
    fn install(&mut self, pending: Pending, found: Ring<Row>) {
        let displayed = &mut self.displayed;
        if pending.appends {
            let first = pending.source.start();
            let evicts = displayed.rows.get(0).is_some_and(|row| row.number < first);
            if evicts || found.len() > 0 {
                let rows = Arc::make_mut(&mut displayed.rows);
                while rows.get(0).is_some_and(|row| row.number < first) {
                    rows.pop_front();
                }
                found.iter().for_each(|row| rows.push(row.clone()));
            }
        } else {
            displayed.rows = Arc::new(found);
            *self.cache.get_mut() = RowCache::default();
        }
        displayed.source = pending.source;
    }
}

fn start_filter(
    ctx: &mut Context<LogViewComponent>,
    tail: Option<u64>,
    previous: Option<Arc<str>>,
) -> Update {
    ctx.state.query_id += 1;
    let query_id = ctx.state.query_id;
    ctx.state.pending = Some(Pending {
        source: ctx.props.source.clone(),
        appends: tail.is_some(),
    });
    let source = ctx.props.source.clone();
    let from = tail.unwrap_or(source.start());
    let previous = previous.map(|query| (query, ctx.state.displayed.rows.clone()));
    let query = ctx.props.filter.clone().unwrap_or_default();
    let mode = ctx.props.filter_mode;
    let case = if ctx.props.case_sensitive {
        CaseMatching::Respect
    } else {
        CaseMatching::Ignore
    };
    let command = ctx
        .link()
        .command_keyed("log-filter", TaskPolicy::LatestOnly, move |link| {
            let compile = |text: &str| Matcher::new(text.trim(), mode, case, Normalization::Smart);
            let mut matcher = compile(&query);
            let candidates = previous
                .as_ref()
                .and_then(|(old, rows)| matcher.can_refine(&compile(old)).then_some(&**rows));
            let batch = filter_entries(&source, from, &mut matcher, candidates);
            link.send(LogViewMsg { query_id, batch });
        });
    Update::render_with_command(command)
}

#[derive(PartialEq)]
struct Presentation {
    levels: Option<[Style; 5]>,
    base: Style,
    highlight: Style,
}

/// List rows for each chunk of matches. A chunk that is still displayed keeps its rows.
#[derive(Default)]
struct RowCache {
    rows: Arc<Ring<Row>>,
    chunks: Vec<Rc<ListChunk>>,
    items: ListItems,
    presentation: Option<Presentation>,
}

impl RowCache {
    fn items(&mut self, displayed: &Displayed, props: &LogViewProps, theme: &Theme) -> ListItems {
        let style = Presentation {
            levels: props.show_level.then_some([
                props.trace_style,
                props.debug_style,
                props.info_style,
                props.warn_style,
                props.error_style,
            ]),
            base: props.style,
            highlight: match props.match_style {
                StyleSlot::Inherit => {
                    resolve_slot(theme, ThemeRole::Selection, &props.selection_style)
                }
                StyleSlot::Extend(extra) => {
                    resolve_slot(theme, ThemeRole::Selection, &props.selection_style).patch(extra)
                }
                StyleSlot::Replace(style) => style,
            },
        };
        if self.presentation.as_ref() != Some(&style) {
            self.chunks.clear();
        } else if Arc::ptr_eq(&self.rows, &displayed.rows) {
            return self.items.clone();
        }
        // Rows leave at the front and arrive at the back, so shared chunks form one run.
        let rows = &displayed.rows;
        let first = rows.chunks().next();
        let mut cached = self
            .rows
            .chunks()
            .zip(self.chunks.drain(..))
            .skip_while(|(chunk, _)| first.is_some_and(|first| !Arc::ptr_eq(chunk, first)));
        let chunks = rows
            .chunks()
            .map(|chunk| match cached.next() {
                Some((old, items)) if Arc::ptr_eq(old, chunk) => items,
                _ => ListChunk::new(
                    chunk
                        .iter()
                        .map(|row| list_item(&displayed.source, row, props, &style))
                        .collect(),
                ),
            })
            .collect::<Vec<_>>();
        drop(cached);
        self.items = ListItems::from_chunks(chunks.iter().cloned(), rows.skip());
        self.chunks = chunks;
        self.rows = rows.clone();
        self.presentation = Some(style);
        self.items.clone()
    }
}

fn list_item(source: &Source, row: &Row, props: &LogViewProps, style: &Presentation) -> ListItem {
    // The first chunk can begin with rows that were evicted and are no longer displayed.
    let Some(entry) = source.index(row.number).and_then(|i| source.entries.get(i)) else {
        return ListItem::new("");
    };
    let mut spans = Vec::new();
    if props.show_level {
        spans.push(
            Span::new(format!("[{}]", entry.level.label())).style(props.level_style(entry.level)),
        );
        spans.push(Span::new(" "));
    }
    if row.hits.is_empty() {
        spans.push(Span::new(entry.message.clone()));
    } else {
        spans.extend(highlight_spans(
            &entry.message,
            &row.hits,
            style.base,
            style.highlight,
        ));
    }
    let stream = source.first.map(|first| first.generation);
    ListItem::from_spans(spans).identified_by((stream, row.number))
}

/// Optimized highlight spans using two-pointer approach.
/// Since hits are sorted, we can iterate through them once instead of binary searching per character.
fn highlight_spans(
    text: &str,
    hits: &[u32],
    base_style: crate::style::Style,
    selection_style: crate::style::Style,
) -> Vec<Span> {
    let mut spans = Vec::new();
    let mut current = String::new();
    let mut current_highlight = false;
    let mut hit_idx = 0;

    for (char_idx, ch) in text.chars().enumerate() {
        // Check if current position is a hit using two-pointer technique
        // Advance hit_idx while the current hit is before our position
        while hit_idx < hits.len() && (hits[hit_idx] as usize) < char_idx {
            hit_idx += 1;
        }
        let is_hit = hit_idx < hits.len() && (hits[hit_idx] as usize) == char_idx;

        if is_hit != current_highlight && !current.is_empty() {
            let style = if current_highlight {
                base_style.patch(selection_style)
            } else {
                base_style
            };
            spans.push(Span::new(std::mem::take(&mut current)).style(style));
        }
        current_highlight = is_hit;
        current.push(ch);
    }

    if !current.is_empty() {
        let style = if current_highlight {
            base_style.patch(selection_style)
        } else {
            base_style
        };
        spans.push(Span::new(current).style(style));
    }

    spans
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use super::*;
    use crate::app::context::SurfaceMode;
    use crate::core::component::Context;
    use crate::core::node::NodeKind;
    use crate::runtime::RuntimeCore;
    use crate::style::{Rect, Theme};
    use crate::widgets::{LogEntry, LogView};

    use crate::style::Style;

    struct LiveFollowLogViewProbe;

    impl Component for LiveFollowLogViewProbe {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            LogView::new()
                .entries([LogEntry::info("first"), LogEntry::info("second")])
                .auto_follow(true)
                .paused(false)
                .on_select(crate::callback::Callback::new(|_| {}))
                .into()
        }
    }

    fn settle(b: &mut crate::TestBackend<LogViewComponent>) {
        let start = std::time::Instant::now();
        while b.state().pending.is_some() {
            b.pump().unwrap();
            assert!(start.elapsed() < std::time::Duration::from_secs(3));
            std::thread::yield_now();
        }
    }

    fn replace(b: &mut crate::TestBackend<LogViewComponent>, props: LogViewProps) {
        let core: &mut RuntimeCore<LogViewComponent> = &mut b.runner.core;
        let old = std::mem::replace(&mut core.ctx.props, props);
        let update = core.component.on_props_changed(&old, &mut core.ctx);
        update.run(&core.command_tx, core.ctx.env());
        b.render();
    }

    #[test]
    fn stream_tail_matches_full_filter_and_reuses_rows_across_redraws() {
        use crate::LogBuffer;
        let mut buffer = LogBuffer::new(4);
        buffer.extend(["low", "hit one", "miss"].map(LogEntry::info));
        let props = |buf: &LogBuffer| LogView::new().buffer(buf).substring().filter("hit").props;
        let mut b = crate::TestBackend::new_with_props(LogViewComponent, props(&buffer));
        b.render();
        settle(&mut b);
        assert_eq!(b.state().examined, 3);
        let chunk = b.state().cache.borrow().chunks[0].clone();
        replace(&mut b, props(&buffer));
        assert!(Rc::ptr_eq(&chunk, &b.state().cache.borrow().chunks[0]));
        assert!(b.state().pending.is_none());

        // Two updates without draining the first completion must not lose the intervening row.
        buffer.push(LogEntry::info("hit two"));
        replace(&mut b, props(&buffer));
        buffer.push(LogEntry::info("hit three"));
        replace(&mut b, props(&buffer));
        settle(&mut b);
        assert_eq!(b.state().examined, 5);
        let mut identities = std::collections::HashMap::new();
        for (i, text) in ["other", "hit four", "hit five", "other", "hit six"]
            .iter()
            .enumerate()
        {
            buffer.push(LogEntry::info(*text));
            replace(&mut b, props(&buffer));
            settle(&mut b);
            assert_eq!(b.state().examined, 6 + i);
            let expected = super::super::matching::match_logs(
                &buffer.snapshot(),
                "hit",
                crate::LogFilterMode::Substring,
                CaseMatching::Respect,
                Normalization::Smart,
            );
            let shown = &b.state().displayed;
            assert_eq!(shown.rows.len(), expected.len());
            for (row, expected) in shown.rows.iter().zip(&expected) {
                assert_eq!(shown.source.index(row.number), Some(expected.source_index));
                assert_eq!(row.hits, expected.hits);
            }
            let frame = b.capture_frame().plain_text();
            let messages: Vec<_> = frame
                .lines()
                .filter_map(|line| line.trim().strip_prefix("[INFO] "))
                .collect();
            let snapshot = buffer.snapshot();
            let expected: Vec<_> = snapshot
                .iter()
                .filter(|e| e.message.contains("hit"))
                .map(|e| &*e.message)
                .collect();
            assert_eq!(messages, expected);
            let event = b.state().displayed.event(0).unwrap();
            assert_eq!(event.entry_id, buffer.entry_id(event.source_index));
            // An entry stays the same item while eviction moves it up.
            for item in b.state().cache.borrow().items.iter() {
                let identity = item.identity().unwrap();
                let message = identities
                    .entry(identity)
                    .or_insert_with(|| item.plain_content());
                assert_eq!(*message, item.plain_content());
            }
        }
        // "hit one" was gone before the first look.
        assert_eq!(identities.len(), 5);
        let before = buffer.entry_id(0).unwrap();
        buffer.clear();
        buffer.push(LogEntry::info("hit reset"));
        assert_ne!(before.generation, buffer.entry_id(0).unwrap().generation);
        replace(&mut b, props(&buffer));
        settle(&mut b);
        assert_eq!(
            &*b.state().displayed.event(0).unwrap().entry.message,
            "hit reset"
        );
        let mut fork = buffer.clone();
        buffer.push(LogEntry::info("hit original"));
        fork.push(LogEntry::info("hit fork"));
        replace(&mut b, props(&buffer));
        replace(&mut b, props(&fork));
        settle(&mut b);
        assert_eq!(
            &*b.state().displayed.event(1).unwrap().entry.message,
            "hit fork"
        );
    }

    #[test]
    fn pending_replacement_keeps_activation_and_context_menu_bound_to_displayed_rows() {
        use crate::callback::Callback;
        use crate::core::event::{KeyMods, MouseButton, MouseEvent, MouseKind};
        use std::cell::RefCell;
        let events = Rc::new(RefCell::new(Vec::new()));
        let sink = events.clone();
        let activated = Rc::new(RefCell::new(Vec::new()));
        let activate = activated.clone();
        let props = LogView::new()
            .entries([
                LogEntry::info("skip"),
                LogEntry::info("keep first"),
                LogEntry::info("skip again"),
                LogEntry::info("keep second"),
            ])
            .filter("keep")
            .auto_follow(false)
            .selected(0)
            .on_select(Callback::new(|_| panic!("right click must not select")))
            .on_activate(Callback::new(move |event| {
                activate.borrow_mut().push(event)
            }))
            .on_context_menu(Callback::new(move |event| sink.borrow_mut().push(event)))
            .props;
        let mut backend = crate::TestBackend::new_with_props(LogViewComponent::new(), props);
        backend.render();
        settle(&mut backend);
        // Keep the command unstarted until after input, so this ordering is deterministic.
        let core: &mut RuntimeCore<LogViewComponent> = &mut backend.runner.core;
        let old = core.ctx.props.clone();
        core.ctx.props.source = LogView::new()
            .entries([LogEntry::info("replacement")])
            .props
            .source;
        core.ctx.props.filter = Some("replacement".into());
        let update = core.component.on_props_changed(&old, &mut core.ctx);
        assert!(update.has_command());
        backend.render();
        backend.focus_next();
        backend
            .send_key(crate::KeyEvent::new(crate::KeyCode::Enter, KeyMods::NONE))
            .unwrap();
        assert_eq!(activated.borrow()[0].source_index, 1);
        assert_eq!(&*activated.borrow()[0].entry.message, "keep first");
        let (x, y) = backend
            .runner
            .core
            .tree
            .iter()
            .find_map(|node| {
                let NodeKind::List(list) = &node.kind else {
                    return None;
                };
                let inner = node.rect.inner(list.border, list.padding);
                Some((inner.x as u16, inner.y as u16 + 1))
            })
            .unwrap();
        for kind in [
            MouseKind::Down(MouseButton::Right),
            MouseKind::Up(MouseButton::Right),
        ] {
            backend
                .send_mouse(MouseEvent {
                    x,
                    y,
                    kind,
                    mods: KeyMods::NONE,
                })
                .unwrap();
        }
        let events = events.borrow();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].0.visible_index, 1);
        assert_eq!(events[0].0.source_index, 3);
        assert_eq!(events[0].0.entry.message.as_ref(), "keep second");
        let core = &backend.runner.core;
        update.run(&core.command_tx, core.ctx.env());
        settle(&mut backend);
        assert_eq!(
            &*backend.state().displayed.event(0).unwrap().entry.message,
            "replacement"
        );
    }

    #[test]
    fn highlight_spans_multibyte() {
        let text = "€a"; // '€' is 3 bytes
        let hits = vec![1]; // 'a' is at char index 1
        let base_style = Style::default();
        let selection_style = Style::new().reverse();

        let spans = highlight_spans(text, &hits, base_style, selection_style);

        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].content.as_ref(), "€");
        assert_eq!(spans[0].style, base_style);
        assert_eq!(spans[1].content.as_ref(), "a");
        assert_eq!(spans[1].style, base_style.patch(selection_style));
    }

    #[test]
    fn highlight_spans_ascii() {
        let text = "abc";
        let hits = vec![1]; // 'b'
        let base_style = Style::default();
        let selection_style = Style::new().reverse();

        let spans = highlight_spans(text, &hits, base_style, selection_style);

        assert_eq!(spans.len(), 3);
        assert_eq!(spans[0].content.as_ref(), "a");
        assert_eq!(spans[1].content.as_ref(), "b");
        assert_eq!(spans[1].style, base_style.patch(selection_style));
        assert_eq!(spans[2].content.as_ref(), "c");
    }

    #[test]
    fn live_follow_list_stays_click_selectable() {
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 8,
        };
        let mouse_capture = Rc::new(Cell::new(false));
        let mut runtime = RuntimeCore::new_test(
            LiveFollowLogViewProbe,
            (),
            bounds,
            Theme::default(),
            SurfaceMode::Fullscreen,
            mouse_capture,
        );

        runtime.init();
        runtime.render_element(bounds, None, None, None);

        let list = runtime
            .tree
            .iter()
            .find_map(|node| match &node.kind {
                NodeKind::List(list) => Some(list),
                _ => None,
            })
            .expect("log view should reconcile to a list node");

        assert!(list.on_select.is_some());
        assert!(list.on_activate.is_some());
    }
}
