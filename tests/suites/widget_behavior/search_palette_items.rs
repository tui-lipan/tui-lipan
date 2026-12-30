use std::cell::RefCell;
use std::rc::Rc;

use tui_lipan::core::event::{MouseButton, MouseEvent, MouseKind};
use tui_lipan::prelude::*;
use tui_lipan::{CapturedFrame, TestBackend};
use tui_lipan::{
    DescriptionPlacement, ItemDescription, ListItemGutter, ListItemLine, ListItemStatus,
    SearchMatchMode,
};

struct Palette(SearchPalette<usize>);

impl Component for Palette {
    type Message = Vec<SearchItem<usize>>;
    type Properties = ();
    type State = Option<Vec<SearchItem<usize>>>;

    fn create_state(&self, _: &()) -> Self::State {
        None
    }

    fn update(&mut self, items: Self::Message, ctx: &mut Context<Self>) -> Update {
        ctx.state = Some(items);
        Update::render()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let mut palette = self.0.clone();
        if let Some(items) = &ctx.state {
            palette = palette.items(items.clone());
        }
        palette.into()
    }
}

fn backend(palette: SearchPalette<usize>) -> TestBackend<Palette> {
    let mut backend = TestBackend::new(Palette(palette));
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 32,
        h: 10,
    });
    backend.render();
    backend
}

fn key(backend: &mut TestBackend<Palette>, code: KeyCode) {
    backend
        .send_key(KeyEvent::new(code, KeyMods::NONE))
        .unwrap();
    backend.render();
}

fn find(frame: &CapturedFrame, symbol: &str) -> (u16, u16) {
    (0..10)
        .flat_map(|y| (0..32).map(move |x| (x, y)))
        .find(|&(x, y)| frame.cell(x, y).symbol == symbol)
        .expect("visible symbol")
}

#[test]
fn item_colours_and_match_highlights_survive_selection_on_active_multiline_row() {
    let mut backend = backend(
        SearchPalette::new()
            .items([SearchItem::new("é猫\nsecond\n", 0)
                .active(true)
                .label_style(Style::new().fg(Color::Green))
                .right_style(Style::new().fg(Color::Cyan))
                .description(ItemDescription::new().right("hint"))])
            .query("s")
            .match_style(Style::new().fg(Color::Yellow).bold())
            .list_selection_style(Style::new().fg(Color::White).bg(Color::Blue))
            .list_active_style(Style::new().bg(Color::Red)),
    );
    backend.focus_next();
    backend.render();
    let frame = backend.capture_frame();
    let (x, y) = find(&frame, "é");
    assert_eq!(frame.cell(x, y).fg, Color::Green);
    assert_eq!(frame.cell(x, y).bg, Color::Blue);
    let (sx, sy) = find(&frame, "s");
    assert_eq!(sy, y + 1);
    assert_eq!(frame.cell(sx, sy).fg, Color::Yellow);
    assert!(frame.cell(sx, sy).modifiers.bold);
    let (hx, hy) = find(&frame, "h");
    assert_eq!(hy, y);
    assert_eq!(frame.cell(hx, hy).fg, Color::Cyan);
    assert_eq!(frame.cell(hx, hy).bg, Color::Blue);
}

fn click(backend: &mut TestBackend<Palette>, x: u16, y: u16) {
    for kind in [
        MouseKind::Down(MouseButton::Left),
        MouseKind::Up(MouseButton::Left),
    ] {
        backend
            .send_mouse(MouseEvent {
                x,
                y,
                kind,
                mods: KeyMods::NONE,
            })
            .unwrap();
        backend.render();
    }
}

#[test]
fn single_click_activates_the_clicked_filtered_result_when_enabled() {
    let activations = Rc::new(RefCell::new(Vec::new()));
    let seen = activations.clone();
    let mut backend = backend(
        SearchPalette::new()
            .items([
                SearchItem::new("other", 0),
                SearchItem::new("match A", 1),
                SearchItem::new("match B", 2),
                SearchItem::new("match C", 3).disabled(true),
            ])
            .initial_query("match")
            .preserve_item_order(true)
            .list_focusable(false)
            .activate_on_click(true)
            .on_activate(Callback::new(move |event: SearchEvent<usize>| {
                seen.borrow_mut()
                    .push((event.match_index, event.item_index, event.item.value))
            })),
    );
    backend.focus_next();
    let frame = backend.capture_frame();
    let (x, y) = find(&frame, "C");
    click(&mut backend, x, y);
    assert!(activations.borrow().is_empty());

    let (x, y) = find(&frame, "B");
    click(&mut backend, x, y);
    assert_eq!(*activations.borrow(), [(1, 2, 2)]);
    key(&mut backend, KeyCode::Enter);
    assert_eq!(*activations.borrow(), [(1, 2, 2), (1, 2, 2)]);
}

#[test]
fn disabled_rows_allow_inspection_but_block_keyboard_and_mouse_activation() {
    let activations = Rc::new(RefCell::new(Vec::new()));
    let seen = activations.clone();
    let mut backend = backend(
        SearchPalette::new()
            .items([
                SearchItem::new("disabled", 0).disabled(true),
                SearchItem::new("enabled", 1),
            ])
            .query("")
            .on_activate(Callback::new(move |event: SearchEvent<usize>| {
                seen.borrow_mut().push(event.item.value)
            })),
    );
    backend.focus_next();
    key(&mut backend, KeyCode::Enter);
    assert!(activations.borrow().is_empty());
    let frame = backend.capture_frame();
    let (x, y) = find(&frame, "d");
    assert!(frame.cell(x, y).modifiers.dim);
    click(&mut backend, x, y);
    click(&mut backend, x, y);
    assert!(activations.borrow().is_empty());
    key(&mut backend, KeyCode::Down);
    key(&mut backend, KeyCode::Enter);
    assert_eq!(*activations.borrow(), [1]);
    let frame = backend.capture_frame();
    let (x, disabled_y) = find(&frame, "d");
    let y = disabled_y + 1;
    // Positive control: the same mouse sequence activates an enabled result.
    click(&mut backend, x, y);
    assert_eq!(*activations.borrow(), [1]);
    click(&mut backend, x, y);
    assert_eq!(*activations.borrow(), [1, 1]);
}

#[test]
fn external_results_ignore_query_priority_and_cap_and_refresh_with_input_intact() {
    let activations = Rc::new(RefCell::new(Vec::new()));
    let queries = Rc::new(RefCell::new(Vec::new()));
    let seen = activations.clone();
    let query_seen = queries.clone();
    let mut backend = backend(
        SearchPalette::new()
            .items([
                SearchItem::new("first", 0),
                SearchItem::new("second", 1).priority(99),
            ])
            .match_mode(SearchMatchMode::External)
            .sync_match_limit(1)
            .initial_query("unrelated")
            .on_query_change(Callback::new(move |query| {
                query_seen.borrow_mut().push(query)
            }))
            .on_activate(Callback::new(move |event: SearchEvent<usize>| {
                seen.borrow_mut().push(event.item.value)
            })),
    );
    backend.focus_next();
    key(&mut backend, KeyCode::Enter);
    key(&mut backend, KeyCode::Down);
    key(&mut backend, KeyCode::Enter);
    assert_eq!(*activations.borrow(), [0, 1]);
    key(&mut backend, KeyCode::Char('x'));
    assert_eq!(
        queries.borrow().last().map(|s| s.as_ref()),
        Some("unrelatedx")
    );
    backend
        .dispatch(vec![
            SearchItem::new("replacement", 2),
            SearchItem::new("second", 1),
        ])
        .unwrap();
    key(&mut backend, KeyCode::End);
    key(&mut backend, KeyCode::Enter);
    assert_eq!(*activations.borrow(), [0, 1, 1]);
    assert!(backend.capture_frame().plain_text().contains("unrelatedx"));
    backend.dispatch(Vec::new()).unwrap();
    key(&mut backend, KeyCode::Enter);
    assert_eq!(*activations.borrow(), [0, 1, 1]);
}

#[test]
fn multiline_labels_keep_blank_lines_and_description_placement_at_narrow_width() {
    for placement in [
        DescriptionPlacement::Inline,
        DescriptionPlacement::Right,
        DescriptionPlacement::Above,
        DescriptionPlacement::Below,
    ] {
        let mut backend = backend(
            SearchPalette::new()
                .items([SearchItem::new("alpha\n\n猫 beta\n", 0).description("details")])
                .description_placement(placement)
                .query("")
                .width(Length::Px(12)),
        );
        backend.render();
        let frame = backend.capture_frame();
        let (_, first) = find(&frame, "p");
        let (_, second) = find(&frame, "猫");
        assert_eq!(second, first + 2, "{placement:?}");
        if placement == DescriptionPlacement::Below {
            let (_, description) = find(&frame, "d");
            assert_eq!(description, first + 4);
        }
        if placement == DescriptionPlacement::Above {
            let (_, description) = find(&frame, "d");
            assert_eq!(description + 1, first);
        }
        assert!(!frame.plain_text().contains("alphadetails"));
    }
}

#[test]
fn disabled_custom_renderer_is_muted_and_cannot_activate() {
    use std::sync::Arc;
    let activations = Rc::new(RefCell::new(Vec::new()));
    let seen = activations.clone();
    let mut backend = backend(
        SearchPalette::new()
            .items([SearchItem::new("label", 0).disabled(true)])
            .query("")
            .render_item(Arc::new(|_, _| {
                Some(ListItem::new("custom").style(Style::new().fg(Color::Red)))
            }))
            .on_activate(Callback::new(move |event: SearchEvent<usize>| {
                seen.borrow_mut().push(event.item.value)
            })),
    );
    backend.focus_next();
    key(&mut backend, KeyCode::Enter);
    let frame = backend.capture_frame();
    let (x, y) = find(&frame, "c");
    assert!(frame.cell(x, y).modifiers.dim);
    assert_ne!(frame.cell(x, y).fg, Color::Red);
    assert!(activations.borrow().is_empty());
}

fn coloured_spinner() -> Spinner {
    Spinner::new()
        .spinner_style(SpinnerStyle::Line)
        .frame(0)
        .label("S")
        .style(Style::new().fg(Color::Red))
        .label_style(Style::new().fg(Color::Red))
}

#[test]
fn disabled_rows_mute_explicit_status_gutter_and_spinner_styles() {
    use std::sync::Arc;
    for selected in [false, true] {
        for spinner_slots in [false, true] {
            for placement in [
                DescriptionPlacement::Inline,
                DescriptionPlacement::Right,
                DescriptionPlacement::Above,
                DescriptionPlacement::Below,
            ] {
                let mut palette = SearchPalette::new()
                    .items([
                        SearchItem::new("label", 0).disabled(true).description(
                            ItemDescription::new()
                                .left("details")
                                .spinner(coloured_spinner()),
                        ),
                        SearchItem::new("other", 1),
                    ])
                    .initial_selected_item_index(Some(usize::from(!selected)))
                    .query("")
                    .description_placement(placement)
                    .list_selection_style(Style::new().fg(Color::Yellow).bg(Color::Blue));
                if spinner_slots {
                    palette = palette
                        .item_status(Arc::new(|item, _| {
                            item.disabled
                                .then(|| ListItemStatus::spinner(coloured_spinner()))
                        }))
                        .item_gutter(Arc::new(|item, _| {
                            item.disabled
                                .then(|| ListItemGutter::spinner(coloured_spinner()))
                        }));
                } else {
                    palette = palette
                        .item_status(Arc::new(|item, _| {
                            item.disabled.then(|| {
                                ListItemStatus::from_spans([Span::new("●").fg(Color::Red)])
                            })
                        }))
                        .item_gutter(Arc::new(|item, _| {
                            item.disabled.then(|| {
                                ListItemGutter::from_spans([Span::new("G").fg(Color::Red)])
                            })
                        }));
                }
                let mut backend = backend(palette);
                backend.focus_next();
                backend.render();
                let frame = backend.capture_frame();
                let (x, y) = find(&frame, "l");
                let muted = frame.cell(x, y).fg;
                for symbol in if spinner_slots {
                    vec!["|", "S"]
                } else {
                    vec!["●", "G", "|", "S"]
                } {
                    let mut count = 0;
                    for y in 0..10 {
                        for x in 0..32 {
                            let cell = frame.cell(x, y);
                            if cell.symbol == symbol {
                                assert_eq!(cell.fg, muted, "{placement:?} {symbol}");
                                assert!(cell.modifiers.dim, "{placement:?} {symbol}");
                                count += 1;
                            }
                        }
                    }
                    assert!(count > 0, "{placement:?} missing {symbol}");
                }
            }
        }
    }
}

#[test]
fn disabled_custom_renderer_mutes_primary_and_extra_line_spinners() {
    use std::sync::Arc;
    let mut backend = backend(
        SearchPalette::new()
            .items([SearchItem::new("label", 0).disabled(true)])
            .query("")
            .list_selection_style(Style::new().fg(Color::Yellow).bg(Color::Blue))
            .render_item(Arc::new(|_, _| {
                Some(
                    ListItem::new("row")
                        .description("hint")
                        .label_spinner(coloured_spinner())
                        .description_spinner(coloured_spinner())
                        .line(
                            ListItemLine::new("extra")
                                .description("info")
                                .label_spinner(coloured_spinner())
                                .description_spinner(coloured_spinner()),
                        ),
                )
            })),
    );
    backend.focus_next();
    backend.render();
    let frame = backend.capture_frame();
    let (x, y) = find(&frame, "r");
    let muted = frame.cell(x, y).fg;
    for symbol in ["|", "S"] {
        let mut count = 0;
        for y in 0..10 {
            for x in 0..32 {
                let cell = frame.cell(x, y);
                if cell.symbol == symbol {
                    assert_eq!(cell.fg, muted);
                    assert!(cell.modifiers.dim);
                    count += 1;
                }
            }
        }
        assert_eq!(
            count, 4,
            "every primary/extra-line spinner must render {symbol}"
        );
    }
}

#[test]
fn fuzzy_search_applies_smart_case_per_term_and_highlights_normalized_matches() {
    let backend = backend(
        SearchPalette::new()
            .items([
                SearchItem::new("Café 猫 Dir", 0),
                SearchItem::new("Cafe 猫 dir", 1),
                SearchItem::new("File", 2).alias("Dir Cafe"),
            ])
            .query("Dir cafe")
            .match_style(Style::new().fg(Color::Yellow)),
    );
    let frame = backend.capture_frame();
    let text = frame.plain_text();
    assert!(!text.contains("dir"), "{text}");
    let (x, y) = find(&frame, "é");
    let (_, alias_y) = find(&frame, "F");
    assert!(y < alias_y, "{text}");
    assert_eq!(frame.cell(x, y).fg, Color::Yellow);
    let (cat_x, _) = find(&frame, "猫");
    assert_ne!(frame.cell(cat_x, y).fg, Color::Yellow);
    // The D follows a double-width glyph and a space.
    assert_eq!(frame.cell(cat_x + 3, y).fg, Color::Yellow);
}

#[test]
fn explicit_palette_settings_preserve_case_and_accent_choices() {
    use tui_lipan::{CaseMatching, Normalization};

    let backend = backend(
        SearchPalette::new()
            .items([
                SearchItem::new("Café", 0),
                SearchItem::new("Cafe Noir", 1),
                SearchItem::new("cafe", 2),
            ])
            .query("Cafe")
            .case_matching(CaseMatching::Respect)
            .normalization(Normalization::Never),
    );
    let text = backend.capture_frame().plain_text();
    assert!(text.contains("Cafe Noir"), "{text}");
    assert!(!text.contains("Café") && !text.contains("cafe"), "{text}");
}

#[test]
fn replacing_a_large_palette_invalidates_prepared_labels_and_prior_matches() {
    let rows = |index| {
        (0..120).map(move |i| {
            let label = if i == index { "active" } else { "other" };
            SearchItem::new(label, i)
        })
    };
    let selected = Rc::new(RefCell::new(Vec::new()));
    let seen = selected.clone();
    let mut backend = backend(
        SearchPalette::new()
            .items(rows(7))
            .query("act")
            .sync_match_limit(120)
            .on_activate(Callback::new(move |event: SearchEvent<usize>| {
                seen.borrow_mut().push((event.item_index, event.item.value));
            })),
    );
    backend.focus_next();
    key(&mut backend, KeyCode::Enter);
    backend.dispatch(rows(119).collect()).unwrap();
    key(&mut backend, KeyCode::Enter);
    assert_eq!(*selected.borrow(), [(7, 7), (119, 119)]);
}

#[test]
fn on_highlight_reports_mount_moves_queries_disabled_and_coexists_with_on_select() {
    // 1. Mount with empty items reports initial None.
    let empty_highlights = Rc::new(RefCell::new(Vec::new()));
    let seen = empty_highlights.clone();
    let _empty = backend(SearchPalette::new().items([]).on_highlight(Callback::new(
        move |event: Option<SearchEvent<usize>>| {
            seen.borrow_mut().push(event.map(|ev| ev.item.value));
        },
    )));
    assert_eq!(*empty_highlights.borrow(), [None]);

    // 2. auto_select(false) mounts with initial None, highlights on Down, clears on query change,
    //    and deduplicates repeated None and repeated clicks on the same row.
    let auto_off = Rc::new(RefCell::new(Vec::new()));
    let seen = auto_off.clone();
    let mut b = backend(
        SearchPalette::new()
            .items([SearchItem::new("alpha", 0), SearchItem::new("beta", 1)])
            .auto_select(false)
            .on_highlight(Callback::new(move |event: Option<SearchEvent<usize>>| {
                seen.borrow_mut().push(event.map(|ev| ev.item.value));
            })),
    );
    assert_eq!(*auto_off.borrow(), [None]);
    b.focus_next();
    key(&mut b, KeyCode::Down);
    assert_eq!(*auto_off.borrow(), [None, Some(0)]);
    // Typing resets selection back to None when auto_select(false).
    key(&mut b, KeyCode::Char('a'));
    key(&mut b, KeyCode::Char('l'));
    assert_eq!(*auto_off.borrow(), [None, Some(0), None]);
    // Clicking the matching row highlights it; clicking the same row again does not re-fire.
    let frame = b.capture_frame();
    let (x, y) = find(&frame, "p");
    click(&mut b, x, y);
    click(&mut b, x, y);
    assert_eq!(*auto_off.borrow(), [None, Some(0), None, Some(0)]);

    // 3. Disabled rows, keyboard/mouse moves, empty query results, reranking deduplication,
    //    and coexistence with on_select + sync_selection(true).
    let highlights = Rc::new(RefCell::new(Vec::new()));
    let selections = Rc::new(RefCell::new(Vec::new()));
    let h_seen = highlights.clone();
    let s_seen = selections.clone();
    let mut b = backend(
        SearchPalette::new()
            .items([
                SearchItem::new("alpha", 0).disabled(true),
                SearchItem::new("alpine", 1),
                SearchItem::new("beta", 2),
            ])
            .sync_selection(true)
            .on_highlight(Callback::new(move |event: Option<SearchEvent<usize>>| {
                h_seen
                    .borrow_mut()
                    .push(event.map(|ev| (ev.item.value, ev.item.disabled)));
            }))
            .on_select(Callback::new(move |event: SearchEvent<usize>| {
                s_seen.borrow_mut().push(event.item.value);
            })),
    );
    assert_eq!(*highlights.borrow(), [Some((0, true))]);
    assert_eq!(*selections.borrow(), [0]);

    b.focus_next();
    // Home while already on first row: on_select fires, on_highlight does not.
    key(&mut b, KeyCode::Home);
    assert_eq!(*highlights.borrow(), [Some((0, true))]);
    assert_eq!(*selections.borrow(), [0, 0]);

    // End moves to beta; second End does not duplicate on_highlight.
    key(&mut b, KeyCode::End);
    key(&mut b, KeyCode::End);
    assert_eq!(*highlights.borrow(), [Some((0, true)), Some((2, false))]);
    assert_eq!(*selections.borrow(), [0, 0, 2, 2]);

    // Filter down to alpine, then refine further with alpine still top (no duplicate).
    for ch in ['a', 'l', 'p', 'i', 'n'] {
        key(&mut b, KeyCode::Char(ch));
    }
    assert_eq!(
        *highlights.borrow(),
        [
            Some((0, true)),
            Some((2, false)),
            Some((0, true)),
            Some((1, false)),
        ]
    );

    // Filter to no matches -> single None; typing more still produces no duplicate None.
    // on_select does not fire for empty results.
    let selects_before_empty = selections.borrow().len();
    key(&mut b, KeyCode::Char('z'));
    key(&mut b, KeyCode::Char('z'));
    assert_eq!(highlights.borrow().last().copied(), Some(None));
    assert_eq!(
        highlights.borrow().iter().filter(|h| h.is_none()).count(),
        1
    );
    assert_eq!(selections.borrow().len(), selects_before_empty);

    // Backspace back to a match -> reports alpine again.
    key(&mut b, KeyCode::Backspace);
    key(&mut b, KeyCode::Backspace);
    assert_eq!(highlights.borrow().last().copied(), Some(Some((1, false))));
}

#[test]
fn on_highlight_follows_controlled_query_reset_key_and_item_replacement() {
    #[derive(Clone)]
    struct DynamicState {
        items: Vec<SearchItem<usize>>,
        query: Option<std::sync::Arc<str>>,
        reset_key: std::sync::Arc<str>,
        keyed: bool,
    }

    type Highlight = Option<(std::sync::Arc<str>, usize)>;

    struct DynamicRoot {
        initial: DynamicState,
        highlights: Rc<RefCell<Vec<Highlight>>>,
    }

    impl Component for DynamicRoot {
        type Message = DynamicState;
        type Properties = ();
        type State = DynamicState;

        fn create_state(&self, _: &()) -> Self::State {
            self.initial.clone()
        }

        fn update(&mut self, next: Self::Message, ctx: &mut Context<Self>) -> Update {
            ctx.state = next;
            Update::render()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            let highlights = self.highlights.clone();
            let mut palette = SearchPalette::new()
                .items(ctx.state.items.clone())
                .reset_key(ctx.state.reset_key.clone())
                .on_highlight(Callback::new(move |event: Option<SearchEvent<usize>>| {
                    highlights
                        .borrow_mut()
                        .push(event.map(|ev| (ev.item.label, ev.item.value)));
                }));
            if let Some(query) = &ctx.state.query {
                palette = palette.query(query.clone());
            }
            if ctx.state.keyed {
                palette = palette.item_key(|item| item.label.clone());
            }
            palette.into()
        }
    }

    let highlights = Rc::new(RefCell::new(Vec::new()));
    let mut state = DynamicState {
        items: vec![SearchItem::new("alpha", 0), SearchItem::new("beta", 1)],
        query: Some(std::sync::Arc::from("")),
        reset_key: std::sync::Arc::from("page-1"),
        keyed: true,
    };
    let mut backend = TestBackend::new(DynamicRoot {
        initial: state.clone(),
        highlights: highlights.clone(),
    });
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 32,
        h: 10,
    });
    backend.render();
    let label = |s: &str, v: usize| Some((std::sync::Arc::from(s), v));
    assert_eq!(*highlights.borrow(), [label("alpha", 0)]);

    // Controlled query transitions: hit -> empty -> empty (deduped) -> hit.
    state.query = Some(std::sync::Arc::from("beta"));
    backend.dispatch(state.clone()).unwrap();
    backend.render();
    state.query = Some(std::sync::Arc::from("zzz"));
    backend.dispatch(state.clone()).unwrap();
    backend.render();
    state.query = Some(std::sync::Arc::from("zzzz"));
    backend.dispatch(state.clone()).unwrap();
    backend.render();
    state.query = Some(std::sync::Arc::from(""));
    backend.dispatch(state.clone()).unwrap();
    backend.render();
    assert_eq!(
        *highlights.borrow(),
        [label("alpha", 0), label("beta", 1), None, label("alpha", 0),]
    );

    // Item replacement with item_key: prepending shifts alpha's index/value without re-firing.
    state.items = vec![
        SearchItem::new("gamma", 0),
        SearchItem::new("alpha", 1),
        SearchItem::new("beta", 2),
    ];
    backend.dispatch(state.clone()).unwrap();
    backend.render();
    assert_eq!(highlights.borrow().len(), 4);

    // Removing alpha moves highlight to nearest visible item (beta).
    state.items = vec![SearchItem::new("gamma", 0), SearchItem::new("beta", 1)];
    backend.dispatch(state.clone()).unwrap();
    backend.render();
    assert_eq!(highlights.borrow().last().cloned(), Some(label("beta", 1)));

    // Emptying items reports None; reloading reports the first item.
    state.items = Vec::new();
    backend.dispatch(state.clone()).unwrap();
    backend.render();
    assert_eq!(highlights.borrow().last().cloned(), Some(None));
    state.items = vec![SearchItem::new("one", 0), SearchItem::new("two", 1)];
    backend.dispatch(state.clone()).unwrap();
    backend.render();
    assert_eq!(highlights.borrow().last().cloned(), Some(label("one", 0)));

    // Unkeyed replacement preserving highlighted value does not re-fire; reset_key on a new page
    // with reused numeric values (0, 1) reports the new page's first item, and an empty page
    // reports None.
    let count_before_unkeyed_prepend = highlights.borrow().len();
    state.keyed = false;
    state.items = vec![
        SearchItem::new("zero", 99),
        SearchItem::new("one", 0),
        SearchItem::new("two", 1),
    ];
    backend.dispatch(state.clone()).unwrap();
    backend.render();
    assert_eq!(highlights.borrow().len(), count_before_unkeyed_prepend);

    state.query = None;
    state.reset_key = std::sync::Arc::from("page-2");
    state.items = vec![SearchItem::new("dark", 0), SearchItem::new("light", 1)];
    backend.dispatch(state.clone()).unwrap();
    backend.render();
    assert_eq!(highlights.borrow().last().cloned(), Some(label("dark", 0)));

    state.reset_key = std::sync::Arc::from("page-3");
    state.items = Vec::new();
    backend.dispatch(state.clone()).unwrap();
    backend.render();
    assert_eq!(highlights.borrow().last().cloned(), Some(None));

    // Enabling sync_selection alongside a changed initial_selected_item_index preserves
    // origin/main branch precedence (no extra on_select or reseed), while newly attaching
    // on_highlight in the same update still reports the resulting highlighted item.
    #[derive(Clone)]
    struct SyncSeedState {
        sync_selection: bool,
        seed: Option<usize>,
        attach_highlight: bool,
    }
    struct SyncSeedRoot {
        selections: Rc<RefCell<Vec<usize>>>,
        highlights: Rc<RefCell<Vec<Option<usize>>>>,
    }
    impl Component for SyncSeedRoot {
        type Message = SyncSeedState;
        type Properties = ();
        type State = SyncSeedState;
        fn create_state(&self, _: &()) -> Self::State {
            SyncSeedState {
                sync_selection: false,
                seed: None,
                attach_highlight: false,
            }
        }
        fn update(&mut self, next: Self::Message, ctx: &mut Context<Self>) -> Update {
            ctx.state = next;
            Update::render()
        }
        fn view(&self, ctx: &Context<Self>) -> Element {
            let selections = self.selections.clone();
            let mut palette = SearchPalette::new()
                .items([SearchItem::new("alpha", 0), SearchItem::new("beta", 1)])
                .sync_selection(ctx.state.sync_selection)
                .initial_selected_item_index(ctx.state.seed)
                .on_select(Callback::new(move |ev: SearchEvent<usize>| {
                    selections.borrow_mut().push(ev.item.value);
                }));
            if ctx.state.attach_highlight {
                let highlights = self.highlights.clone();
                palette =
                    palette.on_highlight(Callback::new(move |ev: Option<SearchEvent<usize>>| {
                        highlights.borrow_mut().push(ev.map(|ev| ev.item.value));
                    }));
            }
            palette.into()
        }
    }
    let sync_selections = Rc::new(RefCell::new(Vec::new()));
    let late_highlights = Rc::new(RefCell::new(Vec::new()));
    let mut sync_backend = TestBackend::new(SyncSeedRoot {
        selections: sync_selections.clone(),
        highlights: late_highlights.clone(),
    });
    sync_backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 32,
        h: 10,
    });
    sync_backend.render();
    assert!(sync_selections.borrow().is_empty());

    sync_backend
        .dispatch(SyncSeedState {
            sync_selection: true,
            seed: Some(1),
            attach_highlight: true,
        })
        .unwrap();
    sync_backend.render();
    assert!(
        sync_selections.borrow().is_empty(),
        "sync_selection toggle must keep its precedence over a simultaneous seed change"
    );
    assert_eq!(
        *late_highlights.borrow(),
        [Some(0)],
        "newly attached on_highlight must report the resulting highlighted item"
    );
}
