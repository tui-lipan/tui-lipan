//! Rich content keeps its text, input and geometry contracts across presentations.
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use tui_lipan::core::event::{MouseButton, MouseEvent, MouseKind};
use tui_lipan::prelude::*;
use tui_lipan::{AnimationFrame, AsciiCanvasBuffer, AsciiPlayback, TestBackend};

fn viewport(w: u16, h: u16) -> Rect {
    Rect { x: 0, y: 0, w, h }
}

fn mouse<C: Component>(backend: &mut TestBackend<C>, x: u16, y: u16, kind: MouseKind) {
    backend
        .send_mouse(MouseEvent {
            x,
            y,
            kind,
            mods: KeyMods::NONE,
        })
        .unwrap();
}

#[test]
fn ascii_playback_uses_frame_durations_and_survives_reconciliation() {
    let frame = |ch, ms| {
        let mut b = AsciiCanvasBuffer::new(1, 1);
        b.fill_char(ch);
        AnimationFrame::new(b).duration(ms)
    };
    let seq = Arc::new(
        [frame('a', 100), frame('b', 200), frame('c', 100)]
            .into_iter()
            .collect::<FrameSequence>(),
    );
    let mode = Rc::new(Cell::new(AsciiPlayback::Loop));
    let state = mode.clone();
    let mut backend = TestBackend::new_with_viewport(
        Mockup::new(move || {
            AsciiCanvas::from_sequence(seq.clone())
                .playback(state.get())
                .into()
        }),
        viewport(1, 1),
    );
    backend.render();
    let read = |b: &TestBackend<_>| b.capture_frame().to_fixed_grid();
    assert_eq!(read(&backend).trim(), "a");
    backend.advance(Duration::from_millis(100));
    backend.render();
    assert_eq!(read(&backend).trim(), "b");
    backend.advance(Duration::from_millis(215));
    assert_eq!(read(&backend).trim(), "c");
    backend.advance(Duration::from_millis(500));
    assert_eq!(read(&backend).trim(), "a");
    mode.set(AsciiPlayback::Once);
    backend.render();
    assert_eq!(read(&backend).trim(), "a");
    backend.advance(Duration::from_millis(940));
    assert_eq!(read(&backend).trim(), "c");
    mode.set(AsciiPlayback::Manual);
    backend.render();
    backend.advance(Duration::from_millis(180));
    assert_eq!(read(&backend).trim(), "a");
}

#[cfg(feature = "qr-code")]
#[test]
fn qr_checks_both_axes_after_final_render_and_quiet_zone_choices() {
    use tui_lipan::QrRender;
    for mode in [QrRender::Wide, QrRender::HalfBlock] {
        let qr = QrCode::new("site").quiet_zone(5).render(mode);
        let (w, h) = qr.size().unwrap();
        for size in [(w, h), (w - 1, h), (w, h - 1)] {
            let mut backend = TestBackend::new_with_viewport(
                Mockup::new(move || {
                    QrCode::new("site")
                        .fit_within(size)
                        .render(mode)
                        .quiet_zone(5)
                        .fallback(Text::new("link"))
                        .into()
                }),
                viewport(w, h),
            );
            backend.render();
            let text = backend.capture_frame().plain_text();
            assert_eq!(text.contains("link"), size != (w, h));
            assert_eq!(text.contains('█'), size == (w, h));
        }
    }
}

#[test]
fn mixed_text_rows_keep_list_columns_and_the_outer_list_owns_clicks() {
    use tui_lipan::ListItemGutter;
    let selected = Rc::new(RefCell::new(Vec::new()));
    let rows = |mixed: bool| {
        let selected = selected.clone();
        let mut backend = TestBackend::new_with_viewport(
            Mockup::new(move || {
                let events = selected.clone();
                let list = List::new()
                    .selection_symbol(Some(">"))
                    .selection_symbol_right(Some("<"))
                    .unselected_symbol(Some("-"))
                    .item_hover_style(Style::new().bg(Color::Rgb(15, 103, 55)))
                    .gutter_gap(1)
                    .item_horizontal_padding((0, 2))
                    .item(
                        ListItem::new("alpha")
                            .numbered(1)
                            .gutter(ListItemGutter::text("界")),
                    )
                    .item(ListItem::new("beta").numbered(10).line("two"))
                    .on_select(Callback::new(move |e: ListEvent| {
                        events.borrow_mut().push(e.index)
                    }));
                if mixed {
                    list.item(ListItem::new("act").content(Button::new("act")))
                        .into()
                } else {
                    list.into()
                }
            }),
            viewport(32, 6),
        );
        backend.render();
        backend
    };
    let mut plain = rows(false);
    let mut mixed = rows(true);
    let capture = |b: &TestBackend<_>| {
        b.capture_frame()
            .to_fixed_grid()
            .lines()
            .take(3)
            .collect::<Vec<_>>()
            .join("\n")
    };
    let expected = capture(&plain);
    assert!(
        expected.contains('>') && expected.contains('<') && expected.contains("two"),
        "{expected}"
    );
    assert_eq!(capture(&mixed), expected);
    let normal = mixed.capture_frame().cell(11, 1).bg;
    for backend in [&mut plain, &mut mixed] {
        mouse(backend, 11, 1, MouseKind::Moved);
        backend.render();
    }
    let hover = mixed.capture_frame().cell(11, 1).bg;
    assert_ne!(hover, normal);
    assert_eq!(hover, plain.capture_frame().cell(11, 1).bg);
    mouse(&mut mixed, 11, 1, MouseKind::Down(MouseButton::Left));
    mouse(&mut mixed, 11, 1, MouseKind::Up(MouseButton::Left));
    mixed.render();
    assert_eq!(*selected.borrow(), [1]);
    // The parent has not supplied an updated selection. Down still moves 0 -> 1.
    mixed
        .send_key(KeyEvent::new(KeyCode::Down, KeyMods::NONE))
        .unwrap();
    assert_eq!(*selected.borrow(), [1, 1]);
}

#[cfg(feature = "markdown")]
#[test]
fn markdown_images_keep_links_without_pixels() {
    use tui_lipan::{DocumentImage, DocumentImageResolver};
    let clicked = Rc::new(RefCell::new(Vec::new()));
    let events = clicked.clone();
    let mut backend = TestBackend::new_with_viewport(
        Mockup::new(move || {
            let events = events.clone();
            DocumentView::new("![海](missing) [site](normal) ![](empty)")
                .markdown()
                .image_resolver(DocumentImageResolver::new(|url| {
                    assert_ne!(url, "normal");
                    DocumentImage::from_bytes(&b"bad"[..])
                }))
                .on_click(Callback::new(move |e: DocumentClickEvent| {
                    events.borrow_mut().push(e.link.unwrap().to_string())
                }))
                .into()
        }),
        viewport(24, 4),
    );
    backend.render();
    let text = backend.capture_frame().plain_text();
    assert_eq!(
        text.split_whitespace().collect::<Vec<_>>(),
        ["海", "site", "empty"]
    );
    for x in [0, 3, 8] {
        mouse(&mut backend, x, 0, MouseKind::Down(MouseButton::Left));
        mouse(&mut backend, x, 0, MouseKind::Up(MouseButton::Left));
    }
    assert_eq!(*clicked.borrow(), ["missing", "normal", "empty"]);
}

#[cfg(all(feature = "markdown", feature = "image"))]
#[test]
fn markdown_preview_keeps_one_link_across_wrap_host_capture_and_scroll() {
    use tui_lipan::host::{PixelSize, PresentOutcome};
    use tui_lipan::{DocumentImage, DocumentImageResolver, DocumentSelectEvent};
    let logo =
        DocumentImage::from_bytes(&include_bytes!("../../../assets/favicon/favicon-96x96.png")[..])
            .unwrap()
            .max_size((8, 4));
    let resolver = DocumentImageResolver::new(move |url| (url == "logo").then(|| logo.clone()));
    let clicked = Rc::new(RefCell::new(Vec::new()));
    let events = clicked.clone();
    let copied = Rc::new(RefCell::new(String::new()));
    let copy_out = copied.clone();
    let mut backend = TestBackend::new_with_viewport(
        Mockup::new(move || {
            let events = events.clone();
            let copy_out = copy_out.clone();
            DocumentView::new("![北海 coast](logo)\nEnd")
                .markdown()
                .scrollbar(false)
                .image_resolver(resolver.clone())
                .focusable(true)
                .on_click(Callback::new(move |e: DocumentClickEvent| {
                    events.borrow_mut().push((e.source_line, e.link))
                }))
                .on_select(Callback::new(move |e: DocumentSelectEvent| {
                    *copy_out.borrow_mut() = e.selected_text.to_string()
                }))
                .key("doc")
        }),
        viewport(8, 9),
    );
    backend.render();
    let cell = PixelSize {
        width: 10,
        height: 20,
    };
    assert!(backend.present(cell, |frame| {
        let images = frame.surfaces[0].images;
        assert_eq!(images.placements().len(), 1);
        let placed = images.placements()[0];
        assert_eq!(
            (placed.dest.y, placed.dest.width, placed.dest.height),
            (40, 80, 80)
        );
        assert_eq!(
            images
                .source(placed.source)
                .unwrap()
                .pixels()
                .unwrap()
                .width(),
            96
        );
        PresentOutcome::Presented
    }));
    let frame = backend.capture_frame();
    let screen = frame.to_fixed_grid();
    assert!(
        screen.lines().nth(6).unwrap().starts_with("End"),
        "{screen}"
    );
    assert_ne!(frame.cell(4, 4).bg, frame.cell(4, 8).bg);
    mouse(&mut backend, 3, 4, MouseKind::Down(MouseButton::Left));
    mouse(&mut backend, 3, 4, MouseKind::Up(MouseButton::Left));
    assert_eq!(clicked.borrow().last(), Some(&(0, Some(Arc::from("logo")))));
    mouse(&mut backend, 0, 0, MouseKind::Down(MouseButton::Left));
    mouse(&mut backend, 5, 6, MouseKind::Drag(MouseButton::Left));
    mouse(&mut backend, 5, 6, MouseKind::Up(MouseButton::Left));
    assert_eq!(&*copied.borrow(), "北海 coast\nEnd");
    backend.set_viewport(viewport(12, 3));
    backend.render();
    assert!(backend.focus_key(&"doc".into()));
    backend
        .send_key(KeyEvent::new(KeyCode::End, KeyMods::NONE))
        .unwrap();
    let scrolled = backend.capture_frame().to_fixed_grid();
    assert!(
        scrolled.lines().nth(2).unwrap().starts_with("End"),
        "{scrolled}"
    );
    assert!(backend.present(cell, |frame| {
        let images = frame.surfaces[0].images;
        let placed = images.placements()[0];
        assert_eq!(placed.dest.y, -40);
        assert_eq!(images.region(placed.visible)[0].height, 40);
        PresentOutcome::Presented
    }));
}

#[cfg(all(feature = "image", feature = "markdown"))]
#[test]
fn replacing_a_catalog_remeasures_auto_height_and_invalidates_the_visual_plan() {
    use tui_lipan::{DocumentImage, DocumentImageResolver};
    let icon =
        DocumentImage::from_bytes(&include_bytes!("../../../assets/favicon/favicon-96x96.png")[..])
            .unwrap()
            .max_size((12, 6));
    let available = DocumentImageResolver::new(move |_| Some(icon.clone()));
    let missing = DocumentImageResolver::new(|_| None);
    let active = Rc::new(Cell::new(false));
    let state = active.clone();
    let mut backend = TestBackend::new_with_viewport(
        Mockup::new(move || {
            let catalog = if state.get() { &available } else { &missing };
            let doc = DocumentView::new("![Icon](asset)")
                .markdown()
                .scrollbar(false)
                .image_resolver(catalog.clone())
                .height(Length::Auto);
            VStack::new()
                .gap(0)
                .child(doc)
                .child(Text::new("after"))
                .into()
        }),
        viewport(18, 12),
    );
    let mut check = |show, width, row| {
        active.set(show);
        backend.set_viewport(viewport(width, 12));
        backend.render();
        let screen = backend.capture_frame().to_fixed_grid();
        assert_eq!(
            screen.lines().position(|line| line.contains("after")),
            Some(row),
            "{screen}"
        );
    };
    check(false, 18, 1);
    check(true, 18, 7);
    check(true, 6, 4);
    check(false, 6, 1);
}

#[cfg(all(feature = "image", feature = "markdown"))]
#[test]
fn repeated_image_links_keep_separate_placements_and_source_anchors() {
    use tui_lipan::host::{PixelSize, PresentOutcome};
    use tui_lipan::{DocumentImage, DocumentImageResolver, DocumentLineNumberMode};
    let icon =
        DocumentImage::from_bytes(&include_bytes!("../../../assets/favicon/favicon-96x96.png")[..])
            .unwrap()
            .max_size((4, 2));
    let resolver = DocumentImageResolver::new(move |_| Some(icon.clone()));
    let jump = Rc::new(Cell::new(false));
    let state = jump.clone();
    let mut backend = TestBackend::new_with_viewport(
        Mockup::new(move || {
            let doc = DocumentView::new("![a](x) ![b](x)\nTarget\nnext\nlast")
                .markdown()
                .image_resolver(resolver.clone())
                .line_numbers(true)
                .line_number_mode(DocumentLineNumberMode::Source)
                .scrollbar(false);
            if state.get() {
                doc.scroll_to_source_line(1).into()
            } else {
                doc.into()
            }
        }),
        viewport(18, 6),
    );
    backend.render();
    let grid = backend.capture_frame().to_fixed_grid();
    let target = grid.lines().nth(5).unwrap().to_string();
    assert!(
        target.trim_start().starts_with('2') && target.contains("Target"),
        "{grid}"
    );
    let cell = PixelSize {
        width: 10,
        height: 20,
    };
    assert!(backend.present(cell, |frame| {
        let images = frame.surfaces[0].images;
        assert_eq!(
            images
                .placements()
                .iter()
                .map(|p| p.dest.y)
                .collect::<Vec<_>>(),
            [20, 60]
        );
        PresentOutcome::Presented
    }));
    jump.set(true);
    backend.set_viewport(viewport(18, 3));
    backend.render();
    assert_eq!(
        backend.capture_frame().to_fixed_grid().lines().next(),
        Some(target.as_str())
    );
    assert!(backend.present(cell, |frame| {
        assert!(frame.surfaces[0].images.placements().is_empty());
        PresentOutcome::Presented
    }));
}
