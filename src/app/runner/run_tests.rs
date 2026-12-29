use std::cell::Cell;
use std::cell::RefCell;
use std::rc::Rc;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;
use web_time::Instant;

use super::{
    AppRunner, DirtyLevel, DirtyTracker, DragState, FrameworkCommandAction,
    effective_active_drag_dirty_level, mouse_dispatch_dirty_level, spinner_frame_for_speed,
};
use crate::TextEditor;
use crate::animation::{Easing, TransitionConfig};
#[cfg(feature = "devtools")]
use crate::app::context::DevToolsConfig;
use crate::app::context::{App, FocusPolicy, InlineHeight, SurfaceMode};
use crate::app::input::convert::crossterm_events;
use crate::app::input::runtime_dispatch::should_dispatch_text_area_tab_first;
use crate::backend::terminal::Terminal as NativeTerminal;
use crate::backend::terminal::TestBackend;
use crate::callback::{Callback, ScopeId};
use crate::clipboard::{ClipboardConfig, ClipboardError, ClipboardProvider};
use crate::core::component::{Component, Context, Update};
use crate::core::element::{Element, IntoElement};
use crate::core::event::{KeyCode, KeyEvent, KeyMods, MouseButton, MouseEvent, MouseKind};
use crate::core::node::{NodeId, NodeKind, NodeTree};
use crate::host::{HostEvent, HostPointer, HostSize};
use crate::layout::LayoutEngine;
use crate::render::buffer::Cell as PaintCell;
use crate::render::primitives::Paragraph;
use crate::runtime::RuntimeCore;
#[cfg(feature = "terminal")]
use crate::style::Span;
use crate::style::{Color, HostTerminalColors, Length, Rect, Style, Theme};
#[cfg(feature = "terminal")]
use crate::widgets::Terminal;
use crate::widgets::internal::AnimatedNode;
use crate::widgets::{
    Animated, Button, DocumentView, DragPayload, DragSource, DropTarget, Frame, HStack, Input,
    List, ListItem, ListItemLine, MouseRegion, ScrollView, Spacer, Spinner, SpinnerSpeed, Text,
    TextArea, TextAreaEvent, VStack,
};
use crossterm::event::{
    KeyCode as CKeyCode, KeyEvent as CKeyEvent, KeyModifiers as CKeyModifiers,
    MouseButton as CMouseButton, MouseEvent as CMouseEvent, MouseEventKind as CMouseEventKind,
};

struct RunnerKeymapSmoke;

#[cfg(feature = "devtools")]
#[derive(Clone)]
struct RunnerDynamicThemeSmoke {
    backdrop: Rc<Cell<Color>>,
}

#[cfg(feature = "devtools")]
impl Component for RunnerDynamicThemeSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        let mut theme = Theme::default();
        theme.surface.backdrop = self.backdrop.get();
        crate::widgets::ThemeProvider::new(theme)
            .child(Text::new("root"))
            .into()
    }
}

#[derive(Clone)]
struct RecordingClipboardProvider {
    writes: Rc<RefCell<Vec<String>>>,
}

impl ClipboardProvider for RecordingClipboardProvider {
    fn read_clipboard_text(&mut self) -> Result<String, ClipboardError> {
        Ok(String::new())
    }

    fn write_clipboard_text(&mut self, text: &str) -> Result<(), ClipboardError> {
        self.writes.borrow_mut().push(text.to_string());
        Ok(())
    }
}

struct PrimaryClipboardProvider;

impl ClipboardProvider for PrimaryClipboardProvider {
    fn read_clipboard_text(&mut self) -> Result<String, ClipboardError> {
        Ok(String::new())
    }

    fn write_clipboard_text(&mut self, _text: &str) -> Result<(), ClipboardError> {
        Ok(())
    }

    fn supports_primary_selection(&self) -> bool {
        true
    }
}

impl Component for RunnerKeymapSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> crate::core::element::Element {
        Input::new("").key("input")
    }
}

/// How long the app has before it next does something on its own.
fn until_deadline<C: Component>(runner: &AppRunner<C>) -> Option<Duration> {
    let now = runner.clock_now();
    runner
        .next_deadline(now)
        .map(|due| due.saturating_duration_since(now))
}

fn c_key(ch: char) -> HostEvent {
    HostEvent::Key(crossterm_events::key(CKeyEvent::new(
        CKeyCode::Char(ch),
        CKeyModifiers::NONE,
    )))
}

fn c_pointer(kind: CMouseEventKind, column: u16, row: u16) -> HostPointer {
    crossterm_events::pointer(CMouseEvent {
        kind,
        column,
        row,
        modifiers: CKeyModifiers::NONE,
    })
}

fn c_mouse(kind: CMouseEventKind, column: u16, row: u16) -> HostEvent {
    HostEvent::Pointer(c_pointer(kind, column, row))
}

fn host_colors(bg: Color) -> HostTerminalColors {
    HostTerminalColors {
        ansi: std::array::from_fn(|i| Color::indexed(i as u8)),
        fg: Color::White,
        bg,
        ansi_reported: HostTerminalColors::ALL_ANSI_REPORTED,
        cursor: None,
    }
}

#[cfg(feature = "image")]
#[test]
fn resize_does_not_suspend_image_updates_by_default() {
    let mut runner = AppRunner::new(App::new(), RunnerKeymapSmoke, ());
    let last_tick = runner.animation.last_image_tick;

    runner.pause_images_after_resize();
    runner.pause_images_after_resize();

    assert!(runner.animation.image_animation_suspend_until.is_none());
    assert!(!runner.image_animations_suspended());
    assert_eq!(runner.animation.last_image_tick, last_tick);
}

#[test]
fn host_terminal_color_cache_generation_changes_only_when_colors_differ() {
    let runner = AppRunner::new(
        App::new().live_host_terminal_colors(true),
        RunnerKeymapSmoke,
        (),
    );
    let env = runner.core.ctx.env();
    let first = host_colors(Color::rgb(1, 2, 3));

    assert_eq!(runner.core.ctx.host_terminal_colors(), None);
    assert_eq!(runner.core.ctx.host_terminal_color_generation(), 0);

    assert!(env.set_host_terminal_colors(Some(first)));
    assert_eq!(runner.core.ctx.host_terminal_colors(), Some(first));
    assert_eq!(runner.core.ctx.host_terminal_color_generation(), 1);

    assert!(!env.set_host_terminal_colors(Some(first)));
    assert_eq!(runner.core.ctx.host_terminal_color_generation(), 1);

    let second = host_colors(Color::rgb(4, 5, 6));
    assert!(env.set_host_terminal_colors(Some(second)));
    assert_eq!(runner.core.ctx.host_terminal_colors(), Some(second));
    assert_eq!(runner.core.ctx.host_terminal_color_generation(), 2);
}

#[test]
fn host_color_scheme_advances_the_color_generation_only_on_change() {
    use crate::style::ColorScheme;
    let runner = AppRunner::new(
        App::new().live_host_terminal_colors(true),
        RunnerKeymapSmoke,
        (),
    );
    let env = runner.core.ctx.env();
    assert_eq!(env.host_color_scheme(), None);

    assert!(env.set_host_color_scheme(ColorScheme::Light));
    assert_eq!(env.host_color_scheme(), Some(ColorScheme::Light));
    assert_eq!(runner.core.ctx.host_terminal_color_generation(), 1);

    // Mode 2031 repeats the current scheme alongside palette changes; that is not a change.
    assert!(!env.set_host_color_scheme(ColorScheme::Light));
    assert_eq!(runner.core.ctx.host_terminal_color_generation(), 1);

    assert!(env.set_host_color_scheme(ColorScheme::Dark));
    assert_eq!(env.host_color_scheme(), Some(ColorScheme::Dark));
    assert_eq!(runner.core.ctx.host_terminal_color_generation(), 2);
}

#[test]
fn host_terminal_color_refresh_request_is_opt_in() {
    let mut disabled = AppRunner::new(App::new(), RunnerKeymapSmoke, ());
    disabled.core.ctx.request_host_terminal_color_refresh();
    assert!(
        !disabled
            .core
            .ctx
            .env()
            .take_host_terminal_color_refresh_request()
    );

    let mut enabled = AppRunner::new(
        App::new().live_host_terminal_colors(true),
        RunnerKeymapSmoke,
        (),
    );
    enabled.core.ctx.request_host_terminal_color_refresh();
    assert!(
        enabled
            .core
            .ctx
            .env()
            .take_host_terminal_color_refresh_request()
    );

    let mut system_theme = AppRunner::new(App::new().system_theme(), RunnerKeymapSmoke, ());
    system_theme.core.ctx.request_host_terminal_color_refresh();
    assert!(
        system_theme
            .core
            .ctx
            .env()
            .take_host_terminal_color_refresh_request()
    );
}

#[test]
fn focus_gained_host_color_refresh_request_is_opt_in() {
    let disabled = AppRunner::new(App::new(), RunnerKeymapSmoke, ());
    disabled.request_host_terminal_color_refresh_from_event();
    assert!(!disabled.take_host_terminal_color_refresh_request());

    let enabled = AppRunner::new(
        App::new().live_host_terminal_colors(true),
        RunnerKeymapSmoke,
        (),
    );
    enabled.request_host_terminal_color_refresh_from_event();
    assert!(enabled.take_host_terminal_color_refresh_request());

    let system_theme = AppRunner::new(App::new().system_theme(), RunnerKeymapSmoke, ());
    system_theme.request_host_terminal_color_refresh_from_event();
    assert!(system_theme.take_host_terminal_color_refresh_request());
}

#[test]
fn host_terminal_color_change_updates_terminal_bg_and_requests_repaint() {
    let mut runner = AppRunner::new(
        App::new()
            .live_host_terminal_colors(true)
            .host_background_hint(Some(Color::rgb(9, 9, 9))),
        RunnerKeymapSmoke,
        (),
    );
    let fallback = runner.core.theme.clone();
    let colors = host_colors(Color::rgb(10, 11, 12));

    assert!(runner.apply_host_terminal_colors(colors, true));
    assert_eq!(runner.terminal_bg, Some(colors.bg));
    assert_eq!(runner.core.theme, fallback);
    assert_eq!(runner.core.ctx.theme(), fallback);
    assert_eq!(runner.core.ctx.host_terminal_colors(), Some(colors));
    assert_eq!(runner.core.ctx.host_terminal_color_generation(), 1);
    assert!(runner.core.take_full_repaint_request());

    assert!(!runner.apply_host_terminal_colors(colors, true));
    assert!(!runner.core.take_full_repaint_request());
}

#[test]
fn system_theme_keeps_fallback_until_host_colors_apply() {
    let fallback = Theme::dracula();
    let runner = AppRunner::new(
        App::new().theme(fallback.clone()).system_theme(),
        RunnerKeymapSmoke,
        (),
    );

    assert_eq!(runner.core.theme, fallback);
    assert_eq!(runner.core.ctx.theme(), fallback);
    assert_eq!(runner.terminal_bg, None);
}

#[test]
fn system_theme_host_color_change_updates_terminal_bg_core_and_context_theme() {
    let mut runner = AppRunner::new(
        App::new()
            .theme(Theme::dracula())
            .system_theme()
            .host_background_hint(Some(Color::rgb(9, 9, 9))),
        RunnerKeymapSmoke,
        (),
    );
    let colors = host_colors(Color::rgb(10, 11, 12));
    let expected = Theme::from_host_colors(colors);

    assert!(runner.apply_host_terminal_colors(colors, true));
    assert_eq!(runner.terminal_bg, Some(colors.bg));
    assert_eq!(runner.core.theme, expected);
    assert_eq!(runner.core.ctx.theme(), expected);
    assert_eq!(runner.core.ctx.host_terminal_colors(), Some(colors));
    assert_eq!(runner.core.ctx.host_terminal_color_generation(), 1);
    assert!(runner.core.take_full_repaint_request());

    assert!(!runner.apply_host_terminal_colors(colors, true));
    assert_eq!(runner.core.theme, expected);
    assert_eq!(runner.core.ctx.theme(), expected);
    assert!(!runner.core.take_full_repaint_request());
}

#[test]
fn system_theme_startup_host_color_apply_does_not_request_repaint() {
    let mut runner = AppRunner::new(App::new().system_theme(), RunnerKeymapSmoke, ());
    let colors = host_colors(Color::rgb(10, 11, 12));
    let expected = Theme::from_host_colors(colors);

    assert!(runner.apply_host_terminal_colors(colors, false));

    assert_eq!(runner.terminal_bg, Some(colors.bg));
    assert_eq!(runner.core.theme, expected);
    assert_eq!(runner.core.ctx.theme(), expected);
    assert!(!runner.core.take_full_repaint_request());
}

#[test]
fn system_theme_palette_change_with_same_background_updates_theme() {
    let mut runner = AppRunner::new(App::new().system_theme(), RunnerKeymapSmoke, ());
    let bg = Color::rgb(10, 11, 12);
    let mut first = host_colors(bg);
    first.ansi[4] = Color::rgb(20, 80, 180);
    let mut second = host_colors(bg);
    second.ansi[4] = Color::rgb(180, 80, 20);

    assert!(runner.apply_host_terminal_colors(first, true));
    let first_theme = runner.core.theme.clone();
    assert!(runner.core.take_full_repaint_request());

    assert!(runner.apply_host_terminal_colors(second, true));

    assert_eq!(runner.terminal_bg, Some(bg));
    assert_eq!(runner.core.theme, Theme::from_host_colors(second));
    assert_eq!(runner.core.ctx.theme(), Theme::from_host_colors(second));
    assert_ne!(runner.core.theme, first_theme);
    assert!(runner.core.take_full_repaint_request());
}

#[test]
fn termina_runtime_refresh_ignores_equal_resolved_colors() {
    let mut runner = AppRunner::new(App::new().system_theme(), RunnerKeymapSmoke, ());
    let colors = host_colors(Color::rgb(10, 11, 12));

    assert!(runner.apply_host_terminal_colors(colors, true));
    assert_eq!(runner.core.ctx.host_terminal_color_generation(), 1);
    assert!(runner.core.take_full_repaint_request());

    assert!(!runner.apply_host_terminal_colors(colors, true));
    assert_eq!(runner.core.ctx.host_terminal_color_generation(), 1);
    assert!(!runner.core.take_full_repaint_request());
}

#[test]
fn previous_frame_invalidation_repaints_without_physically_clearing_first() {
    let mut terminal = NativeTerminal::new(TestBackend::new(6, 1)).unwrap();
    let draw = |frame: &mut crate::render::Frame<'_>| {
        frame.render_widget(Paragraph::new("ok"), frame.area());
    };
    terminal.draw(draw).unwrap();

    let overwritten = PaintCell::new("x");
    let updates: Vec<_> = (0..6).map(|x| (x, 0, &overwritten)).collect();
    crate::backend::terminal::Backend::draw(terminal.backend_mut(), updates.into_iter()).unwrap();
    assert_eq!(
        terminal.backend().buffer().cell((5, 0)).unwrap().symbol(),
        "x"
    );

    super::terminal_loop::invalidate_previous_frame(&mut terminal);
    assert_eq!(
        terminal.backend().buffer().cell((5, 0)).unwrap().symbol(),
        "x",
        "invalidation must not expose an empty intermediate frame"
    );

    terminal.draw(draw).unwrap();
    assert_eq!(
        terminal.backend().buffer().cell((0, 0)).unwrap().symbol(),
        "o"
    );
    assert_eq!(
        terminal.backend().buffer().cell((1, 0)).unwrap().symbol(),
        "k"
    );
    assert_eq!(
        terminal.backend().buffer().cell((5, 0)).unwrap().symbol(),
        " "
    );

    let draw_noncharacter = |frame: &mut crate::render::Frame<'_>| {
        frame.render_widget(Paragraph::new("\u{fdd0}"), frame.area());
    };
    terminal.draw(draw_noncharacter).unwrap();
    let updates: Vec<_> = (0..6).map(|x| (x, 0, &overwritten)).collect();
    crate::backend::terminal::Backend::draw(terminal.backend_mut(), updates.into_iter()).unwrap();

    super::terminal_loop::invalidate_previous_frame(&mut terminal);
    terminal.draw(draw_noncharacter).unwrap();
    assert_eq!(
        terminal.backend().buffer().cell((0, 0)).unwrap().symbol(),
        "\u{fdd0}",
        "forced repaint must not collide with drawable application content"
    );
}

#[test]
fn host_terminal_color_refresh_waits_for_quiet_window() {
    let now = Instant::now();
    let deadline = super::terminal_loop::deferred_host_color_refresh_deadline(now);

    let remaining = super::terminal_loop::host_color_refresh_wait_remaining(Some(deadline), now)
        .expect("deadline should block refresh");
    assert!(remaining > Duration::ZERO);
    assert!(remaining <= super::terminal_loop::HOST_COLOR_REFRESH_QUIET_WINDOW);
    assert_eq!(
        super::terminal_loop::host_color_refresh_wait_remaining(Some(deadline), deadline),
        None
    );
    assert_eq!(
        super::terminal_loop::host_color_refresh_wait_remaining(None, now),
        None
    );
}

#[cfg(feature = "devtools")]
#[test]
fn a_log_line_of_another_thread_wakes_the_panel() {
    use crate::debug::{DevLogEntry, LogSource};

    let wake = crate::callback::CommandWake::default();
    let queue = std::sync::Arc::default();
    let sink = super::devtools_log_sink(std::sync::Arc::clone(&queue), wake.clone());
    let line = || DevLogEntry {
        message: "line".to_owned(),
        source: LogSource::App,
    };
    sink(line());
    assert!(!wake.wait(Duration::ZERO), "a pass of this thread shows it");
    std::thread::spawn(move || sink(line())).join().unwrap();
    assert!(wake.wait(Duration::ZERO));
    assert_eq!(queue.lock().unwrap().len(), 2);
}

#[test]
fn background_command_wakes_the_event_loop_once_until_drained() {
    let (command_tx, command_rx, wake) = crate::callback::CommandTx::channel();
    let (events_tx, events) = std::sync::mpsc::channel();
    let pending = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let hook = super::terminal_loop::CommandWakeHook::install(&wake, &pending, move || {
        events_tx.send(super::RunnerEvent::Command).is_ok()
    });

    let sender = command_tx.clone();
    std::thread::spawn(move || {
        for value in 0..3_u8 {
            sender
                .send((crate::callback::ScopeId(1), Box::new(value)))
                .unwrap();
        }
    })
    .join()
    .unwrap();

    std::assert_matches!(
        events.recv_timeout(Duration::from_secs(1)),
        Ok(super::RunnerEvent::Command)
    );
    assert!(events.try_recv().is_err(), "undrained sends coalesce");
    assert_eq!(command_rx.try_iter().count(), 3);

    pending.store(false, std::sync::atomic::Ordering::Release);
    command_tx
        .send((crate::callback::ScopeId(1), Box::new(())))
        .unwrap();
    std::assert_matches!(events.try_recv(), Ok(super::RunnerEvent::Command));

    drop(hook);
    pending.store(false, std::sync::atomic::Ordering::Release);
    command_tx
        .send((crate::callback::ScopeId(1), Box::new(())))
        .unwrap();
    assert!(events.try_recv().is_err(), "an exited loop is not woken");
}

fn set_inline_viewport<C: Component>(runner: &mut AppRunner<C>, y: u16, height: u16) {
    runner.surface = super::SurfaceDriver::new(SurfaceMode::InlineEphemeral {
        height: InlineHeight::Fixed(height),
    });
    runner.set_viewport_metrics(crate::render::layout::Rect {
        x: 0,
        y,
        width: 80,
        height,
    });
}

#[test]
fn convert_coalesced_pointer_reports_outside_inline_viewport() {
    let mut runner = AppRunner::new(App::new(), RunnerKeymapSmoke, ());
    init_runner(
        &mut runner,
        RunnerKeymapSmoke,
        Rect {
            x: 0,
            y: 0,
            w: 80,
            h: 24,
        },
    );
    set_inline_viewport(&mut runner, 4, 4);

    let inside = runner.convert_pointer(c_pointer(CMouseEventKind::Drag(CMouseButton::Left), 2, 5));
    std::assert_matches!(inside, super::pointer_burst::CoalescedPointer::Inside(mouse) if mouse.kind == MouseKind::Drag(MouseButton::Left) && mouse.y == 1,
        "{inside:?}"
    );

    let outside =
        runner.convert_pointer(c_pointer(CMouseEventKind::Drag(CMouseButton::Left), 2, 2));
    assert_eq!(
        outside,
        super::pointer_burst::CoalescedPointer::OutsideViewport
    );

    let ignored = runner.convert_pointer(c_pointer(CMouseEventKind::ScrollLeft, 2, 5));
    assert_eq!(ignored, super::pointer_burst::CoalescedPointer::Ignored);
}

#[test]
fn held_modifiers_follow_the_kept_mouse_report_and_forget_it_when_reporting_stops() {
    let mut runner = AppRunner::new(App::new(), RunnerKeymapSmoke, ());
    init_runner(
        &mut runner,
        RunnerKeymapSmoke,
        Rect {
            x: 0,
            y: 0,
            w: 80,
            h: 24,
        },
    );
    let moved = |column, modifiers| {
        crossterm_events::pointer(CMouseEvent {
            kind: CMouseEventKind::Moved,
            column,
            row: 2,
            modifiers,
        })
    };
    let mut dirty = DirtyTracker::default();
    runner.core.ctx.set_modifier_key_reporting(true);

    // Ctrl was held as the pointer moved, then released while more motion was queued.
    let _ = runner.convert_pointer(moved(1, CKeyModifiers::CONTROL));
    runner.sync_pointer_modifiers(&mut dirty);
    assert!(runner.held_modifiers.ctrl);
    let _ = runner.convert_pointer(moved(2, CKeyModifiers::CONTROL));
    let _ = runner.convert_pointer(moved(3, CKeyModifiers::NONE));
    runner.sync_pointer_modifiers(&mut dirty);
    assert!(
        !runner.held_modifiers.ctrl,
        "the newest coalesced report wins"
    );

    // A Ctrl seen before reporting stops is not replayed when it resumes with no new report.
    let _ = runner.convert_pointer(moved(4, CKeyModifiers::CONTROL));
    runner.modifier_reporting_changed(true, &mut dirty);
    assert!(runner.held_modifiers.ctrl);
    runner.modifier_reporting_changed(false, &mut dirty);
    runner.modifier_reporting_changed(true, &mut dirty);
    assert_eq!(runner.held_modifiers, KeyMods::NONE);
}

#[test]
fn coalesced_drag_outside_viewport_clears_hover_after_last_in_bounds_drag() {
    let changes = Rc::new(RefCell::new(Vec::new()));
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 8,
        h: 1,
    };
    let component = DescendantMouseRegionHover {
        changes: Rc::clone(&changes),
    };
    let mut runner = AppRunner::new(App::new().mouse(false), component, ());
    init_runner(
        &mut runner,
        DescendantMouseRegionHover {
            changes: Rc::clone(&changes),
        },
        viewport,
    );
    set_inline_viewport(&mut runner, 4, 4);

    assert!(runner.update_hover(0, 0));
    assert!(runner.mouse.hovered.is_some());

    let super::pointer_burst::CoalescedPointer::Inside(drag) =
        runner.convert_pointer(c_pointer(CMouseEventKind::Drag(CMouseButton::Left), 2, 5))
    else {
        panic!("in-bounds drag should convert");
    };
    let _ = runner.dispatch_mouse(drag);
    assert_eq!(
        runner.convert_pointer(c_pointer(CMouseEventKind::Drag(CMouseButton::Left), 2, 2)),
        super::pointer_burst::CoalescedPointer::OutsideViewport
    );

    let mut dirty = DirtyTracker::default();
    runner.apply_pointer_leave(&mut dirty);
    assert!(runner.mouse.hovered.is_none());
    assert_eq!(&*changes.borrow(), &[true, false]);
}

#[test]
fn host_color_refresh_event_does_not_drop_queued_ordinary_input() {
    let (tx, rx) = std::sync::mpsc::channel();
    let colors = host_colors(Color::rgb(3, 4, 5));
    tx.send(super::RunnerEvent::Host(HostEvent::Palette(colors)))
        .unwrap();
    tx.send(super::RunnerEvent::Host(HostEvent::Resize(HostSize::new(
        90, 30,
    ))))
    .unwrap();
    tx.send(super::RunnerEvent::Host(c_mouse(
        CMouseEventKind::ScrollDown,
        2,
        3,
    )))
    .unwrap();
    tx.send(super::RunnerEvent::Host(HostEvent::Paste("paste".into())))
        .unwrap();
    tx.send(super::RunnerEvent::Host(c_key('k'))).unwrap();

    assert_eq!(
        super::terminal_loop::try_recv_channel(Some(&rx)).unwrap(),
        Some(super::RunnerEvent::Host(HostEvent::Palette(colors)))
    );
    std::assert_matches!(
        super::terminal_loop::try_recv_channel(Some(&rx)).unwrap(),
        Some(super::RunnerEvent::Host(HostEvent::Resize(HostSize {
            columns: 90,
            rows: 30,
            ..
        })))
    );
    std::assert_matches!(
        super::terminal_loop::try_recv_channel(Some(&rx)).unwrap(),
        Some(super::RunnerEvent::Host(HostEvent::Pointer(_)))
    );
    std::assert_matches!(
        super::terminal_loop::try_recv_channel(Some(&rx)).unwrap(),
        Some(super::RunnerEvent::Host(HostEvent::Paste(_)))
    );
    std::assert_matches!(
        super::terminal_loop::try_recv_channel(Some(&rx)).unwrap(),
        Some(super::RunnerEvent::Host(HostEvent::Key(_)))
    );
}

#[test]
fn fullscreen_input_channel_disconnect_is_an_error() {
    let (tx, rx) = std::sync::mpsc::channel();
    drop(tx);

    let recv_error = super::terminal_loop::recv_channel(Some(&rx), Duration::ZERO)
        .expect_err("disconnected blocking receiver should fail");
    std::assert_matches!(
        recv_error,
        crate::Error::Io(error) if error.kind() == std::io::ErrorKind::BrokenPipe);

    let (tx, rx) = std::sync::mpsc::channel();
    drop(tx);
    let try_error = super::terminal_loop::try_recv_channel(Some(&rx))
        .expect_err("disconnected non-blocking receiver should fail");
    std::assert_matches!(
        try_error,
        crate::Error::Io(error) if error.kind() == std::io::ErrorKind::BrokenPipe);
}

struct ScrollHoverSmoke;

struct ScrollMultiplierSmoke;

struct ScrollViewMultiplierSmoke;

struct TextAreaMultiplierSmoke;

struct DocumentViewMultiplierSmoke;

struct AutoSpinnerSmoke;

struct ManualSpinnerSmoke;

struct ListDescriptionSpinnerSmoke;

struct PaintOnlyMessageProbe;

#[derive(Clone)]
enum PaintOnlyMessage {
    Tick,
}

impl Component for ScrollHoverSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> crate::core::element::Element {
        List::new()
            .items([
                ListItem::new("one"),
                ListItem::new("two"),
                ListItem::new("three"),
            ])
            .item_hover_style(Style::new().bg(Color::Blue))
            .into()
    }
}

impl Component for ScrollMultiplierSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> crate::core::element::Element {
        List::new()
            .items((0..10).map(|i| ListItem::new(format!("item-{i}"))))
            .into()
    }
}

impl Component for ScrollViewMultiplierSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> crate::core::element::Element {
        ScrollView::new()
            .height(Length::Px(1))
            .scroll_wheel_multiplier(2)
            .children((0..10).map(|i| Text::new(format!("row-{i}")).into()))
            .into()
    }
}

impl Component for TextAreaMultiplierSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> crate::core::element::Element {
        TextArea::new(
            (0..10)
                .map(|i| format!("line-{i}"))
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .border(false)
        .height(Length::Px(1))
        .scroll_wheel_multiplier(2)
        .into()
    }
}

impl Component for DocumentViewMultiplierSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> crate::core::element::Element {
        DocumentView::new(
            (0..10)
                .map(|i| format!("line-{i} with horizontal overflow"))
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .wrap(false)
        .border(false)
        .height(Length::Px(1))
        .scroll_wheel_multiplier(2)
        .into()
    }
}

impl Component for AutoSpinnerSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> crate::core::element::Element {
        Spinner::new().into()
    }
}

impl Component for ListDescriptionSpinnerSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> crate::core::element::Element {
        List::new()
            .items([
                ListItem::new("Deploy")
                    .description("building")
                    .description_spinner(Spinner::new()),
                ListItem::new("Index").line(
                    ListItemLine::new("shard 2")
                        .description("scanning")
                        .description_spinner(Spinner::new().frame(3)),
                ),
            ])
            .into()
    }
}

impl Component for ManualSpinnerSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> crate::core::element::Element {
        Spinner::new().frame(7).into()
    }
}

impl Component for PaintOnlyMessageProbe {
    type Message = PaintOnlyMessage;
    type Properties = ();
    type State = crate::TextSource;

    fn create_state(&self, _: &()) -> Self::State {
        crate::TextSource::new([crate::Span::new("paint-probe")])
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> crate::KeyUpdate {
        #[cfg(feature = "terminal")]
        if key.code == KeyCode::Char('t') {
            ctx.state.set([crate::Span::new("live")]);
            return crate::KeyUpdate::handled(Update::terminal_paint());
        }
        if key.code == KeyCode::Char('p') {
            return crate::KeyUpdate::handled(self.update(PaintOnlyMessage::Tick, ctx));
        }
        crate::KeyUpdate::unhandled(Update::none())
    }

    fn update(&mut self, PaintOnlyMessage::Tick: Self::Message, ctx: &mut Context<Self>) -> Update {
        ctx.state.set([crate::Span::new("tick")]);
        Update::paint()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        Text::from_source(ctx.state.clone()).into()
    }
}

struct StationaryAutoscrollSmoke;

struct StandaloneAutoscrollTextAreaSmoke;

struct StandaloneAutoscrollDocumentViewSmoke;

struct ScrollSelectionTextAreaSmoke;

struct ScrollSelectionDocumentViewSmoke;

struct NestedScrollSelectionTextAreaSmoke;

struct NestedScrollSelectionDocumentViewSmoke;

#[derive(Clone, Debug)]
struct DragTestPayload {
    label: Arc<str>,
}

#[derive(Clone)]
struct DragDropSmoke {
    log: Rc<RefCell<Vec<String>>>,
    source_group: Option<Arc<str>>,
    left_group: Option<Arc<str>>,
    right_group: Option<Arc<str>>,
}

#[derive(Clone)]
struct AnimatedPairSmoke {
    hidden: Rc<Cell<bool>>,
}

#[derive(Clone)]
struct AnimatedHeightSmoke {
    open: Rc<Cell<bool>>,
}

#[derive(Clone)]
struct AnimatedColorSmoke {
    active: Rc<Cell<bool>>,
}

#[derive(Clone)]
struct AnimatedPositionSmoke {
    shifted_height: u16,
    shifted: Rc<Cell<bool>>,
    ended: Rc<Cell<u32>>,
    duration: Duration,
}

#[derive(Clone)]
struct AnimatedPositionRetargetSmoke {
    leading_width: Rc<Cell<u16>>,
    ended: Rc<Cell<u32>>,
    duration: Duration,
}

struct SmoothScrollViewSmoke;

#[derive(Clone)]
struct SmoothWheelScrollSmoke {
    offsets: Rc<RefCell<Vec<usize>>>,
}

struct SmoothDocumentViewSmoke;

struct SmoothTextAreaSmoke;

impl Component for StationaryAutoscrollSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> crate::core::element::Element {
        let body = (0..24)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n");

        ScrollView::new()
            .child(DocumentView::new(body).border(false))
            .into()
    }
}

impl Component for StandaloneAutoscrollTextAreaSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> crate::core::element::Element {
        let body = (0..24)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n");

        TextArea::new(body).line_numbers(false).border(false).into()
    }
}

impl Component for StandaloneAutoscrollDocumentViewSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> crate::core::element::Element {
        let body = (0..24)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n");

        DocumentView::new(body).border(false).into()
    }
}

impl Component for ScrollSelectionTextAreaSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> crate::core::element::Element {
        TextArea::new("zero\none\ntwo")
            .line_numbers(false)
            .border(false)
            .into()
    }
}

impl Component for ScrollSelectionDocumentViewSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> crate::core::element::Element {
        DocumentView::new("zero\none\ntwo").border(false).into()
    }
}

impl Component for NestedScrollSelectionTextAreaSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> crate::core::element::Element {
        ScrollView::new()
            .child(
                TextArea::new("zero\none\ntwo")
                    .line_numbers(false)
                    .border(false)
                    .scroll_wheel(false),
            )
            .into()
    }
}

impl Component for NestedScrollSelectionDocumentViewSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> crate::core::element::Element {
        ScrollView::new()
            .child(
                DocumentView::new("zero\none\ntwo")
                    .border(false)
                    .scroll_wheel(false),
            )
            .into()
    }
}

impl Component for DragDropSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        let log = self.log.clone();
        let mut source = DragSource::new()
            .focusable(true)
            .child(
                Frame::new()
                    .title("Source")
                    .border(true)
                    .padding(1)
                    .height(crate::style::Length::Px(3))
                    .child(Text::new("Drag card")),
            )
            .threshold(3)
            .preview_label("Card A")
            .dragging_style(Style::new().bg(Color::Blue))
            .on_drag_start(move |_| {
                log.borrow_mut().push("start".to_string());
                Some(Box::new(DragTestPayload {
                    label: Arc::from("Card A"),
                }) as Box<dyn DragPayload>)
            });
        if let Some(group) = self.source_group.clone() {
            source = source.drag_group(group);
        }

        let cancel_log = self.log.clone();
        source = source.on_drag_cancel(Callback::new(
            move |event: crate::widgets::DragCancelEvent| {
                let payload = event
                    .payload
                    .downcast_ref::<DragTestPayload>()
                    .expect("payload should downcast");
                cancel_log
                    .borrow_mut()
                    .push(format!("cancel:{}", payload.label));
            },
        ));

        VStack::new()
            .gap(1)
            .child(
                Element::from(source)
                    .min_height(crate::style::Length::Px(3))
                    .max_height(crate::style::Length::Px(3))
                    .key("source"),
            )
            .child(
                HStack::new()
                    .gap(1)
                    .child(make_drop_target(
                        self.log.clone(),
                        "left",
                        self.left_group.clone(),
                    ))
                    .child(make_drop_target(
                        self.log.clone(),
                        "right",
                        self.right_group.clone(),
                    ))
                    .min_height(crate::style::Length::Px(4))
                    .max_height(crate::style::Length::Px(4)),
            )
            .into()
    }
}

impl Component for AnimatedPairSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        let hidden = self.hidden.get();
        let transition = TransitionConfig {
            duration: Duration::from_millis(100),
            easing: Easing::Linear,
        };

        VStack::new()
            .child(
                Animated::new(Text::new("left"))
                    .opacity(if hidden { 0.0 } else { 1.0 })
                    .transition(transition)
                    .key("left"),
            )
            .child(
                Animated::new(Text::new("right"))
                    .opacity(if hidden { 0.0 } else { 1.0 })
                    .transition(transition)
                    .key("right"),
            )
            .into()
    }
}

impl Component for AnimatedHeightSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        let open = self.open.get();
        let transition = TransitionConfig {
            duration: Duration::from_millis(100),
            easing: Easing::Linear,
        };

        VStack::new()
            .child(Text::new("before"))
            .child(
                Animated::new(
                    Frame::new().border(true).child(
                        VStack::new()
                            .child(Text::new("alpha"))
                            .child(Text::new("beta"))
                            .child(Text::new("gamma")),
                    ),
                )
                .height(if open { Length::Auto } else { Length::Px(0) })
                .transition(transition)
                .key("panel"),
            )
            .child(Text::new("after"))
            .into()
    }
}

impl Component for AnimatedColorSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        let transition = TransitionConfig {
            duration: Duration::from_millis(100),
            easing: Easing::Linear,
        };
        let active = self.active.get();

        Animated::new(Text::new("color"))
            .fg(if active {
                Color::rgb(255, 128, 32)
            } else {
                Color::rgb(16, 24, 32)
            })
            .bg(if active {
                Color::rgb(4, 8, 12)
            } else {
                Color::rgb(180, 120, 60)
            })
            .transition(transition)
            .key("color")
    }
}

impl Component for AnimatedPositionSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        let transition = TransitionConfig {
            duration: self.duration,
            easing: Easing::Linear,
        };
        let ended = self.ended.clone();
        let animated = Animated::new(Text::new("move"))
            .position_transition(true)
            .transition(transition)
            .on_position_transition_end(Callback::new(move |_| {
                ended.set(ended.get() + 1);
            }))
            .key("moving");
        let spacer =
            Spacer::new()
                .width(Length::Px(10))
                .height(Length::Px(if self.shifted.get() {
                    self.shifted_height
                } else {
                    1
                }));

        if self.shifted.get() {
            HStack::new().child(spacer).child(animated).into()
        } else {
            HStack::new().child(animated).child(spacer).into()
        }
    }
}

impl Component for AnimatedPositionRetargetSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        let transition = TransitionConfig {
            duration: self.duration,
            easing: Easing::Linear,
        };
        let ended = self.ended.clone();

        HStack::new()
            .child(
                Spacer::new()
                    .width(Length::Px(self.leading_width.get()))
                    .height(Length::Px(1)),
            )
            .child(
                Animated::new(Text::new("move"))
                    .position_transition(true)
                    .transition(transition)
                    .on_position_transition_end(Callback::new(move |_| {
                        ended.set(ended.get() + 1);
                    }))
                    .key("moving"),
            )
            .into()
    }
}

fn smooth_test_transition() -> TransitionConfig {
    TransitionConfig {
        duration: Duration::from_millis(100),
        easing: Easing::Linear,
    }
}

impl Component for SmoothScrollViewSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        Element::from(
            ScrollView::new()
                .height(Length::Px(4))
                .children(
                    (0..10).map(|idx| Text::new(format!("row {idx}")).key(format!("row-{idx}"))),
                )
                .scroll_to_key("row-8")
                .scroll_transition(smooth_test_transition()),
        )
        .key("smooth-scroll")
    }
}

impl Component for SmoothWheelScrollSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        let offsets = self.offsets.clone();
        Element::from(
            ScrollView::new()
                .height(Length::Px(4))
                .smooth_wheel_scroll(true)
                .scroll_acceleration(100.0)
                .on_scroll(Callback::new(move |event: crate::widgets::ScrollEvent| {
                    offsets.borrow_mut().push(event.offset);
                }))
                .children((0..10).map(|idx| Text::new(format!("row {idx}")).into())),
        )
        .key("smooth-wheel-scroll")
    }
}

impl Component for SmoothDocumentViewSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        Element::from(
            DocumentView::new(
                (0..10)
                    .map(|idx| format!("line {idx}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            )
            .border(false)
            .height(Length::Px(4))
            .scroll_to_source_line(8)
            .scroll_transition(smooth_test_transition()),
        )
        .key("smooth-doc")
    }
}

impl Component for SmoothTextAreaSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        Element::from(
            TextArea::new(
                (0..10)
                    .map(|idx| format!("line {idx}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
            )
            .border(false)
            .height(Length::Px(4))
            .scroll_to_line(8)
            .scroll_transition(smooth_test_transition()),
        )
        .key("smooth-text-area")
    }
}

fn make_drop_target(
    log: Rc<RefCell<Vec<String>>>,
    name: &'static str,
    group: Option<Arc<str>>,
) -> Element {
    let mut target = DropTarget::new()
        .child(
            Element::from(
                Frame::new()
                    .title(name)
                    .border(true)
                    .padding(1)
                    .width(crate::style::Length::Px(14))
                    .height(crate::style::Length::Px(4))
                    .child(Text::new(format!("Target {name}"))),
            )
            .key(format!("{name}-frame")),
        )
        .highlight_fill(Style::new().bg(Color::DarkGray))
        .on_drag_over(Callback::new({
            let log = log.clone();
            move |_| {
                log.borrow_mut().push(format!("over:{name}"));
            }
        }))
        .on_drag_leave(Callback::new({
            let log = log.clone();
            move |_| {
                log.borrow_mut().push(format!("leave:{name}"));
            }
        }))
        .on_drop(Callback::new(move |event: crate::widgets::DropEvent| {
            let payload = event
                .payload
                .downcast_ref::<DragTestPayload>()
                .expect("payload should downcast");
            log.borrow_mut()
                .push(format!("drop:{name}:{}", payload.label));
        }));
    if let Some(group) = group {
        target = target.accept_group(group);
    }
    Element::from(target).key(name)
}

fn init_runner<C: Component>(runner: &mut AppRunner<C>, component: C, viewport: Rect)
where
    C::Properties: Default,
{
    let scroll_multiplier = runner.core.ctx.env().scroll_multiplier.get();
    runner.core = RuntimeCore::new_test(
        component,
        Default::default(),
        viewport,
        Theme::default(),
        SurfaceMode::Fullscreen,
        Rc::new(Cell::new(false)),
    )
    .into();
    runner
        .core
        .ctx
        .env()
        .scroll_multiplier
        .set(scroll_multiplier);
    runner.core.init();
    runner.core.render_element(viewport, None, None, None);
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyMods::default())
}

fn ctrl_char(ch: char) -> KeyEvent {
    KeyEvent::new(
        KeyCode::Char(ch),
        KeyMods {
            ctrl: true,
            ..KeyMods::default()
        },
    )
}

fn node_id_by_key(tree: &NodeTree, key: &str) -> NodeId {
    tree.iter()
        .find(|node| {
            node.key
                .as_ref()
                .is_some_and(|node_key| node_key.as_ref() == key)
        })
        .map(|node| node.id)
        .expect("node with key should exist")
}

fn node_center<C: Component>(runner: &AppRunner<C>, key: &str) -> (u16, u16) {
    let id = node_id_by_key(&runner.core.tree, key);
    let rect = runner.core.tree.node(id).rect;
    (
        rect.x.saturating_add((rect.w / 2) as i16) as u16,
        rect.y.saturating_add((rect.h / 2) as i16) as u16,
    )
}

fn arm_drag_from_source(runner: &mut AppRunner<DragDropSmoke>) -> (u16, u16) {
    let source_id = node_id_by_key(&runner.core.tree, "source");
    let (sx, sy) = node_center(runner, "source");
    let origin_local = runner.core.tree.node(source_id).rect.local_point(sx, sy);
    runner.mouse.pending_drag_source = Some(crate::app::input::mouse::DragSourceGrab {
        node_id: source_id,
        origin_local,
    });
    runner.mouse.left_down_pos = Some((sx, sy));
    (sx, sy)
}

fn point_has_drop_target<C: Component>(runner: &AppRunner<C>, x: u16, y: u16) -> bool {
    let mut cur = runner.core.tree.hit_test(x as i16, y as i16);
    while let Some(id) = cur {
        let node = runner.core.tree.node(id);
        if matches!(node.kind, NodeKind::DropTarget(_)) {
            return true;
        }
        cur = node.parent;
    }
    false
}

fn first_spinner_node<C: Component>(runner: &AppRunner<C>) -> (usize, bool, SpinnerSpeed) {
    runner
        .core
        .tree
        .iter()
        .find_map(|node| match &node.kind {
            NodeKind::Spinner(spinner) => Some((spinner.frame, spinner.auto_frame, spinner.speed)),
            _ => None,
        })
        .expect("spinner node should exist")
}

/// Frames of the primary item's description spinner and the extra line's spinner.
fn first_list_description_spinners<C: Component>(runner: &AppRunner<C>) -> (usize, usize) {
    runner
        .core
        .tree
        .iter()
        .find_map(|node| match &node.kind {
            NodeKind::List(list) => {
                let item = list.items.get(0)?;
                let primary = item.description_spinner.as_ref()?.frame;
                let line = list.items[1].extra_lines[0]
                    .description_spinner
                    .as_ref()?
                    .frame;
                Some((primary, line))
            }
            _ => None,
        })
        .expect("list node with description spinners should exist")
}

fn drag_source_dragging<C: Component>(runner: &AppRunner<C>) -> bool {
    let id = node_id_by_key(&runner.core.tree, "source");
    match &runner.core.tree.node(id).kind {
        NodeKind::DragSource(node) => node.is_dragging,
        _ => panic!("expected DragSource node"),
    }
}

#[test]
fn custom_spinner_speed_can_land_between_normal_and_slow() {
    assert_eq!(spinner_frame_for_speed(12, SpinnerSpeed::Normal), 6);
    assert_eq!(
        spinner_frame_for_speed(12, SpinnerSpeed::Custom { frame_ms: 150 }),
        4
    );
    assert_eq!(spinner_frame_for_speed(12, SpinnerSpeed::Slow), 3);
}

#[test]
fn auto_spinner_syncs_to_current_runtime_frame() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 10,
        h: 1,
    };
    let mut runner = AppRunner::new(App::new().mouse(false), AutoSpinnerSmoke, ());
    init_runner(&mut runner, AutoSpinnerSmoke, viewport);

    runner.animation.spinner_frame = 9;
    runner.update_spinner_frames();

    let (frame, auto_frame, speed) = first_spinner_node(&runner);
    assert!(auto_frame);
    assert_eq!(frame, spinner_frame_for_speed(9, speed));
}

#[test]
fn list_description_spinners_sync_to_current_runtime_frame() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 4,
    };
    let mut runner = AppRunner::new(App::new().mouse(false), ListDescriptionSpinnerSmoke, ());
    init_runner(&mut runner, ListDescriptionSpinnerSmoke, viewport);

    assert!(
        runner.core.tree.has_spinners(),
        "a description spinner must register the list as animated"
    );

    runner.animation.spinner_frame = 9;
    runner.update_spinner_frames();

    let (item, line) = first_list_description_spinners(&runner);
    assert_eq!(item, spinner_frame_for_speed(9, SpinnerSpeed::Normal));
    assert_eq!(line, 3, "an explicit frame stays put on an extra line");
}

#[test]
fn manual_spinner_frame_is_not_overwritten_by_runtime_tick() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 10,
        h: 1,
    };
    let mut runner = AppRunner::new(App::new().mouse(false), ManualSpinnerSmoke, ());
    init_runner(&mut runner, ManualSpinnerSmoke, viewport);

    runner.animation.spinner_frame = 9;
    runner.update_spinner_frames();

    let (frame, auto_frame, _) = first_spinner_node(&runner);
    assert!(!auto_frame);
    assert_eq!(frame, 7);
}

#[test]
fn spinner_damage_tracks_glyph_changes_not_clock_ticks() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 12,
    };
    let mut runner = AppRunner::new(App::new().mouse(false), AutoSpinnerSmoke, ());
    init_runner(&mut runner, AutoSpinnerSmoke, viewport);
    for (tick, changed) in [(1, false), (2, true), (3, false), (4, true), (24, false)] {
        runner.animation.spinner_frame = tick;
        assert_eq!(runner.update_spinner_frames(), changed, "tick {tick}");
        assert_eq!(
            runner.animation.paint_damage.nodes.len(),
            usize::from(changed)
        );
        runner.animation.paint_damage.nodes.clear();
    }
}

#[test]
fn spinner_deadlines_follow_speeds_instead_of_unused_fifty_ms_ticks() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 12,
    };
    let mut runner = AppRunner::new(App::new().mouse(false), AutoSpinnerSmoke, ());
    init_runner(&mut runner, AutoSpinnerSmoke, viewport);
    let id = runner.core.tree.spinner_ids()[0];
    for (speed, tick, wait_ms) in [
        (SpinnerSpeed::Fast, 0, 50),
        (SpinnerSpeed::Normal, 0, 100),
        (SpinnerSpeed::Slow, 0, 200),
        (SpinnerSpeed::Custom { frame_ms: 150 }, 0, 150),
        (SpinnerSpeed::Custom { frame_ms: 75 }, 0, 100),
        (SpinnerSpeed::Custom { frame_ms: 75 }, 2, 50),
        (SpinnerSpeed::Custom { frame_ms: 0 }, 0, 50),
    ] {
        let NodeKind::Spinner(node) = &mut runner.core.tree.node_mut(id).kind else {
            panic!("spinner")
        };
        node.speed = speed;
        runner.animation.spinner_frame = tick;
        runner.update_spinner_frames();
        assert_eq!(
            runner.animation.spinner_tick_interval,
            Duration::from_millis(wait_ms),
            "{speed:?} at {tick}"
        );
    }
}

#[test]
fn procedural_spinners_animate_even_when_their_fallback_glyphs_are_identical() {
    for style in [
        crate::widgets::SpinnerStyle::OpenCode,
        crate::widgets::SpinnerStyle::Lightsaber,
    ] {
        let viewport = Rect {
            x: 0,
            y: 0,
            w: 20,
            h: 12,
        };
        let mut runner = AppRunner::new(App::new().mouse(false), AutoSpinnerSmoke, ());
        init_runner(&mut runner, AutoSpinnerSmoke, viewport);
        let id = runner.core.tree.spinner_ids()[0];
        let NodeKind::Spinner(node) = &mut runner.core.tree.node_mut(id).kind else {
            panic!("spinner")
        };
        node.spinner_style = style.into();
        runner.animation.spinner_frame = 1;
        assert!(!runner.update_spinner_frames());
        runner.animation.spinner_frame = 2;
        assert!(runner.update_spinner_frames(), "{style:?}");
        // A ~3 s stall jumps 30 frames: equal modulo OpenCode's 30 fallback frames, but not
        // modulo its 44-phase rendered cycle.
        runner.animation.spinner_frame = 62;
        assert!(runner.update_spinner_frames(), "{style:?} after a stall");
    }
}

#[derive(Clone)]
struct RetainedSpinnerSmoke {
    views: Rc<Cell<usize>>,
}

impl Component for RetainedSpinnerSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &()) {}

    fn update(&mut self, _msg: (), _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        self.views.set(self.views.get() + 1);
        VStack::new()
            .child(Spinner::new().height(Length::Px(1)))
            .child(Text::new("unchanged wide 界 content").height(Length::Flex(1)))
            .into()
    }
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn spinner_paints_reuse_the_retained_frame_without_rebuilding_or_growing_damage() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 12,
    };
    let views = Rc::new(Cell::new(0));
    let component = RetainedSpinnerSmoke {
        views: views.clone(),
    };
    let mut runner = AppRunner::new(App::new().mouse(false), component.clone(), ());
    init_runner(&mut runner, component, viewport);
    let mut terminal = crate::backend::create_test_terminal(40, 12).unwrap();
    runner.render_paint_only(&mut terminal).unwrap();
    let initial = runner.presentation.frame.clone().unwrap();
    let view_count = views.get();
    for tick in (2..=80).step_by(2) {
        runner.animation.spinner_frame = tick;
        assert!(runner.update_spinner_frames());
        runner.render_damage_paint_only(&mut terminal).unwrap();
        assert!(terminal.patched);
        assert!(runner.animation.paint_damage.nodes.is_empty());
        assert_eq!(views.get(), view_count);
        let frame = runner.presentation.frame.as_ref().unwrap();
        for y in 1..12 {
            for x in 0..40 {
                assert_eq!(frame[(x, y)], initial[(x, y)], "unchanged cell {x},{y}");
            }
        }
    }
    // Includes returning to the original glyph, followed by an ordinary full draw.
    let patched = runner.presentation.frame.clone().unwrap();
    runner.render_paint_only(&mut terminal).unwrap();
    assert_eq!(runner.presentation.frame.as_ref(), Some(&patched));
    assert!(!terminal.patched);
}

#[test]
fn list_description_spinner_skips_unchanged_and_manual_frames() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 12,
    };
    let mut runner = AppRunner::new(App::new().mouse(false), ListDescriptionSpinnerSmoke, ());
    init_runner(&mut runner, ListDescriptionSpinnerSmoke, viewport);
    runner.animation.spinner_frame = 1;
    assert!(!runner.update_spinner_frames());
    runner.animation.spinner_frame = 2;
    assert!(runner.update_spinner_frames());
    assert_eq!(first_list_description_spinners(&runner), (1, 3));
    runner.animation.spinner_frame = 3;
    assert!(!runner.update_spinner_frames());
    assert_eq!(
        runner.animation.paint_damage.nodes.len(),
        1,
        "paced frames coalesce damage"
    );
}

fn drop_target_highlighted<C: Component>(runner: &AppRunner<C>, key: &str) -> bool {
    let id = node_id_by_key(&runner.core.tree, key);
    match &runner.core.tree.node(id).kind {
        NodeKind::DropTarget(node) => node.dnd_highlighted,
        _ => panic!("expected DropTarget node"),
    }
}

fn animated_child_height<C: Component>(runner: &AppRunner<C>, key: &str) -> u16 {
    let id = node_id_by_key(&runner.core.tree, key);
    let node = runner.core.tree.node(id);
    let child_id = *node
        .children
        .first()
        .expect("animated node should have child");
    runner.core.tree.node(child_id).rect.h
}

fn animated_node_by_key<'a, C: Component>(runner: &'a AppRunner<C>, key: &str) -> &'a AnimatedNode {
    let id = node_id_by_key(&runner.core.tree, key);
    match &runner.core.tree.node(id).kind {
        NodeKind::Animated(node) => node,
        _ => panic!("expected animated node"),
    }
}

#[test]
fn smooth_scroll_tracking_registers_active_nodes_and_drops_completed_transitions() {
    let mut runner = AppRunner::new(App::new().mouse(false), SmoothDocumentViewSmoke, ());
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 4,
    };
    init_runner(&mut runner, SmoothDocumentViewSmoke, viewport);

    assert!(runner.core.tree.has_animated_scrolls());
    assert_eq!(runner.core.tree.animated_scroll_ids().len(), 1);

    let (changed, needs_paint, needs_layout) =
        runner.update_smooth_scrolls(Duration::from_millis(100));

    assert!(changed);
    assert!(needs_paint);
    assert!(!needs_layout);
    assert!(!runner.core.tree.has_animated_scrolls());
    assert!(runner.core.tree.animated_scroll_ids().is_empty());
}

#[test]
fn smooth_scroll_view_tick_marks_layout_dirty_and_updates_offset() {
    let mut runner = AppRunner::new(App::new().mouse(false), SmoothScrollViewSmoke, ());
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 4,
    };
    init_runner(&mut runner, SmoothScrollViewSmoke, viewport);

    let id = node_id_by_key(&runner.core.tree, "smooth-scroll");
    assert!(runner.core.tree.has_animated_scrolls());

    let (changed, needs_paint, needs_layout) =
        runner.update_smooth_scrolls(Duration::from_millis(50));

    assert!(changed);
    assert!(!needs_paint);
    assert!(needs_layout);
    match &runner.core.tree.node(id).kind {
        NodeKind::ScrollView(node) => {
            assert!(node.offset > 0);
            assert_eq!(node.scroll_offset, node.offset);
            assert_eq!(node.scroll_override, Some(node.offset));
        }
        _ => panic!("expected ScrollView node"),
    }
}

#[test]
fn smooth_wheel_scroll_tick_marks_layout_dirty_and_emits_scroll() {
    let offsets = Rc::new(RefCell::new(Vec::new()));
    let component = SmoothWheelScrollSmoke {
        offsets: offsets.clone(),
    };
    let mut runner = AppRunner::new(App::new().mouse(false), component.clone(), ());
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 4,
    };
    init_runner(&mut runner, component, viewport);

    let id = node_id_by_key(&runner.core.tree, "smooth-wheel-scroll");
    assert!(crate::app::input::handlers::scroll_view::handle_scroll(
        &mut runner.core.tree,
        id,
        crate::widgets::internal::ScrollAction::LineDown(1),
    ));
    assert!(runner.core.tree.has_animated_scrolls());

    let (changed, needs_paint, needs_layout) =
        runner.update_smooth_scrolls(Duration::from_millis(50));

    assert!(changed);
    assert!(!needs_paint);
    assert!(needs_layout);
    match &runner.core.tree.node(id).kind {
        NodeKind::ScrollView(node) => {
            assert!(node.offset > 0);
            assert_eq!(node.scroll_override, Some(node.offset));
            assert_eq!(offsets.borrow().as_slice(), &[node.offset]);
        }
        _ => panic!("expected ScrollView node"),
    }
}

#[test]
fn smooth_document_view_tick_marks_paint_dirty_and_updates_offset() {
    let mut runner = AppRunner::new(App::new().mouse(false), SmoothDocumentViewSmoke, ());
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 4,
    };
    init_runner(&mut runner, SmoothDocumentViewSmoke, viewport);

    let id = node_id_by_key(&runner.core.tree, "smooth-doc");
    let (changed, needs_paint, needs_layout) =
        runner.update_smooth_scrolls(Duration::from_millis(50));

    assert!(changed);
    assert!(needs_paint);
    assert!(!needs_layout);
    match &runner.core.tree.node(id).kind {
        NodeKind::DocumentView(node) => {
            assert!(node.scroll_offset > 0);
            assert_eq!(node.scroll_override, Some(node.scroll_offset));
        }
        _ => panic!("expected DocumentView node"),
    }
}

#[test]
fn smooth_text_area_tick_marks_paint_dirty_and_updates_offset() {
    let mut runner = AppRunner::new(App::new().mouse(false), SmoothTextAreaSmoke, ());
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 4,
    };
    init_runner(&mut runner, SmoothTextAreaSmoke, viewport);

    let id = node_id_by_key(&runner.core.tree, "smooth-text-area");
    let (changed, needs_paint, needs_layout) =
        runner.update_smooth_scrolls(Duration::from_millis(50));

    assert!(changed);
    assert!(needs_paint);
    assert!(!needs_layout);
    match &runner.core.tree.node(id).kind {
        NodeKind::TextArea(node) => {
            assert!(node.scroll_offset > 0);
            assert_eq!(node.scroll_override, Some(node.scroll_offset));
        }
        _ => panic!("expected TextArea node"),
    }
}

#[test]
fn update_animated_widgets_registers_and_ticks_all_animated_nodes_in_one_epoch() {
    let hidden = Rc::new(Cell::new(false));
    let mut runner = AppRunner::new(
        App::new().mouse(false),
        AnimatedPairSmoke {
            hidden: hidden.clone(),
        },
        (),
    );
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 10,
    };
    init_runner(
        &mut runner,
        AnimatedPairSmoke {
            hidden: hidden.clone(),
        },
        viewport,
    );

    hidden.set(true);
    runner.core.render_element(viewport, None, None, None);

    assert!(runner.core.tree.has_animated_widgets());
    assert_eq!(runner.core.tree.animated_widget_ids().len(), 2);

    let left_id = node_id_by_key(&runner.core.tree, "left");
    let right_id = node_id_by_key(&runner.core.tree, "right");

    match (
        &runner.core.tree.node(left_id).kind,
        &runner.core.tree.node(right_id).kind,
    ) {
        (NodeKind::Animated(left), NodeKind::Animated(right)) => {
            assert!(left.opacity_anim.is_some());
            assert!(right.opacity_anim.is_some());
            assert_eq!(left.opacity, 1.0);
            assert_eq!(right.opacity, 1.0);
        }
        _ => panic!("expected animated nodes"),
    }

    let (changed, needs_paint, needs_layout) =
        runner.update_animated_widgets(Duration::from_millis(50));

    assert!(changed);
    assert!(needs_paint);
    assert!(!needs_layout);
    assert_eq!(runner.core.tree.animated_widget_ids().len(), 2);

    match (
        &runner.core.tree.node(left_id).kind,
        &runner.core.tree.node(right_id).kind,
    ) {
        (NodeKind::Animated(left), NodeKind::Animated(right)) => {
            assert!((left.opacity - 0.5).abs() < 0.01);
            assert!((right.opacity - 0.5).abs() < 0.01);
        }
        _ => panic!("expected animated nodes"),
    }
}

#[test]
fn animated_height_transition_moves_through_intermediate_sizes_instead_of_snapping() {
    let open = Rc::new(Cell::new(false));
    let mut runner = AppRunner::new(
        App::new().mouse(false),
        AnimatedHeightSmoke { open: open.clone() },
        (),
    );
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 60,
        h: 16,
    };
    init_runner(
        &mut runner,
        AnimatedHeightSmoke { open: open.clone() },
        viewport,
    );

    assert_eq!(animated_child_height(&runner, "panel"), 0);

    open.set(true);
    runner.core.render_element(viewport, None, None, None);
    assert_eq!(animated_child_height(&runner, "panel"), 0);

    let (_, _, needs_layout) = runner.update_animated_widgets(Duration::from_millis(50));
    assert!(needs_layout);
    runner.core.render_element(viewport, None, None, None);

    let mid_open = animated_child_height(&runner, "panel");
    assert!(mid_open > 0);
    assert!(mid_open < 5);

    let (_, _, needs_layout) = runner.update_animated_widgets(Duration::from_millis(50));
    assert!(needs_layout);
    runner.core.render_element(viewport, None, None, None);

    assert_eq!(animated_child_height(&runner, "panel"), 5);

    open.set(false);
    runner.core.render_element(viewport, None, None, None);
    assert_eq!(animated_child_height(&runner, "panel"), 5);

    let (_, _, needs_layout) = runner.update_animated_widgets(Duration::from_millis(50));
    assert!(needs_layout);
    runner.core.render_element(viewport, None, None, None);

    let mid_closed = animated_child_height(&runner, "panel");
    assert!(mid_closed > 0);
    assert!(mid_closed < 5);

    let (_, _, needs_layout) = runner.update_animated_widgets(Duration::from_millis(50));
    assert!(needs_layout);
    runner.core.render_element(viewport, None, None, None);

    assert_eq!(animated_child_height(&runner, "panel"), 0);
}

#[test]
fn animated_color_transition_marks_paint_dirty_without_layout_dirty() {
    let active = Rc::new(Cell::new(false));
    let mut runner = AppRunner::new(
        App::new().mouse(false),
        AnimatedColorSmoke {
            active: active.clone(),
        },
        (),
    );
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 30,
        h: 4,
    };
    init_runner(
        &mut runner,
        AnimatedColorSmoke {
            active: active.clone(),
        },
        viewport,
    );

    active.set(true);
    runner.core.render_element(viewport, None, None, None);

    let color_id = node_id_by_key(&runner.core.tree, "color");
    match &runner.core.tree.node(color_id).kind {
        NodeKind::Animated(animated) => {
            assert!(animated.fg_anim.is_some());
            assert!(animated.bg_anim.is_some());
        }
        _ => panic!("expected animated node"),
    }

    let (changed, needs_paint, needs_layout) =
        runner.update_animated_widgets(Duration::from_millis(50));

    assert!(changed);
    assert!(needs_paint);
    assert!(!needs_layout);

    match &runner.core.tree.node(color_id).kind {
        NodeKind::Animated(animated) => {
            assert!(animated.current_fg.is_some());
            assert!(animated.current_bg.is_some());
            assert!(animated.fg_anim.is_some());
            assert!(animated.bg_anim.is_some());
        }
        _ => panic!("expected animated node"),
    }
}

#[test]
fn animated_position_transition_ticks_as_paint_only_and_keeps_final_rect() {
    let shifted = Rc::new(Cell::new(false));
    let ended = Rc::new(Cell::new(0));
    let component = AnimatedPositionSmoke {
        shifted_height: 1,
        shifted: shifted.clone(),
        ended: ended.clone(),
        duration: Duration::from_millis(100),
    };
    let mut runner = AppRunner::new(App::new().mouse(false), component.clone(), ());
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 4,
    };
    init_runner(&mut runner, component.clone(), viewport);

    let moving_id = node_id_by_key(&runner.core.tree, "moving");
    let old_rect = runner.core.tree.node(moving_id).rect;
    assert_eq!(old_rect.x, 0);
    assert!(!runner.core.tree.has_animated_widgets());

    shifted.set(true);
    runner.core.render_element(viewport, None, None, None);

    let final_rect = runner.core.tree.node(moving_id).rect;
    assert_eq!(final_rect.x, 10);
    assert_eq!(final_rect.y, old_rect.y);
    assert_eq!(
        animated_node_by_key(&runner, "moving").visual_position_offset_cells(),
        (-10, 0)
    );
    assert!(runner.core.tree.has_animated_widgets());

    let (changed, needs_paint, needs_layout) =
        runner.update_animated_widgets(Duration::from_millis(50));

    assert!(changed);
    assert!(needs_paint);
    assert!(!needs_layout);
    assert_eq!(runner.core.tree.node(moving_id).rect, final_rect);
    assert_eq!(
        animated_node_by_key(&runner, "moving").visual_position_offset_cells(),
        (-5, 0)
    );
    assert_eq!(ended.get(), 0);

    let (changed, needs_paint, needs_layout) =
        runner.update_animated_widgets(Duration::from_millis(50));

    assert!(changed);
    assert!(needs_paint);
    assert!(!needs_layout);
    assert_eq!(runner.core.tree.node(moving_id).rect, final_rect);
    assert_eq!(
        animated_node_by_key(&runner, "moving").visual_position_offset_cells(),
        (0, 0)
    );
    assert!(!runner.core.tree.has_animated_widgets());
    assert_eq!(ended.get(), 1);
}

#[test]
fn animated_position_transition_is_not_reseeded_by_unchanged_reconcile() {
    let shifted = Rc::new(Cell::new(false));
    let ended = Rc::new(Cell::new(0));
    let component = AnimatedPositionSmoke {
        shifted_height: 1,
        shifted: shifted.clone(),
        ended: ended.clone(),
        duration: Duration::from_millis(100),
    };
    let mut runner = AppRunner::new(App::new().mouse(false), component.clone(), ());
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 4,
    };
    init_runner(&mut runner, component.clone(), viewport);

    shifted.set(true);
    runner.core.render_element(viewport, None, None, None);
    let moving_id = node_id_by_key(&runner.core.tree, "moving");
    let final_rect = runner.core.tree.node(moving_id).rect;

    let (_, needs_paint, needs_layout) = runner.update_animated_widgets(Duration::from_millis(50));
    assert!(needs_paint);
    assert!(!needs_layout);
    assert_eq!(
        animated_node_by_key(&runner, "moving").visual_position_offset_cells(),
        (-5, 0)
    );

    runner.core.render_element(viewport, None, None, None);
    assert_eq!(runner.core.tree.node(moving_id).rect, final_rect);
    assert_eq!(
        animated_node_by_key(&runner, "moving").visual_position_offset_cells(),
        (-5, 0)
    );

    let (_, needs_paint, needs_layout) = runner.update_animated_widgets(Duration::from_millis(50));
    assert!(needs_paint);
    assert!(!needs_layout);
    assert_eq!(
        animated_node_by_key(&runner, "moving").visual_position_offset_cells(),
        (0, 0)
    );
    assert_eq!(ended.get(), 1);
}

#[test]
fn animated_position_retarget_to_current_visual_origin_clears_animation() {
    let leading_width = Rc::new(Cell::new(0));
    let ended = Rc::new(Cell::new(0));
    let component = AnimatedPositionRetargetSmoke {
        leading_width: leading_width.clone(),
        ended: ended.clone(),
        duration: Duration::from_millis(100),
    };
    let mut runner = AppRunner::new(App::new().mouse(false), component.clone(), ());
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 4,
    };
    init_runner(&mut runner, component.clone(), viewport);

    leading_width.set(10);
    runner.core.render_element(viewport, None, None, None);
    let (_, needs_paint, needs_layout) = runner.update_animated_widgets(Duration::from_millis(50));
    assert!(needs_paint);
    assert!(!needs_layout);
    assert_eq!(
        animated_node_by_key(&runner, "moving").visual_position_offset_cells(),
        (-5, 0)
    );
    assert_eq!(ended.get(), 0);

    leading_width.set(5);
    runner.core.render_element(viewport, None, None, None);
    let moving_id = node_id_by_key(&runner.core.tree, "moving");

    assert_eq!(runner.core.tree.node(moving_id).rect.x, 5);
    assert_eq!(
        animated_node_by_key(&runner, "moving").visual_position_offset_cells(),
        (0, 0)
    );
    assert!(!runner.core.tree.has_animated_widgets());
    assert_eq!(ended.get(), 1);
}

#[test]
fn animated_position_zero_duration_snaps_and_emits_callback() {
    let shifted = Rc::new(Cell::new(false));
    let ended = Rc::new(Cell::new(0));
    let component = AnimatedPositionSmoke {
        shifted_height: 1,
        shifted: shifted.clone(),
        ended: ended.clone(),
        duration: Duration::ZERO,
    };
    let mut runner = AppRunner::new(App::new().mouse(false), component.clone(), ());
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 4,
    };
    init_runner(&mut runner, component.clone(), viewport);

    shifted.set(true);
    runner.core.render_element(viewport, None, None, None);

    let moving_id = node_id_by_key(&runner.core.tree, "moving");
    assert_eq!(runner.core.tree.node(moving_id).rect.x, 10);
    assert_eq!(
        animated_node_by_key(&runner, "moving").visual_position_offset_cells(),
        (0, 0)
    );
    assert!(!runner.core.tree.has_animated_widgets());
    assert_eq!(ended.get(), 1);
}

struct AnimatedChromeSmoke {
    focused: Rc<Cell<bool>>,
    views: Rc<Cell<usize>>,
    frame_rate: Option<u16>,
}

impl Component for AnimatedChromeSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        self.views.set(self.views.get() + 1);
        let target = if self.focused.get() {
            Color::Rgb(255, 255, 255)
        } else {
            Color::Rgb(0, 0, 0)
        };
        let config = crate::animation::TransitionConfig {
            duration: Duration::from_millis(100),
            easing: crate::animation::Easing::Linear,
        };
        let paint = match self.frame_rate {
            Some(frame_rate) => {
                ctx.animated_color_with_frame_rate("chrome", target, config, frame_rate)
            }
            None => ctx.animated_color("chrome", target, config),
        };
        Text::new("chrome").style(Style::new().fg(paint)).into()
    }
}

/// A colour that only feeds a style must fade without re-running `view()`: the element names the
/// transition, and the renderer resolves it while painting. This is what makes a focus fade cost
/// repaints instead of one rebuild of the window per frame of it.
#[test]
fn an_animated_colour_fades_without_a_view_pass() {
    let focused = Rc::new(Cell::new(false));
    let views = Rc::new(Cell::new(0));
    let mut backend = crate::TestBackend::new(AnimatedChromeSmoke {
        focused: focused.clone(),
        views: views.clone(),
        frame_rate: None,
    });
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 10,
        h: 1,
    });
    backend.render();

    // Retarget the fade, then let the view run once so the new target is registered.
    focused.set(true);
    backend.render();
    let views_at_start = views.get();
    let start = backend.capture_frame().cell(0, 0).fg;

    // Advancing the fade is a repaint: the ticker reports no view work, and the painted colour still
    // moves because the renderer resolves the slot.
    backend.advance_frame(Duration::from_millis(50));
    assert_eq!(
        views.get(),
        views_at_start,
        "advancing a style-only fade must not run view()"
    );
    let midway = backend.capture_frame().cell(0, 0).fg;
    assert_ne!(midway, start, "the painted colour moved anyway");
    assert_eq!(
        backend.capture_ui_snapshot().frame.cell(0, 0).fg,
        midway,
        "a UI snapshot shows the fade where it is, not its resting colour"
    );

    backend.advance_frame(Duration::from_millis(60));
    let settled = backend.capture_frame().cell(0, 0).fg;
    assert_ne!(settled, midway, "and keeps moving to the target");
    assert_eq!(
        views.get(),
        views_at_start,
        "the whole fade cost no view passes"
    );
}

#[test]
fn style_only_color_transitions_use_their_lower_repaint_rate() {
    let focused = Rc::new(Cell::new(false));
    let views = Rc::new(Cell::new(0));
    let component = || AnimatedChromeSmoke {
        focused: focused.clone(),
        views: views.clone(),
        frame_rate: None,
    };
    let mut runner = AppRunner::new(
        App::new()
            .mouse(false)
            .frame_rate(120)
            .color_animation_frame_rate(30),
        component(),
        (),
    );
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 10,
        h: 1,
    };
    init_runner(&mut runner, component(), viewport);

    focused.set(true);
    runner.core.render_element(viewport, None, None, None);
    assert_eq!(
        runner.active_animation_interval(),
        Some(Duration::from_micros(33_333)),
        "a late-bound color alone should not repaint at the 120 Hz geometry rate"
    );

    // A concrete transition has to feed a fresh value through view/layout. When one overlaps the
    // color fade they share its higher-rate frame; the runtime must not run two animation clocks.
    let config = TransitionConfig {
        duration: Duration::from_millis(100),
        easing: Easing::Linear,
    };
    let _ = runner.core.ctx.transition("layout", 0.0_f32, config);
    let _ = runner.core.ctx.transition("layout", 1.0_f32, config);
    assert_eq!(
        runner.active_animation_interval(),
        Some(Duration::from_micros(8_333))
    );
}

#[test]
fn a_color_transition_can_select_a_slower_repaint_rate() {
    let focused = Rc::new(Cell::new(false));
    let views = Rc::new(Cell::new(0));
    let component = || AnimatedChromeSmoke {
        focused: focused.clone(),
        views: views.clone(),
        frame_rate: Some(10),
    };
    let mut runner = AppRunner::new(
        App::new()
            .mouse(false)
            .frame_rate(120)
            .color_animation_frame_rate(30),
        component(),
        (),
    );
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 10,
        h: 1,
    };
    init_runner(&mut runner, component(), viewport);

    focused.set(true);
    runner.core.render_element(viewport, None, None, None);
    assert_eq!(
        runner.active_animation_interval(),
        Some(Duration::from_millis(100)),
        "a long-running subtle fade should not inherit the app's 30 Hz color default"
    );

    let config = TransitionConfig {
        duration: Duration::from_millis(100),
        easing: Easing::Linear,
    };
    let _ = runner
        .core
        .ctx
        .animated_color("ordinary", Color::Black, config);
    let _ = runner
        .core
        .ctx
        .animated_color("ordinary", Color::White, config);
    assert_eq!(
        runner.active_animation_interval(),
        Some(Duration::from_micros(33_333)),
        "overlapping colors share the fastest active cadence"
    );
}

/// The cheaper cadence buys fewer paints, not a longer fade: a 100 ms transition still finishes
/// after 100 ms of clock, it just lands on three frames instead of twelve.
#[test]
fn the_color_cadence_shortens_the_paint_count_not_the_fade() {
    let focused = Rc::new(Cell::new(false));
    let views = Rc::new(Cell::new(0));
    let component = || AnimatedChromeSmoke {
        focused: focused.clone(),
        views: views.clone(),
        frame_rate: None,
    };
    let mut runner = AppRunner::new(
        App::new()
            .mouse(false)
            .frame_rate(120)
            .color_animation_frame_rate(30),
        component(),
        (),
    );
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 10,
        h: 1,
    };
    init_runner(&mut runner, component(), viewport);

    focused.set(true);
    runner.core.render_element(viewport, None, None, None);
    runner.animation.last_animated_tick = runner.core.ctx.env().now();
    let views_at_start = views.get();

    let step = Duration::from_millis(5);
    let mut elapsed = Duration::ZERO;
    let mut paints = 0;
    while runner
        .core
        .ctx
        .env()
        .animations
        .has_active_render_transition()
    {
        runner.core.ctx.env().advance_clock(step);
        elapsed += step;
        assert!(elapsed < Duration::from_millis(500), "the fade never ended");
        let mut dirty = DirtyTracker::default();
        runner.advance_timers(&mut dirty);
        if dirty.level() == DirtyLevel::PaintOnly {
            paints += 1;
        }
    }

    assert!(
        elapsed <= Duration::from_millis(120),
        "a 100 ms fade must not be stretched by its cadence, took {elapsed:?}"
    );
    assert!(
        (3..=4).contains(&paints),
        "30 Hz should cost about three paints, not the dozen 120 Hz would: {paints}"
    );
    assert_eq!(
        views.get(),
        views_at_start,
        "and none of them re-ran view()"
    );
}

/// A cadence slower than the ticker's idle-gap cap must not slow the fade down. Advancing by less
/// than the frame that actually elapsed would stretch a 160 ms transition past 160 ms.
#[test]
fn a_slow_color_cadence_advances_by_its_whole_frame() {
    type Runner = AppRunner<AnimatedChromeSmoke>;
    let slow = Duration::from_micros(66_666);

    assert_eq!(Runner::animation_step(slow, slow), slow);
    assert_eq!(
        Runner::animation_step(Duration::from_millis(500), slow),
        slow,
        "an idle gap is still capped, just no tighter than one frame"
    );
    assert_eq!(
        Runner::animation_step(
            Duration::from_millis(500),
            crate::app::context::frame_interval(120)
        ),
        Duration::from_millis(50),
        "a fast cadence keeps the original catch-up cap"
    );
}

/// How [`AlertTintSmoke`] drives its tint strength.
#[derive(Clone, Copy)]
enum AlertTint {
    /// `ctx.animated_amount` toward 0.6 while alerting, 0.0 otherwise.
    Transition,
}

#[derive(Clone)]
struct AlertTintSmoke {
    alerting: Rc<Cell<bool>>,
    views: Rc<Cell<usize>>,
    tint: AlertTint,
}

impl Component for AlertTintSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        self.views.set(self.views.get() + 1);
        let amount = match self.tint {
            AlertTint::Transition => ctx.animated_amount(
                "alert-tint",
                if self.alerting.get() { 0.6 } else { 0.0 },
                TransitionConfig {
                    duration: Duration::from_millis(100),
                    easing: Easing::Linear,
                },
            ),
        };
        crate::widgets::EffectScope::new()
            .tint_by(Color::Rgb(255, 0, 0), amount)
            .child(
                Text::new("pane").style(
                    Style::new()
                        .fg(Color::Rgb(0, 0, 255))
                        .bg(Color::Rgb(0, 0, 0)),
                ),
            )
            .into()
    }
}

/// A tint strength that only feeds an effect must advance without re-running `view()`: the
/// element names the transition, and the renderer resolves it while painting. This is what lets an
/// app fade an alert tint in without a custom `CellEffect`.
#[test]
fn an_animated_tint_amount_fades_without_a_view_pass() {
    let alerting = Rc::new(Cell::new(false));
    let views = Rc::new(Cell::new(0));
    let mut backend = crate::TestBackend::new(AlertTintSmoke {
        alerting: alerting.clone(),
        views: views.clone(),
        tint: AlertTint::Transition,
    });
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 10,
        h: 1,
    });
    backend.render();
    let untinted = backend.capture_frame().cell(0, 0).bg;

    alerting.set(true);
    backend.render();
    let views_at_start = views.get();
    assert_eq!(
        backend.capture_frame().cell(0, 0).bg,
        untinted,
        "the fade starts where it was"
    );

    backend.advance_frame(Duration::from_millis(50));
    assert_eq!(
        views.get(),
        views_at_start,
        "advancing an effect-only amount must not run view()"
    );
    let midway = backend.capture_frame().cell(0, 0).bg;
    assert_ne!(midway, untinted, "the painted tint moved anyway");

    backend.advance_frame(Duration::from_millis(60));
    let settled = backend.capture_frame().cell(0, 0).bg;
    assert_ne!(settled, midway, "and keeps moving to the target");
    assert_eq!(
        views.get(),
        views_at_start,
        "the whole fade cost no view passes"
    );
}

/// Every frame of an animated tint strength is a paint-only frame: the ticker must never ask for
/// the full rebuild a concrete `ctx.transition()` needs.
#[test]
fn an_animated_tint_amount_ticks_as_paint_only() {
    let alerting = Rc::new(Cell::new(false));
    let views = Rc::new(Cell::new(0));
    let component = || AlertTintSmoke {
        alerting: alerting.clone(),
        views: views.clone(),
        tint: AlertTint::Transition,
    };
    let mut runner = AppRunner::new(App::new().mouse(false), component(), ());
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 10,
        h: 1,
    };
    init_runner(&mut runner, component(), viewport);

    alerting.set(true);
    runner.core.render_element(viewport, None, None, None);
    runner.animation.last_animated_tick = runner.core.ctx.env().now();
    let views_at_start = views.get();

    let step = Duration::from_millis(5);
    let mut elapsed = Duration::ZERO;
    let mut paints = 0;
    while runner
        .core
        .ctx
        .env()
        .animations
        .has_active_render_transition()
    {
        runner.core.ctx.env().advance_clock(step);
        elapsed += step;
        assert!(elapsed < Duration::from_millis(500), "the fade never ended");
        let mut dirty = DirtyTracker::default();
        runner.advance_timers(&mut dirty);
        match dirty.level() {
            DirtyLevel::None => {}
            DirtyLevel::PaintOnly => paints += 1,
            level => panic!("a tint tick asked for {level:?}, not a paint"),
        }
    }

    assert!(paints > 0, "the fade was painted");
    assert_eq!(views.get(), views_at_start, "and never re-ran view()");
}

/// Where [`PulseSmoke`] puts its pulsing tint.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PulsePlacement {
    /// `EffectScope::tint_by`.
    Scope,
    /// `Style::transform_fg` on the text itself.
    StyleFg,
    /// A `MouseRegion` hover effect.
    Hover,
}

#[derive(Clone)]
struct PulseSmoke {
    shown: Rc<Cell<bool>>,
    views: Rc<Cell<usize>>,
    placement: PulsePlacement,
}

impl PulseSmoke {
    fn new(placement: PulsePlacement) -> Self {
        Self {
            shown: Rc::new(Cell::new(true)),
            views: Rc::new(Cell::new(0)),
            placement,
        }
    }

    /// The painted channel the pulse tints.
    fn painted(&self, backend: &crate::TestBackend<Self>) -> Color {
        let cell = backend.capture_frame().cell(0, 0).clone();
        match self.placement {
            PulsePlacement::StyleFg => cell.fg,
            PulsePlacement::Scope | PulsePlacement::Hover => cell.bg,
        }
    }
}

const RED: Color = Color::Rgb(255, 0, 0);

impl Component for PulseSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        self.views.set(self.views.get() + 1);
        let base = Style::new().fg(Color::Rgb(0, 0, 0)).bg(Color::Rgb(0, 0, 0));
        if !self.shown.get() {
            return Text::new("pane").style(base).into();
        }
        let alpha = ctx.pulsing_amount(
            "alert",
            crate::style::EffectPulse::new(0.0, 0.6)
                .period(Duration::from_millis(1000))
                .easing(Easing::Linear)
                .frame_rate(10),
        );
        match self.placement {
            PulsePlacement::Scope => crate::widgets::EffectScope::new()
                .tint_by(RED, alpha)
                .child(Text::new("pane").style(base))
                .into(),
            PulsePlacement::StyleFg => Text::new("pane")
                .style(base.transform_fg(crate::style::ColorTransform::tint(RED, alpha)))
                .into(),
            // Sharing the row with a spacer, so the pointer can leave it inside the viewport.
            PulsePlacement::Hover => HStack::new()
                .child(
                    MouseRegion::new()
                        .hover_effect(
                            crate::style::VisualEffect::tint(RED, alpha).background_only(),
                        )
                        .child(Text::new("pane").style(base)),
                )
                .child(Spacer::new())
                .into(),
        }
    }
}

#[test]
fn tab_marquee_schedules_paint_ticks_only_while_a_truncated_title_is_hovered() {
    use crate::Mockup;
    use crate::widgets::{DraggableTab, DraggableTabBar};

    let component = || {
        Mockup::new(|| {
            DraggableTabBar::new()
                .tab_max_width(Some(8))
                .hover_marquee(true)
                .tab(DraggableTab::new("abcdefghijklmnop"))
                .tab(DraggableTab::new("Short"))
                .into()
        })
    };
    let mut runner = AppRunner::new(App::new(), component(), ());
    init_runner(
        &mut runner,
        component(),
        Rect {
            x: 0,
            y: 0,
            w: 30,
            h: 1,
        },
    );
    let idle = runner.capture_painted_frame().to_fixed_grid();
    assert_eq!(runner.until_next_effect_tick(), None);

    assert!(runner.update_hover(2, 0));
    runner.capture_painted_frame();
    assert!(runner.until_next_effect_tick().is_some());
    runner
        .core
        .ctx
        .env()
        .advance_clock(Duration::from_millis(800));
    assert!(runner.advance_effect_phase());
    assert!(
        runner
            .capture_painted_frame()
            .to_fixed_grid()
            .contains("def")
    );

    let short_tab_x = idle[..idle.find("Short").unwrap()].chars().count();
    assert!(runner.update_hover(short_tab_x as u16, 0));
    runner.capture_painted_frame();
    assert_eq!(runner.until_next_effect_tick(), None);
}

#[test]
fn ascii_playback_stops_waking_the_runner_on_an_untimed_frame() {
    use crate::{
        AnimationFrame, AsciiCanvas, AsciiCanvasBuffer, AsciiPlayback, FrameSequence, Mockup,
    };
    let frame = |ch| {
        let mut cells = AsciiCanvasBuffer::new(1, 1);
        cells.fill_char(ch);
        AnimationFrame::new(cells)
    };
    let sequence = std::sync::Arc::new(
        [frame('A').duration(80), frame('B'), frame('C').duration(50)]
            .into_iter()
            .collect::<FrameSequence>(),
    );
    let component = || {
        let sequence = sequence.clone();
        Mockup::new(move || {
            AsciiCanvas::from_sequence(sequence.clone())
                .playback(AsciiPlayback::Loop)
                .into()
        })
    };
    let mut runner = AppRunner::new(App::new(), component(), ());
    init_runner(
        &mut runner,
        component(),
        Rect {
            x: 0,
            y: 0,
            w: 1,
            h: 1,
        },
    );
    assert_eq!(runner.capture_painted_frame().to_fixed_grid().trim(), "A");
    assert_eq!(
        runner.core.tree.animated_effect_scope_interval(),
        Some(Duration::from_millis(80))
    );
    runner
        .core
        .ctx
        .env()
        .advance_clock(Duration::from_millis(90));
    assert!(runner.advance_effect_phase());
    assert_eq!(runner.capture_painted_frame().to_fixed_grid().trim(), "B");
    assert_eq!(runner.until_next_effect_tick(), None);
}

#[test]
fn once_marquee_stops_scheduling_after_its_configured_traversal() {
    use crate::{Marquee, Mockup};
    let component = || {
        Mockup::new(|| {
            Text::new("abcdefgh")
                .marquee(
                    Marquee::once()
                        .start_delay(Duration::ZERO)
                        .interval(Duration::from_millis(25)),
                )
                .into()
        })
    };
    let mut runner = AppRunner::new(App::new(), component(), ());
    init_runner(
        &mut runner,
        component(),
        Rect {
            x: 0,
            y: 0,
            w: 4,
            h: 1,
        },
    );
    runner.capture_painted_frame();
    assert_eq!(
        runner.core.tree.animated_effect_scope_interval(),
        Some(Duration::from_millis(25))
    );
    runner
        .core
        .ctx
        .env()
        .advance_clock(Duration::from_millis(150));
    assert!(runner.advance_effect_phase());
    assert_eq!(
        runner.capture_painted_frame().to_fixed_grid().trim(),
        "efgh"
    );
    assert_eq!(runner.until_next_effect_tick(), None);
}

#[test]
fn full_paint_stops_a_tab_marquee_when_no_title_is_visible() {
    use crate::Mockup;
    use crate::widgets::{Canvas, DraggableTab, DraggableTabBar};

    #[derive(Clone, Copy)]
    enum Hidden {
        Empty,
        NoInnerWidth,
        NoInnerHeight,
        Clipped,
    }

    let viewport = Rect {
        x: 0,
        y: 0,
        w: 30,
        h: 3,
    };
    for hidden in [
        Hidden::Empty,
        Hidden::NoInnerWidth,
        Hidden::NoInnerHeight,
        Hidden::Clipped,
    ] {
        let mode = Rc::new(Cell::new(None));
        let component = || {
            let mode = mode.clone();
            Mockup::new(move || {
                let mut bar = DraggableTabBar::new()
                    .tab_max_width(Some(8))
                    .hover_marquee(true);
                if !matches!(mode.get(), Some(Hidden::Empty)) {
                    bar = bar.tab(DraggableTab::new("abcdefghijklmnop"));
                }
                let mut rect = Rect {
                    x: 0,
                    y: 0,
                    w: 20,
                    h: 1,
                };
                match mode.get() {
                    Some(Hidden::NoInnerWidth) => bar = bar.padding((0, 20, 0, 0)),
                    Some(Hidden::NoInnerHeight) => bar = bar.padding((1, 0, 0, 0)),
                    Some(Hidden::Clipped) => rect.x = viewport.w as i16,
                    _ => {}
                }
                Canvas::new().child_at(rect, bar).into()
            })
        };
        let mut runner = AppRunner::new(App::new(), component(), ());
        init_runner(&mut runner, component(), viewport);
        assert!(runner.update_hover(2, 0));
        runner.capture_painted_frame();
        assert!(runner.until_next_effect_tick().is_some());

        mode.set(Some(hidden));
        runner.lay_out(viewport);
        assert!(
            runner.until_next_effect_tick().is_some(),
            "clock survives reconciliation"
        );
        runner.capture_painted_frame();
        assert_eq!(runner.until_next_effect_tick(), None);
    }
}

#[test]
fn full_paint_stops_a_clipped_text_marquee() {
    use crate::Mockup;
    use crate::widgets::Canvas;

    let viewport = Rect {
        x: 0,
        y: 0,
        w: 30,
        h: 3,
    };
    let x = Rc::new(Cell::new(0));
    let component = || {
        let x = x.clone();
        Mockup::new(move || {
            Canvas::new()
                .child_at(
                    Rect {
                        x: x.get(),
                        y: 0,
                        w: 8,
                        h: 1,
                    },
                    Text::new("abcdefghijklmnop").marquee(true),
                )
                .into()
        })
    };
    let mut runner = AppRunner::new(App::new(), component(), ());
    init_runner(&mut runner, component(), viewport);
    runner.capture_painted_frame();
    assert!(runner.until_next_effect_tick().is_some());

    #[cfg(feature = "terminal")]
    {
        crate::render::capture_render::render_regions_to_buffer_with_interaction(
            &runner.core.tree,
            viewport,
            runner.capture_interaction(),
            0,
            None,
            &[Rect {
                x: 0,
                y: 1,
                w: 30,
                h: 1,
            }],
        );
        assert!(
            runner.until_next_effect_tick().is_some(),
            "unrelated damage keeps the clock"
        );
    }

    x.set(viewport.w as i16);
    runner.lay_out(viewport);
    assert!(
        runner.until_next_effect_tick().is_some(),
        "clock survives reconciliation"
    );
    runner.capture_painted_frame();
    assert_eq!(runner.until_next_effect_tick(), None);
}

/// Step `backend` through `duration` of clock in ticker-sized frames. `advance_frame` runs
/// `view()` only when something asks for it, unlike `advance`.
fn step_frames(backend: &mut crate::TestBackend<PulseSmoke>, duration: Duration) {
    let frame = Duration::from_millis(25);
    let mut left = duration;
    while !left.is_zero() {
        let step = left.min(frame);
        backend.advance_frame(step);
        left -= step;
    }
}

/// A pulse is registry-owned wherever its amount lands: it schedules its own paint-only frames and
/// breathes on the painted cells without the app re-running `view()`.
#[test]
fn a_pulsing_amount_breathes_on_paints_alone_wherever_it_is_used() {
    for placement in [
        PulsePlacement::Scope,
        PulsePlacement::StyleFg,
        PulsePlacement::Hover,
    ] {
        let component = PulseSmoke::new(placement);
        let viewport = Rect {
            x: 0,
            y: 0,
            w: 10,
            h: 1,
        };

        // The runtime schedules it: 10 fps paint-only frames, no effect-scope clock involved.
        let mut runner = AppRunner::new(App::new().mouse(false), component.clone(), ());
        init_runner(&mut runner, component.clone(), viewport);
        assert_eq!(
            runner.core.tree.animated_effect_scope_interval(),
            None,
            "the element it lands in does not schedule it"
        );
        assert_eq!(
            runner.active_animation_interval(),
            Some(Duration::from_millis(100)),
            "the registry asks for the pulse's own 10 fps"
        );
        // Put the virtual clock well ahead of wall time, off the pulse's cycle boundaries, so each
        // step below is exactly one sample that moves the value.
        runner
            .core
            .ctx
            .env()
            .advance_clock(Duration::from_millis(10_050));
        runner.animation.last_animated_tick = runner.core.ctx.env().now();
        let views_at_start = component.views.get();
        let mut paints = 0;
        for _ in 0..10 {
            runner
                .core
                .ctx
                .env()
                .advance_clock(Duration::from_millis(100));
            let mut dirty = DirtyTracker::default();
            runner.advance_timers(&mut dirty);
            match dirty.level() {
                DirtyLevel::None => {}
                DirtyLevel::PaintOnly => paints += 1,
                level => panic!("a pulse tick asked for {level:?}, not a paint"),
            }
        }
        assert_eq!(paints, 10, "one paint per pulse sample");
        assert_eq!(component.views.get(), views_at_start, "and no view passes");

        // And the painted colour follows the pulse's own timeline.
        let mut backend = crate::TestBackend::new(component.clone());
        backend.set_viewport(viewport);
        backend.render();
        if placement == PulsePlacement::Hover {
            backend
                .send_mouse(crate::core::event::MouseEvent {
                    x: 1,
                    y: 0,
                    kind: MouseKind::Moved,
                    mods: KeyMods::NONE,
                })
                .unwrap();
        }
        let views_at_start = component.views.get();
        let trough = component.painted(&backend);
        step_frames(&mut backend, Duration::from_millis(500));
        let peak = component.painted(&backend);
        step_frames(&mut backend, Duration::from_millis(500));
        let trough_again = component.painted(&backend);
        assert_eq!(
            trough,
            Color::Rgb(0, 0, 0),
            "a pulse from 0.0 starts untinted"
        );
        assert_eq!(
            peak,
            Color::Rgb(153, 0, 0),
            "and peaks at 0.6 of red halfway round"
        );
        assert_eq!(trough_again, trough, "then breathes back out");
        assert_eq!(
            component.views.get(),
            views_at_start,
            "without the app lifting a finger"
        );
    }
}

/// Between two samples every paint agrees on the pulse's value. A terminal-damage repaint of a
/// few rows 25 ms after a full paint must not tint those rows a step further along than the rest.
#[test]
fn every_paint_between_pulse_samples_sees_the_same_value() {
    let component = PulseSmoke::new(PulsePlacement::Scope);
    let mut backend = crate::TestBackend::new(component.clone());
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 10,
        h: 1,
    });
    backend.render();
    step_frames(&mut backend, Duration::from_millis(200));
    let sampled = component.painted(&backend);
    assert_ne!(sampled, Color::Rgb(0, 0, 0), "the pulse is under way");

    // The clock moves on, but no sample is taken: any paint now is a partial repaint's view.
    for _ in 0..3 {
        backend
            .runner
            .core
            .ctx
            .env()
            .advance_clock(Duration::from_millis(25));
        assert_eq!(
            component.painted(&backend),
            sampled,
            "a paint between samples must not advance the pulse"
        );
    }
}

/// A tinted cell that pulses on the literal key `"alert"`, or settles it when `settle` is set.
#[derive(Clone)]
struct AlertCell;

impl Component for AlertCell {
    type Message = ();
    type Properties = bool;
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let alpha = if ctx.props {
            ctx.animated_amount(
                "alert",
                0.0,
                TransitionConfig {
                    duration: Duration::from_millis(100),
                    easing: Easing::Linear,
                },
            )
        } else {
            ctx.pulsing_amount(
                "alert",
                crate::style::EffectPulse::new(0.0, 0.6)
                    .period(Duration::from_millis(1000))
                    .easing(Easing::Linear)
                    .frame_rate(10),
            )
        };
        crate::widgets::EffectScope::new()
            .tint_by(RED, alpha)
            .child(Text::new("x").style(Style::new().bg(Color::Rgb(0, 0, 0))))
            .into()
    }
}

/// Two `AlertCell`s side by side: A always, B once `show_b` is set.
#[derive(Clone)]
struct TwoAlerts {
    show_b: Rc<Cell<bool>>,
    settle_a: Rc<Cell<bool>>,
}

impl Component for TwoAlerts {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        let mut row = HStack::new().child(crate::child(|| AlertCell, self.settle_a.get()).key("a"));
        if self.show_b.get() {
            row = row.child(crate::child(|| AlertCell, false).key("b"));
        }
        row.into()
    }
}

/// Animation keys are component-local: two instances using the literal `"alert"` must not share a
/// pulse, a phase, or a settle.
#[test]
fn two_instances_with_the_same_animation_key_animate_independently() {
    let parent = TwoAlerts {
        show_b: Rc::new(Cell::new(false)),
        settle_a: Rc::new(Cell::new(false)),
    };
    let mut backend = crate::TestBackend::new(parent.clone());
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 4,
        h: 1,
    });
    backend.render();
    let bg = |backend: &crate::TestBackend<TwoAlerts>, x| backend.capture_frame().cell(x, 0).bg;
    let black = Color::Rgb(0, 0, 0);
    for _ in 0..28 {
        backend.advance_frame(Duration::from_millis(25));
    }
    let a_before_b = bg(&backend, 0);
    assert_ne!(a_before_b, black, "A is 700 ms into its breath");

    parent.show_b.set(true);
    backend.render();
    assert_eq!(bg(&backend, 1), black, "B starts at from, not at A's phase");
    assert_eq!(bg(&backend, 0), a_before_b, "and A keeps its own");

    parent.settle_a.set(true);
    backend.render();
    for _ in 0..8 {
        backend.advance_frame(Duration::from_millis(25));
    }
    assert_eq!(bg(&backend, 0), black, "A settled");
    let b_mid = bg(&backend, 1);
    assert_ne!(b_mid, black, "while B keeps pulsing");
    for _ in 0..4 {
        backend.advance_frame(Duration::from_millis(25));
    }
    assert_ne!(bg(&backend, 1), b_mid, "on its own timeline");
}

/// The ticker caps the step it hands transitions, so a stall cannot skip a fade to its end. A
/// pulse must not inherit that cap: after a stall its next sample is at the real elapsed time.
#[test]
fn a_stalled_runner_samples_the_pulse_at_the_real_elapsed_time() {
    let component = PulseSmoke::new(PulsePlacement::Scope);
    component.shown.set(false);
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 10,
        h: 1,
    };
    let mut runner = AppRunner::new(App::new().mouse(false), component.clone(), ());
    init_runner(&mut runner, component.clone(), viewport);

    // Start the pulse at an exact virtual-clock reading, well ahead of wall time.
    runner.core.ctx.env().advance_clock(Duration::from_secs(10));
    component.shown.set(true);
    runner.core.render_element(viewport, None, None, None);
    runner.animation.last_animated_tick = runner.core.ctx.env().now();

    // The loop stalls for 350 ms; the capped step would only be 100 ms.
    runner
        .core
        .ctx
        .env()
        .advance_clock(Duration::from_millis(350));
    let mut dirty = DirtyTracker::default();
    runner.advance_timers(&mut dirty);
    assert_eq!(dirty.level(), DirtyLevel::PaintOnly);
    assert_eq!(
        runner.capture_painted_frame().cell(0, 0).bg,
        Color::Rgb(92, 0, 0),
        "sampled at 300 ms (0.36 of red), not at the capped 100 ms (0.12)"
    );
}

/// A pulse behind a hover effect nobody hovers has nothing on screen reading it. It must not keep
/// an idle app repainting: after a full paint that never read it, it stops asking for paints, and
/// hovering wakes it.
#[test]
fn an_unhovered_pulse_stops_asking_for_paints_until_hovered() {
    let component = PulseSmoke::new(PulsePlacement::Hover);
    let mut backend = crate::TestBackend::new(component.clone());
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 10,
        h: 1,
    });
    backend.render();
    let active = |backend: &crate::TestBackend<PulseSmoke>| {
        backend
            .runner
            .core
            .ctx
            .env()
            .animations
            .active_render_transition_interval(Duration::from_millis(33))
    };
    assert!(
        active(&backend).is_some(),
        "live until a paint says otherwise"
    );

    let _ = backend.capture_frame();
    assert_eq!(active(&backend), None, "a full paint never read it");

    backend
        .send_mouse(crate::core::event::MouseEvent {
            x: 1,
            y: 0,
            kind: MouseKind::Moved,
            mods: KeyMods::NONE,
        })
        .unwrap();
    let _ = backend.capture_frame();
    assert_eq!(
        active(&backend),
        Some(Duration::from_millis(100)),
        "hovering paints the effect, which reads the pulse and wakes it"
    );
}

/// A pulse that was hidden while its timeline ran on shows its latest sample on the very paint
/// that reveals it - not the sample it was hidden at, and without a view pass.
#[test]
fn a_revealed_pulse_paints_its_latest_sample_at_once() {
    let component = PulseSmoke::new(PulsePlacement::Hover);
    let mut backend = crate::TestBackend::new(component.clone());
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 10,
        h: 1,
    });
    backend.render();
    let point = |backend: &mut crate::TestBackend<PulseSmoke>, x| {
        backend
            .send_mouse(crate::core::event::MouseEvent {
                x,
                y: 0,
                kind: MouseKind::Moved,
                mods: KeyMods::NONE,
            })
            .unwrap();
    };

    point(&mut backend, 1);
    step_frames(&mut backend, Duration::from_millis(200));
    assert_eq!(
        component.painted(&backend),
        Color::Rgb(61, 0, 0),
        "hovered: the 200 ms sample (0.24 of red)"
    );

    point(&mut backend, 8);
    let _ = backend.capture_frame();
    assert_eq!(
        backend
            .runner
            .core
            .ctx
            .env()
            .animations
            .active_render_transition_interval(Duration::from_millis(33)),
        None,
        "unhovered: suspended"
    );

    // The clock runs on to 750 ms with no pulse tick in between.
    backend
        .runner
        .core
        .ctx
        .env()
        .advance_clock(Duration::from_millis(550));
    point(&mut backend, 1);
    let views_before_reveal = component.views.get();
    assert_eq!(
        component.painted(&backend),
        Color::Rgb(92, 0, 0),
        "the revealing paint shows the 700 ms sample (0.36 of red), not the stale 200 ms one"
    );
    assert_eq!(
        component.views.get(),
        views_before_reveal,
        "catching up is the paint's own work, not a view pass"
    );
}

/// A memoized child that pulses. Its `view()` only runs when its memo key changes.
#[derive(Clone)]
struct MemoPulseChild {
    views: Rc<Cell<usize>>,
}

impl Component for MemoPulseChild {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn memo_key(&self, _props: &Self::Properties, _ctx: &Context<Self>) -> Option<u64> {
        Some(0)
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        self.views.set(self.views.get() + 1);
        let alpha = ctx.pulsing_amount(
            "alert",
            crate::style::EffectPulse::new(0.0, 0.6)
                .period(Duration::from_millis(1000))
                .easing(Easing::Linear)
                .frame_rate(10),
        );
        crate::widgets::EffectScope::new()
            .tint_by(RED, alpha)
            .child(Text::new("x").style(Style::new().bg(Color::Rgb(0, 0, 0))))
            .into()
    }
}

/// A parent that re-renders for reasons of its own around a memoized pulsing child.
#[derive(Clone)]
struct MemoPulseParent {
    child_views: Rc<Cell<usize>>,
    counter: Rc<Cell<u32>>,
}

impl Component for MemoPulseParent {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        let child_views = self.child_views.clone();
        HStack::new()
            .child(crate::child(
                move || MemoPulseChild {
                    views: child_views.clone(),
                },
                (),
            ))
            .child(Text::new(self.counter.get().to_string()))
            .into()
    }
}

/// Memoization is transparent to animations: a memo-retained child still owns the pulse its
/// cached subtree names, so an unrelated full render must not collect it.
#[test]
fn a_memoized_childs_pulse_survives_an_unrelated_full_render() {
    let parent = MemoPulseParent {
        child_views: Rc::new(Cell::new(0)),
        counter: Rc::new(Cell::new(0)),
    };
    let mut backend = crate::TestBackend::new(parent.clone());
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 6,
        h: 1,
    });
    backend.render();
    let bg = |backend: &crate::TestBackend<MemoPulseParent>| backend.capture_frame().cell(0, 0).bg;
    for _ in 0..8 {
        backend.advance_frame(Duration::from_millis(25));
    }
    assert_eq!(bg(&backend), Color::Rgb(61, 0, 0), "200 ms in: 0.24 of red");
    let child_views = parent.child_views.get();

    // The parent re-renders for its own reasons; the child is a memo hit.
    parent.counter.set(1);
    backend.render();
    assert_eq!(
        parent.child_views.get(),
        child_views,
        "the child's view() did not run"
    );
    assert_eq!(
        bg(&backend),
        Color::Rgb(61, 0, 0),
        "and its pulse is still there"
    );

    for _ in 0..8 {
        backend.advance_frame(Duration::from_millis(25));
    }
    assert_eq!(
        bg(&backend),
        Color::Rgb(122, 0, 0),
        "and still moving: 400 ms in, 0.48 of red"
    );
    assert_eq!(parent.child_views.get(), child_views);
}

/// A pulse starts at `from` when it first appears, whatever the runtime clock says.
#[test]
fn a_newly_shown_pulse_starts_at_its_from_value() {
    let component = PulseSmoke::new(PulsePlacement::Scope);
    component.shown.set(false);
    let mut backend = crate::TestBackend::new(component.clone());
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 10,
        h: 1,
    });
    backend.render();
    // 734 ms into a 1000 ms cycle: a runtime-clock pulse would appear well into its breath.
    step_frames(&mut backend, Duration::from_millis(734));

    component.shown.set(true);
    backend.render();
    assert_eq!(
        component.painted(&backend),
        Color::Rgb(0, 0, 0),
        "the alert starts breathing from its trough"
    );
}

#[test]
fn moved_mouse_events_only_need_paint() {
    assert_eq!(
        mouse_dispatch_dirty_level(MouseKind::Moved, None, None, DirtyLevel::PaintOnly),
        DirtyLevel::PaintOnly
    );
}

/// Motion carries whatever the hover change costs, so a crossing that invalidates a view refreshes
/// that view rather than rebuilding the tree.
#[test]
fn moved_mouse_events_refresh_hover_dependent_views() {
    assert_eq!(
        mouse_dispatch_dirty_level(MouseKind::Moved, None, None, DirtyLevel::LayoutOnly),
        DirtyLevel::LayoutOnly
    );
}

#[test]
fn mouse_down_without_widget_dirty_level_requests_full_render() {
    assert_eq!(
        mouse_dispatch_dirty_level(
            MouseKind::Down(MouseButton::Left),
            None,
            None,
            DirtyLevel::PaintOnly
        ),
        DirtyLevel::Full
    );
}

#[test]
fn drag_drop_does_not_start_before_threshold() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 10,
    };
    let log = Rc::new(RefCell::new(Vec::new()));
    let component = DragDropSmoke {
        log: log.clone(),
        source_group: Some(Arc::from("cards")),
        left_group: Some(Arc::from("cards")),
        right_group: Some(Arc::from("cards")),
    };
    let mut runner = AppRunner::new(App::new().mouse(false), component.clone(), ());
    init_runner(&mut runner, component, viewport);

    let (sx, sy) = arm_drag_from_source(&mut runner);

    assert_eq!(runner.dispatch_active_drag(sx.saturating_add(1), sy), None);
    assert!(!runner.drag.is_active());
    assert!(!drag_source_dragging(&runner));

    assert_eq!(runner.handle_drag_release(sx.saturating_add(1), sy), None);
    assert!(log.borrow().is_empty());
}

#[test]
fn keyboard_drag_routes_native_keys_and_announces_the_destination_without_pointer_capture() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let component = DragDropSmoke {
        log: log.clone(),
        source_group: None,
        left_group: None,
        right_group: None,
    };
    let mut runner = AppRunner::new(App::new().mouse(false), component.clone(), ());
    init_runner(
        &mut runner,
        component,
        Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 10,
        },
    );
    runner.focus.focused = Some(node_id_by_key(&runner.core.tree, "source"));
    let mut dirty = DirtyTracker::default();
    for code in [KeyCode::Char(' '), KeyCode::Right, KeyCode::End] {
        runner.handle_key(key(code), &mut dirty);
    }
    assert!(!runner.drag.is_active());
    let tree = runner.core.semantic_tree(runner.focus.focused);
    assert!(
        tree.nodes()
            .any(|node| node.live == crate::automation::SemanticLive::Polite
                && node.value.as_ref().and_then(|v| v.text.as_deref()) == Some("Insert after"))
    );
    runner.handle_key(key(KeyCode::Enter), &mut dirty);
    assert_eq!(
        *log.borrow(),
        [
            "start",
            "over:left",
            "leave:left",
            "over:right",
            "over:right",
            "drop:right:Card A",
            "leave:right"
        ]
    );
}

#[test]
fn drag_drop_switches_hover_targets_and_drops() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 10,
    };
    let log = Rc::new(RefCell::new(Vec::new()));
    let component = DragDropSmoke {
        log: log.clone(),
        source_group: Some(Arc::from("cards")),
        left_group: Some(Arc::from("cards")),
        right_group: Some(Arc::from("cards")),
    };
    let mut runner = AppRunner::new(App::new().mouse(false), component.clone(), ());
    init_runner(&mut runner, component, viewport);

    let (_sx, _sy) = arm_drag_from_source(&mut runner);
    let (lx, ly) = node_center(&runner, "left-frame");
    let (rx, ry) = node_center(&runner, "right-frame");

    assert!(point_has_drop_target(&runner, lx, ly));
    let mut result = runner.dispatch_active_drag(lx, ly);
    if result == Some(false) {
        result = runner.dispatch_active_drag(lx, ly);
    }
    assert_eq!(result, Some(true));
    assert_eq!(
        log.borrow().clone(),
        vec!["start".to_string(), "over:left".to_string()]
    );
    assert!(drag_source_dragging(&runner));
    assert!(drop_target_highlighted(&runner, "left"));
    assert!(!drop_target_highlighted(&runner, "right"));

    assert!(point_has_drop_target(&runner, rx, ry));
    let mut result = runner.dispatch_active_drag(rx, ry);
    if result == Some(false) {
        result = runner.dispatch_active_drag(rx, ry);
    }
    assert_eq!(result, Some(true));
    assert_eq!(
        log.borrow().clone(),
        vec![
            "start".to_string(),
            "over:left".to_string(),
            "leave:left".to_string(),
            "over:right".to_string(),
        ]
    );
    assert!(drop_target_highlighted(&runner, "right"));
    assert!(!drop_target_highlighted(&runner, "left"));

    assert_eq!(runner.handle_drag_release(rx, ry), Some(true));
    assert_eq!(
        log.borrow().clone(),
        vec![
            "start".to_string(),
            "over:left".to_string(),
            "leave:left".to_string(),
            "over:right".to_string(),
            "drop:right:Card A".to_string(),
            "leave:right".to_string(),
        ]
    );
    assert!(!runner.drag.is_active());
    assert!(!drag_source_dragging(&runner));
    assert!(!drop_target_highlighted(&runner, "left"));
    assert!(!drop_target_highlighted(&runner, "right"));
}

#[test]
fn drag_drop_target_without_group_accepts_any_source_group() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 10,
    };
    let log = Rc::new(RefCell::new(Vec::new()));
    let component = DragDropSmoke {
        log: log.clone(),
        source_group: Some(Arc::from("cards")),
        left_group: None,
        right_group: Some(Arc::from("other")),
    };
    let mut runner = AppRunner::new(App::new().mouse(false), component.clone(), ());
    init_runner(&mut runner, component, viewport);

    let (_sx, _sy) = arm_drag_from_source(&mut runner);
    let (lx, ly) = node_center(&runner, "left-frame");

    assert!(point_has_drop_target(&runner, lx, ly));
    let mut result = runner.dispatch_active_drag(lx, ly);
    if result == Some(false) {
        result = runner.dispatch_active_drag(lx, ly);
    }
    assert_eq!(result, Some(true));
    assert_eq!(runner.handle_drag_release(lx, ly), Some(true));

    assert_eq!(
        log.borrow().clone(),
        vec![
            "start".to_string(),
            "over:left".to_string(),
            "drop:left:Card A".to_string(),
            "leave:left".to_string(),
        ]
    );
}

#[test]
fn cancel_drag_drop_emits_leave_and_cancel() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 10,
    };
    let log = Rc::new(RefCell::new(Vec::new()));
    let component = DragDropSmoke {
        log: log.clone(),
        source_group: Some(Arc::from("cards")),
        left_group: Some(Arc::from("cards")),
        right_group: Some(Arc::from("cards")),
    };
    let mut runner = AppRunner::new(App::new().mouse(false), component.clone(), ());
    init_runner(&mut runner, component, viewport);

    let (_sx, _sy) = arm_drag_from_source(&mut runner);
    let (lx, ly) = node_center(&runner, "left-frame");

    assert!(point_has_drop_target(&runner, lx, ly));
    let mut result = runner.dispatch_active_drag(lx, ly);
    if result == Some(false) {
        result = runner.dispatch_active_drag(lx, ly);
    }
    assert_eq!(result, Some(true));
    assert!(runner.cancel_drag_drop());

    assert_eq!(
        log.borrow().clone(),
        vec![
            "start".to_string(),
            "over:left".to_string(),
            "leave:left".to_string(),
            "cancel:Card A".to_string(),
        ]
    );
    assert!(!runner.drag.is_active());
    assert!(!drag_source_dragging(&runner));
    assert!(!drop_target_highlighted(&runner, "left"));
}

/// A tab dragged out of the window tells its bar, so the app can carry it to another window with a
/// drag of its own, and the host taking the pointer for that drag ends the tab drag as cancelled.
#[test]
fn a_tab_dragged_out_of_the_window_reports_it_and_hands_over() {
    #[derive(Clone)]
    struct TabOutsideSmoke {
        log: Rc<RefCell<Vec<String>>>,
    }

    impl Component for TabOutsideSmoke {
        type State = ();
        type Message = ();
        type Properties = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}
        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }
        fn view(&self, _ctx: &Context<Self>) -> Element {
            let outside_log = self.log.clone();
            let end_log = self.log.clone();
            let bar = crate::widgets::DraggableTabBar::new()
                .tabs([
                    crate::widgets::DraggableTab::new("Files"),
                    crate::widgets::DraggableTab::new("Git"),
                ])
                .bar_id("top")
                .height(Length::Px(1))
                .on_reorder(Callback::new(
                    |_: crate::widgets::DraggableTabReorderEvent| {},
                ))
                .on_drag_outside(Callback::new(
                    move |event: crate::widgets::DraggableTabDragOutsideEvent| {
                        outside_log.borrow_mut().push(format!(
                            "outside:{}:{}",
                            event.bar_id.as_deref().unwrap_or(""),
                            event.index
                        ));
                    },
                ))
                .on_drag_end(Callback::new(
                    move |event: crate::widgets::DraggableTabDragEndEvent| {
                        end_log
                            .borrow_mut()
                            .push(format!("end:{}:{}", event.index, event.cancelled));
                    },
                ));
            VStack::new().child(Element::from(bar).key("bar")).into()
        }
    }

    let viewport = Rect {
        x: 0,
        y: 0,
        w: 30,
        h: 3,
    };
    let log = Rc::new(RefCell::new(Vec::new()));
    let component = TabOutsideSmoke { log: log.clone() };
    let mut runner = AppRunner::new(App::new().mouse(false), component.clone(), ());
    init_runner(&mut runner, component, viewport);

    runner.dispatch_mouse(MouseEvent {
        x: 1,
        y: 0,
        kind: MouseKind::Down(MouseButton::Left),
        mods: KeyMods::NONE,
    });
    runner.dispatch_active_drag(4, 0);
    assert!(runner.drag.is_active());
    assert!(log.borrow().is_empty(), "inside the window it is a reorder");

    // The host reports the pointer past the window's edge, clamped to it.
    runner.mouse.pointer_outside.set(true);
    runner.dispatch_active_drag(29, 0);
    // A live reorder already carried the tab to the last slot on its way out.
    assert_eq!(log.borrow().clone(), ["outside:top:1"]);

    let _ = runner.host_drag_and_drop(crate::dnd::TaggedEvent {
        client_id: None,
        event: crate::dnd::TerminalEvent::DragStarted,
    });
    assert_eq!(log.borrow().clone(), ["outside:top:1", "end:1:true"]);
    assert!(!runner.drag.is_active());
}

#[test]
fn cancel_draggable_tab_bar_drag_emits_leave_and_cancelled_end() {
    #[derive(Clone)]
    struct TabCancelSmoke {
        log: Rc<RefCell<Vec<String>>>,
    }

    impl Component for TabCancelSmoke {
        type State = ();
        type Message = ();
        type Properties = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}
        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }
        fn view(&self, _ctx: &Context<Self>) -> Element {
            let start_log = self.log.clone();
            let end_log = self.log.clone();
            let over_log = self.log.clone();
            let leave_log = self.log.clone();
            VStack::new()
                .child(
                    crate::widgets::DraggableTabBar::new()
                        .tabs([
                            crate::widgets::DraggableTab::new("Files"),
                            crate::widgets::DraggableTab::new("Git"),
                        ])
                        .bar_id("top")
                        .drag_group("sidebar")
                        .height(Length::Px(1))
                        .on_drag_start(Callback::new(
                            move |event: crate::widgets::DraggableTabDragStartEvent| {
                                start_log.borrow_mut().push(format!(
                                    "start:{}:{}",
                                    event.bar_id.as_deref().unwrap_or(""),
                                    event.index
                                ));
                            },
                        ))
                        .on_drag_end(Callback::new(
                            move |event: crate::widgets::DraggableTabDragEndEvent| {
                                end_log.borrow_mut().push(format!(
                                    "end:{}:{}:{}",
                                    event.bar_id.as_deref().unwrap_or(""),
                                    event.index,
                                    event.cancelled
                                ));
                            },
                        ))
                        .key("bar"),
                )
                .child(
                    DropTarget::new()
                        .accept_group("sidebar")
                        .on_drag_over(Callback::new(move |_: crate::widgets::DragOverEvent| {
                            over_log.borrow_mut().push("over".to_string());
                        }))
                        .on_drag_leave(Callback::new(move |_: crate::widgets::DragLeaveEvent| {
                            leave_log.borrow_mut().push("leave".to_string());
                        }))
                        .child(Text::new("Drop").height(Length::Px(3)))
                        .key("zone"),
                )
                .into()
        }
    }

    let viewport = Rect {
        x: 0,
        y: 0,
        w: 30,
        h: 6,
    };
    let log = Rc::new(RefCell::new(Vec::new()));
    let component = TabCancelSmoke { log: log.clone() };
    let mut runner = AppRunner::new(App::new().mouse(false), component.clone(), ());
    init_runner(&mut runner, component, viewport);

    assert!(runner.dispatch_mouse(MouseEvent {
        x: 1,
        y: 0,
        kind: MouseKind::Down(MouseButton::Left),
        mods: KeyMods::NONE,
    }));
    assert_eq!(runner.dispatch_active_drag(2, 2), Some(true));
    assert!(drop_target_highlighted(&runner, "zone"));
    assert!(runner.cancel_draggable_tab_bar_drag());

    assert_eq!(
        log.borrow().clone(),
        vec!["start:top:0", "over", "leave", "end:top:0:true"]
    );
    assert!(!runner.drag.is_active());
    assert!(!drop_target_highlighted(&runner, "zone"));
}

#[test]
fn mouse_up_preserves_active_drag_dirty_level() {
    assert_eq!(
        mouse_dispatch_dirty_level(
            MouseKind::Up(MouseButton::Left),
            Some(DirtyLevel::PaintOnly),
            None,
            DirtyLevel::PaintOnly,
        ),
        DirtyLevel::PaintOnly
    );
}

#[test]
fn effective_drag_dirty_level_promotes_autoscroll_to_layout() {
    let mut drag = DragState::default();
    drag.active =
        crate::app::runner::ActiveDrag::DocumentView(crate::app::input::drag::DocumentViewDrag {
            id: crate::core::node::NodeId::INVALID,
            anchor: crate::app::input::drag::DocumentViewDragAnchor::Linear(0),
            shared_selection_id: None,
            scroll_view_id: None,
            shared_drag_anchor: None,
        });

    assert_eq!(
        effective_active_drag_dirty_level(&drag),
        Some(DirtyLevel::PaintOnly)
    );

    drag.autoscroll_layout_dirty = true;
    assert_eq!(
        effective_active_drag_dirty_level(&drag),
        Some(DirtyLevel::LayoutOnly)
    );
}

#[test]
fn active_splitter_drag_requests_layout() {
    let mut drag = DragState::default();
    drag.active = crate::app::runner::ActiveDrag::Splitter(crate::app::input::drag::SplitterDrag {
        id: NodeId::INVALID,
        handle: 0,
        start_pos: 0,
        start_sizes: vec![10, 10],
        secondary: None,
    });

    assert_eq!(
        effective_active_drag_dirty_level(&drag),
        Some(DirtyLevel::LayoutOnly)
    );
}

#[test]
fn corner_click_finds_perpendicular_junction_splitter() {
    use crate::widgets::{Orientation, Spacer, Splitter};

    let inner = Splitter::horizontal()
        .weights(vec![0.5, 0.5])
        .child(Spacer::new())
        .child(Spacer::new());
    let root: crate::core::element::Element = Splitter::vertical()
        .weights(vec![0.5, 0.5])
        .child(Spacer::new())
        .child(inner)
        .into();

    let mut tree = NodeTree::new();
    LayoutEngine::reconcile_with_focus(
        &mut tree,
        &root,
        Rect {
            x: 0,
            y: 0,
            w: 41,
            h: 21,
        },
        None,
    );

    let mut vertical = None;
    let mut horizontal = None;
    for node in tree.iter() {
        if let crate::core::node::NodeKind::Splitter(s) = &node.kind {
            let entry = Some((node.id, s.handle_rects[0]));
            match s.orientation {
                Orientation::Vertical => vertical = entry,
                Orientation::Horizontal => horizontal = entry,
            }
        }
    }
    let (vertical_id, v_handle) = vertical.expect("outer vertical splitter");
    let (horizontal_id, h_handle) = horizontal.expect("inner horizontal splitter");

    // Junction: the vertical handle column cell on the horizontal handle row.
    let jx = v_handle.x as u16;
    let jy = h_handle.y as u16;

    let target = crate::app::input::drag::find_junction_splitter(
        &tree,
        vertical_id,
        Orientation::Vertical,
        jx,
        jy,
    )
    .expect("junction click grabs the perpendicular splitter");
    assert_eq!(target.id, horizontal_id);

    // Same vertical handle far from the junction stays single-axis.
    assert!(
        crate::app::input::drag::find_junction_splitter(
            &tree,
            vertical_id,
            Orientation::Vertical,
            jx,
            0,
        )
        .is_none()
    );

    // Symmetric: grabbing the horizontal handle beside the junction finds the
    // vertical splitter.
    let target = crate::app::input::drag::find_junction_splitter(
        &tree,
        horizontal_id,
        Orientation::Horizontal,
        jx + 1,
        jy,
    )
    .expect("junction click from the horizontal handle finds the vertical one");
    assert_eq!(target.id, vertical_id);
}

#[test]
fn text_area_gets_first_shot_at_tab_keys() {
    let root = TextArea::new("").into();
    let mut tree = NodeTree::new();
    LayoutEngine::reconcile_with_focus(
        &mut tree,
        &root,
        Rect {
            x: 0,
            y: 0,
            w: 20,
            h: 5,
        },
        None,
    );

    assert!(should_dispatch_text_area_tab_first(
        &tree,
        Some(tree.root),
        key(KeyCode::Tab),
    ));
    assert!(should_dispatch_text_area_tab_first(
        &tree,
        Some(tree.root),
        key(KeyCode::BackTab),
    ));
}

#[test]
fn non_text_area_widgets_keep_default_tab_focus_traversal() {
    let root = Input::new("").into();
    let mut tree = NodeTree::new();
    LayoutEngine::reconcile_with_focus(
        &mut tree,
        &root,
        Rect {
            x: 0,
            y: 0,
            w: 20,
            h: 3,
        },
        None,
    );

    assert!(!should_dispatch_text_area_tab_first(
        &tree,
        Some(tree.root),
        key(KeyCode::Tab),
    ));
}

#[test]
fn manual_focus_policy_leaves_native_tab_unhandled() {
    let mut runner = App::new()
        .focus_policy(FocusPolicy::Manual)
        .mount(RunnerKeymapSmoke);
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 3,
    };
    runner.core.ctx.set_viewport(viewport);
    runner.core.render_element(viewport, None, None, None);

    let result = runner.dispatch_layered_key(KeyEvent::new(KeyCode::Tab, KeyMods::NONE));

    assert!(!result.consumed);
    assert_eq!(runner.focus.focused, None);
}

#[test]
fn manual_focus_policy_ignores_queued_framework_traversal() {
    let mut runner = App::new()
        .focus_policy(FocusPolicy::Manual)
        .mount(RunnerKeymapSmoke);
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 3,
    };
    runner.core.ctx.set_viewport(viewport);
    runner.core.render_element(viewport, None, None, None);
    runner
        .framework_command_queue
        .borrow_mut()
        .push(FrameworkCommandAction::FocusNext);

    assert!(!runner.apply_framework_commands());
    assert_eq!(runner.focus.focused, None);
}

#[test]
fn default_runner_keymap_binds_ctrl_q_and_fallback_ctrl_c_quit() {
    use crate::app::input::keymap::{Action, BindingMode};

    let runner = App::new().mouse(false).mount(RunnerKeymapSmoke);

    let ctrl_c = runner.keymap.matches(KeyEvent::new(
        KeyCode::Char('c'),
        KeyMods {
            ctrl: true,
            ..KeyMods::default()
        },
    ));
    assert!(
        ctrl_c
            .iter()
            .any(|binding| binding.action == Action::Copy
                && binding.mode == BindingMode::Performable)
    );
    assert!(
        ctrl_c
            .iter()
            .any(|binding| binding.action == Action::Quit && binding.mode == BindingMode::Fallback)
    );

    let ctrl_q = runner.keymap.matches(KeyEvent::new(
        KeyCode::Char('q'),
        KeyMods {
            ctrl: true,
            ..KeyMods::default()
        },
    ));
    assert!(
        ctrl_q
            .iter()
            .any(|binding| binding.action == Action::Quit && binding.mode == BindingMode::Always)
    );
}

#[test]
fn ctrl_c_copies_active_input_selection_without_quitting_and_quits_when_unhandled() {
    struct InputSelectionSmoke {
        has_selection: bool,
        intercept_ctrl_c: bool,
        intercepted: Rc<Cell<bool>>,
    }

    impl Component for InputSelectionSmoke {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn on_key(&mut self, key: KeyEvent, _ctx: &mut Context<Self>) -> crate::KeyUpdate {
            if self.intercept_ctrl_c
                && key.mods.ctrl
                && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C'))
            {
                self.intercepted.set(true);
                return crate::KeyUpdate::handled(Update::none());
            }
            crate::KeyUpdate::unhandled(Update::none())
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            let mut input = crate::widgets::Input::new("hello").cursor(5);
            if self.has_selection {
                input = input.anchor(Some(0));
            }
            input.key("input")
        }
    }

    let viewport = Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 6,
    };

    // 1. Active Input selection: Ctrl+C copies and does not quit (runner + TestBackend).
    let writes = Rc::new(RefCell::new(Vec::new()));
    let mut runner = AppRunner::new(
        App::new()
            .mouse(false)
            .user_keymap_policy(crate::UserKeymapPolicy::Disabled)
            .clipboard_provider(RecordingClipboardProvider {
                writes: Rc::clone(&writes),
            }),
        InputSelectionSmoke {
            has_selection: true,
            intercept_ctrl_c: false,
            intercepted: Rc::new(Cell::new(false)),
        },
        (),
    );
    runner.core.render_element(viewport, None, None, None);
    let input_id = runner
        .core
        .tree
        .iter()
        .find_map(|node| matches!(node.kind, NodeKind::Input(_)).then_some(node.id))
        .expect("input widget");
    runner.focus.focused = Some(input_id);
    let res = runner.dispatch_layered_key(ctrl_char('c'));
    assert!(res.consumed);
    assert!(!res.quit, "Ctrl+C with active selection must not quit");
    assert_eq!(writes.borrow().as_slice(), &["hello"]);

    let backend_writes = Rc::new(RefCell::new(Vec::new()));
    let mut backend = crate::TestBackend::new_with_app(
        App::new()
            .mouse(false)
            .user_keymap_policy(crate::UserKeymapPolicy::Disabled)
            .clipboard_provider(RecordingClipboardProvider {
                writes: Rc::clone(&backend_writes),
            }),
        InputSelectionSmoke {
            has_selection: true,
            intercept_ctrl_c: false,
            intercepted: Rc::new(Cell::new(false)),
        },
        (),
    );
    backend.render();
    backend.focus_key(&crate::Key::from("input"));
    backend.send_key(ctrl_char('c')).expect("send ctrl-c");
    assert!(!backend.runner.core.ctx.should_quit());
    assert_eq!(backend_writes.borrow().as_slice(), &["hello"]);

    // 2. Unfocused, no selection, nothing handles Ctrl+C: quits (runner + TestBackend).
    let mut runner = AppRunner::new(
        App::new()
            .mouse(false)
            .user_keymap_policy(crate::UserKeymapPolicy::Disabled),
        InputSelectionSmoke {
            has_selection: false,
            intercept_ctrl_c: false,
            intercepted: Rc::new(Cell::new(false)),
        },
        (),
    );
    runner.core.render_element(viewport, None, None, None);
    runner.focus.focused = None;
    let res = runner.dispatch_layered_key(ctrl_char('c'));
    assert!(res.consumed);
    assert!(
        res.quit,
        "unhandled Ctrl+C without editor focus should quit"
    );

    let mut backend = crate::TestBackend::new_with_app(
        App::new()
            .mouse(false)
            .user_keymap_policy(crate::UserKeymapPolicy::Disabled),
        InputSelectionSmoke {
            has_selection: false,
            intercept_ctrl_c: false,
            intercepted: Rc::new(Cell::new(false)),
        },
        (),
    );
    backend.render();
    backend.send_key(ctrl_char('c')).expect("send ctrl-c");
    assert!(backend.runner.core.ctx.should_quit());

    // 3. Component on_key handles Ctrl+C: does not quit.
    let intercepted = Rc::new(Cell::new(false));
    let mut backend = crate::TestBackend::new_with_app(
        App::new()
            .mouse(false)
            .user_keymap_policy(crate::UserKeymapPolicy::Disabled),
        InputSelectionSmoke {
            has_selection: false,
            intercept_ctrl_c: true,
            intercepted: Rc::clone(&intercepted),
        },
        (),
    );
    backend.render();
    backend.send_key(ctrl_char('c')).expect("send ctrl-c");
    assert!(intercepted.get());
    assert!(!backend.runner.core.ctx.should_quit());

    // 4. App::global_quit(None) disables both Ctrl+Q and Ctrl+C.
    let mut backend = crate::TestBackend::new_with_app(
        App::new()
            .mouse(false)
            .user_keymap_policy(crate::UserKeymapPolicy::Disabled)
            .global_quit(None),
        InputSelectionSmoke {
            has_selection: false,
            intercept_ctrl_c: false,
            intercepted: Rc::new(Cell::new(false)),
        },
        (),
    );
    backend.render();
    backend.send_key(ctrl_char('q')).expect("send ctrl-q");
    assert!(!backend.runner.core.ctx.should_quit());
    backend.send_key(ctrl_char('c')).expect("send ctrl-c");
    assert!(!backend.runner.core.ctx.should_quit());
}

#[test]
fn focused_editors_suppress_fallback_ctrl_c_quit() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn write_unique_temp_keymap(contents: &str) -> std::path::PathBuf {
        static NEXT_FILE: AtomicUsize = AtomicUsize::new(0);
        let unique = NEXT_FILE.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "tui-lipan-editor-ctrl-c-{}-{unique}.conf",
            std::process::id()
        ));
        std::fs::write(&path, contents).expect("write test keymap");
        path
    }

    #[derive(Clone, Copy)]
    enum EditorKind {
        Input { read_only: bool, selected: bool },
        TextArea { read_only: bool },
        HexArea { read_only: bool },
        Button,
    }

    struct EditorFixture {
        kind: EditorKind,
        use_child_wrapper: bool,
        ancestor_quit_on_ctrl_c: bool,
        ancestor_saw_ctrl_c: Rc<Cell<bool>>,
    }

    struct ChildInputWrapper;

    impl Component for ChildInputWrapper {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            crate::widgets::Input::new("nested").cursor(6).key("target")
        }
    }

    impl Component for EditorFixture {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> crate::KeyUpdate {
            if self.ancestor_quit_on_ctrl_c
                && key.mods.ctrl
                && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C'))
            {
                self.ancestor_saw_ctrl_c.set(true);
                ctx.quit();
                return crate::KeyUpdate::handled(Update::none());
            }
            crate::KeyUpdate::unhandled(Update::none())
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            if self.use_child_wrapper {
                return crate::child(|| ChildInputWrapper, ());
            }
            match self.kind {
                EditorKind::Input {
                    read_only,
                    selected,
                } => {
                    let mut input = crate::widgets::Input::new("hello")
                        .cursor(5)
                        .read_only(read_only);
                    if selected {
                        input = input.anchor(Some(0));
                    }
                    input.key("target")
                }
                EditorKind::TextArea { read_only } => crate::widgets::TextArea::new("hello")
                    .cursor(5)
                    .read_only(read_only)
                    .key("target"),
                EditorKind::HexArea { read_only } => {
                    crate::widgets::HexArea::new(vec![0xDE, 0xAD, 0xBE, 0xEF])
                        .read_only(read_only)
                        .key("target")
                }
                EditorKind::Button => crate::widgets::Button::new("OK").key("target"),
            }
        }
    }

    let viewport = Rect {
        x: 0,
        y: 0,
        w: 60,
        h: 12,
    };

    let focus_target_runner = |runner: &mut AppRunner<EditorFixture>| {
        runner.core.render_element(viewport, None, None, None);
        let id = runner
            .core
            .tree
            .iter()
            .find_map(|node| {
                node.key
                    .as_ref()
                    .is_some_and(|k| k.as_ref() == "target")
                    .then_some(node.id)
            })
            .expect("target node");
        runner.focus.focused = Some(id);
    };

    // 1. Input, TextArea, HexArea (editable and read-only) with no selection -> no quit, unhandled.
    let editor_cases = [
        (
            "Input",
            EditorKind::Input {
                read_only: false,
                selected: false,
            },
        ),
        (
            "Input read_only",
            EditorKind::Input {
                read_only: true,
                selected: false,
            },
        ),
        ("TextArea", EditorKind::TextArea { read_only: false }),
        (
            "TextArea read_only",
            EditorKind::TextArea { read_only: true },
        ),
        ("HexArea", EditorKind::HexArea { read_only: false }),
        ("HexArea read_only", EditorKind::HexArea { read_only: true }),
    ];

    for (label, kind) in editor_cases {
        let mut runner = AppRunner::new(
            App::new()
                .mouse(false)
                .user_keymap_policy(crate::UserKeymapPolicy::Disabled),
            EditorFixture {
                kind,
                use_child_wrapper: false,
                ancestor_quit_on_ctrl_c: false,
                ancestor_saw_ctrl_c: Rc::new(Cell::new(false)),
            },
            (),
        );
        focus_target_runner(&mut runner);
        let res = runner.dispatch_layered_key(ctrl_char('c'));
        assert!(
            !res.quit,
            "AppRunner: {label} must not fallback-quit on Ctrl+C"
        );
        assert!(
            !res.consumed,
            "AppRunner: {label} must leave unhandled Ctrl+C unconsumed"
        );

        let mut backend = crate::TestBackend::new_with_app(
            App::new()
                .mouse(false)
                .user_keymap_policy(crate::UserKeymapPolicy::Disabled),
            EditorFixture {
                kind,
                use_child_wrapper: false,
                ancestor_quit_on_ctrl_c: false,
                ancestor_saw_ctrl_c: Rc::new(Cell::new(false)),
            },
            (),
        );
        backend.render();
        backend.focus_key(&crate::Key::from("target"));
        let handled = backend.send_key(ctrl_char('c')).expect("send ctrl-c");
        assert!(
            !backend.runner.core.ctx.should_quit(),
            "TestBackend: {label} must not fallback-quit on Ctrl+C"
        );
        assert!(
            !handled,
            "TestBackend: {label} must report Ctrl+C as unhandled"
        );
    }

    // 2. Selection in focused Input -> copies and does not quit (AppRunner + TestBackend).
    for is_runner in [true, false] {
        let writes = Rc::new(RefCell::new(Vec::new()));
        let app = App::new()
            .mouse(false)
            .user_keymap_policy(crate::UserKeymapPolicy::Disabled)
            .clipboard_provider(RecordingClipboardProvider {
                writes: Rc::clone(&writes),
            });
        let comp = EditorFixture {
            kind: EditorKind::Input {
                read_only: false,
                selected: true,
            },
            use_child_wrapper: false,
            ancestor_quit_on_ctrl_c: false,
            ancestor_saw_ctrl_c: Rc::new(Cell::new(false)),
        };
        if is_runner {
            let mut runner = AppRunner::new(app, comp, ());
            focus_target_runner(&mut runner);
            let res = runner.dispatch_layered_key(ctrl_char('c'));
            assert!(res.consumed);
            assert!(!res.quit);
        } else {
            let mut backend = crate::TestBackend::new_with_app(app, comp, ());
            backend.render();
            backend.focus_key(&crate::Key::from("target"));
            let handled = backend.send_key(ctrl_char('c')).expect("send ctrl-c");
            assert!(handled);
            assert!(!backend.runner.core.ctx.should_quit());
        }
        assert_eq!(writes.borrow().as_slice(), &["hello"]);
    }

    // 3. Ancestor component on_key receives Ctrl+C from a focused child Input and may call ctx.quit().
    for is_runner in [true, false] {
        let saw = Rc::new(Cell::new(false));
        let app = App::new()
            .mouse(false)
            .user_keymap_policy(crate::UserKeymapPolicy::Disabled);
        let comp = EditorFixture {
            kind: EditorKind::Input {
                read_only: false,
                selected: false,
            },
            use_child_wrapper: true,
            ancestor_quit_on_ctrl_c: true,
            ancestor_saw_ctrl_c: Rc::clone(&saw),
        };
        if is_runner {
            let mut runner = AppRunner::new(app, comp, ());
            focus_target_runner(&mut runner);
            let res = runner.dispatch_layered_key(ctrl_char('c'));
            assert!(res.consumed);
            assert!(saw.get());
            assert!(runner.core.ctx.should_quit());
        } else {
            let mut backend = crate::TestBackend::new_with_app(app, comp, ());
            backend.render();
            backend.focus_key(&crate::Key::from("target"));
            let handled = backend.send_key(ctrl_char('c')).expect("send ctrl-c");
            assert!(handled);
            assert!(saw.get());
            assert!(backend.runner.core.ctx.should_quit());
        }
    }

    // 4. App command bound to ctrl-c runs from a focused Input (AppRunner + TestBackend).
    for is_runner in [true, false] {
        let fired = Rc::new(Cell::new(false));
        let fired_sink = Rc::clone(&fired);
        let app = App::new()
            .mouse(false)
            .user_keymap_policy(crate::UserKeymapPolicy::Disabled);
        let comp = EditorFixture {
            kind: EditorKind::Input {
                read_only: false,
                selected: false,
            },
            use_child_wrapper: false,
            ancestor_quit_on_ctrl_c: false,
            ancestor_saw_ctrl_c: Rc::new(Cell::new(false)),
        };
        let entry = crate::CommandEntry::builder("app.copy_or_cancel")
            .label("Cancel")
            .shortcut(crate::KeyBinding::from_str("ctrl-c").expect("ctrl-c"))
            .handler(Callback::new(move |_| fired_sink.set(true)))
            .build();
        if is_runner {
            let mut runner = AppRunner::new(app, comp, ());
            runner.core.ctx.register_command(entry);
            focus_target_runner(&mut runner);
            let res = runner.dispatch_layered_key(ctrl_char('c'));
            assert!(res.consumed);
            assert!(!res.quit);
            assert!(fired.get());
        } else {
            let mut backend = crate::TestBackend::new_with_app(app, comp, ());
            backend.runner.core.ctx.register_command(entry);
            backend.render();
            backend.focus_key(&crate::Key::from("target"));
            let handled = backend.send_key(ctrl_char('c')).expect("send ctrl-c");
            assert!(handled);
            assert!(!backend.runner.core.ctx.should_quit());
            assert!(fired.get());
        }
    }

    // 5. Always quit (`Ctrl+Q` and chord `ctrl-x q`) still quits from a focused Input.
    for is_runner in [true, false] {
        let app = App::new()
            .mouse(false)
            .user_keymap_policy(crate::UserKeymapPolicy::Disabled);
        let comp = EditorFixture {
            kind: EditorKind::Input {
                read_only: false,
                selected: false,
            },
            use_child_wrapper: false,
            ancestor_quit_on_ctrl_c: false,
            ancestor_saw_ctrl_c: Rc::new(Cell::new(false)),
        };
        if is_runner {
            let mut runner = AppRunner::new(app, comp, ());
            focus_target_runner(&mut runner);
            let res = runner.dispatch_layered_key(ctrl_char('q'));
            assert!(res.consumed);
            assert!(res.quit);
        } else {
            let mut backend = crate::TestBackend::new_with_app(app, comp, ());
            backend.render();
            backend.focus_key(&crate::Key::from("target"));
            let handled = backend.send_key(ctrl_char('q')).expect("send ctrl-q");
            assert!(handled);
            assert!(backend.runner.core.ctx.should_quit());
        }

        let chord_app = App::new()
            .mouse(false)
            .user_keymap_policy(crate::UserKeymapPolicy::Disabled)
            .global_quit(Some(
                crate::input::KeyBindings::from_str("ctrl-x q").expect("chord"),
            ));
        let chord_comp = EditorFixture {
            kind: EditorKind::Input {
                read_only: false,
                selected: false,
            },
            use_child_wrapper: false,
            ancestor_quit_on_ctrl_c: false,
            ancestor_saw_ctrl_c: Rc::new(Cell::new(false)),
        };
        let q_key = KeyEvent::new(KeyCode::Char('q'), KeyMods::default());
        if is_runner {
            let mut runner = AppRunner::new(chord_app, chord_comp, ());
            focus_target_runner(&mut runner);
            assert!(!runner.dispatch_layered_key(ctrl_char('x')).quit);
            assert!(runner.dispatch_layered_key(q_key).quit);
        } else {
            let mut backend = crate::TestBackend::new_with_app(chord_app, chord_comp, ());
            backend.render();
            backend.focus_key(&crate::Key::from("target"));
            backend.send_key(ctrl_char('x')).expect("send ctrl-x");
            assert!(!backend.runner.core.ctx.should_quit());
            backend.send_key(q_key).expect("send q");
            assert!(backend.runner.core.ctx.should_quit());
        }
    }

    // 6. Focused Button and no focus -> Ctrl+C quits; blurring a focused Input restores it.
    for is_runner in [true, false] {
        // Focused Button
        let app = App::new()
            .mouse(false)
            .user_keymap_policy(crate::UserKeymapPolicy::Disabled);
        let comp = EditorFixture {
            kind: EditorKind::Button,
            use_child_wrapper: false,
            ancestor_quit_on_ctrl_c: false,
            ancestor_saw_ctrl_c: Rc::new(Cell::new(false)),
        };
        if is_runner {
            let mut runner = AppRunner::new(app, comp, ());
            focus_target_runner(&mut runner);
            assert!(runner.dispatch_layered_key(ctrl_char('c')).quit);
        } else {
            let mut backend = crate::TestBackend::new_with_app(app, comp, ());
            backend.render();
            backend.focus_key(&crate::Key::from("target"));
            backend.send_key(ctrl_char('c')).expect("send ctrl-c");
            assert!(backend.runner.core.ctx.should_quit());
        }

        // Focused Input -> does not quit -> blur -> Ctrl+C quits
        let app = App::new()
            .mouse(false)
            .user_keymap_policy(crate::UserKeymapPolicy::Disabled);
        let comp = EditorFixture {
            kind: EditorKind::Input {
                read_only: false,
                selected: false,
            },
            use_child_wrapper: false,
            ancestor_quit_on_ctrl_c: false,
            ancestor_saw_ctrl_c: Rc::new(Cell::new(false)),
        };
        if is_runner {
            let mut runner = AppRunner::new(app, comp, ());
            focus_target_runner(&mut runner);
            assert!(!runner.dispatch_layered_key(ctrl_char('c')).quit);
            runner.focus.focused = None;
            assert!(runner.dispatch_layered_key(ctrl_char('c')).quit);
        } else {
            let mut backend = crate::TestBackend::new_with_app(app, comp, ());
            backend.render();
            backend.focus_key(&crate::Key::from("target"));
            backend.send_key(ctrl_char('c')).expect("send ctrl-c");
            assert!(!backend.runner.core.ctx.should_quit());
            backend.blur();
            backend
                .send_key(ctrl_char('c'))
                .expect("send ctrl-c after blur");
            assert!(backend.runner.core.ctx.should_quit());
        }
    }

    // 7. File-configured `quit = ctrl-q, ctrl-c` with a focused Input -> Ctrl+C does not quit.
    let path = write_unique_temp_keymap("quit = ctrl-q, ctrl-c\n");
    for is_runner in [true, false] {
        let app = App::new().mouse(false).keymap_path(&path);
        let comp = EditorFixture {
            kind: EditorKind::Input {
                read_only: false,
                selected: false,
            },
            use_child_wrapper: false,
            ancestor_quit_on_ctrl_c: false,
            ancestor_saw_ctrl_c: Rc::new(Cell::new(false)),
        };
        if is_runner {
            let mut runner = AppRunner::new(app, comp, ());
            focus_target_runner(&mut runner);
            let res = runner.dispatch_layered_key(ctrl_char('c'));
            assert!(!res.quit);
            assert!(!res.consumed);
        } else {
            let mut backend = crate::TestBackend::new_with_app(app, comp, ());
            backend.render();
            backend.focus_key(&crate::Key::from("target"));
            let handled = backend.send_key(ctrl_char('c')).expect("send ctrl-c");
            assert!(!handled);
            assert!(!backend.runner.core.ctx.should_quit());
        }
    }
    let _ = std::fs::remove_file(&path);
}

#[test]
fn runtime_clipboard_config_updates_runner_environment_and_derived_keymap() {
    let app = App::new()
        .mouse(false)
        .framework_keymap(crate::FrameworkKeymap::default().unbind(crate::FrameworkAction::Quit))
        .clipboard_provider(PrimaryClipboardProvider);
    let mut runner = AppRunner::new(app, RunnerKeymapSmoke, ());
    let requested = ClipboardConfig {
        enable_performable_ctrl_c_copy: false,
        enable_primary_selection: true,
        paste_shift_insert_behavior: crate::PasteShiftInsertBehavior::PrimarySelection,
        copy_on_mouse_select: crate::CopyOnSelect::Both,
        middle_click_paste: crate::PasteSource::PrimarySelection,
        right_click_action: crate::RightClickAction::CopyOrPaste,
        ..ClipboardConfig::default()
    };

    runner.core.ctx.set_clipboard_config(requested);
    runner.sync_clipboard_config();

    let effective = runner.core.ctx.clipboard_config();
    assert!(!effective.enable_performable_ctrl_c_copy);
    assert!(effective.enable_primary_selection);
    assert_eq!(
        effective.paste_shift_insert_behavior,
        crate::PasteShiftInsertBehavior::PrimarySelection
    );
    assert_eq!(
        runner.clipboard_config.copy_on_mouse_select,
        crate::CopyOnSelect::Both
    );
    assert_eq!(
        runner.clipboard_config.middle_click_paste,
        crate::PasteSource::PrimarySelection
    );
    assert_eq!(
        runner.clipboard_config.right_click_action,
        crate::RightClickAction::CopyOrPaste
    );

    assert!(
        runner
            .keymap
            .matches(ctrl_char('c'))
            .iter()
            .all(|binding| binding.action != crate::app::input::keymap::Action::Copy)
    );
    assert!(
        runner
            .keymap
            .matches(KeyEvent::new(
                KeyCode::Insert,
                KeyMods {
                    shift: true,
                    ..KeyMods::default()
                }
            ))
            .iter()
            .any(|binding| binding.action == crate::app::input::keymap::Action::PasteFromSelection)
    );
    assert!(
        runner
            .keymap
            .matches(ctrl_char('q'))
            .iter()
            .all(|binding| binding.action != crate::app::input::keymap::Action::Quit)
    );

    runner.core.ctx.set_clipboard_config(ClipboardConfig {
        enable_primary_selection: false,
        copy_on_mouse_select: crate::CopyOnSelect::Both,
        middle_click_paste: crate::PasteSource::PrimarySelection,
        ..ClipboardConfig::default()
    });
    runner.sync_clipboard_config();
    let effective = runner.core.ctx.clipboard_config();
    assert_eq!(
        effective.copy_on_mouse_select,
        crate::CopyOnSelect::Clipboard
    );
    assert_eq!(effective.middle_click_paste, crate::PasteSource::Disabled);
}

#[test]
fn clipboard_error_handler_runs_after_the_reporter_with_the_toast_api() {
    let reported = Rc::new(RefCell::new(Vec::new()));
    let handled = Rc::new(RefCell::new(Vec::new()));
    let app = App::new()
        .mouse(false)
        .clipboard_reporter({
            let reported = reported.clone();
            move |error| reported.borrow_mut().push(error)
        })
        .on_clipboard_error({
            let handled = handled.clone();
            move |error, toasts| {
                toasts.push(crate::widgets::Toast::new(error.user_message()));
                handled.borrow_mut().push(error.user_message());
            }
        });
    let runner = AppRunner::new(app, RunnerKeymapSmoke, ());

    // Every framework copy and paste path reports through the service; keymap paste
    // (`ui::router`) reports any read error, so this is what a failed Ctrl+V sends.
    runner.clipboard.report_error(ClipboardError::unsupported(
        crate::clipboard::ClipboardOperation::ReadClipboard,
    ));

    assert_eq!(reported.borrow().len(), 1);
    assert_eq!(
        handled.borrow().as_slice(),
        &["Reading the clipboard is not supported on this system"]
    );
    assert_eq!(runner.core.overlay_manager.borrow().entries().len(), 1);
}

#[test]
fn clipboard_errors_without_a_handler_only_reach_the_reporter() {
    let reported = Rc::new(RefCell::new(0));
    let app = App::new().mouse(false).clipboard_reporter({
        let reported = reported.clone();
        move |_| *reported.borrow_mut() += 1
    });
    let runner = AppRunner::new(app, RunnerKeymapSmoke, ());
    runner.clipboard.report_error(ClipboardError::unsupported(
        crate::clipboard::ClipboardOperation::WriteClipboard,
    ));
    assert_eq!(*reported.borrow(), 1);
    assert!(runner.core.overlay_manager.borrow().entries().is_empty());
}

#[test]
fn runtime_clipboard_config_normalizes_against_the_active_provider() {
    let writes = Rc::new(RefCell::new(Vec::new()));
    let app = App::new()
        .mouse(false)
        .clipboard_provider(RecordingClipboardProvider { writes });
    let mut runner = AppRunner::new(app, RunnerKeymapSmoke, ());

    runner.core.ctx.set_clipboard_config(ClipboardConfig {
        enable_primary_selection: false,
        paste_shift_insert_behavior: crate::PasteShiftInsertBehavior::PrimarySelection,
        copy_on_mouse_select: crate::CopyOnSelect::Both,
        middle_click_paste: crate::PasteSource::PrimarySelection,
        ..ClipboardConfig::default()
    });
    runner.sync_clipboard_config();

    let effective = runner.core.ctx.clipboard_config();
    assert!(!effective.enable_primary_selection);
    assert_eq!(
        effective.paste_shift_insert_behavior,
        crate::PasteShiftInsertBehavior::Clipboard
    );
    assert_eq!(
        effective.copy_on_mouse_select,
        crate::CopyOnSelect::Clipboard
    );
    assert_eq!(effective.middle_click_paste, crate::PasteSource::Disabled);
    assert_eq!(
        runner.clipboard_config.copy_on_mouse_select,
        crate::CopyOnSelect::Clipboard
    );
}

#[test]
fn runtime_framework_keymap_updates_runner_keymap_and_cancels_pending_framework_chord() {
    use std::str::FromStr;

    let app = App::new()
        .mouse(false)
        .user_keymap_policy(crate::UserKeymapPolicy::Disabled)
        .key_dispatch_policy(crate::KeyDispatchPolicy::AppCommandsFirst)
        .framework_keymap(crate::FrameworkKeymap::default().bind(
            crate::FrameworkAction::Quit,
            crate::input::KeyBindings::from_str("ctrl-x q").unwrap(),
        ));
    let mut runner = AppRunner::new(app, RunnerKeymapSmoke, ());

    let command_fired = Rc::new(Cell::new(false));
    let command_fired_sink = Rc::clone(&command_fired);
    runner.core.ctx.register_command(
        crate::CommandEntry::builder("app.chord")
            .label("App Chord")
            .shortcut(crate::input::KeyBinding::from_str("ctrl-k a").unwrap())
            .handler(Callback::new(move |_| {
                command_fired_sink.set(true);
            }))
            .build(),
    );

    // Start both a pending framework chord (Ctrl+X) and a pending command chord (Ctrl+K).
    let prefix = runner.dispatch_layered_key(ctrl_char('x'));
    assert!(prefix.consumed);
    assert!(!prefix.quit);
    assert!(runner.keymap_runtime.is_pending());

    let cmd_prefix = runner.dispatch_layered_key(ctrl_char('k'));
    assert!(cmd_prefix.consumed);
    assert!(runner.key_dispatch_state.command_runtime.is_pending());

    // Start the framework chord again before replacing the framework keymap.
    let _ = runner.dispatch_layered_key(ctrl_char('x'));
    assert!(runner.keymap_runtime.is_pending());

    // Start the command chord again so both are pending when the framework keymap changes.
    runner.keymap_runtime.reset();
    let _ = runner.dispatch_layered_key(ctrl_char('k'));
    assert!(runner.key_dispatch_state.command_runtime.is_pending());
    let _ = runner.keymap_runtime.feed(ctrl_char('x'));
    assert!(runner.keymap_runtime.is_pending());

    // Two calls before sync: last replacement wins.
    runner
        .core
        .ctx
        .set_framework_keymap(crate::FrameworkKeymap::default().bind(
            crate::FrameworkAction::Quit,
            crate::input::KeyBindings::from_str("ctrl-y").unwrap(),
        ));
    runner
        .core
        .ctx
        .set_framework_keymap(crate::FrameworkKeymap::default());
    runner.sync_runtime_keymap_config();

    assert!(
        !runner.keymap_runtime.is_pending(),
        "replacing the framework keymap must cancel a pending framework chord"
    );
    assert!(
        runner.key_dispatch_state.command_runtime.is_pending(),
        "replacing the framework keymap must leave a pending command-registry chord untouched"
    );
    assert!(
        runner
            .keymap
            .matches(ctrl_char('q'))
            .iter()
            .any(|binding| binding.action == crate::app::input::keymap::Action::Quit),
        "replacing with FrameworkKeymap::default() must restore built-in Ctrl+Q"
    );

    // Completing the pending command-registry chord still works.
    let complete_cmd =
        runner.dispatch_layered_key(KeyEvent::new(KeyCode::Char('a'), KeyMods::default()));
    assert!(complete_cmd.consumed);
    assert!(command_fired.get());

    // Sending 'q' now does not complete the old 'ctrl-x q' framework chord.
    let q_result =
        runner.dispatch_layered_key(KeyEvent::new(KeyCode::Char('q'), KeyMods::default()));
    assert!(!q_result.quit);

    // Built-in Ctrl+Q quits again.
    let ctrl_q_result = runner.dispatch_layered_key(ctrl_char('q'));
    assert!(ctrl_q_result.quit);
}

#[test]
fn selected_document_view_copy_inside_scroll_view_is_paint_only() {
    let writes = Rc::new(RefCell::new(Vec::new()));
    let app = App::new()
        .mouse(false)
        .clipboard_config(ClipboardConfig {
            enable_osc52: false,
            ..Default::default()
        })
        .clipboard_provider(RecordingClipboardProvider {
            writes: writes.clone(),
        });
    let mut runner = AppRunner::new(app, NestedScrollSelectionDocumentViewSmoke, ());
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 24,
        h: 5,
    };
    init_runner(
        &mut runner,
        NestedScrollSelectionDocumentViewSmoke,
        viewport,
    );

    let document_view_id = runner
        .core
        .tree
        .iter()
        .find(|node| matches!(node.kind, NodeKind::DocumentView(_)))
        .map(|node| node.id)
        .expect("document view exists");
    if let NodeKind::DocumentView(node) = &mut runner.core.tree.node_mut(document_view_id).kind {
        node.selection_cursor = 4;
        node.selection_anchor = Some(0);
    }

    let dispatch = runner.dispatch_selection_clipboard_shortcut(ctrl_char('c'));

    assert!(dispatch.handled);
    assert_eq!(dispatch.dirty_override, Some(DirtyLevel::PaintOnly));
    assert_eq!(writes.borrow().as_slice(), &["zero"]);
    assert!(runner.copy_feedback.is_active(document_view_id));
}

#[test]
fn focused_document_view_copy_is_paint_only() {
    let writes = Rc::new(RefCell::new(Vec::new()));
    let app = App::new()
        .mouse(false)
        .clipboard_config(ClipboardConfig {
            enable_osc52: false,
            ..Default::default()
        })
        .clipboard_provider(RecordingClipboardProvider {
            writes: writes.clone(),
        });
    let mut runner = AppRunner::new(app, ScrollSelectionDocumentViewSmoke, ());
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 24,
        h: 5,
    };
    init_runner(&mut runner, ScrollSelectionDocumentViewSmoke, viewport);

    let document_view_id = runner
        .core
        .tree
        .iter()
        .find(|node| matches!(node.kind, NodeKind::DocumentView(_)))
        .map(|node| node.id)
        .expect("document view exists");
    runner.focus.focused = Some(document_view_id);
    if let NodeKind::DocumentView(node) = &mut runner.core.tree.node_mut(document_view_id).kind {
        node.selection_cursor = 4;
        node.selection_anchor = Some(0);
    }

    let dispatch = runner.dispatch_focused_key(ctrl_char('c'));

    assert!(dispatch.handled);
    assert_eq!(dispatch.dirty_override, Some(DirtyLevel::PaintOnly));
    assert_eq!(writes.borrow().as_slice(), &["zero"]);
    assert!(runner.copy_feedback.is_active(document_view_id));
}

#[test]
fn copy_feedback_expiry_marks_paint_only() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 4,
    };
    let mut runner = AppRunner::new(App::new().mouse(false), RunnerKeymapSmoke, ());
    init_runner(&mut runner, RunnerKeymapSmoke, viewport);
    runner.copy_feedback.trigger(
        runner.core.tree.root,
        crate::clipboard::CopyFeedback::default().duration(Duration::from_millis(2)),
    );

    let mut dirty = DirtyTracker::default();
    runner.advance_timers(&mut dirty);
    let until_due = until_deadline(&runner);

    assert_eq!(dirty.level(), DirtyLevel::None);
    assert!(until_due.is_some());
    assert!(until_due <= Some(Duration::from_millis(2)));

    std::thread::sleep(Duration::from_millis(8));
    let mut dirty = DirtyTracker::default();
    runner.advance_timers(&mut dirty);

    assert_eq!(dirty.level(), DirtyLevel::PaintOnly);
}

/// The reveal frame has to reconcile, not just repaint. A panel that appears on reveal is a subtree
/// the view did not previously return, and `DirtyLevel::PaintOnly` redraws the existing tree without
/// re-running `view` - so a paint-only reveal renders nothing at all, forever.
#[test]
fn a_chord_reveal_marks_a_full_frame_so_the_view_runs_again() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 4,
    };
    let delay = Duration::from_millis(20);
    let mut runner = AppRunner::new(
        App::new()
            .mouse(false)
            .key_dispatch_policy(crate::KeyDispatchPolicy::AppCommandsFirst)
            .command_chord_reveal_delay(delay),
        RunnerKeymapSmoke,
        (),
    );
    // The production path: `AppRunner::new` puts the app's delay in the env it built.
    assert_eq!(
        runner.core.ctx.env().command_chord_reveal_delay.get(),
        delay,
        "AppRunner::new must carry the configured delay into the runtime env"
    );
    // `init_runner` then swaps in a fresh `RuntimeCore`, and with it a fresh env, so the delay has
    // to be re-applied to the env actually under test below.
    init_runner(&mut runner, RunnerKeymapSmoke, viewport);
    runner.core.ctx.env().command_chord_reveal_delay.set(delay);
    runner.core.ctx.command_registry().register(
        crate::CommandEntry::builder("test.chord")
            .shortcut(crate::KeyBinding::from_str("ctrl-x q").expect("binding"))
            .handler(Callback::new(|_| {}))
            .build(),
    );

    runner.dispatch_layered_key(KeyEvent::new(KeyCode::Char('x'), KeyMods::CTRL));
    assert!(runner.core.ctx.command_chord_pending());

    // Before the delay: nothing to redraw, but the loop must wake in time to draw the reveal.
    let mut dirty = DirtyTracker::default();
    runner.advance_timers(&mut dirty);
    let until_due = until_deadline(&runner);
    assert_eq!(dirty.level(), DirtyLevel::None);
    assert!(until_due.is_some());
    assert!(until_due <= Some(delay));

    std::thread::sleep(delay + Duration::from_millis(10));
    let mut dirty = DirtyTracker::default();
    runner.advance_timers(&mut dirty);
    assert_eq!(dirty.level(), DirtyLevel::Full);

    // Idempotent once revealed - the reveal is an edge, not a per-frame repaint.
    let mut dirty = DirtyTracker::default();
    runner.advance_timers(&mut dirty);
    assert_eq!(dirty.level(), DirtyLevel::None);
}

#[cfg(feature = "devtools")]
#[test]
fn devtools_stats_panel_uses_compact_default_size() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 80,
        h: 80,
    };
    let mut runner = AppRunner::new(App::new().mouse(false), RunnerKeymapSmoke, ());
    runner.devtools_state.borrow_mut().set_visible(true);
    runner
        .core
        .set_extra_root_element(Some(crate::devtools::panel_element(Rc::clone(
            &runner.devtools_state,
        ))));
    runner.core.render_element(viewport, None, None, None);

    let panel_node = runner
        .core
        .tree
        .iter()
        .find(|node| {
            node.key
                .as_ref()
                .is_some_and(|key| key.as_ref() == crate::devtools::DEVTOOLS_KEY)
        })
        .expect("devtools panel node should exist");

    assert_eq!(panel_node.rect.w, 48);
    assert_eq!(panel_node.rect.h, 15); // 13 stats rows + 2 borders
    assert_eq!(panel_node.rect.y, 65); // anchored to bottom
}

#[cfg(feature = "devtools")]
#[test]
fn hidden_log_ingestion_keeps_snapshot_stale_until_devtools_visible() {
    let mut runner = AppRunner::new(App::new().mouse(false), RunnerKeymapSmoke, ());
    assert!(!runner.devtools_state.borrow().visible);

    {
        let mut queue = runner
            .devtools_log_queue
            .lock()
            .expect("devtools log queue should lock");
        queue.push_back(crate::debug::DevLogEntry {
            message: "hidden-entry".to_string(),
            source: crate::debug::LogSource::App,
        });
    }

    runner.ingest_pending_devtools_logs();

    {
        let state = runner.devtools_state.borrow();
        assert_eq!(state.log_buffer.len(), 1);
        assert_eq!(state.log_entries.len(), 0);
    }

    assert!(runner.set_devtools_visible(true));
    let state = runner.devtools_state.borrow();
    assert_eq!(state.log_entries.len(), 1);
}

#[cfg(feature = "devtools")]
#[test]
fn showing_devtools_does_not_sync_logs_when_paused() {
    let mut runner = AppRunner::new(App::new().mouse(false), RunnerKeymapSmoke, ());
    runner.devtools_state.borrow_mut().toggle_log_paused();

    {
        let mut queue = runner
            .devtools_log_queue
            .lock()
            .expect("devtools log queue should lock");
        queue.push_back(crate::debug::DevLogEntry {
            message: "paused-hidden-entry".to_string(),
            source: crate::debug::LogSource::App,
        });
    }
    runner.ingest_pending_devtools_logs();
    assert_eq!(runner.devtools_state.borrow().log_entries.len(), 0);

    assert!(runner.set_devtools_visible(true));
    assert_eq!(runner.devtools_state.borrow().log_entries.len(), 0);
}

#[cfg(feature = "devtools")]
#[test]
fn disabled_log_ingestion_drains_queue_without_touching_state() {
    let mut runner = AppRunner::new(
        App::new().mouse(false).devtools_config(DevToolsConfig {
            logs: false,
            metrics: true,
            show_framework_logs: true,
        }),
        RunnerKeymapSmoke,
        (),
    );

    {
        let mut queue = runner
            .devtools_log_queue
            .lock()
            .expect("devtools log queue should lock");
        queue.push_back(crate::debug::DevLogEntry {
            message: "discard-me".to_string(),
            source: crate::debug::LogSource::App,
        });
    }

    runner.ingest_pending_devtools_logs();

    let queue = runner
        .devtools_log_queue
        .lock()
        .expect("devtools log queue should lock");
    assert!(queue.is_empty());
    let state = runner.devtools_state.borrow();
    assert!(state.log_buffer.is_empty());
    assert!(state.log_entries.is_empty());
}

#[cfg(feature = "devtools")]
#[test]
fn devtools_logs_panel_uses_full_width_default_size() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 80,
        h: 80,
    };
    let mut runner = AppRunner::new(App::new().mouse(false), RunnerKeymapSmoke, ());
    {
        let mut state = runner.devtools_state.borrow_mut();
        state.set_visible(true);
        state.set_active_tab(1); // Logs tab
        for i in 0..500 {
            state.push_log_entry(crate::devtools::DevLogEntry {
                timestamp: std::time::SystemTime::now(),
                message: format!("log entry number {i} with some extra text to make it longer"),
                source: crate::debug::LogSource::App,
            });
        }
    }
    runner
        .core
        .set_extra_root_element(Some(crate::devtools::panel_element(Rc::clone(
            &runner.devtools_state,
        ))));
    runner.core.render_element(viewport, None, None, None);

    let panel_node = runner
        .core
        .tree
        .iter()
        .find(|node| {
            node.key
                .as_ref()
                .is_some_and(|key| key.as_ref() == crate::devtools::DEVTOOLS_KEY)
        })
        .expect("devtools panel node should exist");

    assert_eq!(panel_node.rect.w, 80);
    assert_eq!(panel_node.rect.h, 26);
    assert_eq!(panel_node.rect.y, 54);
}

#[cfg(feature = "devtools")]
#[test]
fn fill_background_uses_app_root_theme_when_devtools_extra_root_is_present() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 80,
        h: 20,
    };
    let stale = Color::Rgb(1, 2, 3);
    let live = Color::Rgb(9, 8, 7);
    let mut app_theme = Theme::default();
    app_theme.surface.backdrop = stale;
    let backdrop = Rc::new(Cell::new(live));
    let mut runner = AppRunner::new(
        App::new()
            .mouse(false)
            .theme(app_theme)
            .background(crate::ScreenBackground::Theme),
        RunnerDynamicThemeSmoke {
            backdrop: Rc::clone(&backdrop),
        },
        (),
    );
    runner.devtools_state.borrow_mut().set_visible(true);
    runner
        .core
        .set_extra_root_element(Some(crate::devtools::panel_element(Rc::clone(
            &runner.devtools_state,
        ))));

    runner.core.render_element(viewport, None, None, None);

    let resolved = runner
        .resolved_screen_background()
        .expect("fill background should resolve");
    assert_eq!(
        resolved.bg,
        Some(crate::render::common::to_cell_color(live))
    );
    assert_ne!(
        resolved.bg,
        Some(crate::render::common::to_cell_color(stale))
    );
}

#[cfg(feature = "devtools")]
#[test]
fn attribution_records_component_full_update() {
    use super::render_service::DrawMode;
    use crate::devtools::state::UpdateSource;

    #[derive(Clone)]
    enum Msg {
        Bump,
    }

    struct AttributionFullProbe;

    impl Component for AttributionFullProbe {
        type Message = Msg;
        type Properties = ();
        type State = u32;

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            0
        }

        fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
            match msg {
                Msg::Bump => {
                    ctx.state = ctx.state.wrapping_add(1);
                    Update::full()
                }
            }
        }

        fn view(&self, ctx: &Context<Self>) -> crate::core::element::Element {
            Text::new(format!("count={}", ctx.state)).into()
        }
    }

    let viewport = Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 10,
    };
    let mut runner = AppRunner::new(
        App::new().mouse(false).devtools_config(DevToolsConfig {
            logs: false,
            metrics: true,
            show_framework_logs: false,
        }),
        AttributionFullProbe,
        (),
    );
    init_runner(&mut runner, AttributionFullProbe, viewport);
    runner.devtools_state.borrow_mut().set_visible(true);

    runner
        .core
        .queue
        .borrow_mut()
        .push_back((ScopeId(1), Box::new(Msg::Bump)));

    let mut dirty = DirtyTracker::default();
    runner
        .process_pending_messages(&mut dirty)
        .expect("full update message should process");
    assert_eq!(dirty.level(), DirtyLevel::Full);

    let dur = Duration::from_millis(1);
    runner.record_devtools_frame_metrics(DrawMode::Full, dur, dur, dur);

    let frame = runner
        .devtools_state
        .borrow()
        .latest_frame()
        .cloned()
        .expect("frame metrics should be recorded");
    assert!(
        frame.attributions.iter().any(|entry| {
            matches!(
                &entry.source,
                UpdateSource::Component { name, .. } if name.as_ref() == "AttributionFullProbe"
            ) && entry.level == DirtyLevel::Full
                && entry.count >= 1
        }),
        "expected AttributionFullProbe Full attribution, got {:?}",
        frame.attributions
    );
}

struct HoverPaintSmoke;

impl Component for HoverPaintSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        HStack::new()
            .children([
                // Click-only: hoverable, but nothing about it paints differently.
                MouseRegion::new()
                    .on_click(
                        ctx.link()
                            .callback(|_: crate::core::event::MouseRegionEvent| ()),
                    )
                    .child(Text::new("aaaaa"))
                    .key("click-only-a"),
                MouseRegion::new()
                    .on_click(
                        ctx.link()
                            .callback(|_: crate::core::event::MouseRegionEvent| ()),
                    )
                    .child(Text::new("bbbbb"))
                    .key("click-only-b"),
                MouseRegion::new()
                    .on_click(
                        ctx.link()
                            .callback(|_: crate::core::event::MouseRegionEvent| ()),
                    )
                    .hover_style(Style::new().bg(Color::Blue))
                    .child(Text::new("ccccc"))
                    .key("hover-styled"),
            ])
            .into()
    }
}

/// Motion across click-only mouse regions must not repaint. The hover node
/// changes on every boundary crossing, but neither side renders differently
/// while hovered, so a repaint there is pure waste — and with a masked
/// `hit_test` the hover flaps on every gap, repainting many times per second.
#[test]
fn hover_transition_between_click_only_regions_is_not_dirty() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 15,
        h: 1,
    };
    let mut runner = AppRunner::new(App::new().mouse(false), HoverPaintSmoke, ());
    init_runner(&mut runner, HoverPaintSmoke, viewport);

    assert!(!runner.update_hover(1, 0), "entering click-only a");
    assert!(!runner.update_hover(6, 0), "crossing into click-only b");
    assert!(
        runner.update_hover(11, 0),
        "entering the hover-styled region"
    );
    assert!(runner.update_hover(1, 0), "leaving the hover-styled region");
}

struct DescendantMouseRegionHover {
    changes: Rc<RefCell<Vec<bool>>>,
}

impl Component for DescendantMouseRegionHover {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        let changes = Rc::clone(&self.changes);
        MouseRegion::new()
            .on_hover_change(Callback::new(move |hovered| {
                changes.borrow_mut().push(hovered);
            }))
            .hover_style(Style::new().bg(Color::Blue))
            .child(
                Button::new("go")
                    .width(Length::Px(4))
                    .on_click(Callback::new(|_| {})),
            )
            .into()
    }
}

#[test]
fn mouse_region_hover_tracks_interactive_descendants() {
    let changes = Rc::new(RefCell::new(Vec::new()));
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 8,
        h: 1,
    };
    let component = DescendantMouseRegionHover {
        changes: Rc::clone(&changes),
    };
    let mut runner = AppRunner::new(
        App::new().mouse(false).dismiss_hover_on_key(true),
        component,
        (),
    );
    init_runner(
        &mut runner,
        DescendantMouseRegionHover {
            changes: Rc::clone(&changes),
        },
        viewport,
    );

    assert!(runner.update_hover(0, 0));
    let hovered = runner.mouse.hovered.expect("button should be hovered");
    assert!(matches!(
        runner.core.tree.node(hovered).kind,
        NodeKind::Button(_)
    ));
    assert_eq!(&*changes.borrow(), &[true]);

    let mut dirty = DirtyTracker::default();
    let key = KeyEvent::new(KeyCode::Down, KeyMods::NONE);
    runner.handle_key(key.with_kind(crate::KeyEventKind::Release), &mut dirty);
    assert_eq!(&*changes.borrow(), &[true]);
    runner.handle_key(key, &mut dirty);
    assert!(dirty.is_dirty());
    assert!(!runner.refresh_hover_from_last_mouse());
    assert_eq!(&*changes.borrow(), &[true, false]);

    assert!(runner.update_hover(1, 0));
    assert!(runner.update_hover(8, 0));
    assert_eq!(&*changes.borrow(), &[true, false, true, false]);
}

#[test]
fn host_focus_loss_clears_pointer_hover() {
    let changes = Rc::new(RefCell::new(Vec::new()));
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 8,
        h: 1,
    };
    let component = DescendantMouseRegionHover {
        changes: Rc::clone(&changes),
    };
    let mut runner = AppRunner::new(App::new().mouse(false), component, ());
    init_runner(
        &mut runner,
        DescendantMouseRegionHover {
            changes: Rc::clone(&changes),
        },
        viewport,
    );

    assert!(runner.update_hover(0, 0));
    assert!(runner.mouse.hovered.is_some());
    assert_eq!(&*changes.borrow(), &[true]);

    let mut dirty = DirtyTracker::default();
    assert!(runner.set_window_focused(false, &mut dirty));
    assert!(runner.mouse.hovered.is_none());
    assert!(runner.mouse.last_mouse.get().is_none());
    assert_eq!(&*changes.borrow(), &[true, false]);
    assert!(!matches!(dirty.level(), DirtyLevel::None));
}

struct StyleOnlyHitTestRegion;

impl Component for StyleOnlyHitTestRegion {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        MouseRegion::new()
            .hit_test(|x, _| x < 2)
            .hover_style(Style::new().bg(Color::Blue))
            .child(
                Button::new("go")
                    .width(Length::Px(4))
                    .on_click(Callback::new(|_| {})),
            )
            .into()
    }
}

#[test]
fn style_only_mouse_region_repaints_across_its_hit_test_boundary() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 4,
        h: 1,
    };
    let mut runner = AppRunner::new(App::new().mouse(false), StyleOnlyHitTestRegion, ());
    init_runner(&mut runner, StyleOnlyHitTestRegion, viewport);

    assert!(runner.update_hover(0, 0), "entering the region repaints");
    let hovered = runner.mouse.hovered.expect("button should be hovered");
    assert_eq!(runner.mouse.mouse_region_hover_chain.len(), 1);

    assert!(
        runner.update_hover(3, 0),
        "leaving only the region hit-test must still repaint"
    );
    assert_eq!(
        runner.mouse.hovered,
        Some(hovered),
        "the interactive child remains the hover target"
    );
    assert!(runner.mouse.mouse_region_hover_chain.is_empty());
}

struct ConfigurableMouseRegion {
    enabled: Rc<Cell<bool>>,
    changes: Rc<RefCell<Vec<bool>>>,
}

impl Component for ConfigurableMouseRegion {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        let changes = Rc::clone(&self.changes);
        MouseRegion::new()
            .disabled(!self.enabled.get())
            .on_hover_change(Callback::new(move |hovered| {
                changes.borrow_mut().push(hovered);
            }))
            .hover_style(Style::new().bg(Color::Blue))
            .child(
                Button::new("go")
                    .width(Length::Px(4))
                    .on_click(Callback::new(|_| {})),
            )
            .into()
    }
}

#[test]
fn disabling_hovered_mouse_region_emits_leave_after_reconcile() {
    let enabled = Rc::new(Cell::new(true));
    let changes = Rc::new(RefCell::new(Vec::new()));
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 4,
        h: 1,
    };
    let component = ConfigurableMouseRegion {
        enabled: Rc::clone(&enabled),
        changes: Rc::clone(&changes),
    };
    let mut runner = AppRunner::new(App::new().mouse(false), component, ());
    init_runner(
        &mut runner,
        ConfigurableMouseRegion {
            enabled: Rc::clone(&enabled),
            changes: Rc::clone(&changes),
        },
        viewport,
    );

    assert!(runner.update_hover(0, 0));
    assert_eq!(&*changes.borrow(), &[true]);

    enabled.set(false);
    runner
        .core
        .render_element(viewport, None, None, runner.mouse.hovered);

    assert!(runner.refresh_hover_from_last_mouse());
    assert_eq!(&*changes.borrow(), &[true, false]);
    assert!(runner.mouse.mouse_region_hover_chain.is_empty());
}

/// A tab strip beside a keyed region whose look depends on hover — the shape of an app with a tab
/// bar across the top and a sidebar whose rows reveal a hover-only affordance.
struct KeyedHoverDependencySmoke;

impl Component for KeyedHoverDependencySmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        // Reading hover for one keyed region must not price motion everywhere else in the window.
        let row_hovered = ctx.has_hover_within_key("row");
        HStack::new()
            .children([
                crate::widgets::Tabs::new()
                    .tabs(["one", "two"].map(crate::widgets::Tab::new))
                    .tab_hover_style(Style::new().bg(Color::Blue))
                    .width(Length::Px(11))
                    .into(),
                MouseRegion::new()
                    .on_click(
                        ctx.link()
                            .callback(|_: crate::core::event::MouseRegionEvent| ()),
                    )
                    .child(Text::new(if row_hovered { "row x" } else { "row  " }))
                    .key("row"),
            ])
            .into()
    }
}

/// Motion the views do not care about must stay a repaint even when some view reads hover.
///
/// The blunt version of this check asked only whether *any* view reads hover, so one keyed
/// `has_hover_within_key` call promoted every pointer crossing in the window to a full rebuild —
/// visible in a multiplexer as "opening the sidebar makes hovering the tab bar expensive".
#[test]
fn a_hover_change_outside_every_queried_key_stays_a_repaint() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 1,
    };
    let mut runner = AppRunner::new(App::new().mouse(false), KeyedHoverDependencySmoke, ());
    init_runner(&mut runner, KeyedHoverDependencySmoke, viewport);

    // Crossing between tabs: the strip repaints its own highlight, and the keyed region's answer is
    // unchanged, so no view has to run.
    assert!(runner.update_hover(1, 0), "entering the first tab");
    assert_eq!(
        runner.motion_hover_dirty_level(),
        DirtyLevel::PaintOnly,
        "a crossing outside every queried key needs no view pass"
    );
    assert!(runner.update_hover(7, 0), "crossing onto the second tab");
    assert_eq!(
        runner.motion_hover_dirty_level(),
        DirtyLevel::PaintOnly,
        "and neither does the next one"
    );
    assert!(
        runner.take_dirty_scopes().is_empty(),
        "a repaint marks no scope for refresh"
    );

    // Reaching the keyed region does change what its view would produce - but only that view, so
    // the frame is a layout pass over the asking scope rather than a rebuild of everything.
    let row = node_id_by_key(&runner.core.tree, "row");
    let row_x = runner.core.tree.node(row).rect.x as u16;
    assert!(runner.update_hover(row_x, 0), "entering the keyed region");
    assert_eq!(
        runner.motion_hover_dirty_level(),
        DirtyLevel::LayoutOnly,
        "the queried key now answers differently, so its view must run"
    );
    assert_eq!(
        runner.take_dirty_scopes().as_slice(),
        &[ScopeId(1)],
        "and the scope that asked is marked, which is what makes the layout pass legal"
    );
}

/// The text rendered under the node carrying `key`.
fn text_under_key<C: Component>(runner: &AppRunner<C>, key: &str) -> String {
    let tree = &runner.core.tree;
    let mut out = String::new();
    let mut stack = vec![node_id_by_key(tree, key)];
    while let Some(id) = stack.pop() {
        if !tree.is_valid(id) {
            continue;
        }
        let node = tree.node(id);
        if let NodeKind::Text(text) = &node.kind {
            for span in &text.spans {
                out.push_str(&span.content);
            }
        }
        stack.extend(node.children.iter().rev().copied());
    }
    out
}

/// The frame a `LayoutOnly` hover crossing asks for: refresh the marked scopes, then reconcile.
fn render_layout_only_frame<C: Component>(
    runner: &mut AppRunner<C>,
    viewport: Rect,
) -> Vec<ScopeId> {
    let scopes = runner.take_dirty_scopes();
    assert!(
        runner
            .core
            .refresh_cached_scopes(&scopes, viewport, runner.mouse.hovered),
        "the marked scopes should refresh"
    );
    assert!(
        runner.core.reconcile_cached_element(
            viewport,
            runner.focus.focused,
            None,
            runner.mouse.hovered,
        ),
        "the refreshed element should reconcile"
    );
    scopes
}

type ScopeViews = Rc<RefCell<Vec<(&'static str, usize)>>>;

const DIRTY_SCOPE_VIEWPORT: Rect = Rect {
    x: 0,
    y: 0,
    w: 30,
    h: 8,
};

#[derive(Clone)]
struct DirtyScopeProbe {
    name: &'static str,
    views: ScopeViews,
    children: Vec<Self>,
    wrap_middle_in_memo: bool,
}

impl DirtyScopeProbe {
    fn new(name: &'static str, views: &ScopeViews) -> Self {
        Self {
            name,
            views: Rc::clone(views),
            children: Vec::new(),
            wrap_middle_in_memo: false,
        }
    }

    fn element(self) -> Element {
        let name = self.name;
        crate::child(move || self.clone(), ()).key(name)
    }
}

impl Component for DirtyScopeProbe {
    type Message = ();
    type Properties = ();
    type State = usize;

    fn create_state(&self, _: &()) -> usize {
        0
    }

    fn memo_key(&self, _: &(), _: &Context<Self>) -> Option<u64> {
        matches!(self.name, "ancestor" | "middle").then_some(0)
    }

    fn on_window_focus_changed(&mut self, _: bool, ctx: &mut Context<Self>) -> Update {
        match self.name {
            "root" | "middle" => Update::none(),
            _ => self.update((), ctx),
        }
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> crate::KeyUpdate {
        use crate::KeyUpdate;
        match (self.name, key.code) {
            ("leaf", KeyCode::Char('n')) => KeyUpdate::handled(Update::none()),
            ("leaf", KeyCode::Char('t')) => {
                ctx.toast().push(crate::Toast::new("notice"));
                KeyUpdate::handled(Update::none())
            }
            ("leaf", KeyCode::Char('l')) => KeyUpdate::handled(self.update((), ctx)),
            ("leaf", KeyCode::Char('a' | 'u')) => KeyUpdate::unhandled(self.update((), ctx)),
            ("ancestor", KeyCode::Char('a')) => KeyUpdate::handled(self.update((), ctx)),
            _ => KeyUpdate::unhandled(Update::none()),
        }
    }

    fn update(&mut self, _: (), ctx: &mut Context<Self>) -> Update {
        ctx.state += 1;
        Update::render()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        self.views.borrow_mut().push((self.name, ctx.state));
        let mut stack = VStack::new().child(Text::new(ctx.state.to_string()));
        for child in &self.children {
            let element = if self.wrap_middle_in_memo && child.name == "middle" {
                let child = child.clone();
                crate::Memo::new(0).build(move || child.clone().element())
            } else {
                child.clone().element()
            };
            stack = stack.child(element);
        }
        stack.into()
    }
}

fn dirty_scope_runner(wrap_middle_in_memo: bool) -> AppRunner<DirtyScopeProbe> {
    dirty_scope_runner_at_depth(wrap_middle_in_memo, 1)
}

fn dirty_scope_runner_at_depth(
    wrap_middle_in_memo: bool,
    intermediates: usize,
) -> AppRunner<DirtyScopeProbe> {
    let views = Rc::default();
    let mut root = DirtyScopeProbe::new("root", &views);
    let mut ancestor = DirtyScopeProbe::new("ancestor", &views);
    ancestor.wrap_middle_in_memo = wrap_middle_in_memo;
    let mut descendant = DirtyScopeProbe::new("leaf", &views);
    for _ in 0..intermediates {
        let mut middle = DirtyScopeProbe::new("middle", &views);
        middle.children.push(descendant);
        descendant = middle;
    }
    ancestor.children.push(descendant);
    root.children = vec![ancestor, DirtyScopeProbe::new("sibling", &views)];

    let mut runner = AppRunner::new(App::new().mouse(false), root.clone(), ());
    init_runner(&mut runner, root, DIRTY_SCOPE_VIEWPORT);
    views.borrow_mut().clear();
    runner
}

fn probe_scope(runner: &AppRunner<DirtyScopeProbe>, key: &str) -> ScopeId {
    let tree = &runner.core.tree;
    let id = node_id_by_key(tree, key);
    let NodeKind::Group(group) = &tree.node(id).kind else {
        panic!("{key} should be a component group");
    };
    group.scope
}

fn assert_dirty_scope_frame(runner: &mut AppRunner<DirtyScopeProbe>) {
    render_layout_only_frame(runner, DIRTY_SCOPE_VIEWPORT);
    let views = runner.core.component.views.borrow();
    assert_eq!(
        views.as_slice(),
        [("ancestor", 1), ("leaf", 1), ("sibling", 1)]
    );
    assert_eq!(text_under_key(runner, "leaf"), "1");
    assert_eq!(text_under_key(runner, "sibling"), "1");
}

#[test]
fn bubbling_key_updates_refresh_their_scopes_independently_of_consumption() {
    let mut runner = dirty_scope_runner(false);
    for (ch, consumed, scope) in [
        ('l', true, "leaf"),
        ('u', false, "leaf"),
        ('a', true, "ancestor"),
    ] {
        let mut dirty = DirtyTracker::default();
        assert_eq!(
            runner.press_key(key(KeyCode::Char(ch)), &mut dirty).handled,
            consumed
        );
        assert_eq!(dirty.level(), DirtyLevel::LayoutOnly);
        let expected = probe_scope(&runner, scope);
        assert_eq!(
            render_layout_only_frame(&mut runner, DIRTY_SCOPE_VIEWPORT),
            [expected]
        );
    }
    assert_eq!(text_under_key(&runner, "leaf"), "3");
    let views = runner.core.component.views.borrow();
    assert!(views.contains(&("ancestor", 1)));
    assert!(
        !views
            .iter()
            .any(|(name, _)| matches!(*name, "root" | "sibling"))
    );
}

#[test]
fn test_backend_keys_refresh_only_the_changed_component() {
    let views = Rc::default();
    let mut root = DirtyScopeProbe::new("root", &views);
    root.children.push(DirtyScopeProbe::new("leaf", &views));
    let mut backend = crate::TestBackend::new(root);
    views.borrow_mut().clear();
    assert!(backend.send_key(key(KeyCode::Char('n'))).unwrap());
    assert!(views.borrow().is_empty());
    assert!(!backend.send_key(key(KeyCode::Char('u'))).unwrap());
    assert_eq!(views.borrow().as_slice(), [("leaf", 1)]);
    assert_eq!(text_under_key(&backend.runner, "leaf"), "1");

    // A component can change overlays independently of its own view.
    assert!(backend.send_key(key(KeyCode::Char('t'))).unwrap());
    assert!(!backend.runner.core.tree.overlay_roots().is_empty());
}

#[test]
fn replaying_a_consumed_prefix_keeps_its_update_but_does_not_consume_the_next_key() {
    let views = Rc::default();
    let mut root = DirtyScopeProbe::new("root", &views);
    root.children.push(DirtyScopeProbe::new("leaf", &views));
    let app = App::new()
        .key_dispatch_policy(crate::KeyDispatchPolicy::AppCommandsFirst)
        .chord_mismatch_policy(crate::ChordMismatchPolicy::ForwardPrefixAndCurrent);
    let mut backend = crate::TestBackend::new_with_app(app, root, ());
    backend.runner.core.ctx.command_registry().register(
        crate::CommandEntry::builder("example")
            .shortcut(crate::KeyBinding::from_str("ctrl-l d").unwrap())
            .handler(Callback::new(|_| {}))
            .build(),
    );
    assert!(backend.send_key(ctrl_char('l')).unwrap());
    assert_eq!(text_under_key(&backend.runner, "leaf"), "0");
    assert!(!backend.send_key(key(KeyCode::Char('u'))).unwrap());
    assert_eq!(text_under_key(&backend.runner, "leaf"), "2");
    assert!(!backend.runner.core.ctx.command_chord_pending());
}

#[test]
fn dirty_scope_coalescing_refreshes_each_view_once_after_a_hook_broadcast() {
    let mut runner = dirty_scope_runner(false);
    let mut dirty = DirtyTracker::default();
    assert!(runner.set_window_focused(false, &mut dirty));
    assert_eq!(dirty.level(), DirtyLevel::LayoutOnly);
    assert_dirty_scope_frame(&mut runner);
}

#[test]
fn dirty_scope_coalescing_replaces_a_recorded_descendant_with_its_ancestor() {
    let mut runner = dirty_scope_runner(false);
    for key in ["leaf", "ancestor", "sibling"] {
        let scope = probe_scope(&runner, key);
        runner
            .core
            .queue
            .borrow_mut()
            .push_back((scope, Box::new(())));
    }
    let mut dirty = DirtyTracker::default();
    runner.process_pending_messages(&mut dirty).unwrap();
    assert_eq!(dirty.level(), DirtyLevel::LayoutOnly);
    assert_dirty_scope_frame(&mut runner);
}

#[test]
fn dirty_scope_coalescing_refreshes_a_leaf_inside_a_retained_memo_subtree_once() {
    let mut runner = dirty_scope_runner(true);
    let mut dirty = DirtyTracker::default();
    assert!(runner.set_window_focused(false, &mut dirty));
    assert_eq!(dirty.level(), DirtyLevel::LayoutOnly);
    assert_dirty_scope_frame(&mut runner);
}

#[cfg(feature = "devtools")]
#[test]
fn dirty_scope_coalescing_subsumes_the_extra_root_only_for_the_application_root() {
    let mut runner = dirty_scope_runner(false);
    let views = &runner.core.component.views;
    let extra = DirtyScopeProbe::new("extra", views).element();
    runner.core.set_extra_root_element(Some(extra));
    runner
        .core
        .render_element(DIRTY_SCOPE_VIEWPORT, None, None, None);
    let extra = runner.core.extra_root_scope().expect("mounted extra root");
    let leaf = probe_scope(&runner, "leaf");

    runner.mark_dirty_scope(leaf);
    runner.mark_dirty_scope(extra);
    assert_eq!(runner.take_dirty_scopes(), [leaf, extra]);

    runner.mark_dirty_scope(leaf);
    runner.mark_dirty_scope(extra);
    let root = ScopeId(1);
    runner.mark_dirty_scope(root);
    runner.mark_dirty_scope(extra);
    runner.mark_dirty_scope(leaf);

    for scope in [extra, leaf] {
        runner.core.update_from_boxed(scope, Box::new(())).unwrap();
    }
    assert_eq!(
        render_layout_only_frame(&mut runner, DIRTY_SCOPE_VIEWPORT),
        [root]
    );
    assert_eq!(text_under_key(&runner, "leaf"), "1");
    assert_eq!(text_under_key(&runner, "extra"), "1");
}

fn sibling_scope_runner(count: usize) -> (AppRunner<DirtyScopeProbe>, Vec<ScopeId>) {
    const KEYS: [&str; 32] = [
        "01", "02", "03", "04", "05", "06", "07", "08", "09", "10", "11", "12", "13", "14", "15",
        "16", "17", "18", "19", "20", "21", "22", "23", "24", "25", "26", "27", "28", "29", "30",
        "31", "32",
    ];
    let keys = &KEYS[..count];
    let views = Rc::default();
    let mut root = DirtyScopeProbe::new("root", &views);
    root.children = keys
        .iter()
        .map(|key| DirtyScopeProbe::new(key, &views))
        .collect();

    let mut runner = AppRunner::new(App::new().mouse(false), root.clone(), ());
    init_runner(&mut runner, root, DIRTY_SCOPE_VIEWPORT);
    let scopes = keys.iter().map(|key| probe_scope(&runner, key)).collect();
    (runner, scopes)
}

#[test]
fn dirty_scope_preparation_uses_linear_parent_lookups_for_siblings() {
    fn lookups(count: usize) -> usize {
        let (mut runner, scopes) = sibling_scope_runner(count);
        runner.core.components.parent_scope_lookups.set(0);
        for &scope in &scopes {
            runner.mark_dirty_scope(scope);
        }
        assert_eq!(runner.take_dirty_scopes(), scopes);
        runner.core.components.parent_scope_lookups.get()
    }

    let small = lookups(16);
    let large = lookups(32);
    println!("parent lookups for 16 and 32 siblings: {small}, {large}");
    assert!(
        large <= small * 2,
        "doubling siblings should at most double parent lookups: {small} to {large}"
    );
}

#[test]
fn dirty_scope_preparation_coalesces_a_deep_chain_in_either_order() {
    let mut runner = dirty_scope_runner_at_depth(false, 8);
    let ancestor = probe_scope(&runner, "ancestor");
    let leaf = probe_scope(&runner, "leaf");
    let sibling = probe_scope(&runner, "sibling");

    for (queued, expected) in [
        ([leaf, sibling, ancestor], [sibling, ancestor]),
        ([ancestor, sibling, leaf], [ancestor, sibling]),
    ] {
        for scope in queued {
            runner.mark_dirty_scope(scope);
        }
        assert_eq!(runner.take_dirty_scopes(), expected);
        assert!(runner.take_dirty_scopes().is_empty());
    }
}

#[test]
fn dirty_scope_preparation_keeps_an_unmounted_scope_for_the_render_fallback() {
    let mut runner = dirty_scope_runner(false);
    let leaf = probe_scope(&runner, "leaf");
    runner.mark_dirty_scope(leaf);
    runner.core.component.children.clear();
    runner
        .core
        .render_element(DIRTY_SCOPE_VIEWPORT, None, None, None);

    let scopes = runner.take_dirty_scopes();
    assert_eq!(scopes, [leaf]);
    assert!(
        !runner
            .core
            .refresh_cached_scopes(&scopes, DIRTY_SCOPE_VIEWPORT, None)
    );
}

/// The layout pass a crossing asks for has to actually land, twice over: the view it re-runs must
/// see the hover position that made it dirty, and the questions asked during that partial pass must
/// outlive the frame so the *next* crossing is priced as a view pass too.
///
/// Losing either half leaves the tree describing where the pointer used to be — in a multiplexer,
/// a sidebar row whose hover styling drops the moment the pointer reaches the close button nested
/// inside it, and never comes back until something else forces a full render.
#[test]
fn a_hover_layout_frame_sees_the_new_hover_and_keeps_its_questions() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 1,
    };
    let mut runner = AppRunner::new(App::new().mouse(false), KeyedHoverDependencySmoke, ());
    init_runner(&mut runner, KeyedHoverDependencySmoke, viewport);

    let row = node_id_by_key(&runner.core.tree, "row");
    let row_x = runner.core.tree.node(row).rect.x as u16;
    assert_eq!(text_under_key(&runner, "row"), "row  ", "resting");

    assert!(runner.update_hover(row_x, 0), "entering the keyed region");
    assert_eq!(runner.motion_hover_dirty_level(), DirtyLevel::LayoutOnly);
    render_layout_only_frame(&mut runner, viewport);
    assert_eq!(
        text_under_key(&runner, "row"),
        "row x",
        "the refreshed view builds against the hover that dirtied it"
    );

    assert!(runner.update_hover(1, 0), "leaving for the tab strip");
    assert_eq!(
        runner.motion_hover_dirty_level(),
        DirtyLevel::LayoutOnly,
        "the question asked during the partial pass still prices the next crossing"
    );
    render_layout_only_frame(&mut runner, viewport);
    assert_eq!(
        text_under_key(&runner, "row"),
        "row  ",
        "and leaving takes the affordance back off"
    );
}

struct TabStripHoverSmoke;

impl Component for TabStripHoverSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        // " one " | " two " | " three ": 5, 5 and 7 columns with single-column dividers between.
        crate::widgets::Tabs::new()
            .tabs(["one", "two", "three"].map(crate::widgets::Tab::new))
            .tab_hover_style(Style::new().bg(Color::Blue))
            .into()
    }
}

/// A tab strip must report hover dirt when the pointer moves to a *different* tab, not on every
/// motion event that happens to be over it. A strip spanning the top of a window otherwise makes
/// every pointer movement anywhere along it repaint the whole tree.
#[test]
fn tab_hover_repaints_across_dividers_in_both_directions() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 1,
    };
    let mut runner = AppRunner::new(App::new().mouse(false), TabStripHoverSmoke, ());
    init_runner(&mut runner, TabStripHoverSmoke, viewport);

    assert!(runner.update_hover(1, 0), "entering the first tab");
    assert_eq!(runner.mouse.hovered_item_index, Some(0));
    assert!(
        !runner.update_hover(2, 0),
        "sliding within the first tab paints nothing new"
    );
    assert!(
        !runner.update_hover(3, 0),
        "still within the first tab: no repaint"
    );

    assert!(runner.update_hover(5, 0), "crossing onto the first divider");
    assert_eq!(runner.mouse.hovered_item_index, None);
    assert!(
        runner.update_hover(6, 0),
        "crossing from the first divider onto the second tab"
    );
    assert_eq!(runner.mouse.hovered_item_index, Some(1));
    assert!(!runner.update_hover(8, 0), "sliding within the second tab");

    assert!(
        runner.update_hover(11, 0),
        "crossing onto the second divider"
    );
    assert_eq!(runner.mouse.hovered_item_index, None);
    assert!(
        runner.update_hover(12, 0),
        "crossing from the second divider onto the third tab"
    );
    assert_eq!(runner.mouse.hovered_item_index, Some(2));
    assert!(
        !runner.update_hover(17, 0),
        "sliding across the whole third tab paints nothing new"
    );

    assert!(
        runner.update_hover(11, 0),
        "crossing back onto the second divider"
    );
    assert_eq!(runner.mouse.hovered_item_index, None);
    assert!(
        runner.update_hover(10, 0),
        "crossing back from the second divider onto the second tab"
    );
    assert_eq!(runner.mouse.hovered_item_index, Some(1));
    assert!(
        runner.update_hover(5, 0),
        "crossing back onto the first divider"
    );
    assert_eq!(runner.mouse.hovered_item_index, None);
    assert!(
        runner.update_hover(4, 0),
        "crossing back from the first divider onto the first tab"
    );
    assert_eq!(runner.mouse.hovered_item_index, Some(0));
}

struct DraggableTabStripHoverSmoke;

impl Component for DraggableTabStripHoverSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        crate::widgets::DraggableTabBar::new()
            .tabs([
                crate::widgets::DraggableTab::new("one").closeable(true),
                crate::widgets::DraggableTab::new("two").closeable(true),
                crate::widgets::DraggableTab::new("three").closeable(true),
            ])
            .show_close_buttons(true)
            .tab_hover_style(Style::new().bg(Color::Blue))
            .close_hover_style(Style::new().fg(Color::Red))
            .into()
    }
}

#[test]
fn draggable_tab_motion_is_dirty_only_when_the_painted_target_changes() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 1,
    };
    let mut runner = AppRunner::new(App::new().mouse(false), DraggableTabStripHoverSmoke, ());
    init_runner(&mut runner, DraggableTabStripHoverSmoke, viewport);

    let bar_id = runner
        .core
        .tree
        .iter()
        .find(|node| matches!(node.kind, NodeKind::DraggableTabBar(_)))
        .map(|node| node.id)
        .expect("draggable tab bar node");
    let node = runner.core.tree.node(bar_id);
    let NodeKind::DraggableTabBar(bar) = &node.kind else {
        unreachable!();
    };
    let inner = node.rect.inner(bar.border, bar.padding);
    let layout = crate::widgets::DraggableTabBar::viewport_layout(
        &bar.tabs,
        &bar.display_options(),
        &bar.viewport_options(inner.w as usize),
    );
    let first = &layout.visible_tabs[0];
    let second = &layout.visible_tabs[1];
    let first_close_local = first.metrics.close_start.expect("first close slot");
    let first_body_x = inner.x as u16 + first.start as u16;
    let first_close_x = inner.x as u16
        + first.start as u16
        + first_close_local.saturating_sub(first.clip_left) as u16;
    let second_body_x = inner.x as u16 + second.start as u16;

    assert!(runner.update_hover(first_body_x, inner.y as u16));
    assert_eq!(
        runner.mouse.hover_paint_target,
        Some(
            crate::app::interaction_state::HoverPaintTarget::DraggableTabBar(
                crate::widgets::draggable_tab_bar::DraggableTabHitTarget::Tab(
                    crate::widgets::draggable_tab_bar::DraggableTabHit {
                        index: 0,
                        part: crate::widgets::DraggableTabHitPart::Body,
                    },
                ),
            ),
        )
    );
    assert!(
        !runner.update_hover(first_body_x + 1, inner.y as u16),
        "motion within the first tab body changes no painted state"
    );

    assert!(
        runner.update_hover(first_close_x, inner.y as u16),
        "the close affordance has its own hover style"
    );
    assert_eq!(
        runner.mouse.hover_paint_target,
        Some(
            crate::app::interaction_state::HoverPaintTarget::DraggableTabBar(
                crate::widgets::draggable_tab_bar::DraggableTabHitTarget::Tab(
                    crate::widgets::draggable_tab_bar::DraggableTabHit {
                        index: 0,
                        part: crate::widgets::DraggableTabHitPart::Close,
                    },
                ),
            ),
        )
    );

    assert!(runner.update_hover(second_body_x, inner.y as u16));
    assert_eq!(
        runner.mouse.hover_paint_target,
        Some(
            crate::app::interaction_state::HoverPaintTarget::DraggableTabBar(
                crate::widgets::draggable_tab_bar::DraggableTabHitTarget::Tab(
                    crate::widgets::draggable_tab_bar::DraggableTabHit {
                        index: 1,
                        part: crate::widgets::DraggableTabHitPart::Body,
                    },
                ),
            ),
        )
    );
}

#[test]
fn draggable_tab_width_lock_clears_when_pointer_leaves_bar() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 2,
    };
    let mut runner = AppRunner::new(App::new().mouse(false), DraggableTabStripHoverSmoke, ());
    init_runner(&mut runner, DraggableTabStripHoverSmoke, viewport);

    let bar_id = runner
        .core
        .tree
        .iter()
        .find(|node| matches!(node.kind, NodeKind::DraggableTabBar(_)))
        .map(|node| node.id)
        .expect("draggable tab bar node");
    assert!(runner.update_hover(1, 0));
    let NodeKind::DraggableTabBar(bar) = &mut runner.core.tree.node_mut(bar_id).kind else {
        unreachable!();
    };
    bar.width_lock = Some(crate::widgets::draggable_tab_bar::TabWidthLock {
        index: 0,
        width: 12,
    });

    assert!(runner.update_hover(1, 1));
    let NodeKind::DraggableTabBar(bar) = &runner.core.tree.node(bar_id).kind else {
        unreachable!();
    };
    assert_eq!(bar.width_lock, None);
}

#[test]
fn host_focus_loss_clears_draggable_tab_width_lock() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 2,
    };
    let mut runner = AppRunner::new(App::new().mouse(false), DraggableTabStripHoverSmoke, ());
    init_runner(&mut runner, DraggableTabStripHoverSmoke, viewport);

    let bar_id = runner
        .core
        .tree
        .iter()
        .find(|node| matches!(node.kind, NodeKind::DraggableTabBar(_)))
        .map(|node| node.id)
        .expect("draggable tab bar node");
    assert!(runner.update_hover(1, 0));
    let NodeKind::DraggableTabBar(bar) = &mut runner.core.tree.node_mut(bar_id).kind else {
        unreachable!();
    };
    bar.width_lock = Some(crate::widgets::draggable_tab_bar::TabWidthLock {
        index: 0,
        width: 12,
    });

    let mut dirty = DirtyTracker::default();
    assert!(runner.set_window_focused(false, &mut dirty));
    assert!(runner.mouse.hovered.is_none());
    let NodeKind::DraggableTabBar(bar) = &runner.core.tree.node(bar_id).kind else {
        unreachable!();
    };
    assert_eq!(bar.width_lock, None);
    assert!(!matches!(dirty.level(), DirtyLevel::None));
}

struct TextAreaSentinelHoverSmoke;

impl Component for TextAreaSentinelHoverSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        let mut sentinels = Vec::new();
        let (value, cursor) = crate::widgets::insert_sentinel(
            "",
            0,
            &mut sentinels,
            crate::widgets::TextAreaSentinel::new("FIRST")
                .hover_style(Style::new().bg(Color::Blue)),
        );
        let (value, _) = crate::widgets::insert_sentinel(
            &value,
            cursor,
            &mut sentinels,
            crate::widgets::TextAreaSentinel::new("SECOND")
                .hover_style(Style::new().bg(Color::Red)),
        );
        TextArea::new(value)
            .sentinels(sentinels)
            .read_only(true)
            .into()
    }
}

#[test]
fn text_area_sentinel_motion_is_dirty_only_between_placeholders() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 30,
        h: 1,
    };
    let mut runner = AppRunner::new(App::new().mouse(false), TextAreaSentinelHoverSmoke, ());
    init_runner(&mut runner, TextAreaSentinelHoverSmoke, viewport);

    let text_area_id = runner
        .core
        .tree
        .iter()
        .find(|node| matches!(node.kind, NodeKind::TextArea(_)))
        .map(|node| node.id)
        .expect("text area node");
    let node = runner.core.tree.node(text_area_id);
    let NodeKind::TextArea(text_area) = &node.kind else {
        unreachable!();
    };
    let content = text_area.metrics(node.rect).content_rect;
    let second_byte = text_area
        .value
        .char_indices()
        .nth(1)
        .map(|(byte, _)| byte)
        .expect("second sentinel byte");

    assert!(runner.update_hover(content.x as u16, content.y as u16));
    assert_eq!(
        runner.mouse.hover_paint_target,
        Some(crate::app::interaction_state::HoverPaintTarget::TextArea {
            sentinel_byte: Some(0),
            diff_separator_source_line: None,
        },)
    );
    assert!(
        !runner.update_hover(content.x as u16 + 3, content.y as u16),
        "motion within the wide FIRST placeholder changes nothing"
    );

    assert!(
        runner.update_hover(content.x as u16 + 5, content.y as u16),
        "crossing to SECOND changes the painted placeholder"
    );
    assert_eq!(
        runner.mouse.hover_paint_target,
        Some(crate::app::interaction_state::HoverPaintTarget::TextArea {
            sentinel_byte: Some(second_byte),
            diff_separator_source_line: None,
        },)
    );
    assert!(
        !runner.update_hover(content.x as u16 + 8, content.y as u16),
        "motion within SECOND is quiet"
    );
}

#[cfg(feature = "diff-view")]
struct DocumentDiffSeparatorHoverSmoke;

#[cfg(feature = "diff-view")]
impl Component for DocumentDiffSeparatorHoverSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        let before: String = (1..=30).map(|line| format!("line {line}\n")).collect();
        let mut after_lines: Vec<String> = (1..=30).map(|line| format!("line {line}\n")).collect();
        after_lines[14] = "changed\n".to_owned();
        crate::widgets::DiffView::with_content(before, after_lines.concat())
            .mode(crate::widgets::DiffViewMode::Unified)
            .backend(crate::widgets::DiffViewBackend::DocumentView)
            .context_lines(1)
            .context_separator_hover_style(Style::new().bg(Color::Blue))
            .into()
    }
}

#[cfg(feature = "diff-view")]
#[test]
fn document_diff_separator_motion_is_dirty_only_between_separator_rows() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 80,
        h: 30,
    };
    let mut runner = AppRunner::new(App::new().mouse(false), DocumentDiffSeparatorHoverSmoke, ());
    init_runner(&mut runner, DocumentDiffSeparatorHoverSmoke, viewport);

    let document_id = runner
        .core
        .tree
        .iter()
        .find(|node| matches!(node.kind, NodeKind::DocumentView(_)))
        .map(|node| node.id)
        .expect("document view node");
    let node = runner.core.tree.node(document_id);
    let NodeKind::DocumentView(document) = &node.kind else {
        unreachable!();
    };
    let config = document
        .diff_context_separator_click
        .as_ref()
        .expect("separator hover config");
    let separator_rows: Vec<_> = document
        .visual_cache
        .source_line_map
        .iter()
        .enumerate()
        .filter(|(_, source_line)| {
            config
                .events_by_source_line
                .get(**source_line)
                .is_some_and(Option::is_some)
        })
        .map(|(visual_row, source_line)| (visual_row, *source_line))
        .collect();
    assert!(separator_rows.len() >= 2, "expected two context separators");
    let inner = node.rect.inner(document.border, document.padding);
    let content = document.content_layout(inner);
    let first = separator_rows[0];
    let second = separator_rows[1];
    let first_y = inner.y as u16 + first.0 as u16;
    let second_y = inner.y as u16 + second.0 as u16;
    let x = content.content_x as u16;

    assert!(runner.update_hover(x, first_y));
    assert_eq!(
        runner.mouse.hover_paint_target,
        Some(
            crate::app::interaction_state::HoverPaintTarget::DocumentViewDiffSeparator {
                source_line: first.1,
            },
        )
    );
    assert!(
        !runner.update_hover(x + 5, first_y),
        "motion within one separator row is quiet"
    );

    assert!(runner.update_hover(x, second_y));
    assert_eq!(
        runner.mouse.hover_paint_target,
        Some(
            crate::app::interaction_state::HoverPaintTarget::DocumentViewDiffSeparator {
                source_line: second.1,
            },
        )
    );
}

#[test]
fn refresh_hover_tracks_item_hover_during_scroll() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 1,
    };
    let mut runner = AppRunner::new(App::new().mouse(false), ScrollHoverSmoke, ());
    init_runner(&mut runner, ScrollHoverSmoke, viewport);

    assert!(runner.update_hover(1, 0));
    assert!(runner.refresh_hover_from_last_mouse());
    assert_eq!(runner.mouse.hovered_item_index, Some(0));

    assert!(runner.dispatch_mouse_scroll(
        MouseEvent {
            x: 1,
            y: 0,
            kind: MouseKind::ScrollDown,
            mods: KeyMods::default(),
        },
        1,
    ));

    assert_eq!(runner.mouse.hovered_item_index, Some(1));
}

#[test]
fn dispatch_mouse_scroll_applies_configured_multiplier() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 1,
    };
    let mut runner = AppRunner::new(
        App::new().mouse(false).scroll_wheel_multiplier(3),
        ScrollMultiplierSmoke,
        (),
    );
    init_runner(&mut runner, ScrollMultiplierSmoke, viewport);

    assert!(runner.dispatch_mouse_scroll(
        MouseEvent {
            x: 1,
            y: 0,
            kind: MouseKind::ScrollDown,
            mods: KeyMods::default(),
        },
        1,
    ));

    let offset = runner
        .core
        .tree
        .iter()
        .find_map(|node| match &node.kind {
            NodeKind::List(list) => Some(list.offset),
            _ => None,
        })
        .expect("list exists");
    assert_eq!(
        offset, 3,
        "single wheel tick should apply the configured multiplier"
    );
}

#[test]
fn dispatch_mouse_scroll_uses_scroll_view_multiplier_override() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 1,
    };
    let mut runner = AppRunner::new(
        App::new().mouse(false).scroll_wheel_multiplier(5),
        ScrollViewMultiplierSmoke,
        (),
    );
    init_runner(&mut runner, ScrollViewMultiplierSmoke, viewport);

    assert!(runner.dispatch_mouse_scroll(
        MouseEvent {
            x: 1,
            y: 0,
            kind: MouseKind::ScrollDown,
            mods: KeyMods::default(),
        },
        1,
    ));

    let offset = runner
        .core
        .tree
        .iter()
        .find_map(|node| match &node.kind {
            NodeKind::ScrollView(scroll) => Some(scroll.offset),
            _ => None,
        })
        .expect("scroll view exists");
    assert_eq!(offset, 2);
}

#[test]
fn dispatch_mouse_scroll_uses_text_area_multiplier_override() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 1,
    };
    let mut runner = AppRunner::new(
        App::new().mouse(false).scroll_wheel_multiplier(5),
        TextAreaMultiplierSmoke,
        (),
    );
    init_runner(&mut runner, TextAreaMultiplierSmoke, viewport);

    assert!(runner.dispatch_mouse_scroll(
        MouseEvent {
            x: 1,
            y: 0,
            kind: MouseKind::ScrollDown,
            mods: KeyMods::default(),
        },
        1,
    ));

    let offset = runner
        .core
        .tree
        .iter()
        .find_map(|node| match &node.kind {
            NodeKind::TextArea(text_area) => Some(text_area.scroll_offset),
            _ => None,
        })
        .expect("text area exists");
    assert_eq!(offset, 2);
}

#[test]
fn dispatch_mouse_scroll_uses_document_view_multiplier_override() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 1,
    };
    let mut runner = AppRunner::new(
        App::new().mouse(false).scroll_wheel_multiplier(5),
        DocumentViewMultiplierSmoke,
        (),
    );
    init_runner(&mut runner, DocumentViewMultiplierSmoke, viewport);

    assert!(runner.dispatch_mouse_scroll(
        MouseEvent {
            x: 1,
            y: 0,
            kind: MouseKind::ScrollDown,
            mods: KeyMods::default(),
        },
        1,
    ));

    let offsets = |runner: &AppRunner<DocumentViewMultiplierSmoke>| {
        runner
            .core
            .tree
            .iter()
            .find_map(|node| match &node.kind {
                NodeKind::DocumentView(dv) => Some((dv.scroll_offset, dv.h_scroll_offset)),
                _ => None,
            })
            .expect("document view exists")
    };
    assert_eq!(offsets(&runner), (2, 0));
    assert!(runner.dispatch_mouse_scroll(
        MouseEvent {
            x: 1,
            y: 0,
            kind: MouseKind::ScrollDown,
            mods: KeyMods::SHIFT,
        },
        1,
    ));
    // A hidden horizontal track must not reset wheel panning on the next layout.
    runner.core.render_element(viewport, None, None, None);
    assert_eq!(offsets(&runner), (2, 2));
    runner
        .core
        .render_element(Rect { w: 60, ..viewport }, None, None, None);
    assert_eq!(offsets(&runner), (2, 0));
}

#[test]
fn scroll_wheel_refreshes_textarea_drag_selection_without_mouse_motion() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 1,
    };
    let mut runner = AppRunner::new(App::new().mouse(false), ScrollSelectionTextAreaSmoke, ());
    init_runner(&mut runner, ScrollSelectionTextAreaSmoke, viewport);

    let text_area_id = runner
        .core
        .tree
        .iter()
        .find(|node| matches!(node.kind, NodeKind::TextArea(_)))
        .map(|node| node.id)
        .expect("text area exists");

    runner.drag.active =
        crate::app::runner::ActiveDrag::TextArea(crate::app::input::drag::TextAreaDrag {
            id: text_area_id,
            anchor: 0,
        });

    if let NodeKind::TextArea(node) = &mut runner.core.tree.node_mut(text_area_id).kind {
        node.cursor = 0;
        node.anchor = Some(0);
    }

    assert!(runner.dispatch_mouse_scroll(
        MouseEvent {
            x: 0,
            y: 0,
            kind: MouseKind::ScrollDown,
            mods: KeyMods::default(),
        },
        1,
    ));

    let (scroll_offset, cursor, anchor) = match &runner.core.tree.node(text_area_id).kind {
        NodeKind::TextArea(node) => (node.scroll_offset, node.cursor, node.anchor),
        _ => unreachable!(),
    };

    assert_eq!(scroll_offset, 1);
    assert_eq!(cursor, 5);
    assert_eq!(anchor, Some(0));
}

#[test]
fn dispatch_mouse_scroll_without_active_drag_does_not_seed_textarea_drag_pointer() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 1,
    };
    let mut runner = AppRunner::new(App::new().mouse(false), ScrollSelectionTextAreaSmoke, ());
    init_runner(&mut runner, ScrollSelectionTextAreaSmoke, viewport);

    let text_area_id = runner
        .core
        .tree
        .iter()
        .find(|node| matches!(node.kind, NodeKind::TextArea(_)))
        .map(|node| node.id)
        .expect("text area exists");

    assert!(runner.dispatch_mouse_scroll(
        MouseEvent {
            x: 0,
            y: 0,
            kind: MouseKind::ScrollDown,
            mods: KeyMods::default(),
        },
        1,
    ));

    let scroll_offset = match &runner.core.tree.node(text_area_id).kind {
        NodeKind::TextArea(node) => node.scroll_offset,
        _ => unreachable!(),
    };

    assert_eq!(scroll_offset, 1);
    assert_eq!(runner.drag.last_pointer_pos, None);
}

#[test]
fn scroll_wheel_refreshes_document_view_drag_selection_without_mouse_motion() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 1,
    };
    let mut runner = AppRunner::new(
        App::new().mouse(false),
        ScrollSelectionDocumentViewSmoke,
        (),
    );
    init_runner(&mut runner, ScrollSelectionDocumentViewSmoke, viewport);

    let document_view_id = runner
        .core
        .tree
        .iter()
        .find(|node| matches!(node.kind, NodeKind::DocumentView(_)))
        .map(|node| node.id)
        .expect("document view exists");

    runner.drag.active =
        crate::app::runner::ActiveDrag::DocumentView(crate::app::input::drag::DocumentViewDrag {
            id: document_view_id,
            anchor: crate::app::input::drag::DocumentViewDragAnchor::Linear(0),
            shared_selection_id: None,
            scroll_view_id: None,
            shared_drag_anchor: None,
        });

    if let NodeKind::DocumentView(node) = &mut runner.core.tree.node_mut(document_view_id).kind {
        node.selection_cursor = 0;
        node.selection_anchor = Some(0);
    }

    assert!(runner.dispatch_mouse_scroll(
        MouseEvent {
            x: 0,
            y: 0,
            kind: MouseKind::ScrollDown,
            mods: KeyMods::default(),
        },
        1,
    ));

    let (scroll_offset, cursor, anchor) = match &runner.core.tree.node(document_view_id).kind {
        NodeKind::DocumentView(node) => (
            node.scroll_offset,
            node.selection_cursor,
            node.selection_anchor,
        ),
        _ => unreachable!(),
    };

    assert_eq!(scroll_offset, 1);
    assert_eq!(cursor, 5);
    assert_eq!(anchor, Some(0));
}

#[test]
fn nested_scroll_view_refreshes_textarea_drag_selection_without_mouse_motion() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 1,
    };
    let mut runner = AppRunner::new(
        App::new().mouse(false),
        NestedScrollSelectionTextAreaSmoke,
        (),
    );
    init_runner(&mut runner, NestedScrollSelectionTextAreaSmoke, viewport);

    let text_area_id = runner
        .core
        .tree
        .iter()
        .find(|node| matches!(node.kind, NodeKind::TextArea(_)))
        .map(|node| node.id)
        .expect("text area exists");

    runner.drag.active =
        crate::app::runner::ActiveDrag::TextArea(crate::app::input::drag::TextAreaDrag {
            id: text_area_id,
            anchor: 0,
        });
    runner.drag.last_pointer_pos = Some((0, 0));

    if let NodeKind::TextArea(node) = &mut runner.core.tree.node_mut(text_area_id).kind {
        node.cursor = 0;
        node.anchor = Some(0);
    }

    assert!(runner.dispatch_mouse_scroll(
        MouseEvent {
            x: 0,
            y: 0,
            kind: MouseKind::ScrollDown,
            mods: KeyMods::default(),
        },
        1,
    ));

    runner.core.render_element(viewport, None, None, None);
    assert!(runner.refresh_active_selection_drag_from_last_pointer());

    let cursor = match &runner.core.tree.node(text_area_id).kind {
        NodeKind::TextArea(node) => node.cursor,
        _ => unreachable!(),
    };

    assert_eq!(cursor, 5);
}

#[test]
fn nested_scroll_view_refreshes_document_view_drag_selection_without_mouse_motion() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 1,
    };
    let mut runner = AppRunner::new(
        App::new().mouse(false),
        NestedScrollSelectionDocumentViewSmoke,
        (),
    );
    init_runner(
        &mut runner,
        NestedScrollSelectionDocumentViewSmoke,
        viewport,
    );

    let document_view_id = runner
        .core
        .tree
        .iter()
        .find(|node| matches!(node.kind, NodeKind::DocumentView(_)))
        .map(|node| node.id)
        .expect("document view exists");

    runner.drag.active =
        crate::app::runner::ActiveDrag::DocumentView(crate::app::input::drag::DocumentViewDrag {
            id: document_view_id,
            anchor: crate::app::input::drag::DocumentViewDragAnchor::Linear(0),
            shared_selection_id: None,
            scroll_view_id: None,
            shared_drag_anchor: None,
        });
    runner.drag.last_pointer_pos = Some((0, 0));

    if let NodeKind::DocumentView(node) = &mut runner.core.tree.node_mut(document_view_id).kind {
        node.selection_cursor = 0;
        node.selection_anchor = Some(0);
    }

    assert!(runner.dispatch_mouse_scroll(
        MouseEvent {
            x: 0,
            y: 0,
            kind: MouseKind::ScrollDown,
            mods: KeyMods::default(),
        },
        1,
    ));

    runner.core.render_element(viewport, None, None, None);
    assert!(runner.refresh_active_selection_drag_from_last_pointer());

    let cursor = match &runner.core.tree.node(document_view_id).kind {
        NodeKind::DocumentView(node) => node.selection_cursor,
        _ => unreachable!(),
    };

    assert_eq!(cursor, 5);
}

#[test]
fn standalone_text_widget_drag_edges_autoscroll() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 24,
        h: 4,
    };

    {
        let mut runner = AppRunner::new(
            App::new().mouse(false),
            StandaloneAutoscrollTextAreaSmoke,
            (),
        );
        init_runner(&mut runner, StandaloneAutoscrollTextAreaSmoke, viewport);

        let text_area_id = runner
            .core
            .tree
            .iter()
            .find(|node| matches!(node.kind, NodeKind::TextArea(_)))
            .map(|node| node.id)
            .expect("text area exists");
        let rect = runner.core.tree.node(text_area_id).rect;
        let x = rect.x.max(0) as u16;
        let second_from_bottom_y = rect.y.saturating_add(rect.h as i16).saturating_sub(2) as u16;
        let edge_y = rect.y.saturating_add(rect.h as i16).saturating_sub(1) as u16;

        runner.drag.active =
            crate::app::runner::ActiveDrag::TextArea(crate::app::input::drag::TextAreaDrag {
                id: text_area_id,
                anchor: 0,
            });
        if let NodeKind::TextArea(node) = &mut runner.core.tree.node_mut(text_area_id).kind {
            node.cursor = 0;
            node.anchor = Some(0);
        }

        assert_eq!(
            runner.dispatch_active_drag(x, second_from_bottom_y),
            Some(true)
        );

        let NodeKind::TextArea(node) = &runner.core.tree.node(text_area_id).kind else {
            unreachable!()
        };
        assert_eq!(node.scroll_offset, 0);

        assert_eq!(runner.dispatch_active_drag(x, edge_y), Some(true));

        let NodeKind::TextArea(node) = &runner.core.tree.node(text_area_id).kind else {
            unreachable!()
        };
        assert!(node.scroll_offset > 0);
        assert!(node.cursor > 0);
        assert_eq!(node.anchor, Some(0));
    }

    {
        let mut runner = AppRunner::new(
            App::new().mouse(false),
            StandaloneAutoscrollDocumentViewSmoke,
            (),
        );
        init_runner(&mut runner, StandaloneAutoscrollDocumentViewSmoke, viewport);

        let document_view_id = runner
            .core
            .tree
            .iter()
            .find(|node| matches!(node.kind, NodeKind::DocumentView(_)))
            .map(|node| node.id)
            .expect("document view exists");
        let rect = runner.core.tree.node(document_view_id).rect;
        let x = rect.x.max(0) as u16;
        let second_from_bottom_y = rect.y.saturating_add(rect.h as i16).saturating_sub(2) as u16;
        let edge_y = rect.y.saturating_add(rect.h as i16).saturating_sub(1) as u16;

        runner.drag.active = crate::app::runner::ActiveDrag::DocumentView(
            crate::app::input::drag::DocumentViewDrag {
                id: document_view_id,
                anchor: crate::app::input::drag::DocumentViewDragAnchor::Linear(0),
                shared_selection_id: None,
                scroll_view_id: None,
                shared_drag_anchor: None,
            },
        );
        if let NodeKind::DocumentView(node) = &mut runner.core.tree.node_mut(document_view_id).kind
        {
            node.selection_cursor = 0;
            node.selection_anchor = Some(0);
        }

        assert_eq!(
            runner.dispatch_active_drag(x, second_from_bottom_y),
            Some(true)
        );

        let NodeKind::DocumentView(node) = &runner.core.tree.node(document_view_id).kind else {
            unreachable!()
        };
        assert_eq!(node.scroll_offset, 0);

        assert_eq!(runner.dispatch_active_drag(x, edge_y), Some(true));

        let NodeKind::DocumentView(node) = &runner.core.tree.node(document_view_id).kind else {
            unreachable!()
        };
        assert!(node.scroll_offset > 0);
        assert!(node.selection_cursor > 0);
        assert_eq!(node.selection_anchor, Some(0));
    }
}

#[test]
fn standalone_text_widget_stationary_drag_autoscroll_ticks_without_mouse_motion() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 24,
        h: 4,
    };

    {
        let mut runner = AppRunner::new(
            App::new().mouse(false),
            StandaloneAutoscrollTextAreaSmoke,
            (),
        );
        init_runner(&mut runner, StandaloneAutoscrollTextAreaSmoke, viewport);

        let text_area_id = runner
            .core
            .tree
            .iter()
            .find(|node| matches!(node.kind, NodeKind::TextArea(_)))
            .map(|node| node.id)
            .expect("text area exists");
        let rect = runner.core.tree.node(text_area_id).rect;
        let x = rect.x.max(0) as u16;
        let y = rect.y.saturating_add(rect.h as i16).saturating_sub(1) as u16;

        runner.drag.active =
            crate::app::runner::ActiveDrag::TextArea(crate::app::input::drag::TextAreaDrag {
                id: text_area_id,
                anchor: 0,
            });
        runner.drag.last_pointer_pos = Some((x, y));
        runner.drag.last_autoscroll_tick = Some(
            Instant::now()
                - runner.stationary_drag_autoscroll_interval()
                - Duration::from_millis(1),
        );
        if let NodeKind::TextArea(node) = &mut runner.core.tree.node_mut(text_area_id).kind {
            node.cursor = 0;
            node.anchor = Some(0);
        }

        assert!(runner.stationary_drag_autoscroll_pending());
        let mut dirty = DirtyTracker::default();
        runner.advance_timers(&mut dirty);

        let NodeKind::TextArea(node) = &runner.core.tree.node(text_area_id).kind else {
            unreachable!()
        };
        assert!(node.scroll_offset > 0);
        assert!(node.cursor > 0);
        assert_eq!(dirty.level(), DirtyLevel::PaintOnly);
    }

    {
        let mut runner = AppRunner::new(
            App::new().mouse(false),
            StandaloneAutoscrollDocumentViewSmoke,
            (),
        );
        init_runner(&mut runner, StandaloneAutoscrollDocumentViewSmoke, viewport);

        let document_view_id = runner
            .core
            .tree
            .iter()
            .find(|node| matches!(node.kind, NodeKind::DocumentView(_)))
            .map(|node| node.id)
            .expect("document view exists");
        let rect = runner.core.tree.node(document_view_id).rect;
        let x = rect.x.max(0) as u16;
        let y = rect.y.saturating_add(rect.h as i16).saturating_sub(1) as u16;

        runner.drag.active = crate::app::runner::ActiveDrag::DocumentView(
            crate::app::input::drag::DocumentViewDrag {
                id: document_view_id,
                anchor: crate::app::input::drag::DocumentViewDragAnchor::Linear(0),
                shared_selection_id: None,
                scroll_view_id: None,
                shared_drag_anchor: None,
            },
        );
        runner.drag.last_pointer_pos = Some((x, y));
        runner.drag.last_autoscroll_tick = Some(
            Instant::now()
                - runner.stationary_drag_autoscroll_interval()
                - Duration::from_millis(1),
        );
        if let NodeKind::DocumentView(node) = &mut runner.core.tree.node_mut(document_view_id).kind
        {
            node.selection_cursor = 0;
            node.selection_anchor = Some(0);
        }

        assert!(runner.stationary_drag_autoscroll_pending());
        let mut dirty = DirtyTracker::default();
        runner.advance_timers(&mut dirty);

        let NodeKind::DocumentView(node) = &runner.core.tree.node(document_view_id).kind else {
            unreachable!()
        };
        assert!(node.scroll_offset > 0);
        assert!(node.selection_cursor > 0);
        assert_eq!(dirty.level(), DirtyLevel::PaintOnly);
    }
}

#[test]
fn standalone_text_area_stationary_drag_keeps_scrolling_after_anchor_leaves_view() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 24,
        h: 4,
    };
    let mut runner = AppRunner::new(
        App::new().mouse(false),
        StandaloneAutoscrollTextAreaSmoke,
        (),
    );
    init_runner(&mut runner, StandaloneAutoscrollTextAreaSmoke, viewport);

    let text_area_id = runner
        .core
        .tree
        .iter()
        .find(|node| matches!(node.kind, NodeKind::TextArea(_)))
        .map(|node| node.id)
        .expect("text area exists");
    let rect = runner.core.tree.node(text_area_id).rect;
    let x = rect.x.max(0) as u16;
    let y = rect.y.saturating_add(rect.h as i16).saturating_sub(1) as u16;

    runner.drag.active =
        crate::app::runner::ActiveDrag::TextArea(crate::app::input::drag::TextAreaDrag {
            id: text_area_id,
            anchor: 0,
        });
    runner.drag.last_pointer_pos = Some((x, y));
    if let NodeKind::TextArea(node) = &mut runner.core.tree.node_mut(text_area_id).kind {
        node.cursor = 0;
        node.anchor = Some(0);
    }

    for _ in 0..3 {
        runner.drag.last_autoscroll_tick = Some(
            Instant::now()
                - runner.stationary_drag_autoscroll_interval()
                - Duration::from_millis(1),
        );
        let mut dirty = DirtyTracker::default();
        runner.advance_timers(&mut dirty);
        if matches!(dirty.level(), DirtyLevel::LayoutOnly | DirtyLevel::Full) {
            runner.core.render_element(viewport, None, None, None);
        }
    }

    let NodeKind::TextArea(node) = &runner.core.tree.node(text_area_id).kind else {
        unreachable!()
    };
    assert!(
        node.scroll_offset >= 3,
        "scroll should continue after the anchor line leaves the viewport"
    );
    assert!(node.cursor > 0);
    assert_eq!(node.anchor, Some(0));
}

#[test]
fn stationary_document_drag_autoscroll_ticks_without_mouse_motion() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 24,
        h: 4,
    };
    let mut runner = AppRunner::new(App::new().mouse(false), StationaryAutoscrollSmoke, ());
    init_runner(&mut runner, StationaryAutoscrollSmoke, viewport);

    let scroll_view_id = runner
        .core
        .tree
        .iter()
        .find(|node| matches!(node.kind, NodeKind::ScrollView(_)))
        .map(|node| node.id)
        .expect("scroll view exists");
    let document_view_id = runner
        .core
        .tree
        .iter()
        .find(|node| matches!(node.kind, NodeKind::DocumentView(_)))
        .map(|node| node.id)
        .expect("document view exists");

    let scroll_rect = runner.core.tree.node(scroll_view_id).rect;
    let x = scroll_rect.x.saturating_add(1) as u16;
    let y = scroll_rect
        .y
        .saturating_add(scroll_rect.h as i16)
        .saturating_sub(1) as u16;

    runner.drag.active =
        crate::app::runner::ActiveDrag::DocumentView(crate::app::input::drag::DocumentViewDrag {
            id: document_view_id,
            anchor: crate::app::input::drag::DocumentViewDragAnchor::Linear(0),
            shared_selection_id: None,
            scroll_view_id: None,
            shared_drag_anchor: None,
        });
    runner.drag.last_pointer_pos = Some((x, y));
    runner.drag.last_autoscroll_tick = Some(
        Instant::now() - runner.stationary_drag_autoscroll_interval() - Duration::from_millis(1),
    );

    assert!(runner.stationary_drag_autoscroll_pending());

    let start_offset = match &runner.core.tree.node(scroll_view_id).kind {
        NodeKind::ScrollView(node) => node.offset,
        _ => unreachable!(),
    };
    let start_cursor = match &runner.core.tree.node(document_view_id).kind {
        NodeKind::DocumentView(node) => node.selection_cursor,
        _ => unreachable!(),
    };

    let mut dirty = DirtyTracker::default();
    runner.advance_timers(&mut dirty);
    let until_due = until_deadline(&runner);

    let end_offset = match &runner.core.tree.node(scroll_view_id).kind {
        NodeKind::ScrollView(node) => node.offset,
        _ => unreachable!(),
    };
    let end_cursor = match &runner.core.tree.node(document_view_id).kind {
        NodeKind::DocumentView(node) => node.selection_cursor,
        _ => unreachable!(),
    };

    assert!(end_offset > start_offset);
    assert!(end_cursor > start_cursor);
    assert_eq!(dirty.level(), DirtyLevel::LayoutOnly);
    assert!(until_due.is_some());
    assert!(until_due <= Some(runner.stationary_drag_autoscroll_interval()));
}

#[test]
fn bubbling_keys_preserve_paint_levels_and_live_text() {
    let mut runner = AppRunner::new(App::new().mouse(false), PaintOnlyMessageProbe, ());
    init_runner(&mut runner, PaintOnlyMessageProbe, DIRTY_SCOPE_VIEWPORT);
    let mut backend = crate::TestBackend::new(PaintOnlyMessageProbe);
    for (ch, level, title) in [
        ('p', DirtyLevel::PaintOnly, "tick"),
        #[cfg(feature = "terminal")]
        ('t', DirtyLevel::TerminalPaintOnly, "live"),
    ] {
        let mut dirty = DirtyTracker::default();
        let event = key(KeyCode::Char(ch));
        assert!(runner.press_key(event, &mut dirty).handled);
        assert_eq!(dirty.level(), level);
        assert!(backend.send_key(event).unwrap());
        assert!(backend.capture_frame().plain_text().starts_with(title));
    }
}

#[test]
fn process_pending_messages_routes_paint_only_without_scope_enqueue() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 4,
    };
    let mut runner = AppRunner::new(App::new().mouse(false), PaintOnlyMessageProbe, ());
    init_runner(&mut runner, PaintOnlyMessageProbe, viewport);

    runner
        .core
        .queue
        .borrow_mut()
        .push_back((ScopeId(1), Box::new(PaintOnlyMessage::Tick)));

    let mut dirty = DirtyTracker::default();
    runner
        .process_pending_messages(&mut dirty)
        .expect("pending paint message should process");

    assert_eq!(dirty.level(), DirtyLevel::PaintOnly);
    assert!(runner.take_dirty_scopes().is_empty());
}

#[test]
fn process_pending_messages_routes_root_layout_to_layout_scope_refresh() {
    #[derive(Clone)]
    enum Msg {
        RootLayout,
    }

    struct RootLayoutMessageProbe;

    impl Component for RootLayoutMessageProbe {
        type Message = Msg;
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn update(&mut self, msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            match msg {
                Msg::RootLayout => Update::render(),
            }
        }

        fn view(&self, _ctx: &Context<Self>) -> crate::core::element::Element {
            Text::new("root-layout").into()
        }
    }

    let viewport = Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 4,
    };
    let mut runner = AppRunner::new(App::new().mouse(false), RootLayoutMessageProbe, ());
    init_runner(&mut runner, RootLayoutMessageProbe, viewport);

    runner
        .core
        .queue
        .borrow_mut()
        .push_back((ScopeId(1), Box::new(Msg::RootLayout)));

    let mut dirty = DirtyTracker::default();
    runner
        .process_pending_messages(&mut dirty)
        .expect("pending root layout message should process");

    assert_eq!(dirty.level(), DirtyLevel::LayoutOnly);
    assert_eq!(runner.take_dirty_scopes(), vec![ScopeId(1)]);
}

#[test]
fn root_window_focus_lifecycle_applies_each_update_level_once_per_transition() {
    #[derive(Clone, Copy)]
    enum RequestedUpdate {
        None,
        Paint,
        Layout,
        Full,
    }

    struct FocusLifecycleProbe {
        requested: RequestedUpdate,
        calls: Rc<Cell<usize>>,
    }

    impl Component for FocusLifecycleProbe {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn on_window_focus_changed(&mut self, _focused: bool, _ctx: &mut Context<Self>) -> Update {
            self.calls.set(self.calls.get() + 1);
            match self.requested {
                RequestedUpdate::None => Update::none(),
                RequestedUpdate::Paint => Update::paint(),
                RequestedUpdate::Layout => Update::render(),
                RequestedUpdate::Full => Update::full(),
            }
        }

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            Text::new("focus").into()
        }
    }

    let viewport = Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 4,
    };
    for (requested, expected) in [
        (RequestedUpdate::None, DirtyLevel::None),
        (RequestedUpdate::Paint, DirtyLevel::PaintOnly),
        (RequestedUpdate::Layout, DirtyLevel::LayoutOnly),
        (RequestedUpdate::Full, DirtyLevel::Full),
    ] {
        let calls = Rc::new(Cell::new(0));
        let probe = FocusLifecycleProbe {
            requested,
            calls: Rc::clone(&calls),
        };
        let mut runner = AppRunner::new(App::new().mouse(false), probe, ());
        init_runner(
            &mut runner,
            FocusLifecycleProbe {
                requested,
                calls: Rc::clone(&calls),
            },
            viewport,
        );

        let mut dirty = DirtyTracker::default();
        assert!(runner.set_window_focused(false, &mut dirty));
        assert_eq!(dirty.level(), expected);
        assert_eq!(calls.get(), 1);
        assert!(!runner.set_window_focused(false, &mut dirty));
        assert_eq!(calls.get(), 1);
        assert_eq!(
            runner.take_dirty_scopes(),
            if matches!(expected, DirtyLevel::LayoutOnly) {
                vec![ScopeId(1)]
            } else {
                Vec::new()
            }
        );
    }
}

#[test]
fn controlled_text_area_input_remains_layout_only() {
    #[derive(Clone)]
    enum Msg {
        Changed(TextAreaEvent),
        SentinelsChanged,
        VimModeChanged,
        AsyncAutocomplete,
    }

    struct TextAreaLayoutProbe;

    impl Component for TextAreaLayoutProbe {
        type Message = Msg;
        type Properties = ();
        type State = TextEditor;

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            TextEditor::new("")
        }

        fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
            match msg {
                Msg::Changed(event) => event.apply_to(&mut ctx.state),
                Msg::SentinelsChanged | Msg::VimModeChanged => return Update::render(),
                Msg::AsyncAutocomplete => {
                    return Update::render_with_command(crate::Command::on_ui_thread(|| {}));
                }
            }
            Update::render()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            Element::from(TextArea::bound(&ctx.state).on_change(ctx.link().callback(Msg::Changed)))
                .key("editor")
        }
    }

    let viewport = Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 4,
    };
    let mut runner = AppRunner::new(App::new().mouse(false), TextAreaLayoutProbe, ());
    init_runner(&mut runner, TextAreaLayoutProbe, viewport);
    runner.focus.focused = Some(node_id_by_key(&runner.core.tree, "editor"));

    let key_result = runner.dispatch_focused_key(key(KeyCode::Char('x')));
    assert!(key_result.handled);

    let mut dirty = DirtyTracker::default();
    dirty.mark_layout();
    runner
        .process_pending_messages(&mut dirty)
        .expect("TextArea callback should process");

    assert_eq!(dirty.level(), DirtyLevel::LayoutOnly);
    assert_eq!(runner.take_dirty_scopes(), vec![ScopeId(1)]);

    for msg in [
        Msg::SentinelsChanged,
        Msg::VimModeChanged,
        Msg::AsyncAutocomplete,
    ] {
        runner
            .core
            .queue
            .borrow_mut()
            .push_back((ScopeId(1), Box::new(msg)));
        let mut dirty = DirtyTracker::default();
        runner
            .process_pending_messages(&mut dirty)
            .expect("prompt-local callback should process");
        assert_eq!(dirty.level(), DirtyLevel::LayoutOnly);
    }
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn controlled_text_area_edit_retains_rows_across_sibling_layout_and_reflows_at_width() {
    use super::pass::{Pass, Turn};
    use crate::render::layout::Position;

    struct Editor {
        editor: TextEditor,
        views: Rc<Cell<usize>>,
    }

    impl Component for Editor {
        type Message = TextAreaEvent;
        type Properties = ();
        type State = ();

        fn create_state(&self, _: &()) {}

        fn update(&mut self, event: TextAreaEvent, ctx: &mut Context<Self>) -> Update {
            event.apply_to(&mut self.editor);
            if self.editor.text().ends_with('!') {
                return Update::render();
            }
            ctx.text_area_edit("editor", &self.editor)
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            self.views.set(self.views.get() + 1);
            Element::from(
                TextArea::new(self.editor.text().to_owned())
                    .cursor(self.editor.cursor())
                    .anchor(self.editor.anchor())
                    .width(Length::Percent(100))
                    .height(Length::Auto)
                    .placeholder("type")
                    .on_change(ctx.link().callback(std::convert::identity)),
            )
            .key("editor")
        }
    }

    #[derive(Clone)]
    struct Root(Rc<Cell<usize>>);

    impl Component for Root {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _: &()) {}

        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, _: &Context<Self>) -> Element {
            let views = self.0.clone();
            VStack::new()
                .child(crate::child(
                    move || Editor {
                        editor: TextEditor::new(""),
                        views: views.clone(),
                    },
                    (),
                ))
                .child(DirtyScopeProbe::new("sibling", &Rc::default()).element())
                .into()
        }
    }

    let views = Rc::new(Cell::new(0));
    let root = Root(views.clone());
    let mut runner = AppRunner::new(App::new().mouse(false), root.clone(), ());
    init_runner(
        &mut runner,
        root,
        Rect {
            x: 0,
            y: 0,
            w: 6,
            h: 8,
        },
    );
    runner.set_focus(node_id_by_key(&runner.core.tree, "editor"));
    let mut terminal = crate::backend::create_test_terminal(6, 8).unwrap();
    runner.render_paint_only(&mut terminal).unwrap();
    let initial_views = views.get();
    let mut turn = Turn::new(Duration::from_millis(16));
    for (code, x) in [
        (KeyCode::Char('λ'), 1),
        (KeyCode::Char('界'), 3),
        (KeyCode::Backspace, 1),
    ] {
        let mut pass = Pass::new();
        assert!(runner.press_key(key(code), &mut pass.dirty).handled);
        runner.process_pending_messages(&mut pass.dirty).unwrap();
        assert_eq!(pass.dirty.level(), DirtyLevel::DamagePaintOnly);
        runner.draw_pass(&mut terminal, &pass, &mut turn).unwrap();
        assert!(terminal.patched);
        assert_eq!(views.get(), initial_views);
        let id = node_id_by_key(&runner.core.tree, "editor");
        let identity = crate::core::runtime_env::ScrollIdentity {
            scope: crate::core::component::node_scope(&runner.core.tree, id),
            key: "editor".into(),
        };
        let metrics = runner.core.scroll.text_area_metrics(&identity).unwrap();
        assert_eq!(metrics.cursor.unwrap().rect.x, x as i16);
        assert_eq!(runner.recorded_caret, Some(Position::new(x, 0)));
        let frame = runner.presentation.frame.as_ref().unwrap();
        assert_eq!(frame[(0, 0)].symbol(), "λ");
        assert_eq!(frame[(1, 0)].symbol(), if x == 3 { "界" } else { " " });
    }

    // Reconciliation of a sibling must not resurrect stale text in the cached editor element.
    let sibling = node_id_by_key(&runner.core.tree, "sibling");
    let NodeKind::Group(group) = &runner.core.tree.node(sibling).kind else {
        panic!("missing sibling scope");
    };
    runner
        .core
        .queue
        .borrow_mut()
        .push_back((group.scope, Box::new(())));
    let mut pass = Pass::new();
    runner.process_pending_messages(&mut pass.dirty).unwrap();
    runner.draw_pass(&mut terminal, &pass, &mut turn).unwrap();
    assert_eq!(text_under_key(&runner, "sibling"), "1");
    assert_eq!(
        runner.presentation.frame.as_ref().unwrap()[(0, 0)].symbol(),
        "λ"
    );
    assert_eq!(runner.recorded_caret, Some(Position::new(1, 0)));

    // An ordinary render request and the extra caret row at exact width both need layout.
    for (ch, needs_layout) in [('!', true), ('界', false), ('界', true)] {
        let before = views.get();
        let mut pass = Pass::new();
        assert!(
            runner
                .press_key(key(KeyCode::Char(ch)), &mut pass.dirty)
                .handled
        );
        runner.process_pending_messages(&mut pass.dirty).unwrap();
        runner.draw_pass(&mut terminal, &pass, &mut turn).unwrap();
        assert_eq!(views.get() > before, needs_layout);
    }
    let editor = node_id_by_key(&runner.core.tree, "editor");
    assert_eq!(runner.core.tree.node(editor).rect.h, 2);
    let expected = runner.presentation.frame.clone();
    let caret = runner.recorded_caret;
    runner.render(&mut terminal).unwrap();
    assert_eq!(runner.presentation.frame, expected);
    assert_eq!(runner.recorded_caret, caret);
}

/// Shared fixture for scroll view-dependency tests: a controlled TextArea
/// whose view optionally reads scroll data through the `Context` accessors.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ScrollReadMode {
    None,
    Scrollbars,
    Metrics,
}

fn scroll_dependency_probe_stale_after_edits(mode: ScrollReadMode, edits: &[KeyCode]) -> bool {
    #[derive(Clone)]
    enum Msg {
        Changed(TextAreaEvent),
    }

    struct ScrollReadProbe {
        mode: ScrollReadMode,
    }

    impl Component for ScrollReadProbe {
        type Message = Msg;
        type Properties = ();
        type State = TextEditor;

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            TextEditor::new("")
        }

        fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
            match msg {
                Msg::Changed(event) => event.apply_to(&mut ctx.state),
            }
            Update::render()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            match self.mode {
                ScrollReadMode::None => {}
                ScrollReadMode::Scrollbars => {
                    let _ = ctx.text_area_scrollbars("editor");
                }
                ScrollReadMode::Metrics => {
                    let _ = ctx.text_area_metrics("editor");
                }
            }
            Element::from(TextArea::bound(&ctx.state).on_change(ctx.link().callback(Msg::Changed)))
                .key("editor")
        }
    }

    let viewport = Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 4,
    };
    let mut runner = AppRunner::new(App::new().mouse(false), ScrollReadProbe { mode }, ());
    init_runner(&mut runner, ScrollReadProbe { mode }, viewport);
    runner.focus.focused = Some(node_id_by_key(&runner.core.tree, "editor"));

    let scroll_generations = runner.core.scroll.view_generations();
    let mut stale = false;
    for code in edits {
        let key_result = runner.dispatch_focused_key(key(*code));
        assert!(key_result.handled);
        let mut dirty = DirtyTracker::default();
        runner
            .process_pending_messages(&mut dirty)
            .expect("TextArea callback should process");
        assert_eq!(dirty.level(), DirtyLevel::LayoutOnly);

        // Mirror the layout-only render path for the frame: refresh dirty
        // scopes' views, reconcile the cached element, then ask whether
        // cached views became stale.
        let scopes = runner.take_dirty_scopes();
        assert!(
            runner
                .core
                .refresh_cached_scopes(&scopes, viewport, runner.mouse.hovered)
        );
        assert!(runner.core.reconcile_cached_element(
            viewport,
            runner.focus.focused,
            runner.focus.focused_key.as_ref().cloned().as_ref(),
            None,
        ));
        stale |= runner
            .core
            .scroll
            .view_dependencies_stale(&scroll_generations);
    }
    stale
}

#[test]
fn text_area_edit_keeps_layout_only_without_scroll_readers() {
    // No view reads scroll data: a keystroke changes TextArea metrics but must
    // not invalidate cached views (the pre-fix behavior escalated to full).
    assert!(!scroll_dependency_probe_stale_after_edits(
        ScrollReadMode::None,
        &[KeyCode::Char('x')],
    ));
}

#[test]
fn scrollbar_reader_ignores_edits_that_keep_visibility() {
    // The view reads only scrollbar visibility; a single typed char cannot
    // flip it, so cached views stay valid.
    assert!(!scroll_dependency_probe_stale_after_edits(
        ScrollReadMode::Scrollbars,
        &[KeyCode::Char('x')],
    ));
}

#[test]
fn scrollbar_reader_staled_by_visibility_flip() {
    // Enough newlines to overflow the 4-row area flip vertical scrollbar
    // visibility, which the reading view must observe via a full rebuild.
    assert!(scroll_dependency_probe_stale_after_edits(
        ScrollReadMode::Scrollbars,
        &[
            KeyCode::Enter,
            KeyCode::Enter,
            KeyCode::Enter,
            KeyCode::Enter,
            KeyCode::Enter,
            KeyCode::Enter,
        ],
    ));
}

#[test]
fn metrics_reader_staled_by_any_edit() {
    // Full-metrics readers observe cursor/offset changes, so any edit stales
    // their cached views.
    assert!(scroll_dependency_probe_stale_after_edits(
        ScrollReadMode::Metrics,
        &[KeyCode::Char('x')],
    ));
}

struct UiSnapshotRoot;

impl Component for UiSnapshotRoot {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        Text::new("snapshot probe").into()
    }
}

#[test]
fn ui_snapshot_slot_delivered_after_render() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 24,
        h: 5,
    };
    let mut runner = AppRunner::new(App::new().mouse(false), UiSnapshotRoot, ());
    let slot = crate::ui_snapshot::UiSnapshotSlot::new();
    runner.core.ctx.request_ui_snapshot_to_slot(&slot);
    runner.core.render_element(viewport, None, None, None);
    runner
        .apply_pending_ui_snapshot_request()
        .expect("snapshot delivery should succeed");
    assert!(slot.take().is_some());
}

#[test]
fn ui_snapshot_callbacks_share_the_delivered_snapshot() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 24,
        h: 5,
    };
    let mut runner = AppRunner::new(App::new().mouse(false), UiSnapshotRoot, ());
    let slot = crate::ui_snapshot::UiSnapshotSlot::new();
    let widths = Rc::new(RefCell::new(Vec::new()));
    runner.core.ctx.request_ui_snapshot_to_slot(&slot);
    for _ in 0..2 {
        let widths = Rc::clone(&widths);
        runner
            .core
            .ctx
            .request_ui_snapshot(crate::callback::Callback::new(
                move |snapshot: crate::ui_snapshot::UiSnapshot| {
                    widths.borrow_mut().push(snapshot.viewport.w);
                },
            ));
    }
    runner.core.render_element(viewport, None, None, None);
    runner
        .apply_pending_ui_snapshot_request()
        .expect("snapshot delivery should succeed");
    assert!(slot.take().is_some());
    assert_eq!(*widths.borrow(), vec![24, 24]);
}

#[test]
fn painted_frame_delivered_only_to_subscribers() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 24,
        h: 5,
    };
    let mut runner = AppRunner::new(App::new().mouse(false), UiSnapshotRoot, ());
    runner.core.render_element(viewport, None, None, None);
    assert!(
        !runner.deliver_painted_frame(),
        "no subscriber, no delivery"
    );

    let rows = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&rows);
    let subscription = runner
        .core
        .ctx
        .observe_painted_frames(crate::callback::Callback::new(
            move |painted: crate::capture::PaintedFrame| {
                sink.borrow_mut()
                    .push(painted.frame.to_fixed_grid_lines().remove(0));
            },
        ));
    assert!(runner.deliver_painted_frame());
    assert_eq!(rows.borrow().len(), 1);
    assert!(rows.borrow()[0].starts_with("snapshot probe"));

    drop(subscription);
    assert!(!runner.deliver_painted_frame());
    assert_eq!(rows.borrow().len(), 1);
}

struct HScrollOffsetSmoke;

impl Component for HScrollOffsetSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        ScrollView::new()
            .axis(crate::widgets::ScrollAxis::Both)
            .h_scrollbar(true)
            .children((0..6).map(|i| {
                Text::new("x".repeat(80))
                    .width(Length::Auto)
                    .height(Length::Px(1))
                    .key(format!("row-{i}"))
            }))
            .into()
    }
}

// Regression: the runner's drag redraw gate (`dispatch_active_drag`) compares the
// scrollbar offset before/after `handle_drag` to decide whether to repaint. The
// horizontal arm of `get_scrollbar_offset` had no `ScrollView` case and always
// returned 0, so a horizontal scrollbar drag never reported a change and the thumb
// froze until release.
#[test]
fn horizontal_scrollbar_offset_reads_scroll_view_h_offset() {
    use crate::core::node::ScrollbarAxis;

    let viewport = Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 6,
    };
    let mut runner = AppRunner::new(App::new().mouse(false), HScrollOffsetSmoke, ());
    init_runner(&mut runner, HScrollOffsetSmoke, viewport);

    let id = runner
        .core
        .tree
        .iter()
        .find(|node| matches!(node.kind, NodeKind::ScrollView(_)))
        .map(|node| node.id)
        .expect("scroll view node should exist");

    {
        let NodeKind::ScrollView(sv) = &mut runner.core.tree.node_mut(id).kind else {
            panic!("expected scroll view");
        };
        sv.h_offset = 4;
    }
    assert_eq!(
        runner.get_scrollbar_offset(id, ScrollbarAxis::Horizontal),
        4
    );

    // A live drag pins the position via `h_scroll_override`, which must take priority.
    {
        let NodeKind::ScrollView(sv) = &mut runner.core.tree.node_mut(id).kind else {
            panic!("expected scroll view");
        };
        sv.h_scroll_override = Some(7);
    }
    assert_eq!(
        runner.get_scrollbar_offset(id, ScrollbarAxis::Horizontal),
        7
    );
}

struct HScrollMultiplierSmoke;

impl Component for HScrollMultiplierSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        ScrollView::new()
            .axis(crate::widgets::ScrollAxis::Both)
            .h_scroll_wheel_multiplier(8)
            .children((0..4).map(|i| {
                Text::new("x".repeat(60))
                    .width(Length::Auto)
                    .height(Length::Px(1))
                    .key(format!("row-{i}"))
            }))
            .into()
    }
}

// Shift+wheel panning uses the dedicated horizontal multiplier, not the app-wide
// vertical one, so wide content can be scrolled comfortably (columns are finer
// than rows).
#[test]
fn dispatch_mouse_scroll_uses_scroll_view_horizontal_multiplier() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 10,
        h: 4,
    };
    let mut runner = AppRunner::new(
        App::new().mouse(false).scroll_wheel_multiplier(1),
        HScrollMultiplierSmoke,
        (),
    );
    init_runner(&mut runner, HScrollMultiplierSmoke, viewport);

    assert!(runner.dispatch_mouse_scroll(
        MouseEvent {
            x: 1,
            y: 0,
            kind: MouseKind::ScrollDown,
            mods: KeyMods {
                shift: true,
                ..KeyMods::default()
            },
        },
        1,
    ));

    let h_offset = runner
        .core
        .tree
        .iter()
        .find_map(|node| match &node.kind {
            NodeKind::ScrollView(scroll) => Some(scroll.h_offset),
            _ => None,
        })
        .expect("scroll view exists");
    assert_eq!(
        h_offset, 8,
        "shift+wheel should apply the horizontal multiplier, not the vertical default"
    );
}

#[test]
fn app_runner_and_test_backend_share_global_quit_unbind_behavior() {
    let runner = AppRunner::new(
        App::new().mouse(false).global_quit(None),
        RunnerKeymapSmoke,
        (),
    );
    assert!(runner.keymap.matches(ctrl_char('q')).is_empty());

    let mut backend = crate::TestBackend::new_with_app(
        App::new().mouse(false).global_quit(None),
        RunnerKeymapSmoke,
        (),
    );
    assert!(!backend.send_key(ctrl_char('q')).expect("send_key succeeds"));
    assert!(!backend.runner.core.ctx.should_quit());
}

struct CommandShortcutSmoke {
    _hit: Rc<Cell<bool>>,
}

impl Component for CommandShortcutSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        Input::new("").key("input")
    }
}

#[test]
fn command_shortcut_runs_in_test_backend_same_as_runner_policy() {
    let hit = Rc::new(Cell::new(false));
    let app = App::new()
        .mouse(false)
        .key_dispatch_policy(crate::KeyDispatchPolicy::AppCommandsFirst);
    let mut backend =
        crate::TestBackend::new_with_app(app, CommandShortcutSmoke { _hit: hit.clone() }, ());
    backend.runner.core.ctx.command_registry().register(
        crate::CommandEntry::builder("app.test")
            .shortcut(crate::KeyBinding::from_str("ctrl-k").expect("binding"))
            .handler(Callback::new({
                let hit = hit.clone();
                move |_| hit.set(true)
            }))
            .build(),
    );

    assert!(backend.send_key(ctrl_char('k')).expect("send_key succeeds"));
    assert!(hit.get());
}

#[test]
fn app_command_highest_priority_policy_affects_real_dispatch() {
    let low_hit = Rc::new(Cell::new(false));
    let high_hit = Rc::new(Cell::new(false));
    let app = App::new()
        .mouse(false)
        .key_dispatch_policy(crate::KeyDispatchPolicy::AppCommandsFirst)
        .command_conflict_policy(crate::CommandConflictPolicy::HighestPriority);
    let mut backend = crate::TestBackend::new_with_app(
        app,
        CommandShortcutSmoke {
            _hit: Rc::new(Cell::new(false)),
        },
        (),
    );
    backend.runner.core.ctx.command_registry().register(
        crate::CommandEntry::builder("low")
            .priority(0)
            .shortcut(crate::KeyBinding::from_str("ctrl-k").expect("binding"))
            .handler(Callback::new({
                let low_hit = low_hit.clone();
                move |_| low_hit.set(true)
            }))
            .build(),
    );
    backend.runner.core.ctx.command_registry().register(
        crate::CommandEntry::builder("high")
            .priority(10)
            .shortcut(crate::KeyBinding::from_str("ctrl-k").expect("binding"))
            .handler(Callback::new({
                let high_hit = high_hit.clone();
                move |_| high_hit.set(true)
            }))
            .build(),
    );

    assert!(backend.send_key(ctrl_char('k')).expect("send_key succeeds"));
    assert!(!low_hit.get());
    assert!(high_hit.get());
}

#[cfg(feature = "terminal")]
struct TerminalKeyPolicySmoke {
    keys: Rc<RefCell<Vec<KeyEvent>>>,
}

#[cfg(feature = "terminal")]
impl Component for TerminalKeyPolicySmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        let keys = self.keys.clone();
        Terminal::new()
            .focusable(true)
            .on_key(crate::callback::KeyHandler::new(move |key| {
                keys.borrow_mut().push(key);
                true
            }))
            .into()
    }
}

#[cfg(feature = "terminal")]
#[test]
fn chord_mismatch_policy_affects_real_dispatch() {
    let terminal_keys = Rc::new(RefCell::new(Vec::new()));
    let app = App::new()
        .mouse(false)
        .terminal_key_policy(crate::TerminalKeyPolicy::AppCommandsThenTerminal)
        .chord_mismatch_policy(crate::ChordMismatchPolicy::ForwardPrefixAndCurrent);
    let mut backend = crate::TestBackend::new_with_app(
        app,
        TerminalKeyPolicySmoke {
            keys: terminal_keys.clone(),
        },
        (),
    );
    backend.runner.core.ctx.command_registry().register(
        crate::CommandEntry::builder("mux.detach")
            .shortcut(crate::KeyBinding::from_str("ctrl-a d").expect("binding"))
            .build(),
    );
    let terminal_id = backend
        .runner
        .core
        .tree
        .iter()
        .find_map(|node| matches!(node.kind, NodeKind::Terminal(_)).then_some(node.id))
        .expect("terminal widget");
    backend.set_focused(terminal_id);

    assert!(backend.send_key(ctrl_char('a')).expect("prefix succeeds"));
    assert!(
        backend
            .send_key(KeyEvent::new(KeyCode::Char('x'), KeyMods::default()))
            .expect("mismatch succeeds")
    );
    assert_eq!(
        terminal_keys.borrow().as_slice(),
        &[
            ctrl_char('a'),
            KeyEvent::new(KeyCode::Char('x'), KeyMods::default())
        ]
    );
}

/// A terminal that declines function keys and takes everything else, recording all it sees,
/// inside a component that records the keys bubbling past it.
#[cfg(feature = "terminal")]
struct FunctionKeyDecliningTerminal {
    keys: Rc<RefCell<Vec<KeyEvent>>>,
    bubbled: Rc<RefCell<Vec<KeyEvent>>>,
}

#[cfg(feature = "terminal")]
impl Component for FunctionKeyDecliningTerminal {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn on_key(&mut self, key: KeyEvent, _ctx: &mut Context<Self>) -> crate::KeyUpdate {
        self.bubbled.borrow_mut().push(key);
        crate::KeyUpdate::unhandled(Update::none())
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        let keys = self.keys.clone();
        Terminal::new()
            .focusable(true)
            .on_key(crate::callback::KeyHandler::new(move |key: KeyEvent| {
                keys.borrow_mut().push(key);
                !matches!(key.code, KeyCode::F(_))
            }))
            .into()
    }
}

/// A `TerminalFirst` app with `F1 F2` and `F3` registered: the keys the terminal saw, the keys
/// that bubbled, and how often each command ran.
#[cfg(feature = "terminal")]
struct TerminalFirstChord {
    backend: crate::TestBackend<FunctionKeyDecliningTerminal>,
    keys: Rc<RefCell<Vec<KeyEvent>>>,
    bubbled: Rc<RefCell<Vec<KeyEvent>>>,
    chord: Rc<Cell<u32>>,
    single: Rc<Cell<u32>>,
}

#[cfg(feature = "terminal")]
fn terminal_first_chord(policy: crate::ChordMismatchPolicy) -> TerminalFirstChord {
    let keys = Rc::new(RefCell::new(Vec::new()));
    let bubbled = Rc::new(RefCell::new(Vec::new()));
    let app = App::new()
        .mouse(false)
        .terminal_key_policy(crate::TerminalKeyPolicy::TerminalFirst)
        .chord_mismatch_policy(policy);
    let mut backend = crate::TestBackend::new_with_app(
        app,
        FunctionKeyDecliningTerminal {
            keys: keys.clone(),
            bubbled: bubbled.clone(),
        },
        (),
    );
    let chord = Rc::new(Cell::new(0));
    let single = Rc::new(Cell::new(0));
    for (id, binding, count) in [
        ("test.chord", "f1 f2", &chord),
        ("test.single", "f3", &single),
    ] {
        let count = count.clone();
        backend.runner.core.ctx.command_registry().register(
            crate::CommandEntry::builder(id)
                .shortcut(crate::KeyBinding::from_str(binding).expect("binding"))
                .handler(Callback::new(move |_| count.set(count.get() + 1)))
                .build(),
        );
    }
    let terminal_id = backend
        .runner
        .core
        .tree
        .iter()
        .find_map(|node| matches!(node.kind, NodeKind::Terminal(_)).then_some(node.id))
        .expect("terminal widget");
    backend.set_focused(terminal_id);
    TerminalFirstChord {
        backend,
        keys,
        bubbled,
        chord,
        single,
    }
}

#[cfg(feature = "terminal")]
fn function_key(n: u8) -> KeyEvent {
    KeyEvent::new(KeyCode::F(n), KeyMods::default())
}

#[cfg(feature = "terminal")]
#[test]
fn terminal_first_replays_a_key_that_breaks_a_chord_as_a_fresh_command() {
    let TerminalFirstChord {
        mut backend,
        chord,
        single,
        ..
    } = terminal_first_chord(crate::ChordMismatchPolicy::SwallowPrefixReplayCurrent);

    backend.send_key(function_key(1)).expect("prefix");
    backend.send_key(function_key(3)).expect("mismatch");

    assert_eq!(chord.get(), 0);
    assert_eq!(single.get(), 1, "the mismatching key was not replayed");
    assert!(!backend.runner.core.ctx.command_chord_pending());
}

#[cfg(feature = "terminal")]
#[test]
fn terminal_first_cancel_only_drops_the_key_that_breaks_a_chord() {
    let TerminalFirstChord {
        mut backend,
        bubbled,
        chord,
        single,
        ..
    } = terminal_first_chord(crate::ChordMismatchPolicy::CancelOnly);

    backend.send_key(function_key(1)).expect("prefix");
    backend.send_key(function_key(3)).expect("mismatch");

    assert_eq!(chord.get(), 0);
    assert_eq!(single.get(), 0, "CancelOnly still ran the mismatching key");
    assert!(
        bubbled.borrow().is_empty(),
        "CancelOnly let the mismatching key bubble: {:?}",
        bubbled.borrow()
    );
    assert!(!backend.runner.core.ctx.command_chord_pending());
}

#[cfg(feature = "terminal")]
#[test]
fn terminal_first_forwards_each_chord_key_to_the_terminal_once() {
    let TerminalFirstChord {
        mut backend,
        keys,
        chord,
        ..
    } = terminal_first_chord(crate::ChordMismatchPolicy::ForwardPrefixAndCurrent);

    backend.send_key(function_key(1)).expect("prefix");
    backend.send_key(function_key(2)).expect("suffix");

    assert_eq!(chord.get(), 1);
    assert_eq!(
        keys.borrow().as_slice(),
        &[function_key(1), function_key(2)],
        "the prefix reached the terminal again before the chord resolved"
    );
}

#[cfg(feature = "terminal")]
#[test]
fn focused_terminal_receives_ctrl_c_without_quitting() {
    // Under the default TerminalKeyPolicy::FrameworkFirst, Ctrl+C must still reach the
    // focused terminal (so child processes get SIGINT) instead of triggering fallback quit,
    // while Ctrl+Q continues to quit as an Always framework shortcut.
    let terminal_keys = Rc::new(RefCell::new(Vec::new()));
    let mut backend = crate::TestBackend::new_with_app(
        App::new()
            .mouse(false)
            .user_keymap_policy(crate::UserKeymapPolicy::Disabled),
        TerminalKeyPolicySmoke {
            keys: Rc::clone(&terminal_keys),
        },
        (),
    );
    backend.render();
    let terminal_id = backend
        .runner
        .core
        .tree
        .iter()
        .find_map(|node| matches!(node.kind, NodeKind::Terminal(_)).then_some(node.id))
        .expect("terminal widget");
    backend.set_focused(terminal_id);

    backend.send_key(ctrl_char('c')).expect("send ctrl-c");
    assert!(
        !backend.runner.core.ctx.should_quit(),
        "focused terminal must consume Ctrl+C instead of quitting the app"
    );
    assert_eq!(terminal_keys.borrow().as_slice(), &[ctrl_char('c')]);

    backend.send_key(ctrl_char('q')).expect("send ctrl-q");
    assert!(
        backend.runner.core.ctx.should_quit(),
        "Ctrl+Q still quits under FrameworkFirst"
    );

    // Verify the same on AppRunner::dispatch_layered_key directly.
    let runner_keys = Rc::new(RefCell::new(Vec::new()));
    let mut runner = AppRunner::new(
        App::new()
            .mouse(false)
            .user_keymap_policy(crate::UserKeymapPolicy::Disabled),
        TerminalKeyPolicySmoke {
            keys: Rc::clone(&runner_keys),
        },
        (),
    );
    runner.core.render_element(
        Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 10,
        },
        None,
        None,
        None,
    );
    let terminal_id = runner
        .core
        .tree
        .iter()
        .find_map(|node| matches!(node.kind, NodeKind::Terminal(_)).then_some(node.id))
        .expect("terminal widget");
    runner.focus.focused = Some(terminal_id);

    let res = runner.dispatch_layered_key(ctrl_char('c'));
    assert!(res.consumed);
    assert!(!res.quit);
    assert_eq!(runner_keys.borrow().as_slice(), &[ctrl_char('c')]);
}

#[cfg(feature = "terminal")]
#[test]
fn file_configured_quit_keeps_ctrl_c_fallback_for_terminal_and_selection_copy() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct SelectedInputSmoke;

    impl Component for SelectedInputSmoke {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            crate::widgets::Input::new("copied")
                .cursor(6)
                .anchor(Some(0))
                .key("input")
        }
    }

    static NEXT_FILE: AtomicUsize = AtomicUsize::new(0);
    let unique = NEXT_FILE.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "tui-lipan-file-quit-{}-{unique}.conf",
        std::process::id()
    ));
    std::fs::write(&path, "quit = ctrl-q, ctrl-c\n").expect("write test keymap");

    // 1. Focused interactive Terminal with file-configured `quit = ctrl-q, ctrl-c` (TestBackend).
    let terminal_keys = Rc::new(RefCell::new(Vec::new()));
    let mut backend = crate::TestBackend::new_with_app(
        App::new().mouse(false).keymap_path(&path),
        TerminalKeyPolicySmoke {
            keys: Rc::clone(&terminal_keys),
        },
        (),
    );
    backend.render();
    let terminal_id = backend
        .runner
        .core
        .tree
        .iter()
        .find_map(|node| matches!(node.kind, NodeKind::Terminal(_)).then_some(node.id))
        .expect("terminal widget");
    backend.set_focused(terminal_id);

    backend.send_key(ctrl_char('c')).expect("send ctrl-c");
    assert!(
        !backend.runner.core.ctx.should_quit(),
        "file-configured quit = ctrl-q, ctrl-c must let focused Terminal consume Ctrl+C"
    );
    assert_eq!(terminal_keys.borrow().as_slice(), &[ctrl_char('c')]);

    // 2. Same on AppRunner::dispatch_layered_key directly.
    let runner_keys = Rc::new(RefCell::new(Vec::new()));
    let mut runner = AppRunner::new(
        App::new().mouse(false).keymap_path(&path),
        TerminalKeyPolicySmoke {
            keys: Rc::clone(&runner_keys),
        },
        (),
    );
    runner.core.render_element(
        Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 10,
        },
        None,
        None,
        None,
    );
    let terminal_id = runner
        .core
        .tree
        .iter()
        .find_map(|node| matches!(node.kind, NodeKind::Terminal(_)).then_some(node.id))
        .expect("terminal widget");
    runner.focus.focused = Some(terminal_id);
    let res = runner.dispatch_layered_key(ctrl_char('c'));
    assert!(res.consumed);
    assert!(
        !res.quit,
        "AppRunner must let focused Terminal consume Ctrl+C under file-configured quit"
    );
    assert_eq!(runner_keys.borrow().as_slice(), &[ctrl_char('c')]);

    // 3. Selection copy still wins over file-configured `quit = ctrl-q, ctrl-c` (TestBackend).
    let writes = Rc::new(RefCell::new(Vec::new()));
    let mut copy_backend = crate::TestBackend::new_with_app(
        App::new()
            .mouse(false)
            .keymap_path(&path)
            .clipboard_provider(RecordingClipboardProvider {
                writes: Rc::clone(&writes),
            }),
        SelectedInputSmoke,
        (),
    );
    copy_backend.render();
    copy_backend.focus_key(&crate::Key::from("input"));
    copy_backend.send_key(ctrl_char('c')).expect("send ctrl-c");
    assert!(
        !copy_backend.runner.core.ctx.should_quit(),
        "selection copy must win over file-configured fallback Ctrl+C quit"
    );
    assert_eq!(writes.borrow().as_slice(), &["copied"]);

    // 4. Rust API (`App::global_quit(Some("ctrl-q, ctrl-c"))`) behaves identically on TestBackend.
    let rust_terminal_keys = Rc::new(RefCell::new(Vec::new()));
    let mut rust_backend = crate::TestBackend::new_with_app(
        App::new()
            .mouse(false)
            .user_keymap_policy(crate::UserKeymapPolicy::Disabled)
            .global_quit(Some(
                crate::input::KeyBindings::from_str("ctrl-q, ctrl-c").expect("bindings"),
            )),
        TerminalKeyPolicySmoke {
            keys: Rc::clone(&rust_terminal_keys),
        },
        (),
    );
    rust_backend.render();
    let terminal_id = rust_backend
        .runner
        .core
        .tree
        .iter()
        .find_map(|node| matches!(node.kind, NodeKind::Terminal(_)).then_some(node.id))
        .expect("terminal widget");
    rust_backend.set_focused(terminal_id);
    rust_backend.send_key(ctrl_char('c')).expect("send ctrl-c");
    assert!(
        !rust_backend.runner.core.ctx.should_quit(),
        "App::global_quit(Some(ctrl-q, ctrl-c)) must keep Ctrl+C as fallback for focused Terminal"
    );
    assert_eq!(rust_terminal_keys.borrow().as_slice(), &[ctrl_char('c')]);

    let _ = std::fs::remove_file(&path);
}

#[cfg(feature = "terminal")]
#[test]
fn forward_prefix_replays_swallowed_prefix_on_pending_chord_mismatch() {
    let terminal_keys = Rc::new(RefCell::new(Vec::new()));
    let app = App::new()
        .mouse(false)
        .key_dispatch_policy(crate::KeyDispatchPolicy::AppCommandsFirst)
        .terminal_key_policy(crate::TerminalKeyPolicy::AppCommandsThenTerminal)
        .chord_mismatch_policy(crate::ChordMismatchPolicy::ForwardPrefixAndCurrent);
    let mut backend = crate::TestBackend::new_with_app(
        app,
        TerminalKeyPolicySmoke {
            keys: terminal_keys.clone(),
        },
        (),
    );
    backend.runner.core.ctx.command_registry().register(
        crate::CommandEntry::builder("mux.detach")
            .shortcut(crate::KeyBinding::from_str("ctrl-a d").expect("binding"))
            .build(),
    );
    let terminal_id = backend
        .runner
        .core
        .tree
        .iter()
        .find_map(|node| matches!(node.kind, NodeKind::Terminal(_)).then_some(node.id))
        .expect("terminal widget");
    backend.set_focused(terminal_id);

    backend.send_key(ctrl_char('a')).expect("prefix");
    backend
        .send_key(KeyEvent::new(KeyCode::Char('x'), KeyMods::default()))
        .expect("mismatch");
    // Documented ForwardPrefixAndCurrent: terminal should receive BOTH the
    // swallowed prefix (ctrl-a) and the mismatching key (x).
    assert_eq!(
        terminal_keys.borrow().as_slice(),
        &[
            ctrl_char('a'),
            KeyEvent::new(KeyCode::Char('x'), KeyMods::default())
        ],
        "prefix should be forwarded on mismatch"
    );
}

#[cfg(feature = "terminal")]
struct TerminalWheelForwardSmoke {
    forwarded: Rc<RefCell<Vec<Vec<u8>>>>,
    multiplier: Option<u16>,
}

#[cfg(feature = "terminal")]
impl Component for TerminalWheelForwardSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        let forwarded = self.forwarded.clone();
        let terminal = Terminal::new()
            .snapshot(crate::widgets::TerminalRenderSnapshot {
                mouse_mode: crate::widgets::MouseModeState {
                    mode: crate::widgets::MouseMode::Normal,
                    encoding: crate::widgets::MouseEncoding::Sgr,
                    focus_events_enabled: false,
                },
                ..Default::default()
            })
            .width(Length::Flex(1))
            .height(Length::Flex(1))
            .on_mouse_forward(Callback::new(move |bytes: Vec<u8>| {
                forwarded.borrow_mut().push(bytes);
            }));
        match self.multiplier {
            Some(multiplier) => terminal.scroll_wheel_multiplier(multiplier),
            None => terminal,
        }
        .into()
    }
}

#[cfg(feature = "terminal")]
fn wheel_forward_runner(
    forwarded: &Rc<RefCell<Vec<Vec<u8>>>>,
    app: App,
) -> AppRunner<TerminalWheelForwardSmoke> {
    wheel_forward_runner_with_multiplier(forwarded, app, None)
}

#[cfg(feature = "terminal")]
fn wheel_forward_runner_with_multiplier(
    forwarded: &Rc<RefCell<Vec<Vec<u8>>>>,
    app: App,
    multiplier: Option<u16>,
) -> AppRunner<TerminalWheelForwardSmoke> {
    let component = || TerminalWheelForwardSmoke {
        forwarded: forwarded.clone(),
        multiplier,
    };
    let mut runner = AppRunner::new(app, component(), ());
    init_runner(
        &mut runner,
        component(),
        Rect {
            x: 0,
            y: 0,
            w: 20,
            h: 5,
        },
    );
    runner
}

#[cfg(feature = "terminal")]
#[test]
fn first_left_gesture_focuses_a_tracking_terminal_without_reaching_the_child() {
    let forwarded = Rc::new(RefCell::new(Vec::new()));
    let mut runner = wheel_forward_runner(&forwarded, App::new().mouse(false));
    assert!(
        runner.focus.focused.is_none(),
        "on-demand focus starts empty"
    );

    for (x, kind) in [
        (2, MouseKind::Down(MouseButton::Left)),
        (3, MouseKind::Drag(MouseButton::Left)),
        (3, MouseKind::Up(MouseButton::Left)),
    ] {
        assert!(runner.dispatch_mouse(MouseEvent {
            x,
            y: 1,
            kind,
            mods: KeyMods::default(),
        }));
    }

    assert!(
        runner.focus.focused.is_some(),
        "the first press must still focus the terminal"
    );
    assert!(
        forwarded.borrow().is_empty(),
        "the child must not receive any part of the gesture whose press only focused it"
    );

    for kind in [
        MouseKind::Down(MouseButton::Left),
        MouseKind::Up(MouseButton::Left),
    ] {
        assert!(runner.dispatch_mouse(MouseEvent {
            x: 3,
            y: 1,
            kind,
            mods: KeyMods::default(),
        }));
    }
    assert_eq!(
        forwarded.borrow().len(),
        2,
        "a later click on the focused terminal must reach the child normally"
    );
}

#[cfg(feature = "terminal")]
#[test]
fn a_click_forwarded_to_a_tracking_terminal_clears_its_shift_selection() {
    let forwarded = Rc::new(RefCell::new(Vec::new()));
    let mut runner = wheel_forward_runner(&forwarded, App::new().mouse(false));
    let (plain, shift) = (KeyMods::NONE, KeyMods::SHIFT);
    let (down, drag, up) = (
        MouseKind::Down(MouseButton::Left),
        MouseKind::Drag(MouseButton::Left),
        MouseKind::Up(MouseButton::Left),
    );
    let mut send =
        |events: &[(u16, MouseKind, KeyMods)]| {
            for &(x, kind, mods) in events {
                assert!(runner.dispatch_mouse(MouseEvent {
                    x,
                    y: 1,
                    kind,
                    mods
                }));
            }
            runner.core.tree.iter().any(
                |node| matches!(&node.kind, NodeKind::Terminal(term) if term.selection.is_some()),
            )
        };

    // The first click only focuses the terminal.
    send(&[(2, down, plain), (2, up, plain)]);
    let selected = send(&[(2, down, shift), (8, drag, shift), (8, up, shift)]);
    assert!(selected, "Shift+drag selects locally");
    assert!(forwarded.borrow().is_empty());

    let selected = send(&[(4, down, plain)]);
    assert!(
        !selected,
        "a plain click on the terminal clears the selection"
    );
    assert_eq!(forwarded.borrow().len(), 1, "and still reaches the child");
}

#[cfg(feature = "terminal")]
#[test]
fn coalesced_wheel_ticks_forward_one_sequence_per_tick() {
    let forwarded = Rc::new(RefCell::new(Vec::new()));
    let mut runner = wheel_forward_runner(&forwarded, App::new().mouse(false));

    // The runner batches a burst of same-direction wheel events into one dispatch. A child in
    // mouse-tracking mode must still see every raw tick, or a host that emits several events per
    // physical notch scrolls the child a fraction of what the user asked for.
    assert!(runner.dispatch_mouse_scroll(
        MouseEvent {
            x: 2,
            y: 1,
            kind: MouseKind::ScrollDown,
            mods: KeyMods::default(),
        },
        6,
    ));

    let emitted = forwarded.borrow();
    assert_eq!(emitted.len(), 1, "a batch should cost one callback");
    assert_eq!(
        emitted[0],
        "\x1b[<65;3;2M".repeat(6).into_bytes(),
        "six coalesced ticks should reach the child as six wheel reports"
    );
}

#[cfg(feature = "terminal")]
#[test]
fn forwarded_wheel_ticks_ignore_app_scroll_wheel_multiplier() {
    let forwarded = Rc::new(RefCell::new(Vec::new()));
    let mut runner = wheel_forward_runner(
        &forwarded,
        App::new().mouse(false).scroll_wheel_multiplier(3),
    );

    assert!(runner.dispatch_mouse_scroll(
        MouseEvent {
            x: 2,
            y: 1,
            kind: MouseKind::ScrollUp,
            mods: KeyMods::default(),
        },
        1,
    ));

    // Forwarding is a passthrough of what the host sent; the child applies its own scroll step, so
    // scaling here would multiply the two together.
    let emitted = forwarded.borrow();
    assert_eq!(emitted.len(), 1);
    assert_eq!(emitted[0], b"\x1b[<64;3;2M".to_vec());
}

/// A wheel burst is reported where it turned, not where the pointer did what ended the burst.
#[cfg(feature = "terminal")]
#[test]
fn a_wheel_burst_keeps_its_place_in_the_cell_when_another_report_ends_it() {
    use crate::Mockup;
    use crate::host::HostPointerKind;
    use crate::widgets::{TerminalCellSize, TerminalScreen};

    let mut screen = TerminalScreen::new(3, 8, 0);
    screen.set_cell_size(TerminalCellSize::new(10, 20));
    screen.process_bytes(b"\x1b[?1000;1016h");
    let screen = Rc::new(RefCell::new(screen));
    let pixels = Rc::new(RefCell::new(Vec::new()));
    let component = || {
        let (screen, pixels) = (screen.clone(), pixels.clone());
        Mockup::new(move || {
            let pixels = pixels.clone();
            Terminal::new()
                .screen(screen.clone())
                .on_mouse_forward_event(Callback::new(move |event: crate::ForwardedMouseEvent| {
                    pixels.borrow_mut().push(event.pixel);
                }))
                .into()
        })
    };
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 8,
        h: 3,
    };
    let mut runner = AppRunner::new(App::new(), component(), ());
    init_runner(&mut runner, component(), viewport);

    let report = |kind, sub_cell| HostPointer {
        sub_cell: Some(sub_cell),
        ..HostPointer::new(kind, 1, 1)
    };
    let wheel = report(HostPointerKind::ScrollDown, (2, 3));
    let up = report(HostPointerKind::ScrollUp, (8, 9));
    let mut input = super::input_queue::tests::queue([wheel, up].map(HostEvent::Pointer));
    runner.mouse.sub_cell.set(wheel.sub_cell);
    let mut dirty = DirtyTracker::default();
    runner
        .handle_pointer(wheel, &mut input, &mut dirty)
        .expect("pointer");

    assert_eq!(*pixels.borrow(), [Some((12, 23)), Some((18, 29))]);
}

/// A terminal's own multiplier scales its scrollback only. A mouse-tracking child still gets one
/// wheel report per host tick, so the child's own scroll step is not multiplied by it.
#[cfg(feature = "terminal")]
#[test]
fn forwarded_wheel_ticks_ignore_terminal_scroll_wheel_multiplier() {
    let forwarded = Rc::new(RefCell::new(Vec::new()));
    let mut runner =
        wheel_forward_runner_with_multiplier(&forwarded, App::new().mouse(false), Some(3));

    assert!(runner.dispatch_mouse_scroll(
        MouseEvent {
            x: 2,
            y: 1,
            kind: MouseKind::ScrollUp,
            mods: KeyMods::default(),
        },
        1,
    ));

    let emitted = forwarded.borrow();
    assert_eq!(emitted.len(), 1);
    assert_eq!(emitted[0], b"\x1b[<64;3;2M".to_vec());
}

#[cfg(feature = "terminal")]
#[derive(Clone)]
struct TerminalLinkClickSmoke {
    snapshot: crate::widgets::TerminalRenderSnapshot,
    activated: Rc<RefCell<Vec<crate::widgets::TerminalLinkEvent>>>,
    forwarded: Rc<RefCell<Vec<Vec<u8>>>>,
    paths: Option<crate::widgets::TerminalPathFilter>,
}

#[cfg(feature = "terminal")]
impl Component for TerminalLinkClickSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        let activated = self.activated.clone();
        let forwarded = self.forwarded.clone();
        let mut terminal = Terminal::new();
        if let Some(paths) = self.paths.clone() {
            terminal = terminal.link_paths(paths);
        }
        terminal
            .snapshot(self.snapshot.clone())
            .width(Length::Flex(1))
            .height(Length::Flex(1))
            .on_link_activate(Callback::new(
                move |event: crate::widgets::TerminalLinkEvent| {
                    activated.borrow_mut().push(event);
                },
            ))
            .on_mouse_forward(Callback::new(move |bytes| {
                forwarded.borrow_mut().push(bytes);
            }))
            .into()
    }
}

#[cfg(feature = "terminal")]
fn terminal_link_snapshot(text: &str) -> crate::widgets::TerminalRenderSnapshot {
    crate::widgets::TerminalRenderSnapshot::from_parts(
        text,
        vec![vec![Span::new(text)]],
        0,
        0,
        true,
        crate::CaretShape::Block,
        true,
        1,
        0,
        0,
        crate::widgets::MouseModeState {
            mode: crate::widgets::MouseMode::Normal,
            encoding: crate::widgets::MouseEncoding::Sgr,
            focus_events_enabled: false,
        },
        crate::widgets::TerminalKeyModes::default(),
    )
}

#[cfg(feature = "terminal")]
fn terminal_link_backend(
    snapshot: crate::widgets::TerminalRenderSnapshot,
    activated: &Rc<RefCell<Vec<crate::widgets::TerminalLinkEvent>>>,
    forwarded: &Rc<RefCell<Vec<Vec<u8>>>>,
) -> crate::TestBackend<TerminalLinkClickSmoke> {
    terminal_link_backend_with(TerminalLinkClickSmoke {
        snapshot,
        activated: activated.clone(),
        forwarded: forwarded.clone(),
        paths: None,
    })
}

#[cfg(feature = "terminal")]
fn terminal_link_backend_with(
    component: TerminalLinkClickSmoke,
) -> crate::TestBackend<TerminalLinkClickSmoke> {
    let mut backend = crate::TestBackend::new(component);
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 3,
    });
    backend.render();
    backend
}

#[cfg(feature = "terminal")]
fn send_left_mouse(
    backend: &mut crate::TestBackend<TerminalLinkClickSmoke>,
    x: u16,
    kind: MouseKind,
    mods: KeyMods,
) {
    backend
        .send_mouse(MouseEvent {
            x,
            y: 0,
            kind,
            mods,
        })
        .expect("mouse dispatch");
}

#[cfg(feature = "terminal")]
#[test]
fn ctrl_click_activates_plain_terminal_urls_before_mouse_forwarding() {
    let activated = Rc::new(RefCell::new(Vec::new()));
    let forwarded = Rc::new(RefCell::new(Vec::new()));
    let mut backend = terminal_link_backend(
        terminal_link_snapshot("open https://example.com/docs"),
        &activated,
        &forwarded,
    );

    send_left_mouse(
        &mut backend,
        10,
        MouseKind::Down(MouseButton::Left),
        KeyMods::CTRL,
    );
    send_left_mouse(
        &mut backend,
        10,
        MouseKind::Up(MouseButton::Left),
        KeyMods::NONE,
    );

    assert_eq!(
        activated.borrow().as_slice(),
        &[crate::widgets::TerminalLinkEvent {
            uri: Arc::from("https://example.com/docs"),
            kind: crate::widgets::TerminalLinkKind::Url,
            row: 0,
            col: 10,
        }]
    );
    assert!(
        forwarded.borrow().is_empty(),
        "a tracking child must receive neither half of an activated host link click"
    );
}

#[cfg(feature = "terminal")]
#[test]
fn activation_modifiers_hover_only_the_terminal_link_under_the_pointer() {
    let activated = Rc::new(RefCell::new(Vec::new()));
    let forwarded = Rc::new(RefCell::new(Vec::new()));
    let mut backend = terminal_link_backend(
        terminal_link_snapshot("open https://example.com"),
        &activated,
        &forwarded,
    );

    send_left_mouse(&mut backend, 10, MouseKind::Moved, KeyMods::CTRL);
    let hovered = backend.capture_frame();
    assert!(
        (5..24).all(|col| hovered.cell(col, 0).modifiers.underline.is_some()),
        "the complete detected URL is underlined"
    );
    assert!(
        hovered.cell(4, 0).modifiers.underline.is_none(),
        "text outside the link keeps its original style"
    );

    send_left_mouse(&mut backend, 10, MouseKind::Moved, KeyMods::NONE);
    let cleared = backend.capture_frame();
    assert!(
        (5..24).all(|col| cleared.cell(col, 0).modifiers.underline.is_none()),
        "moving without the activation modifiers clears the link hover"
    );
}

#[cfg(feature = "terminal")]
#[test]
fn terminal_link_hover_requests_native_pointer_motion_reports() {
    let component = TerminalLinkClickSmoke {
        snapshot: terminal_link_snapshot("https://example.com"),
        activated: Rc::new(RefCell::new(Vec::new())),
        forwarded: Rc::new(RefCell::new(Vec::new())),
        paths: None,
    };
    let mut runner = AppRunner::new(App::new().dismiss_hover_on_key(true), component.clone(), ());
    init_runner(
        &mut runner,
        component,
        Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 3,
        },
    );

    assert!(
        runner.needs_mouse_motion(),
        "an activatable terminal link must enable host all-motion reporting"
    );

    runner.mouse.last_mouse.set(Some((10, 0)));
    assert!(runner.refresh_terminal_link_hover_at_pointer(KeyMods::CTRL));
    let terminal = runner
        .core
        .tree
        .iter()
        .find_map(|node| match &node.kind {
            NodeKind::Terminal(terminal) => Some(terminal),
            _ => None,
        })
        .expect("terminal widget");
    assert_eq!(
        terminal.link_hover.as_ref().map(|hover| hover.uri.as_ref()),
        Some("https://example.com"),
        "pressing the modifier reuses the remembered pointer cell"
    );

    assert!(runner.refresh_terminal_link_hover_at_pointer(KeyMods::NONE));
    let terminal = runner
        .core
        .tree
        .iter()
        .find_map(|node| match &node.kind {
            NodeKind::Terminal(terminal) => Some(terminal),
            _ => None,
        })
        .expect("terminal widget");
    assert!(
        terminal.link_hover.is_none(),
        "releasing the modifier clears the remembered hover"
    );

    assert!(runner.refresh_terminal_link_hover_at_pointer(KeyMods::CTRL));
    runner.handle_key(
        KeyEvent::new(KeyCode::Down, KeyMods::NONE),
        &mut DirtyTracker::default(),
    );
    assert!(runner.mouse.terminal_link_hover.is_none());
    assert!(!runner.refresh_terminal_link_hover_at_pointer(KeyMods::CTRL));
    assert!(runner.mouse.terminal_link_hover.is_none());
}

#[cfg(feature = "terminal")]
#[test]
fn paths_are_links_only_when_the_filter_accepts_them() {
    let activated = Rc::new(RefCell::new(Vec::new()));
    let forwarded = Rc::new(RefCell::new(Vec::new()));
    let mut backend = terminal_link_backend_with(TerminalLinkClickSmoke {
        snapshot: terminal_link_snapshot("see src/main.rs:12:3 or docs/gone.md"),
        activated: activated.clone(),
        forwarded: forwarded.clone(),
        paths: Some(crate::widgets::TerminalPathFilter::new(|path| {
            path.starts_with("src/")
        })),
    });

    for x in [6, 30] {
        send_left_mouse(
            &mut backend,
            x,
            MouseKind::Down(MouseButton::Left),
            KeyMods::CTRL,
        );
        send_left_mouse(
            &mut backend,
            x,
            MouseKind::Up(MouseButton::Left),
            KeyMods::CTRL,
        );
    }

    assert_eq!(
        activated.borrow().as_slice(),
        &[crate::widgets::TerminalLinkEvent {
            uri: Arc::from("src/main.rs:12:3"),
            kind: crate::widgets::TerminalLinkKind::Path,
            row: 0,
            col: 6,
        }],
        "the rejected path is plain text"
    );
}

/// A terminal that switches to its second screen and path filter on its one message.
#[cfg(feature = "terminal")]
struct TerminalLinkSwitch {
    screens: [crate::widgets::TerminalRenderSnapshot; 2],
    accepts: [bool; 2],
    activated: Rc<RefCell<Vec<crate::widgets::TerminalLinkEvent>>>,
}

#[cfg(feature = "terminal")]
impl Component for TerminalLinkSwitch {
    type Message = ();
    type Properties = ();
    type State = usize;

    fn create_state(&self, _props: &Self::Properties) -> Self::State {
        0
    }

    fn update(&mut self, _msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        ctx.state = 1;
        Update::full()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let activated = self.activated.clone();
        let accept = self.accepts[ctx.state];
        // A new filter each render, as an application that builds it from current state does.
        Terminal::new()
            .snapshot(self.screens[ctx.state].clone())
            .link_paths(crate::widgets::TerminalPathFilter::new(move |_| accept))
            .on_link_activate(Callback::new(move |event| {
                activated.borrow_mut().push(event)
            }))
            .into()
    }
}

#[cfg(feature = "terminal")]
#[test]
fn a_path_link_follows_the_current_filter_and_kind() {
    let path = terminal_link_snapshot("src/main.rs");
    let hyperlink = path
        .clone()
        .with_hyperlinks(vec![crate::widgets::TerminalHyperlink::new(
            "src/main.rs",
            0,
            0..11,
        )]);
    let backend = |screens, accepts| {
        let mut backend = crate::TestBackend::new(TerminalLinkSwitch {
            screens,
            accepts,
            activated: Rc::new(RefCell::new(Vec::new())),
        });
        backend.set_viewport(Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 3,
        });
        backend.render();
        backend
    };
    let mouse = |backend: &mut crate::TestBackend<TerminalLinkSwitch>, kind| {
        backend
            .send_mouse(MouseEvent {
                x: 3,
                y: 0,
                kind,
                mods: KeyMods::CTRL,
            })
            .expect("mouse dispatch");
    };

    let mut rejected = backend([path.clone(), path], [true, false]);
    mouse(&mut rejected, MouseKind::Moved);
    assert!(
        rejected
            .capture_frame()
            .cell(3, 0)
            .modifiers
            .underline
            .is_some()
    );
    rejected.dispatch(()).expect("switch filters");
    rejected.render();
    assert!(
        rejected
            .capture_frame()
            .cell(3, 0)
            .modifiers
            .underline
            .is_none(),
        "a path the new filter rejects is no longer shown as a link"
    );

    let mut reclassified = backend(
        [hyperlink, terminal_link_snapshot("src/main.rs")],
        [true; 2],
    );
    mouse(&mut reclassified, MouseKind::Down(MouseButton::Left));
    reclassified.dispatch(()).expect("drop the hyperlink");
    reclassified.render();
    mouse(&mut reclassified, MouseKind::Up(MouseButton::Left));
    assert!(
        reclassified.component().activated.borrow().is_empty(),
        "a release on the same text as a path does not finish a press on a hyperlink"
    );
}

#[cfg(feature = "terminal")]
#[test]
fn terminal_link_activation_prefers_explicit_osc8_destinations() {
    let activated = Rc::new(RefCell::new(Vec::new()));
    let forwarded = Rc::new(RefCell::new(Vec::new()));
    let snapshot = terminal_link_snapshot("read docs").with_hyperlinks(vec![
        crate::widgets::TerminalHyperlink::new("https://example.com/hidden", 0, 5..9),
    ]);
    let mut backend = terminal_link_backend(snapshot, &activated, &forwarded);

    send_left_mouse(
        &mut backend,
        6,
        MouseKind::Down(MouseButton::Left),
        KeyMods::CTRL,
    );
    send_left_mouse(
        &mut backend,
        6,
        MouseKind::Up(MouseButton::Left),
        KeyMods::CTRL,
    );

    assert_eq!(
        activated.borrow()[0].uri.as_ref(),
        "https://example.com/hidden"
    );
    assert!(forwarded.borrow().is_empty());
}

#[cfg(feature = "terminal")]
#[test]
fn ordinary_terminal_clicks_forward_after_the_focus_gesture() {
    let activated = Rc::new(RefCell::new(Vec::new()));
    let forwarded = Rc::new(RefCell::new(Vec::new()));
    let mut backend = terminal_link_backend(
        terminal_link_snapshot("https://example.com"),
        &activated,
        &forwarded,
    );

    for (x, mods) in [(2, KeyMods::NONE), (30, KeyMods::CTRL)] {
        send_left_mouse(&mut backend, x, MouseKind::Down(MouseButton::Left), mods);
        send_left_mouse(&mut backend, x, MouseKind::Up(MouseButton::Left), mods);
    }

    assert!(activated.borrow().is_empty());
    assert_eq!(
        forwarded.borrow().len(),
        2,
        "the first click only focuses; both halves of the later ordinary click reach the child"
    );
}

#[cfg(feature = "terminal")]
fn scan_test_tags(line: &str, out: &mut Vec<std::ops::Range<usize>>) {
    let mut cursor = 0usize;
    while let Some(rel) = line[cursor..].find("tag:") {
        let start = cursor + rel;
        let rest = &line[start + 4..];
        let len = rest
            .bytes()
            .take_while(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
            .count();
        if len > 0 {
            out.push(start..start + 4 + len);
            cursor = start + 4 + len;
        } else {
            cursor = start + 4;
        }
    }
}

#[cfg(feature = "terminal")]
#[test]
fn custom_link_patterns_hover_and_activate_across_soft_wraps() {
    const TAG_ID: u16 = 7;

    struct WrappedPatternSmoke {
        activated: Rc<RefCell<Vec<crate::widgets::TerminalLinkEvent>>>,
        hovered: Rc<RefCell<Vec<Option<crate::widgets::TerminalLinkEvent>>>>,
    }

    impl Component for WrappedPatternSmoke {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}
        fn update(&mut self, _msg: (), _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }
        fn view(&self, _ctx: &Context<Self>) -> Element {
            let activated = self.activated.clone();
            let hovered = self.hovered.clone();
            let mut snapshot = crate::widgets::TerminalRenderSnapshot::from_parts(
                "see tag:al\npha-1 and https://example.com/tag:beta-2",
                vec![
                    vec![Span::new("see tag:al")],
                    vec![Span::new("pha-1 and https://example.com/tag:beta-2")],
                ],
                0,
                0,
                true,
                crate::CaretShape::Block,
                true,
                2,
                0,
                0,
                crate::widgets::MouseModeState::default(),
                crate::widgets::TerminalKeyModes::default(),
            );
            snapshot.wrapped_rows = Arc::from([true, false]);
            Terminal::new()
                .snapshot(snapshot)
                .width(Length::Flex(1))
                .height(Length::Flex(1))
                .link_pattern(TAG_ID, scan_test_tags)
                .on_link_hover(Callback::new(move |event| {
                    hovered.borrow_mut().push(event);
                }))
                .on_link_activate(Callback::new(move |event| {
                    activated.borrow_mut().push(event);
                }))
                .into()
        }
    }

    let activated = Rc::new(RefCell::new(Vec::new()));
    let hovered = Rc::new(RefCell::new(Vec::new()));
    let mut backend = crate::TestBackend::new(WrappedPatternSmoke {
        activated: activated.clone(),
        hovered: hovered.clone(),
    });
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 45,
        h: 3,
    });
    backend.render();

    // Hover the wrapped custom match on its second row: both wrapped segments must underline.
    backend
        .send_mouse(MouseEvent {
            x: 2,
            y: 1,
            kind: MouseKind::Moved,
            mods: KeyMods::CTRL,
        })
        .expect("hover wrapped custom link");
    let frame = backend.capture_frame();
    assert!(
        (4..10).all(|col| frame.cell(col, 0).modifiers.underline.is_some()),
        "first wrapped segment of custom match is underlined"
    );
    assert!(
        (0..5).all(|col| frame.cell(col, 1).modifiers.underline.is_some()),
        "second wrapped segment of custom match is underlined"
    );
    assert_eq!(hovered.borrow().len(), 1);
    assert_eq!(
        hovered.borrow()[0]
            .as_ref()
            .map(|e| (e.kind, e.uri.as_ref())),
        Some((
            crate::widgets::TerminalLinkKind::Custom(TAG_ID),
            "tag:alpha-1"
        ))
    );

    // Moving onto the first row of the same wrapped link must NOT re-fire on_link_hover.
    backend
        .send_mouse(MouseEvent {
            x: 5,
            y: 0,
            kind: MouseKind::Moved,
            mods: KeyMods::CTRL,
        })
        .expect("move within same wrapped link");
    assert_eq!(
        hovered.borrow().len(),
        1,
        "moving across cells of the same link must not fire on_link_hover again"
    );

    // Activate the wrapped custom link.
    for kind in [
        MouseKind::Down(MouseButton::Left),
        MouseKind::Up(MouseButton::Left),
    ] {
        backend
            .send_mouse(MouseEvent {
                x: 5,
                y: 0,
                kind,
                mods: KeyMods::CTRL,
            })
            .expect("activate custom link");
    }
    assert_eq!(
        activated.borrow().as_slice(),
        &[crate::widgets::TerminalLinkEvent {
            uri: Arc::from("tag:alpha-1"),
            kind: crate::widgets::TerminalLinkKind::Custom(TAG_ID),
            row: 0,
            col: 5,
        }]
    );

    // A built-in URL wins where a custom pattern overlaps inside it.
    backend
        .send_mouse(MouseEvent {
            x: 32,
            y: 1,
            kind: MouseKind::Moved,
            mods: KeyMods::CTRL,
        })
        .expect("hover overlapping url");
    assert_eq!(hovered.borrow().len(), 2);
    assert_eq!(
        hovered.borrow()[1]
            .as_ref()
            .map(|e| (e.kind, e.uri.as_ref())),
        Some((
            crate::widgets::TerminalLinkKind::Url,
            "https://example.com/tag:beta-2",
        ))
    );
}

#[cfg(feature = "terminal")]
#[test]
fn on_link_hover_deduplicates_survives_rebuild_and_clears_on_content_change() {
    const TAG_ID: u16 = 3;

    #[derive(Clone)]
    enum HoverMsg {
        Hover(Option<crate::widgets::TerminalLinkEvent>),
        ReplaceText(&'static str),
    }

    struct HoverLifecycleSmoke {
        events: Rc<RefCell<Vec<Option<crate::widgets::TerminalLinkEvent>>>>,
    }

    impl Component for HoverLifecycleSmoke {
        type Message = HoverMsg;
        type Properties = ();
        type State = &'static str;

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            "tag:one and tag:two"
        }

        fn update(&mut self, msg: HoverMsg, ctx: &mut Context<Self>) -> Update {
            match msg {
                HoverMsg::Hover(event) => {
                    self.events.borrow_mut().push(event);
                    // Trigger a full view rebuild on every hover transition to ensure inline
                    // pattern registration does not drop the active hover during reconciliation.
                    Update::render()
                }
                HoverMsg::ReplaceText(text) => {
                    ctx.state = text;
                    Update::render()
                }
            }
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            Terminal::new()
                .snapshot(terminal_link_snapshot(ctx.state))
                .width(Length::Flex(1))
                .height(Length::Flex(1))
                .link_pattern(TAG_ID, scan_test_tags)
                .on_link_hover(ctx.link().callback(HoverMsg::Hover))
                .into()
        }
    }

    let events = Rc::new(RefCell::new(Vec::new()));
    let mut backend = crate::TestBackend::new(HoverLifecycleSmoke {
        events: events.clone(),
    });
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 3,
    });
    backend.render();

    // Enter first link -> fires Some(tag:one) and survives the view() rebuild triggered by Hover.
    backend
        .send_mouse(MouseEvent {
            x: 1,
            y: 0,
            kind: MouseKind::Moved,
            mods: KeyMods::CTRL,
        })
        .expect("enter first link");
    backend
        .send_mouse(MouseEvent {
            x: 4,
            y: 0,
            kind: MouseKind::Moved,
            mods: KeyMods::CTRL,
        })
        .expect("move within first link");
    assert_eq!(events.borrow().len(), 1);
    assert_eq!(
        events.borrow()[0].as_ref().map(|e| e.uri.as_ref()),
        Some("tag:one")
    );

    // Move directly to second link -> fires Some(tag:two) with no spurious None in between.
    backend
        .send_mouse(MouseEvent {
            x: 14,
            y: 0,
            kind: MouseKind::Moved,
            mods: KeyMods::CTRL,
        })
        .expect("switch to second link");
    assert_eq!(events.borrow().len(), 2);
    assert_eq!(
        events.borrow()[1].as_ref().map(|e| e.uri.as_ref()),
        Some("tag:two")
    );

    // Replacing terminal text clears the hovered link and notifies None.
    backend
        .dispatch(HoverMsg::ReplaceText("nothing here"))
        .expect("replace text");
    backend.pump().expect("drain hover leave");
    assert_eq!(events.borrow().len(), 3);
    assert!(events.borrow()[2].is_none());
}

#[cfg(feature = "terminal")]
#[test]
fn terminal_link_hover_survives_unrelated_live_output_and_ends_when_link_changes() {
    const TAG_ID: u16 = 4;

    struct LiveScreenHoverSmoke {
        screen: crate::widgets::TerminalScreenHandle,
        events: Rc<RefCell<Vec<Option<crate::widgets::TerminalLinkEvent>>>>,
    }

    impl Component for LiveScreenHoverSmoke {
        type Message = Option<crate::widgets::TerminalLinkEvent>;
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn update(&mut self, msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            self.events.borrow_mut().push(msg);
            Update::none()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            Terminal::new()
                .screen(self.screen.clone())
                .width(Length::Flex(1))
                .height(Length::Flex(1))
                .link_pattern(TAG_ID, scan_test_tags)
                .on_link_hover(ctx.link().callback(|event| event))
                .into()
        }
    }

    let mut raw = crate::widgets::TerminalScreen::new(4, 40, 32);
    raw.process_bytes(b"see tag:one\r\nidle");
    let screen_rc = Rc::new(RefCell::new(raw));
    let screen = crate::widgets::TerminalScreenHandle::new(screen_rc.clone());
    let events = Rc::new(RefCell::new(Vec::new()));
    let mut backend = crate::TestBackend::new(LiveScreenHoverSmoke {
        screen,
        events: events.clone(),
    });
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 4,
    });
    backend.render();

    // Hover `tag:one` on row 0.
    backend
        .send_mouse(MouseEvent {
            x: 6,
            y: 0,
            kind: MouseKind::Moved,
            mods: KeyMods::CTRL,
        })
        .expect("hover link");
    assert_eq!(events.borrow().len(), 1);
    assert_eq!(
        events.borrow()[0].as_ref().map(|e| e.uri.as_ref()),
        Some("tag:one")
    );
    assert!(
        (4..11).all(|col| backend
            .capture_frame()
            .cell(col, 0)
            .modifiers
            .underline
            .is_some()),
        "hovered link is underlined"
    );

    // Stream unrelated output on row 1: hover must remain active with no transition.
    screen_rc
        .borrow_mut()
        .process_bytes(b"\x1b[2;1Hstreaming output...");
    assert!(backend.refresh_live_terminals());
    backend.pump().expect("pump after unrelated output");
    assert_eq!(
        events.borrow().len(),
        1,
        "unrelated terminal output must not emit a hover transition"
    );
    assert!(
        (4..11).all(|col| backend
            .capture_frame()
            .cell(col, 0)
            .modifiers
            .underline
            .is_some()),
        "hovered link stays underlined across unrelated live output"
    );

    // Replace the hovered link with a different link under the stationary pointer: Some(a) -> Some(b).
    screen_rc
        .borrow_mut()
        .process_bytes(b"\x1b[1;1Hsee tag:two   ");
    assert!(backend.refresh_live_terminals());
    backend.pump().expect("pump after link replacement");
    assert_eq!(events.borrow().len(), 2);
    assert_eq!(
        events.borrow()[1].as_ref().map(|e| e.uri.as_ref()),
        Some("tag:two")
    );

    // Overwrite row 0 so nothing matches at the pointer: hover must end.
    screen_rc
        .borrow_mut()
        .process_bytes(b"\x1b[1;1Hplain text    ");
    assert!(backend.refresh_live_terminals());
    backend.pump().expect("pump after link removal");
    assert_eq!(events.borrow().len(), 3);
    assert!(events.borrow()[2].is_none());
    assert!(
        (4..11).all(|col| backend
            .capture_frame()
            .cell(col, 0)
            .modifiers
            .underline
            .is_none()),
        "underline clears when the hovered link disappears"
    );
}

#[cfg(feature = "terminal")]
#[test]
fn terminal_link_hover_ends_when_layout_moves_terminal_or_overlay_covers_pointer() {
    const TAG_ID: u16 = 5;

    #[derive(Clone)]
    enum LayoutMsg {
        Hover(Option<crate::widgets::TerminalLinkEvent>),
        SetTopOffset(u16),
        SetModal(bool),
    }

    struct LayoutHoverSmoke {
        events: Rc<RefCell<Vec<Option<crate::widgets::TerminalLinkEvent>>>>,
    }

    struct LayoutHoverState {
        top_offset: u16,
        modal_open: bool,
    }

    impl Component for LayoutHoverSmoke {
        type Message = LayoutMsg;
        type Properties = ();
        type State = LayoutHoverState;

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            LayoutHoverState {
                top_offset: 0,
                modal_open: false,
            }
        }

        fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
            match msg {
                LayoutMsg::Hover(event) => {
                    self.events.borrow_mut().push(event);
                    Update::none()
                }
                LayoutMsg::SetTopOffset(offset) => {
                    ctx.state.top_offset = offset;
                    Update::full()
                }
                LayoutMsg::SetModal(open) => {
                    ctx.state.modal_open = open;
                    Update::full()
                }
            }
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            let mut stack = VStack::new().width(Length::Flex(1)).height(Length::Flex(1));
            if ctx.state.top_offset > 0 {
                stack = stack.child(Text::new("header").height(Length::Px(ctx.state.top_offset)));
            }
            stack = stack.child(
                Terminal::new()
                    .snapshot(terminal_link_snapshot("see tag:one"))
                    .width(Length::Flex(1))
                    .height(Length::Flex(1))
                    .link_pattern(TAG_ID, scan_test_tags)
                    .on_link_hover(ctx.link().callback(LayoutMsg::Hover)),
            );
            if ctx.state.modal_open {
                let modal = crate::widgets::Modal::new()
                    .title("Blocking")
                    .child(Text::new("dialog body"));
                crate::widgets::ZStack::new()
                    .child(stack)
                    .child(modal)
                    .into()
            } else {
                stack.into()
            }
        }
    }

    let events = Rc::new(RefCell::new(Vec::new()));
    let mut backend = crate::TestBackend::new(LayoutHoverSmoke {
        events: events.clone(),
    });
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 8,
    });
    backend.render();

    // Hover `tag:one` at (6, 0).
    backend
        .send_mouse(MouseEvent {
            x: 6,
            y: 0,
            kind: MouseKind::Moved,
            mods: KeyMods::CTRL,
        })
        .expect("hover link");
    assert_eq!(events.borrow().len(), 1);
    assert_eq!(
        events.borrow()[0].as_ref().map(|e| e.uri.as_ref()),
        Some("tag:one")
    );

    // Shifting the terminal down moves the link off (6, 0): hover must end immediately.
    backend
        .dispatch(LayoutMsg::SetTopOffset(2))
        .expect("shift terminal down");
    backend.pump().expect("drain hover leave after shift");
    assert_eq!(events.borrow().len(), 2);
    assert!(events.borrow()[1].is_none());
    assert!(
        (4..11).all(|col| backend
            .capture_frame()
            .cell(col, 2)
            .modifiers
            .underline
            .is_none()),
        "shifted link is no longer underlined"
    );

    // Shift back and hover again, then open a modal covering the viewport: hover must end.
    backend
        .dispatch(LayoutMsg::SetTopOffset(0))
        .expect("shift terminal back");
    backend
        .pump()
        .expect("drain hover re-entry after shift back");
    assert_eq!(events.borrow().len(), 3);
    assert_eq!(
        events.borrow()[2].as_ref().map(|e| e.uri.as_ref()),
        Some("tag:one")
    );

    backend
        .dispatch(LayoutMsg::SetModal(true))
        .expect("open modal overlay");
    backend.pump().expect("drain hover leave under modal");
    assert_eq!(events.borrow().len(), 4);
    assert!(events.borrow()[3].is_none());
}

#[cfg(feature = "terminal")]
#[test]
fn terminal_link_hover_syncs_modifiers_from_wheel_and_click_reports() {
    const TAG_ID: u16 = 6;

    #[derive(Clone)]
    enum ScrollHoverMsg {
        Hover(Option<crate::widgets::TerminalLinkEvent>),
        ScrollTo(usize),
    }

    #[derive(Clone)]
    struct ScrollHoverSmoke {
        screen: Rc<RefCell<crate::widgets::TerminalScreen>>,
        events: Rc<RefCell<Vec<Option<crate::widgets::TerminalLinkEvent>>>>,
    }

    impl Component for ScrollHoverSmoke {
        type Message = ScrollHoverMsg;
        type Properties = ();
        type State = usize;

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            0
        }

        fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
            match msg {
                ScrollHoverMsg::Hover(event) => {
                    self.events.borrow_mut().push(event);
                    Update::none()
                }
                ScrollHoverMsg::ScrollTo(offset) => {
                    self.screen.borrow_mut().set_scrollback(offset);
                    ctx.state = offset;
                    Update::full()
                }
            }
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            let snapshot = self.screen.borrow_mut().render_snapshot();
            Terminal::new()
                .snapshot(snapshot)
                .width(Length::Flex(1))
                .height(Length::Flex(1))
                .scroll_wheel(true)
                .scroll_wheel_multiplier(1)
                .link_pattern(TAG_ID, scan_test_tags)
                .on_scroll_to(ctx.link().callback(ScrollHoverMsg::ScrollTo))
                .on_link_hover(ctx.link().callback(ScrollHoverMsg::Hover))
                .into()
        }
    }

    let viewport = Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 2,
    };
    let screen = Rc::new(RefCell::new(crate::widgets::TerminalScreen::new(2, 40, 20)));
    screen
        .borrow_mut()
        .process_bytes(b"see tag:old\r\nsee tag:mid\r\nsee tag:now");
    let events = Rc::new(RefCell::new(Vec::new()));
    let mut backend = crate::TestBackend::new(ScrollHoverSmoke {
        screen: screen.clone(),
        events: events.clone(),
    });
    backend.set_viewport(viewport);
    backend.render();

    let terminal_hover_uri = |backend: &crate::TestBackend<ScrollHoverSmoke>| {
        backend
            .runner
            .core
            .tree
            .iter()
            .find_map(|node| match &node.kind {
                NodeKind::Terminal(term) => term.link_hover.as_ref().map(|h| h.uri.to_string()),
                _ => None,
            })
    };

    // 1. Ctrl-hover `tag:mid` on row 0 (top visible row before scrolling up).
    assert!(backend.runner.dispatch_mouse(MouseEvent {
        x: 6,
        y: 0,
        kind: MouseKind::Moved,
        mods: KeyMods::CTRL,
    }));
    backend.pump().expect("pump initial hover");
    assert_eq!(terminal_hover_uri(&backend).as_deref(), Some("tag:mid"));
    assert_eq!(backend.runner.mouse.last_pointer_mods, KeyMods::CTRL);
    assert_eq!(events.borrow().len(), 1);

    // 2. Release Ctrl without moving (no standalone modifier key event) and scroll up normally.
    let level = backend.runner.dispatch_wheel(
        MouseEvent {
            x: 6,
            y: 0,
            kind: MouseKind::ScrollUp,
            mods: KeyMods::NONE,
        },
        crate::app::input::mouse::Wheel::notches(1),
    );
    assert_eq!(level, DirtyLevel::PaintOnly);
    assert_eq!(backend.runner.mouse.last_pointer_mods, KeyMods::NONE);
    assert_eq!(terminal_hover_uri(&backend), None);

    // Pump on_scroll_to + re-render so `tag:old` scrolls into row 0 under the pointer.
    backend.pump().expect("pump scroll and hover leave");
    backend.render();
    backend.pump().expect("pump after scroll settle");
    assert_eq!(
        terminal_hover_uri(&backend),
        None,
        "scrolling after releasing Ctrl must not highlight links scrolling under the pointer"
    );
    assert_eq!(events.borrow().len(), 2);
    assert!(events.borrow()[1].is_none());
    assert!(
        (4..11).all(|col| backend
            .capture_frame()
            .cell(col, 0)
            .modifiers
            .underline
            .is_none()),
        "scrolled-in link must not be underlined when Ctrl was released"
    );

    // 3. Re-acquire Ctrl-hover on `tag:old` at the top of scrollback, then scroll up again with
    //    NONE (scroll itself is a no-op, but clearing link hover must still request a repaint).
    assert!(backend.runner.dispatch_mouse(MouseEvent {
        x: 6,
        y: 0,
        kind: MouseKind::Moved,
        mods: KeyMods::CTRL,
    }));
    backend.pump().expect("pump re-hover");
    assert_eq!(terminal_hover_uri(&backend).as_deref(), Some("tag:old"));

    let noop_scroll_level = backend.runner.dispatch_wheel(
        MouseEvent {
            x: 6,
            y: 0,
            kind: MouseKind::ScrollUp,
            mods: KeyMods::NONE,
        },
        crate::app::input::mouse::Wheel::notches(1),
    );
    assert_eq!(
        noop_scroll_level,
        DirtyLevel::PaintOnly,
        "clearing hover from a no-op wheel report must still schedule a repaint"
    );
    assert_eq!(terminal_hover_uri(&backend), None);
    backend.pump().expect("pump leave after no-op scroll");
    assert_eq!(events.borrow().len(), 4);
    assert!(events.borrow()[3].is_none());

    // 4. Ctrl-hover again, release Ctrl without moving, then click normally via dispatch_mouse.
    assert!(backend.runner.dispatch_mouse(MouseEvent {
        x: 6,
        y: 0,
        kind: MouseKind::Moved,
        mods: KeyMods::CTRL,
    }));
    backend.pump().expect("pump hover before click");
    assert_eq!(terminal_hover_uri(&backend).as_deref(), Some("tag:old"));

    assert!(backend.runner.dispatch_mouse(MouseEvent {
        x: 6,
        y: 0,
        kind: MouseKind::Down(MouseButton::Left),
        mods: KeyMods::NONE,
    }));
    backend.pump().expect("pump leave after click");
    assert_eq!(backend.runner.mouse.last_pointer_mods, KeyMods::NONE);
    assert_eq!(terminal_hover_uri(&backend), None);
    assert_eq!(events.borrow().len(), 6);
    assert!(events.borrow()[5].is_none());
}

#[cfg(feature = "terminal")]
struct ControlledTerminalSelectionSmoke {
    selection: crate::widgets::TerminalSelection,
    events: Rc<RefCell<Vec<crate::widgets::TerminalSelectionEvent>>>,
}

#[cfg(feature = "terminal")]
impl Component for ControlledTerminalSelectionSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        let events = self.events.clone();
        Terminal::new()
            .content("one two three four")
            .focusable(true)
            .border(false)
            .padding(0)
            .scrollbar(false)
            .width(Length::Flex(1))
            .height(Length::Flex(1))
            .selection(Some(self.selection))
            .on_selection(Callback::new(
                move |event: crate::widgets::TerminalSelectionEvent| {
                    events.borrow_mut().push(event);
                },
            ))
            .into()
    }
}

/// A controlled selection is whatever the parent last rendered (a copy-mode cursor cell, say),
/// so a drag must grow from where the button went down and report the pointer on each event.
#[cfg(feature = "terminal")]
#[test]
fn controlled_terminal_drag_anchors_at_the_press_and_reports_the_pointer() {
    use crate::widgets::{TerminalPos, TerminalSelection};

    let events = Rc::new(RefCell::new(Vec::new()));
    let rendered = TerminalSelection {
        anchor: TerminalPos { line: 0, col: 0 },
        cursor: TerminalPos { line: 0, col: 2 },
    };
    let component = || ControlledTerminalSelectionSmoke {
        selection: rendered,
        events: events.clone(),
    };
    let mut runner = AppRunner::new(App::new().mouse(false), component(), ());
    init_runner(
        &mut runner,
        component(),
        Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 3,
        },
    );

    for (x, kind) in [
        (8, MouseKind::Down(MouseButton::Left)),
        (4, MouseKind::Drag(MouseButton::Left)),
        (4, MouseKind::Up(MouseButton::Left)),
    ] {
        runner.dispatch_mouse(MouseEvent {
            x,
            y: 0,
            kind,
            mods: KeyMods::NONE,
        });
    }

    let events = events.borrow();
    let press = events.first().expect("press event");
    assert_eq!(press.selection, None);
    assert_eq!(press.pointer, Some(TerminalPos { line: 0, col: 8 }));
    let drag = events.last().expect("drag event");
    assert_eq!(
        drag.selection,
        Some(TerminalSelection {
            anchor: TerminalPos { line: 0, col: 8 },
            cursor: TerminalPos { line: 0, col: 4 },
        }),
        "events: {events:?}"
    );
    assert_eq!(drag.pointer, Some(TerminalPos { line: 0, col: 4 }));
}

/// A controlled terminal rendering a copy-mode cursor cell at column 8, as `[8, 9)`.
#[cfg(feature = "terminal")]
fn copy_cursor_runner(
    app: App,
    events: &Rc<RefCell<Vec<crate::widgets::TerminalSelectionEvent>>>,
) -> AppRunner<ControlledTerminalSelectionSmoke> {
    use crate::widgets::{TerminalPos, TerminalSelection};

    let component = || ControlledTerminalSelectionSmoke {
        selection: TerminalSelection {
            anchor: TerminalPos { line: 0, col: 8 },
            cursor: TerminalPos { line: 0, col: 9 },
        },
        events: events.clone(),
    };
    let mut runner = AppRunner::new(app, component(), ());
    init_runner(
        &mut runner,
        component(),
        Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 3,
        },
    );
    runner
}

#[cfg(feature = "terminal")]
fn left_mouse_at(
    runner: &mut AppRunner<ControlledTerminalSelectionSmoke>,
    x: u16,
    kind: MouseKind,
) {
    runner.dispatch_mouse(MouseEvent {
        x,
        y: 0,
        kind,
        mods: KeyMods::NONE,
    });
}

/// The rendered cursor cell is parent state, not a selection the mouse made: a click that only
/// moves the cursor must not copy it, while a real drag still does.
#[cfg(feature = "terminal")]
#[test]
fn controlled_terminal_click_does_not_copy_the_rendered_selection() {
    let writes = Rc::new(RefCell::new(Vec::new()));
    let events = Rc::new(RefCell::new(Vec::new()));
    let app = App::new()
        .mouse(false)
        .clipboard_provider(RecordingClipboardProvider {
            writes: writes.clone(),
        });
    let mut runner = copy_cursor_runner(app, &events);
    runner.core.ctx.set_clipboard_config(ClipboardConfig {
        copy_on_mouse_select: crate::CopyOnSelect::Clipboard,
        ..ClipboardConfig::default()
    });
    runner.sync_clipboard_config();

    left_mouse_at(&mut runner, 8, MouseKind::Down(MouseButton::Left));
    left_mouse_at(&mut runner, 8, MouseKind::Up(MouseButton::Left));
    assert!(
        writes.borrow().is_empty(),
        "a click copied {:?}",
        writes.borrow()
    );

    left_mouse_at(&mut runner, 8, MouseKind::Down(MouseButton::Left));
    left_mouse_at(&mut runner, 12, MouseKind::Drag(MouseButton::Left));
    left_mouse_at(&mut runner, 12, MouseKind::Up(MouseButton::Left));
    // The parent still renders `[8, 9)` ("t"); release copies what the drag selected.
    assert_eq!(writes.borrow().as_slice(), ["thre"]);

    // A double-click selects the word under the pointer and copies it the same way.
    writes.borrow_mut().clear();
    for kind in [
        MouseKind::Down(MouseButton::Left),
        MouseKind::Up(MouseButton::Left),
    ] {
        left_mouse_at(&mut runner, 10, kind);
    }
    writes.borrow_mut().clear();
    for kind in [
        MouseKind::Down(MouseButton::Left),
        MouseKind::Up(MouseButton::Left),
    ] {
        left_mouse_at(&mut runner, 10, kind);
    }
    assert_eq!(writes.borrow().as_slice(), ["three"]);
}

/// The copy flash follows the copied range, not the parent's `[8, 9)`, and a ranged flash leaves
/// that unrelated parent selection alone even when copies clear their selection.
#[cfg(feature = "terminal")]
#[test]
fn controlled_terminal_drag_flashes_the_copied_range() {
    use crate::utils::{GridPos, GridSelection};

    for clear_selection in [false, true] {
        let events = Rc::new(RefCell::new(Vec::new()));
        let app = App::new()
            .mouse(false)
            .clipboard_provider(RecordingClipboardProvider {
                writes: Rc::new(RefCell::new(Vec::new())),
            });
        let mut runner = copy_cursor_runner(app, &events);
        runner.core.ctx.set_clipboard_config(ClipboardConfig {
            copy_on_mouse_select: crate::CopyOnSelect::Clipboard,
            copy_feedback: crate::clipboard::CopyFeedback::new(
                crate::clipboard::CopyFeedbackEffect::Pulse,
            )
            .on_select(true)
            .clear_selection(clear_selection),
            ..ClipboardConfig::default()
        });
        runner.sync_clipboard_config();
        let terminal = runner
            .core
            .tree
            .iter()
            .find(|node| matches!(node.kind, NodeKind::Terminal(_)))
            .map(|node| node.id)
            .expect("terminal node");

        left_mouse_at(&mut runner, 8, MouseKind::Down(MouseButton::Left));
        left_mouse_at(&mut runner, 12, MouseKind::Drag(MouseButton::Left));
        left_mouse_at(&mut runner, 12, MouseKind::Up(MouseButton::Left));

        let range = runner
            .copy_feedback
            .active_range(terminal)
            .unwrap_or_else(|| panic!("a ranged flash (clear_selection: {clear_selection})"));
        assert_eq!(
            range.selection,
            GridSelection {
                anchor: GridPos { row: 0, col: 8 },
                cursor: GridPos { row: 0, col: 12 },
            },
            "clear_selection: {clear_selection}"
        );
    }
}

/// Dragging one cell right from the cursor proposes exactly the cell the parent already renders;
/// that is still a new selection and must be reported.
#[cfg(feature = "terminal")]
#[test]
fn controlled_terminal_reports_a_drag_matching_the_rendered_selection() {
    use crate::widgets::{TerminalPos, TerminalSelection};

    let events = Rc::new(RefCell::new(Vec::new()));
    let mut runner = copy_cursor_runner(App::new().mouse(false), &events);

    left_mouse_at(&mut runner, 8, MouseKind::Down(MouseButton::Left));
    left_mouse_at(&mut runner, 9, MouseKind::Drag(MouseButton::Left));

    let events = events.borrow();
    assert_eq!(
        events.last().and_then(|event| event.selection),
        Some(TerminalSelection {
            anchor: TerminalPos { line: 0, col: 8 },
            cursor: TerminalPos { line: 0, col: 9 },
        }),
        "events: {events:?}"
    );
}

#[cfg(feature = "terminal")]
#[test]
fn dragging_cancels_terminal_link_activation_without_leaking_to_the_child() {
    let activated = Rc::new(RefCell::new(Vec::new()));
    let forwarded = Rc::new(RefCell::new(Vec::new()));
    let mut backend = terminal_link_backend(
        terminal_link_snapshot("https://example.com"),
        &activated,
        &forwarded,
    );

    send_left_mouse(
        &mut backend,
        2,
        MouseKind::Down(MouseButton::Left),
        KeyMods::CTRL,
    );
    send_left_mouse(
        &mut backend,
        8,
        MouseKind::Drag(MouseButton::Left),
        KeyMods::CTRL,
    );
    send_left_mouse(
        &mut backend,
        2,
        MouseKind::Up(MouseButton::Left),
        KeyMods::CTRL,
    );

    assert!(activated.borrow().is_empty());
    assert!(forwarded.borrow().is_empty());
}

/// End-to-end check of a tmux-style leader model:
/// `AppCommandsFirst` + `AppCommandsThenTerminal` + the default
/// `SwallowPrefixReplayCurrent`. The leader prefix is swallowed, a completing key runs the
/// command, a mismatching key is replayed to the PTY while the prefix is dropped, and plain typing
/// reaches the PTY untouched.
#[cfg(feature = "terminal")]
#[test]
fn mux_leader_chord_model_matches_prefix_semantics() {
    let terminal_keys = Rc::new(RefCell::new(Vec::new()));
    let detached = Rc::new(Cell::new(0u32));
    let app = App::new()
        .mouse(false)
        .key_dispatch_policy(crate::KeyDispatchPolicy::AppCommandsFirst)
        .terminal_key_policy(crate::TerminalKeyPolicy::AppCommandsThenTerminal);
    let mut backend = crate::TestBackend::new_with_app(
        app,
        TerminalKeyPolicySmoke {
            keys: terminal_keys.clone(),
        },
        (),
    );
    backend.runner.core.ctx.command_registry().register(
        crate::CommandEntry::builder("mux.detach")
            .shortcut(crate::KeyBinding::from_str("ctrl-a d").expect("binding"))
            .handler(Callback::new({
                let detached = detached.clone();
                move |_| detached.set(detached.get() + 1)
            }))
            .build(),
    );
    let terminal_id = backend
        .runner
        .core
        .tree
        .iter()
        .find_map(|node| matches!(node.kind, NodeKind::Terminal(_)).then_some(node.id))
        .expect("terminal widget");
    backend.set_focused(terminal_id);

    let plain = |ch: char| KeyEvent::new(KeyCode::Char(ch), KeyMods::default());

    // Completed leader chord runs the command; nothing leaks to the PTY.
    backend.send_key(ctrl_char('a')).expect("prefix");
    backend.send_key(plain('d')).expect("completion");
    assert_eq!(detached.get(), 1, "ctrl-a d should run mux.detach");
    assert!(
        terminal_keys.borrow().is_empty(),
        "leader chord must not leak keys to the PTY"
    );

    // Mismatch replays only the current key to the PTY; prefix is dropped.
    backend.send_key(ctrl_char('a')).expect("prefix");
    backend.send_key(plain('x')).expect("mismatch");
    assert_eq!(detached.get(), 1, "mismatch must not run the command");
    assert_eq!(
        terminal_keys.borrow().as_slice(),
        &[plain('x')],
        "mismatch forwards current key only, prefix swallowed"
    );

    // Plain typing flows straight to the PTY.
    terminal_keys.borrow_mut().clear();
    backend.send_key(plain('l')).expect("plain");
    backend.send_key(plain('s')).expect("plain");
    assert_eq!(
        terminal_keys.borrow().as_slice(),
        &[plain('l'), plain('s')],
        "plain keys reach the PTY untouched"
    );
}

#[cfg(feature = "terminal")]
fn ctrl_shift_char(ch: char) -> KeyEvent {
    KeyEvent::new(
        KeyCode::Char(ch),
        KeyMods {
            ctrl: true,
            shift: true,
            ..KeyMods::default()
        },
    )
}

#[cfg(feature = "terminal")]
struct StaticReadClipboardProvider(&'static str);

#[cfg(feature = "terminal")]
impl ClipboardProvider for StaticReadClipboardProvider {
    fn read_clipboard_text(&mut self) -> Result<String, ClipboardError> {
        Ok(self.0.to_string())
    }

    fn write_clipboard_text(&mut self, _text: &str) -> Result<(), ClipboardError> {
        Ok(())
    }
}

#[cfg(feature = "terminal")]
struct ClassifiedClipboardProvider {
    content: crate::ClipboardPasteContent,
    text_fallback: Option<&'static str>,
}

#[cfg(feature = "terminal")]
impl ClipboardProvider for ClassifiedClipboardProvider {
    fn read_clipboard_text(&mut self) -> Result<String, ClipboardError> {
        self.text_fallback.map(str::to_string).ok_or_else(|| {
            ClipboardError::provider(
                crate::clipboard::error::ClipboardOperation::ReadClipboard,
                "text representation unavailable",
            )
        })
    }

    fn write_clipboard_text(&mut self, _text: &str) -> Result<(), ClipboardError> {
        Ok(())
    }

    fn read_terminal_paste(&mut self) -> Result<crate::ClipboardPasteContent, ClipboardError> {
        Ok(self.content.clone())
    }
}

#[cfg(feature = "terminal")]
struct FailingClipboardProvider;

#[cfg(feature = "terminal")]
impl ClipboardProvider for FailingClipboardProvider {
    fn read_clipboard_text(&mut self) -> Result<String, ClipboardError> {
        Err(ClipboardError::provider(
            crate::clipboard::error::ClipboardOperation::ReadClipboard,
            "clipboard unavailable",
        ))
    }

    fn write_clipboard_text(&mut self, _text: &str) -> Result<(), ClipboardError> {
        Ok(())
    }
}

#[cfg(feature = "terminal")]
struct CapturedTerminalPasteSmoke {
    keys: Rc<RefCell<Vec<KeyEvent>>>,
    inputs: Rc<RefCell<Vec<crate::widgets::TerminalInputEvent>>>,
    behavior: crate::widgets::TerminalPasteShortcutBehavior,
    key_modes: crate::widgets::TerminalKeyModes,
}

#[cfg(feature = "terminal")]
impl Component for CapturedTerminalPasteSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        let keys = self.keys.clone();
        let inputs = self.inputs.clone();
        Terminal::new()
            .key_modes(self.key_modes)
            .paste_shortcut_behavior(self.behavior)
            .on_key(crate::callback::KeyHandler::new(move |key| {
                keys.borrow_mut().push(key);
                true
            }))
            .on_input(Callback::new(
                move |event: crate::widgets::TerminalInputEvent| {
                    inputs.borrow_mut().push(event);
                },
            ))
            .key("terminal")
    }
}

#[cfg(feature = "terminal")]
struct PasteDispatchResult {
    keys: Rc<RefCell<Vec<KeyEvent>>>,
    inputs: Rc<RefCell<Vec<crate::widgets::TerminalInputEvent>>>,
    command_hit: Rc<Cell<bool>>,
    errors: Rc<RefCell<Vec<ClipboardError>>>,
}

#[cfg(feature = "terminal")]
fn dispatch_ctrl_v(
    provider: impl ClipboardProvider + 'static,
    behavior: crate::widgets::TerminalPasteShortcutBehavior,
    key_modes: crate::widgets::TerminalKeyModes,
) -> PasteDispatchResult {
    let keys = Rc::new(RefCell::new(Vec::new()));
    let inputs = Rc::new(RefCell::new(Vec::new()));
    let command_hit = Rc::new(Cell::new(false));
    let errors = Rc::new(RefCell::new(Vec::new()));
    let app = App::new()
        .mouse(false)
        .terminal_key_policy(crate::TerminalKeyPolicy::AppCommandsThenTerminal)
        .clipboard_provider(provider)
        .clipboard_reporter({
            let errors = errors.clone();
            move |error| errors.borrow_mut().push(error)
        });
    let mut backend = crate::TestBackend::new_with_app(
        app,
        CapturedTerminalPasteSmoke {
            keys: keys.clone(),
            inputs: inputs.clone(),
            behavior,
            key_modes,
        },
        (),
    );
    backend.runner.core.ctx.command_registry().register(
        crate::CommandEntry::builder("mux.paste")
            .shortcut(crate::KeyBinding::from_str("ctrl-v").expect("binding"))
            .handler(Callback::new({
                let command_hit = command_hit.clone();
                move |_| command_hit.set(true)
            }))
            .build(),
    );
    let terminal_id = node_id_by_key(&backend.runner.core.tree, "terminal");
    backend.set_focused(terminal_id);
    assert!(backend.send_key(ctrl_char('v')).expect("send_key succeeds"));

    PasteDispatchResult {
        keys,
        inputs,
        command_hit,
        errors,
    }
}

#[cfg(feature = "terminal")]
struct TerminalDispatchSmoke {
    keys: Rc<RefCell<Vec<KeyEvent>>>,
    inputs: Rc<RefCell<Vec<crate::widgets::TerminalInputKind>>>,
}

#[cfg(feature = "terminal")]
impl Component for TerminalDispatchSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        let keys = self.keys.clone();
        let inputs = self.inputs.clone();
        Terminal::new()
            .focusable(true)
            .paste_shortcut_behavior(crate::widgets::TerminalPasteShortcutBehavior::Performable)
            .on_key(crate::callback::KeyHandler::new(move |key| {
                keys.borrow_mut().push(key);
                true
            }))
            .on_input(Callback::new(
                move |event: crate::widgets::TerminalInputEvent| {
                    inputs.borrow_mut().push(event.kind);
                },
            ))
            .key("terminal")
    }
}

#[cfg(feature = "terminal")]
fn set_terminal_selection<C: Component>(
    backend: &mut crate::TestBackend<C>,
    terminal_id: NodeId,
    line: &str,
    end_col: usize,
) {
    if let NodeKind::Terminal(term) = &mut backend.runner.core.tree.node_mut(terminal_id).kind {
        term.lines = vec![vec![Span::new(line)]].into();
        let mut selection =
            crate::widgets::TerminalSelection::new(crate::widgets::TerminalPos { line: 0, col: 0 });
        selection.extend_to(crate::widgets::TerminalPos {
            line: 0,
            col: end_col,
        });
        term.selection = Some(selection);
    }
}

#[cfg(feature = "terminal")]
#[test]
fn terminal_ctrl_c_with_selection_copies_before_app_command() {
    let command_hit = Rc::new(Cell::new(false));
    let keys = Rc::new(RefCell::new(Vec::new()));
    let inputs = Rc::new(RefCell::new(Vec::new()));
    let app = App::new()
        .mouse(false)
        .terminal_key_policy(crate::TerminalKeyPolicy::AppCommandsThenTerminal);
    let mut backend = crate::TestBackend::new_with_app(
        app,
        TerminalDispatchSmoke {
            keys: keys.clone(),
            inputs: inputs.clone(),
        },
        (),
    );
    backend.runner.core.ctx.command_registry().register(
        crate::CommandEntry::builder("mux.copy")
            .shortcut(crate::KeyBinding::from_str("ctrl-c").expect("binding"))
            .handler(Callback::new({
                let command_hit = command_hit.clone();
                move |_| command_hit.set(true)
            }))
            .build(),
    );
    let terminal_id = node_id_by_key(&backend.runner.core.tree, "terminal");
    set_terminal_selection(&mut backend, terminal_id, "hello", 5);
    backend.set_focused(terminal_id);

    assert!(backend.send_key(ctrl_char('c')).expect("send_key succeeds"));
    assert!(
        !command_hit.get(),
        "app command must not run when copy preflight applies"
    );
    assert!(
        keys.borrow().is_empty(),
        "terminal on_key must not receive ctrl-c"
    );
}

/// Keys each pane's `on_key` received, tagged with the pane's key.
#[cfg(feature = "terminal")]
type PaneKeyLog = Rc<RefCell<Vec<(&'static str, KeyEvent)>>>;

/// Two terminals side by side, as multiplexer panes, plus an input that is not a terminal.
#[cfg(feature = "terminal")]
struct PanesWithInputSmoke {
    keys: PaneKeyLog,
}

#[cfg(feature = "terminal")]
impl Component for PanesWithInputSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        let pane = |key: &'static str| {
            let keys = self.keys.clone();
            Terminal::new()
                .focusable(true)
                .width(Length::Px(10))
                .on_key(crate::callback::KeyHandler::new(move |event| {
                    keys.borrow_mut().push((key, event));
                    true
                }))
                .key(key)
        };
        crate::widgets::VStack::new()
            .child(
                crate::widgets::HStack::new()
                    .height(Length::Px(2))
                    .child(pane("left"))
                    .child(pane("right")),
            )
            .child(crate::widgets::Input::new("").key("input"))
            .into()
    }
}

#[cfg(feature = "terminal")]
fn panes_with_input_backend(
    policy: Option<crate::TerminalKeyPolicy>,
) -> (
    crate::TestBackend<PanesWithInputSmoke>,
    PaneKeyLog,
    Rc<RefCell<Vec<String>>>,
) {
    let keys = Rc::new(RefCell::new(Vec::new()));
    let writes = Rc::new(RefCell::new(Vec::new()));
    let mut app = App::new()
        .mouse(false)
        .clipboard_config(ClipboardConfig {
            enable_osc52: false,
            ..Default::default()
        })
        .clipboard_provider(RecordingClipboardProvider {
            writes: writes.clone(),
        });
    if let Some(policy) = policy {
        app = app.terminal_key_policy(policy);
    }
    let mut backend =
        crate::TestBackend::new_with_app(app, PanesWithInputSmoke { keys: keys.clone() }, ());
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 3,
    });
    backend.render();
    (backend, keys, writes)
}

/// A selection left in one pane must not swallow `Ctrl+C` meant for the program in another.
#[cfg(feature = "terminal")]
#[test]
fn ctrl_c_in_focused_terminal_ignores_selection_in_another_terminal() {
    let (mut backend, keys, writes) = panes_with_input_backend(None);
    let left = node_id_by_key(&backend.runner.core.tree, "left");
    let right = node_id_by_key(&backend.runner.core.tree, "right");
    set_terminal_selection(&mut backend, left, "hello", 5);
    backend.set_focused(right);

    assert!(backend.send_key(ctrl_char('c')).expect("send_key succeeds"));

    assert!(writes.borrow().is_empty(), "nothing is copied");
    assert_eq!(
        keys.borrow().as_slice(),
        &[("right", ctrl_char('c'))],
        "the focused pane's program receives ctrl-c"
    );
    let NodeKind::Terminal(term) = &backend.runner.core.tree.node(left).kind else {
        unreachable!();
    };
    assert!(
        term.selection.is_some(),
        "the other pane keeps its selection"
    );
}

#[cfg(feature = "terminal")]
#[test]
fn ctrl_c_copies_the_focused_terminal_selection_before_another() {
    let (mut backend, keys, writes) = panes_with_input_backend(None);
    let left = node_id_by_key(&backend.runner.core.tree, "left");
    let right = node_id_by_key(&backend.runner.core.tree, "right");
    set_terminal_selection(&mut backend, left, "left", 4);
    set_terminal_selection(&mut backend, right, "right", 5);
    backend.set_focused(left);

    assert!(backend.send_key(ctrl_char('c')).expect("send_key succeeds"));

    assert_eq!(writes.borrow().as_slice(), &["left"]);
    assert!(
        keys.borrow().is_empty(),
        "a copy does not reach the program"
    );
}

/// Declining another pane's selection only hands the key back to the terminal key policy. Under
/// `AppCommandsThenTerminal` an app command on the same key still runs before the terminal does.
#[cfg(feature = "terminal")]
#[test]
fn app_command_on_ctrl_c_still_runs_when_another_terminal_has_a_selection() {
    let (mut backend, keys, writes) =
        panes_with_input_backend(Some(crate::TerminalKeyPolicy::AppCommandsThenTerminal));
    let command_hit = Rc::new(Cell::new(false));
    backend.runner.core.ctx.command_registry().register(
        crate::CommandEntry::builder("mux.interrupt")
            .shortcut(crate::KeyBinding::from_str("ctrl-c").expect("binding"))
            .handler(Callback::new({
                let command_hit = command_hit.clone();
                move |_| command_hit.set(true)
            }))
            .build(),
    );
    let left = node_id_by_key(&backend.runner.core.tree, "left");
    let right = node_id_by_key(&backend.runner.core.tree, "right");
    set_terminal_selection(&mut backend, left, "hello", 5);
    backend.set_focused(right);

    assert!(backend.send_key(ctrl_char('c')).expect("send_key succeeds"));

    assert!(
        writes.borrow().is_empty(),
        "the other pane's selection is not copied"
    );
    assert!(
        command_hit.get(),
        "the app command bound to ctrl-c still runs"
    );
    assert!(
        keys.borrow().is_empty(),
        "the command consumes the key before the terminal"
    );
}

/// Outside a terminal, focus does not own the shortcut: an app can keep focus in an input while
/// the user copies a selection made elsewhere.
#[cfg(feature = "terminal")]
#[test]
fn ctrl_c_in_focused_input_still_copies_a_selection_elsewhere() {
    let (mut backend, keys, writes) = panes_with_input_backend(None);
    let left = node_id_by_key(&backend.runner.core.tree, "left");
    let input = node_id_by_key(&backend.runner.core.tree, "input");
    set_terminal_selection(&mut backend, left, "hello", 5);
    backend.set_focused(input);

    assert!(backend.send_key(ctrl_char('c')).expect("send_key succeeds"));

    assert_eq!(writes.borrow().as_slice(), &["hello"]);
    assert!(keys.borrow().is_empty());
}

#[cfg(feature = "terminal")]
struct LiveScreenSmoke {
    screen: Rc<RefCell<crate::widgets::TerminalScreen>>,
    views: Rc<Cell<usize>>,
}

#[cfg(feature = "terminal")]
#[test]
fn live_terminal_preserves_legacy_emoji_columns_on_repaint() {
    use crate::widgets::TerminalScreen;

    let screen = Rc::new(RefCell::new(TerminalScreen::new(4, 20, 0)));
    screen
        .borrow_mut()
        .process_bytes("👨‍👩‍👧X\r\n❤️X\r\n👍🏽X\r\n🇯🇵X".as_bytes());
    let mut backend = crate::TestBackend::new(LiveScreenSmoke {
        screen: screen.clone(),
        views: Rc::new(Cell::new(0)),
    });
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 4,
    });
    backend.render();
    let frame = backend.capture_frame();
    for (x, y) in [(6, 0), (1, 1), (4, 2), (2, 3)] {
        assert_eq!(
            frame.cell(x, y).symbol,
            "X",
            "column {x}, row {y}: {frame:?}"
        );
    }
    assert_eq!(frame.cell(0, 0).symbol, "👨");
    assert_eq!(frame.cell(2, 0).symbol, "👩");
    assert_eq!(frame.cell(0, 1).symbol, "❤");
    assert!(screen.borrow_mut().render_snapshot().text.contains("❤️X"));
    let id = node_id_by_key(&backend.runner.core.tree, "terminal");
    let NodeKind::Terminal(node) = &mut backend.runner.core.tree.node_mut(id).kind else {
        panic!("terminal")
    };
    node.decorations = vec![
        crate::TerminalDecoration::highlight(0, 6..7, Style::new().fg(Color::Rgb(200, 10, 20))),
        crate::TerminalDecoration::overlay(0, 1, Span::new("Z")),
        crate::TerminalDecoration::label(2, 4, Span::new("!")),
    ]
    .into();
    let decorated = backend.capture_frame();
    assert_eq!(decorated.cell(6, 0).fg, Color::Rgb(200, 10, 20));
    assert_eq!(decorated.cell(0, 0).symbol, " ");
    assert_eq!(decorated.cell(1, 0).symbol, "Z");
    assert_eq!(decorated.cell(4, 2).symbol, "!");
    assert_eq!(decorated.cell(5, 2).symbol, "X");
    let NodeKind::Terminal(node) = &mut backend.runner.core.tree.node_mut(id).kind else {
        panic!("terminal")
    };
    node.decorations = Arc::from([]);

    screen.borrow_mut().process_bytes(b"\x1b[1;7HY");
    assert!(backend.refresh_live_terminals());
    let repainted = backend.capture_frame();
    assert_eq!(repainted.cell(6, 0).symbol, "Y");
    assert_eq!(
        repainted.cell(1, 1).symbol,
        "X",
        "unchanged row retains cell layout"
    );
    screen
        .borrow_mut()
        .process_bytes("\x1bc\x1b[?2027h👨‍👩‍👧X\r\n❤️X\r\n👍🏽X\r\n🇯🇵X".as_bytes());
    assert!(backend.refresh_live_terminals());
    let clustered = backend.capture_frame();
    for row in 0..4 {
        assert_eq!(clustered.cell(2, row).symbol, "X", "clustered row {row}");
    }
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 1,
        h: 4,
    });
    backend.render();
    assert_eq!(
        backend.capture_frame().cell(0, 0).symbol,
        " ",
        "a clipped wide cluster stays inside the pane"
    );
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 4,
    });
    backend.render();
    screen.borrow_mut().process_bytes(b"\x1bcabcdefghij");
    assert!(backend.refresh_live_terminals());
    assert!(backend.capture_frame().to_fixed_grid_lines()[0].starts_with("abcdefghij"));
    screen.borrow_mut().process_bytes("\x1b[2;1H❤️X".as_bytes());
    assert!(backend.refresh_live_terminals());
    assert_eq!(
        backend.capture_frame().cell(1, 1).symbol,
        "X",
        "damaged ASCII row starts using cell layout"
    );
}

#[cfg(feature = "terminal")]
#[test]
fn live_emoji_row_labels_snap_before_wide_cells() {
    use crate::widgets::{TerminalDecoration, TerminalScreen};
    let screen = Rc::new(RefCell::new(TerminalScreen::new(1, 20, 0)));
    // A sensitive emoji selects cell layout without affecting the earlier CJK glyph.
    screen.borrow_mut().process_bytes("a界b ❤️".as_bytes());
    let mut backend = crate::TestBackend::new(LiveScreenSmoke {
        screen,
        views: Rc::new(Cell::new(0)),
    });
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 1,
    });
    backend.render();
    let id = node_id_by_key(&backend.runner.core.tree, "terminal");
    for (label, prefix, glyph_col, suffix_col) in [
        ("!", "a", 2, 4),
        ("", "a", 1, 3),
        ("\u{301}", "a\u{301}", 1, 3),
    ] {
        let NodeKind::Terminal(node) = &mut backend.runner.core.tree.node_mut(id).kind else {
            panic!("terminal")
        };
        node.decorations = vec![TerminalDecoration::label(0, 2, Span::new(label))].into();
        let frame = backend.capture_frame();
        assert_eq!(
            frame.cell(0, 0).symbol,
            prefix,
            "label {label:?}: {frame:?}"
        );
        assert_eq!(
            frame.cell(glyph_col, 0).symbol,
            "界",
            "label {label:?}: {frame:?}"
        );
        assert_eq!(
            frame.cell(suffix_col, 0).symbol,
            "b",
            "label {label:?}: {frame:?}"
        );
        if label == "!" {
            assert_eq!(frame.cell(1, 0).symbol, "!");
        }
    }
    for label in ["", "\u{301}"] {
        let NodeKind::Terminal(node) = &mut backend.runner.core.tree.node_mut(id).kind else {
            panic!("terminal")
        };
        node.decorations = vec![TerminalDecoration::overlay(0, 2, Span::new(label))].into();
        let frame = backend.capture_frame();
        assert_eq!(frame.cell(0, 0).symbol, "a");
        assert_eq!(frame.cell(1, 0).symbol, "界");
        assert_eq!(frame.cell(3, 0).symbol, "b");
    }
}

#[cfg(feature = "terminal")]
impl Component for LiveScreenSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        self.views.set(self.views.get() + 1);
        Terminal::new()
            .screen(crate::widgets::TerminalScreenHandle::new(
                self.screen.clone(),
            ))
            .key("terminal")
    }
}

#[cfg(feature = "terminal")]
#[test]
fn live_cursor_blink_override_survives_child_requests_and_paint_only_refreshes() {
    use crate::core::node::NodeKind;
    use crate::layout::LayoutEngine;
    for blinking in [false, true] {
        let screen = Rc::new(RefCell::new(crate::widgets::TerminalScreen::new(
            4, 20, 100,
        )));
        // Request the opposite before binding, then again on a paint-only refresh.
        let request: &[u8] = if blinking { b"\x1b[2 q" } else { b"\x1b[1 q" };
        screen.borrow_mut().process_bytes(request);
        let widget: Element = Terminal::new()
            .screen(crate::widgets::TerminalScreenHandle::new(screen.clone()))
            .cursor_blinking(blinking)
            .into();
        let mut tree = crate::core::node::NodeTree::new();
        LayoutEngine::reconcile_with_focus(
            &mut tree,
            &widget,
            Rect {
                x: 0,
                y: 0,
                w: 20,
                h: 4,
            },
            None,
        );
        let NodeKind::Terminal(node) = &tree.node(tree.root).kind else {
            panic!("terminal")
        };
        assert_eq!(node.cursor_blinking, blinking);
        screen.borrow_mut().process_bytes(b"x");
        screen.borrow_mut().process_bytes(request);
        let NodeKind::Terminal(node) = &mut tree.node_mut(tree.root).kind else {
            panic!("terminal")
        };
        node.refresh_from_live_screen(None);
        assert_eq!(node.cursor_blinking, blinking);
        assert_eq!(
            screen.borrow_mut().render_snapshot().cursor_blinking,
            !blinking,
            "the display override must not alter the child's terminal state"
        );
    }
}

/// An app-placed caret wins over the child's on bind and on every paint-only refresh, shows while
/// the child hides its own, still yields to `show_cursor(false)`, and leaves the child's state alone.
#[cfg(feature = "terminal")]
#[test]
fn live_cursor_override_places_and_shows_the_caret_over_the_childs() {
    use crate::core::node::NodeKind;
    use crate::layout::LayoutEngine;
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 4,
    };
    let screen = Rc::new(RefCell::new(crate::widgets::TerminalScreen::new(
        4, 20, 100,
    )));
    // The child parks its cursor at (0, 6) and hides it.
    screen.borrow_mut().process_bytes(b"prompt\x1b[?25l");
    let caret = |override_at: Option<(u16, u16)>, shown: bool| {
        let widget: Element = Terminal::new()
            .screen(crate::widgets::TerminalScreenHandle::new(screen.clone()))
            .cursor_override(override_at)
            .show_cursor(shown)
            .into();
        let mut tree = crate::core::node::NodeTree::new();
        LayoutEngine::reconcile_with_focus(&mut tree, &widget, viewport, None);
        let read = |tree: &crate::core::node::NodeTree| {
            let NodeKind::Terminal(node) = &tree.node(tree.root).kind else {
                panic!("terminal")
            };
            (node.cursor_row, node.cursor_col, node.cursor_visible)
        };
        let bound = read(&tree);
        screen.borrow_mut().process_bytes(b"!");
        let NodeKind::Terminal(node) = &mut tree.node_mut(tree.root).kind else {
            panic!("terminal")
        };
        node.refresh_from_live_screen(None);
        (bound, read(&tree))
    };

    let (bound, refreshed) = caret(Some((2, 3)), true);
    assert_eq!(bound, (2, 3, true));
    assert_eq!(
        refreshed,
        (2, 3, true),
        "a paint-only refresh keeps the app's caret"
    );
    assert_eq!(caret(Some((2, 3)), false).1, (2, 3, false));
    let (_, child) = caret(None, true);
    assert_eq!(
        (child.0, child.2),
        (0, false),
        "without an override the child decides"
    );
    let snapshot = screen.borrow_mut().render_snapshot();
    assert!(
        !snapshot.cursor_visible,
        "the child's own cursor state is untouched"
    );
}

/// A selection hides the child's caret but not an app-placed one, which is drawn where the app put
/// it: a copy mode selects and keeps its cursor.
#[cfg(feature = "terminal")]
#[test]
fn an_app_placed_caret_is_drawn_over_a_selection() {
    struct Selecting {
        screen: Rc<RefCell<crate::widgets::TerminalScreen>>,
        placed: Option<(u16, u16)>,
    }
    impl Component for Selecting {
        type Message = ();
        type Properties = ();
        type State = ();
        fn create_state(&self, _: &()) {}
        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            Update::none()
        }
        fn view(&self, _: &Context<Self>) -> Element {
            Terminal::new()
                .screen(crate::widgets::TerminalScreenHandle::new(
                    self.screen.clone(),
                ))
                .selection(Some(crate::widgets::TerminalSelection {
                    anchor: crate::widgets::TerminalPos { line: 0, col: 0 },
                    cursor: crate::widgets::TerminalPos { line: 0, col: 2 },
                }))
                .cursor_override(self.placed)
                .key("terminal")
        }
    }

    for (placed, expected) in [(None, None), (Some((1, 2)), Some((2, 1)))] {
        let screen = Rc::new(RefCell::new(crate::widgets::TerminalScreen::new(
            4, 20, 100,
        )));
        screen.borrow_mut().process_bytes(b"one\r\ntwo");
        let mut backend = crate::TestBackend::new(Selecting { screen, placed });
        backend.set_viewport(Rect {
            x: 0,
            y: 0,
            w: 20,
            h: 4,
        });
        backend.render();
        backend.focus_key(&"terminal".into());
        backend.render();
        let cursor = backend
            .capture_frame()
            .cursor
            .map(|cursor| (cursor.x, cursor.y));
        assert_eq!(cursor, expected, "override {placed:?}");
    }
}

/// Host state belongs to the runtime, and applies to screens bound before or after startup.
#[cfg(feature = "terminal")]
#[test]
fn live_screens_inherit_host_cursor_defaults_and_keep_explicit_preferences() {
    use crate::{CaretShape, TerminalCursorStyle};
    let host = TerminalCursorStyle {
        shape: CaretShape::Bar,
        blinking: false,
    };
    for before_binding in [true, false] {
        let screen = Rc::new(RefCell::new(crate::widgets::TerminalScreen::new(
            4, 20, 100,
        )));
        let mut backend = crate::TestBackend::new(LiveScreenSmoke {
            screen: screen.clone(),
            views: Rc::new(Cell::new(0)),
        });
        backend.set_viewport(Rect {
            x: 0,
            y: 0,
            w: 20,
            h: 4,
        });
        if before_binding {
            backend.runner.core.tree.host_cursor_style = Some(host);
        }
        backend.render();
        if !before_binding {
            backend.runner.core.tree.host_cursor_style = Some(host);
            assert!(backend.refresh_live_terminals());
        }
        let snapshot = screen.borrow_mut().render_snapshot();
        assert_eq!(snapshot.cursor_shape, CaretShape::Bar);
        assert!(!snapshot.cursor_blinking);
        assert!(
            !backend.refresh_live_terminals(),
            "an unchanged default causes no damage"
        );
        screen.borrow_mut().process_bytes(b"\x1b[3 q");
        backend.refresh_live_terminals();
        assert!(screen.borrow_mut().render_snapshot().cursor_blinking);
        screen.borrow_mut().process_bytes(b"\x1b[0 q");
        backend.refresh_live_terminals();
        assert!(!screen.borrow_mut().render_snapshot().cursor_blinking);
        screen
            .borrow_mut()
            .set_default_cursor_style(TerminalCursorStyle {
                shape: CaretShape::Underline,
                blinking: true,
            });
        backend.render();
        let configured = screen.borrow_mut().render_snapshot();
        assert_eq!(configured.cursor_shape, CaretShape::Underline);
        assert!(
            configured.cursor_blinking,
            "application defaults take precedence"
        );
    }
}

/// Output written to a screen the widget holds a handle to must reach the node without `view()`
/// running again. That is what lets a streaming pane cost a repaint instead of a rebuild of every
/// pane, workbar segment and sidebar row in the window.
#[cfg(feature = "terminal")]
#[test]
fn live_screen_output_reaches_the_node_without_a_view_pass() {
    let screen = Rc::new(RefCell::new(crate::widgets::TerminalScreen::new(
        4, 20, 100,
    )));
    let views = Rc::new(Cell::new(0));
    let mut backend = crate::TestBackend::new(LiveScreenSmoke {
        screen: screen.clone(),
        views: views.clone(),
    });
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 4,
    });
    screen.borrow_mut().process_bytes(b"first");
    backend.render();

    let views_after_first_frame = views.get();
    assert!(
        backend.capture_frame().to_fixed_grid_lines()[0].contains("first"),
        "the first frame shows what the screen already had"
    );

    // The child program writes again. No message, no `view()` — just the refresh the runtime does
    // on its way to the buffer.
    screen.borrow_mut().process_bytes(b"\r\nsecond");
    assert!(
        backend.refresh_live_terminals(),
        "the refresh reports that the screen moved"
    );

    let lines = backend.capture_frame().to_fixed_grid_lines();
    assert!(
        lines[1].contains("second"),
        "new output is painted without a view pass: {lines:#?}"
    );
    assert_eq!(
        views.get(),
        views_after_first_frame,
        "and `view()` was not run to get it there"
    );

    assert!(
        !backend.refresh_live_terminals(),
        "a refresh that finds the screen unmoved does nothing"
    );
}

#[cfg(feature = "terminal")]
struct LivePixelMouse {
    screen: Rc<RefCell<crate::widgets::TerminalScreen>>,
    views: Rc<Cell<usize>>,
}

#[cfg(feature = "terminal")]
impl Component for LivePixelMouse {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        self.views.set(self.views.get() + 1);
        Terminal::new()
            .screen(crate::widgets::TerminalScreenHandle::new(
                self.screen.clone(),
            ))
            .on_mouse_forward(Callback::new(|_| {}))
            .key("terminal")
    }
}

/// A child asks for pixel reports whenever it likes, and a live screen carries that to the node
/// without a view pass. The host has to be asked anyway, or the child gets cell corners only.
#[cfg(feature = "terminal")]
#[test]
fn a_live_screen_asking_for_pixel_reports_is_heard_without_a_view_pass() {
    let screen = Rc::new(RefCell::new(crate::widgets::TerminalScreen::new(
        4, 20, 100,
    )));
    let views = Rc::new(Cell::new(0));
    let mut backend = crate::TestBackend::new(LivePixelMouse {
        screen: screen.clone(),
        views: views.clone(),
    });
    backend.render();
    let views_after_first_frame = views.get();
    assert!(!backend.runner.core.tree.has_terminal_pixel_mouse());

    screen
        .borrow_mut()
        .process_bytes(b"\x1b[?1003h\x1b[?1006h\x1b[?1016h");
    assert!(backend.refresh_live_terminals());
    assert!(
        backend.runner.core.tree.has_terminal_pixel_mouse(),
        "the child's request reaches the runner"
    );

    screen.borrow_mut().process_bytes(b"\x1b[?1016l");
    assert!(backend.refresh_live_terminals());
    assert!(
        !backend.runner.core.tree.has_terminal_pixel_mouse(),
        "and so does its withdrawal"
    );
    assert_eq!(views.get(), views_after_first_frame, "with no view pass");
}

#[cfg(feature = "terminal")]
struct WheelTerminalSmoke {
    screen: Rc<RefCell<crate::widgets::TerminalScreen>>,
    multiplier: Option<u16>,
}

#[cfg(feature = "terminal")]
impl Component for WheelTerminalSmoke {
    type Message = usize;
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, offset: Self::Message, _ctx: &mut Context<Self>) -> Update {
        self.screen.borrow_mut().set_scrollback(offset);
        Update::paint()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let terminal = Terminal::new()
            .screen(crate::widgets::TerminalScreenHandle::new(
                self.screen.clone(),
            ))
            .on_scroll_to(ctx.link().callback(|offset| offset));
        match self.multiplier {
            Some(multiplier) => terminal.scroll_wheel_multiplier(multiplier),
            None => terminal,
        }
        .key("terminal")
    }
}

/// A terminal reads its rows when it paints and has no children to place, so a wheel tick that
/// moves its scrollback asks for a repaint. Reconciling the whole tree for every tick of a fast
/// wheel is what made scrolling a pane cost a large share of a core.
#[cfg(feature = "terminal")]
#[test]
fn wheel_over_a_terminal_asks_only_for_a_repaint() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 4,
    };
    let screen = Rc::new(RefCell::new(crate::widgets::TerminalScreen::new(
        4, 20, 100,
    )));
    for line in 0..20 {
        screen
            .borrow_mut()
            .process_bytes(format!("line {line}\r\n").as_bytes());
    }
    let component = || WheelTerminalSmoke {
        screen: screen.clone(),
        multiplier: None,
    };
    let mut runner = AppRunner::new(App::new().mouse(false), component(), ());
    init_runner(&mut runner, component(), viewport);
    let wheel = |kind| MouseEvent {
        x: 1,
        y: 1,
        kind,
        mods: KeyMods::default(),
    };

    assert_eq!(
        runner.dispatch_wheel(
            wheel(MouseKind::ScrollUp),
            crate::app::input::mouse::Wheel::notches(1)
        ),
        DirtyLevel::PaintOnly
    );
    assert_eq!(
        runner.dispatch_wheel(
            wheel(MouseKind::ScrollDown),
            crate::app::input::mouse::Wheel::notches(1)
        ),
        DirtyLevel::PaintOnly
    );
    assert_eq!(
        runner.dispatch_wheel(
            wheel(MouseKind::ScrollDown),
            crate::app::input::mouse::Wheel::notches(1)
        ),
        DirtyLevel::None,
        "a terminal already at the bottom does not scroll"
    );
}

/// A terminal's own multiplier sets how many scrollback rows a wheel tick moves, over the app-wide
/// default, and coalesced ticks multiply by it too.
#[cfg(feature = "terminal")]
#[test]
fn terminal_scroll_wheel_multiplier_overrides_the_app_default() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 4,
    };
    let screen = Rc::new(RefCell::new(crate::widgets::TerminalScreen::new(
        4, 20, 100,
    )));
    for line in 0..20 {
        screen
            .borrow_mut()
            .process_bytes(format!("line {line}\r\n").as_bytes());
    }
    let component = || WheelTerminalSmoke {
        screen: screen.clone(),
        multiplier: Some(3),
    };
    let mut runner = AppRunner::new(
        App::new().mouse(false).scroll_wheel_multiplier(2),
        component(),
        (),
    );
    init_runner(&mut runner, component(), viewport);
    let wheel = MouseEvent {
        x: 1,
        y: 1,
        kind: MouseKind::ScrollUp,
        mods: KeyMods::default(),
    };

    let terminal_offset = |runner: &AppRunner<WheelTerminalSmoke>| {
        runner
            .core
            .tree
            .iter()
            .find_map(|node| match &node.kind {
                NodeKind::Terminal(terminal) => Some(terminal.scrollback_offset),
                _ => None,
            })
            .expect("terminal widget")
    };

    runner.dispatch_wheel(wheel, crate::app::input::mouse::Wheel::notches(1));
    assert_eq!(terminal_offset(&runner), 3);

    runner.dispatch_wheel(wheel, crate::app::input::mouse::Wheel::notches(2));
    assert_eq!(terminal_offset(&runner), 9);
}

/// Dragging a terminal's scrollbar moves its scrollback the way the wheel does, so it costs a
/// repaint per report rather than a reconcile of the whole tree.
#[cfg(feature = "terminal")]
#[test]
fn dragging_a_terminal_scrollbar_asks_only_for_a_repaint() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 4,
    };
    let screen = Rc::new(RefCell::new(crate::widgets::TerminalScreen::new(
        4, 19, 100,
    )));
    for line in 0..20 {
        screen
            .borrow_mut()
            .process_bytes(format!("line {line}\r\n").as_bytes());
    }
    let component = || WheelTerminalSmoke {
        screen: screen.clone(),
        multiplier: None,
    };
    let mut runner = AppRunner::new(App::new().mouse(false), component(), ());
    init_runner(&mut runner, component(), viewport);

    runner.dispatch_mouse(MouseEvent {
        x: 19,
        y: 3,
        kind: MouseKind::Down(MouseButton::Left),
        mods: KeyMods::default(),
    });
    assert!(
        matches!(
            runner.drag.active,
            crate::app::interaction_state::ActiveDrag::Scrollbar(_)
        ),
        "the press lands on the terminal's scrollbar"
    );
    assert_eq!(
        effective_active_drag_dirty_level(&runner.drag),
        Some(DirtyLevel::PaintOnly)
    );
}

#[cfg(feature = "terminal")]
struct RebindScrollbarSmoke {
    screen: Rc<RefCell<crate::widgets::TerminalScreen>>,
    terminal: Rc<Cell<bool>>,
}

#[cfg(feature = "terminal")]
impl Component for RebindScrollbarSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        if self.terminal.get() {
            Terminal::new()
                .screen(crate::widgets::TerminalScreenHandle::new(
                    self.screen.clone(),
                ))
                .key("pane")
        } else {
            ScrollView::new()
                .scrollbar(true)
                .children((0..20).map(|i| Text::new(format!("row-{i}")).into()))
                .key("pane")
        }
    }
}

/// A scrollbar drag follows its key across reconciliation, and the key can come to name another
/// kind of widget. The drag must then cost what the new widget needs: a `ScrollView` has children
/// to lay out, so carrying the terminal's paint-only verdict over would leave rows unplaced.
#[cfg(feature = "terminal")]
#[test]
fn a_rebound_scrollbar_drag_takes_the_new_widgets_dirty_level() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 4,
    };
    let screen = Rc::new(RefCell::new(crate::widgets::TerminalScreen::new(
        4, 19, 100,
    )));
    for line in 0..20 {
        screen
            .borrow_mut()
            .process_bytes(format!("line {line}\r\n").as_bytes());
    }
    let terminal = Rc::new(Cell::new(true));
    let component = || RebindScrollbarSmoke {
        screen: screen.clone(),
        terminal: terminal.clone(),
    };
    let mut runner = AppRunner::new(App::new().mouse(false), component(), ());
    init_runner(&mut runner, component(), viewport);

    runner.dispatch_mouse(MouseEvent {
        x: 19,
        y: 3,
        kind: MouseKind::Down(MouseButton::Left),
        mods: KeyMods::default(),
    });
    assert_eq!(
        effective_active_drag_dirty_level(&runner.drag),
        Some(DirtyLevel::PaintOnly),
        "the drag starts on the terminal"
    );

    terminal.set(false);
    runner.core.render_element(viewport, None, None, None);
    let crate::app::interaction_state::ActiveDrag::Scrollbar(drag) = &mut runner.drag.active else {
        panic!("the scrollbar drag is still active");
    };
    assert!(
        crate::app::input::scrollbar::rebind_drag_to_key(&runner.core.tree, drag),
        "the key now names a scroll view with a scrollbar"
    );
    assert!(matches!(
        runner.core.tree.node(drag.id).kind,
        NodeKind::ScrollView(_)
    ));
    assert_eq!(
        effective_active_drag_dirty_level(&runner.drag),
        Some(DirtyLevel::LayoutOnly)
    );
}

/// A pane nobody is looking at still has a child program writing to it, so the cadence the loop
/// wakes on has to follow the live screen rather than the focus. The interval is the app's frame
/// rate, which is at once the fastest such a pane can redraw and the only cost an idle one imposes.
#[cfg(feature = "terminal")]
#[test]
fn an_unfocused_live_terminal_paces_the_loop_at_the_configured_frame_rate() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 4,
    };
    let screen = Rc::new(RefCell::new(crate::widgets::TerminalScreen::new(
        4, 20, 100,
    )));
    let views = Rc::new(Cell::new(0));
    let component = || LiveScreenSmoke {
        screen: screen.clone(),
        views: views.clone(),
    };

    for (fps, expected) in [(120u16, 8_333u64), (60, 16_666)] {
        let mut runner = AppRunner::new(App::new().mouse(false).frame_rate(fps), component(), ());
        init_runner(&mut runner, component(), viewport);
        runner.focus.focused = None;

        let mut dirty = DirtyTracker::default();
        runner.advance_timers(&mut dirty);
        assert_eq!(
            until_deadline(&runner),
            Some(Duration::from_micros(expected)),
            "{fps} fps"
        );
    }
}

/// Chord mismatch under `AppCommandsThenTerminal` forwards the key (no frame for the key itself)
/// but must still claim a frame so PREFIX chrome can clear. Without that, a busy child TUI keeps
/// painting the pane while the stale badge stays until an unrelated full `view()` pass.
#[cfg(feature = "terminal")]
#[test]
fn chord_mismatch_while_terminal_focused_claims_a_frame_for_prefix_chrome() {
    let keys = Rc::new(RefCell::new(Vec::new()));
    let app = App::new()
        .mouse(false)
        .key_dispatch_policy(crate::KeyDispatchPolicy::AppCommandsFirst)
        .terminal_key_policy(crate::TerminalKeyPolicy::AppCommandsThenTerminal);
    let mut runner = AppRunner::new(
        app,
        TerminalDispatchSmoke {
            keys: keys.clone(),
            inputs: Rc::new(RefCell::new(Vec::new())),
        },
        (),
    );
    init_runner(
        &mut runner,
        TerminalDispatchSmoke {
            keys: keys.clone(),
            inputs: Rc::new(RefCell::new(Vec::new())),
        },
        Rect {
            x: 0,
            y: 0,
            w: 20,
            h: 5,
        },
    );
    runner.core.ctx.command_registry().register(
        crate::CommandEntry::builder("mux.detach")
            .shortcut(crate::KeyBinding::from_str("ctrl-a d").expect("binding"))
            .handler(Callback::new(|_| {}))
            .build(),
    );
    let terminal = node_id_by_key(&runner.core.tree, "terminal");
    runner.focus.focused = Some(terminal);

    let prefix = runner.dispatch_layered_key(ctrl_char('a'));
    assert!(prefix.consumed);
    assert!(
        runner
            .core
            .ctx
            .env()
            .command_chord_pending_since
            .get()
            .is_some()
    );
    assert!(
        prefix.mark_full && prefix.dirty_override.is_none(),
        "entering a leader chord must claim a frame for PREFIX chrome"
    );

    let mismatch = runner.dispatch_layered_key(key(KeyCode::Char('x')));
    assert!(mismatch.consumed);
    assert_eq!(keys.borrow().as_slice(), &[key(KeyCode::Char('x'))]);
    assert!(
        runner
            .core
            .ctx
            .env()
            .command_chord_pending_since
            .get()
            .is_none()
    );
    assert!(
        mismatch.mark_full && mismatch.dirty_override.is_none(),
        "clearing PREFIX after a forwarded mismatch must claim a frame: {mismatch:?}"
    );
}

/// A key forwarded to a terminal changes nothing on screen: it becomes bytes for the child program,
/// and whatever the child draws in response arrives later as output that asks for its own frame.
/// Claiming a frame here too means every keystroke costs two — one speculative, one real.
#[cfg(feature = "terminal")]
#[test]
fn a_key_forwarded_to_a_terminal_claims_no_frame() {
    let keys = Rc::new(RefCell::new(Vec::new()));
    let mut runner = AppRunner::new(
        App::new().mouse(false),
        TerminalDispatchSmoke {
            keys: keys.clone(),
            inputs: Rc::new(RefCell::new(Vec::new())),
        },
        (),
    );
    init_runner(
        &mut runner,
        TerminalDispatchSmoke {
            keys: keys.clone(),
            inputs: Rc::new(RefCell::new(Vec::new())),
        },
        Rect {
            x: 0,
            y: 0,
            w: 20,
            h: 5,
        },
    );
    let terminal = node_id_by_key(&runner.core.tree, "terminal");
    runner.focus.focused = Some(terminal);

    let result = runner.dispatch_layered_key(key(KeyCode::Char('a')));

    assert!(result.consumed, "the terminal claims the key");
    assert_eq!(keys.borrow().len(), 1, "and forwards it to the child");
    assert_eq!(
        result.dirty_override,
        Some(DirtyLevel::None),
        "forwarding asks for no frame of its own"
    );
    assert!(
        !result.mark_full,
        "the override is what the event loop honors, so it must not also ask for a full frame"
    );
}

/// Dropping a live selection *is* a visible change, so that key does owe a frame.
#[cfg(feature = "terminal")]
#[test]
fn a_key_that_clears_a_terminal_selection_still_claims_a_frame() {
    let keys = Rc::new(RefCell::new(Vec::new()));
    let mut runner = AppRunner::new(
        App::new().mouse(false),
        TerminalDispatchSmoke {
            keys: keys.clone(),
            inputs: Rc::new(RefCell::new(Vec::new())),
        },
        (),
    );
    init_runner(
        &mut runner,
        TerminalDispatchSmoke {
            keys: keys.clone(),
            inputs: Rc::new(RefCell::new(Vec::new())),
        },
        Rect {
            x: 0,
            y: 0,
            w: 20,
            h: 5,
        },
    );
    let terminal = node_id_by_key(&runner.core.tree, "terminal");
    runner.focus.focused = Some(terminal);
    if let NodeKind::Terminal(term) = &mut runner.core.tree.node_mut(terminal).kind {
        term.lines = vec![vec![Span::new("selected")]].into();
        let mut selection =
            crate::widgets::TerminalSelection::new(crate::widgets::TerminalPos { line: 0, col: 0 });
        selection.extend_to(crate::widgets::TerminalPos { line: 0, col: 8 });
        term.selection = Some(selection);
    }

    let result = runner.dispatch_layered_key(key(KeyCode::Char('a')));

    assert!(result.consumed);
    assert_eq!(
        result.dirty_override, None,
        "a cleared selection leaves the generic handled-key level in place"
    );
    assert!(result.mark_full, "so the frame still happens");
}

#[cfg(feature = "terminal")]
#[test]
fn terminal_ctrl_c_without_selection_runs_app_command_before_forwarding_in_mux_policy() {
    let command_hit = Rc::new(Cell::new(false));
    let keys = Rc::new(RefCell::new(Vec::new()));
    let inputs = Rc::new(RefCell::new(Vec::new()));
    let app = App::new()
        .mouse(false)
        .terminal_key_policy(crate::TerminalKeyPolicy::AppCommandsThenTerminal);
    let mut backend = crate::TestBackend::new_with_app(
        app,
        TerminalDispatchSmoke {
            keys: keys.clone(),
            inputs,
        },
        (),
    );
    backend.runner.core.ctx.command_registry().register(
        crate::CommandEntry::builder("mux.copy")
            .shortcut(crate::KeyBinding::from_str("ctrl-c").expect("binding"))
            .handler(Callback::new({
                let command_hit = command_hit.clone();
                move |_| command_hit.set(true)
            }))
            .build(),
    );
    let terminal_id = node_id_by_key(&backend.runner.core.tree, "terminal");
    backend.set_focused(terminal_id);

    assert!(backend.send_key(ctrl_char('c')).expect("send_key succeeds"));
    assert!(command_hit.get());
    assert!(keys.borrow().is_empty());
}

#[cfg(feature = "terminal")]
#[test]
fn terminal_ctrl_shift_v_still_pastes_to_terminal_before_command() {
    let command_hit = Rc::new(Cell::new(false));
    let keys = Rc::new(RefCell::new(Vec::new()));
    let inputs = Rc::new(RefCell::new(Vec::new()));
    let app = App::new()
        .mouse(false)
        .terminal_key_policy(crate::TerminalKeyPolicy::AppCommandsThenTerminal)
        .clipboard_provider(StaticReadClipboardProvider("pasted-text"));
    let mut backend = crate::TestBackend::new_with_app(
        app,
        TerminalDispatchSmoke {
            keys,
            inputs: inputs.clone(),
        },
        (),
    );
    backend.runner.core.ctx.command_registry().register(
        crate::CommandEntry::builder("mux.paste")
            .shortcut(crate::KeyBinding::from_str("ctrl-shift-v").expect("binding"))
            .handler(Callback::new({
                let command_hit = command_hit.clone();
                move |_| command_hit.set(true)
            }))
            .build(),
    );
    let terminal_id = node_id_by_key(&backend.runner.core.tree, "terminal");
    backend.set_focused(terminal_id);

    assert!(
        backend
            .send_key(ctrl_shift_char('v'))
            .expect("send_key succeeds")
    );
    assert_eq!(
        inputs.borrow().as_slice(),
        &[crate::widgets::TerminalInputKind::Paste]
    );
    assert!(!command_hit.get());
}

#[cfg(feature = "terminal")]
#[test]
fn terminal_performable_ctrl_v_pastes_text_before_app_command() {
    let command_hit = Rc::new(Cell::new(false));
    let keys = Rc::new(RefCell::new(Vec::new()));
    let inputs = Rc::new(RefCell::new(Vec::new()));
    let app = App::new()
        .mouse(false)
        .terminal_key_policy(crate::TerminalKeyPolicy::AppCommandsThenTerminal)
        .clipboard_provider(StaticReadClipboardProvider("pasted-text"));
    let mut backend = crate::TestBackend::new_with_app(
        app,
        TerminalDispatchSmoke {
            keys: keys.clone(),
            inputs: inputs.clone(),
        },
        (),
    );
    backend.runner.core.ctx.command_registry().register(
        crate::CommandEntry::builder("mux.paste")
            .shortcut(crate::KeyBinding::from_str("ctrl-v").expect("binding"))
            .handler(Callback::new({
                let command_hit = command_hit.clone();
                move |_| command_hit.set(true)
            }))
            .build(),
    );
    let terminal_id = node_id_by_key(&backend.runner.core.tree, "terminal");
    backend.set_focused(terminal_id);

    assert!(backend.send_key(ctrl_char('v')).expect("send_key succeeds"));
    assert_eq!(
        inputs.borrow().as_slice(),
        &[crate::widgets::TerminalInputKind::Paste]
    );
    assert!(keys.borrow().is_empty());
    assert!(!command_hit.get());
}

#[cfg(feature = "terminal")]
#[test]
fn terminal_native_ctrl_v_clears_a_pending_command_chord_and_prefix_state() {
    let command_hit = Rc::new(Cell::new(false));
    let keys = Rc::new(RefCell::new(Vec::new()));
    let inputs = Rc::new(RefCell::new(Vec::new()));
    let app = App::new()
        .mouse(false)
        .key_dispatch_policy(crate::KeyDispatchPolicy::AppCommandsFirst)
        .terminal_key_policy(crate::TerminalKeyPolicy::AppCommandsThenTerminal)
        .clipboard_provider(StaticReadClipboardProvider("pasted-text"));
    let mut backend = crate::TestBackend::new_with_app(
        app,
        TerminalDispatchSmoke {
            keys,
            inputs: inputs.clone(),
        },
        (),
    );
    backend.runner.core.ctx.command_registry().register(
        crate::CommandEntry::builder("mux.detach")
            .shortcut(crate::KeyBinding::from_str("ctrl-a d").expect("binding"))
            .handler(Callback::new({
                let command_hit = command_hit.clone();
                move |_| command_hit.set(true)
            }))
            .build(),
    );
    let terminal_id = node_id_by_key(&backend.runner.core.tree, "terminal");
    backend.set_focused(terminal_id);

    assert!(backend.send_key(ctrl_char('a')).expect("prefix succeeds"));
    assert!(
        backend
            .runner
            .core
            .ctx
            .env()
            .command_chord_pending_since
            .get()
            .is_some(),
        "the prefix indicator must be visible while the chord waits"
    );

    assert!(
        backend
            .send_key(ctrl_char('v'))
            .expect("native paste succeeds")
    );
    assert_eq!(
        inputs.borrow().as_slice(),
        &[crate::widgets::TerminalInputKind::Paste]
    );
    assert!(
        !command_hit.get(),
        "native paste must not run the pending command"
    );
    assert!(
        backend
            .runner
            .core
            .ctx
            .env()
            .command_chord_pending_since
            .get()
            .is_none(),
        "native paste must clear the visible PREFIX state"
    );
}

#[cfg(feature = "terminal")]
fn assert_performable_forwarded(result: &PasteDispatchResult, modes: crate::TerminalKeyModes) {
    let key = ctrl_char('v');
    assert_eq!(result.keys.borrow().as_slice(), &[key]);
    let inputs = result.inputs.borrow();
    assert_eq!(inputs.len(), 1);
    assert_eq!(inputs[0].kind, crate::widgets::TerminalInputKind::Key);
    assert_eq!(inputs[0].key, Some(key));
    assert_eq!(
        inputs[0].bytes.as_ref(),
        crate::widgets::key_event_to_bytes(key, modes)
            .expect("ctrl-v is encodable")
            .as_slice()
    );
    assert!(!result.command_hit.get());
    assert!(result.errors.borrow().is_empty());
}

#[cfg(feature = "terminal")]
#[test]
fn terminal_performable_ctrl_v_emits_plain_text_without_bracketed_mode() {
    let result = dispatch_ctrl_v(
        ClassifiedClipboardProvider {
            content: crate::ClipboardPasteContent::Text("plain text".into()),
            text_fallback: Some("plain text"),
        },
        crate::TerminalPasteShortcutBehavior::Performable,
        crate::TerminalKeyModes::default(),
    );

    assert!(result.keys.borrow().is_empty());
    assert_eq!(
        result.inputs.borrow()[0].kind,
        crate::widgets::TerminalInputKind::Paste
    );
    assert_eq!(result.inputs.borrow()[0].bytes.as_ref(), b"plain text");
    assert!(!result.command_hit.get());
    assert!(result.errors.borrow().is_empty());
}

#[cfg(feature = "terminal")]
#[test]
fn terminal_performable_ctrl_v_wraps_text_in_bracketed_mode() {
    let modes = crate::TerminalKeyModes {
        bracketed_paste: true,
        ..crate::TerminalKeyModes::default()
    };
    let result = dispatch_ctrl_v(
        ClassifiedClipboardProvider {
            content: crate::ClipboardPasteContent::Text("plain text".into()),
            text_fallback: Some("plain text"),
        },
        crate::TerminalPasteShortcutBehavior::Performable,
        modes,
    );

    assert!(result.keys.borrow().is_empty());
    assert_eq!(
        result.inputs.borrow()[0].kind,
        crate::widgets::TerminalInputKind::Paste
    );
    assert_eq!(
        result.inputs.borrow()[0].bytes.as_ref(),
        b"\x1b[200~plain text\x1b[201~"
    );
    assert!(!result.command_hit.get());
    assert!(result.errors.borrow().is_empty());
}

#[cfg(feature = "terminal")]
#[test]
fn terminal_performable_ctrl_v_prefers_file_list_over_text_fallback() {
    let result = dispatch_ctrl_v(
        ClassifiedClipboardProvider {
            content: crate::ClipboardPasteContent::Rich,
            text_fallback: Some("file:///tmp/photo.png"),
        },
        crate::TerminalPasteShortcutBehavior::Performable,
        crate::TerminalKeyModes::default(),
    );
    assert_performable_forwarded(&result, crate::TerminalKeyModes::default());
}

#[cfg(feature = "terminal")]
#[test]
fn terminal_performable_ctrl_v_prefers_image_over_text_fallback() {
    let result = dispatch_ctrl_v(
        ClassifiedClipboardProvider {
            content: crate::ClipboardPasteContent::Rich,
            text_fallback: Some("image fallback"),
        },
        crate::TerminalPasteShortcutBehavior::Performable,
        crate::TerminalKeyModes::default(),
    );
    assert_performable_forwarded(&result, crate::TerminalKeyModes::default());
}

#[cfg(feature = "terminal")]
#[test]
fn terminal_performable_ctrl_v_forwards_file_list_without_text() {
    let result = dispatch_ctrl_v(
        ClassifiedClipboardProvider {
            content: crate::ClipboardPasteContent::Rich,
            text_fallback: None,
        },
        crate::TerminalPasteShortcutBehavior::Performable,
        crate::TerminalKeyModes::default(),
    );
    assert_performable_forwarded(&result, crate::TerminalKeyModes::default());
}

#[cfg(feature = "terminal")]
#[test]
fn terminal_performable_ctrl_v_forwards_image_without_text() {
    let result = dispatch_ctrl_v(
        ClassifiedClipboardProvider {
            content: crate::ClipboardPasteContent::Rich,
            text_fallback: None,
        },
        crate::TerminalPasteShortcutBehavior::Performable,
        crate::TerminalKeyModes::default(),
    );
    assert_performable_forwarded(&result, crate::TerminalKeyModes::default());
}

#[cfg(feature = "terminal")]
#[test]
fn terminal_performable_ctrl_v_forwards_empty_clipboard() {
    let result = dispatch_ctrl_v(
        ClassifiedClipboardProvider {
            content: crate::ClipboardPasteContent::Unavailable,
            text_fallback: None,
        },
        crate::TerminalPasteShortcutBehavior::Performable,
        crate::TerminalKeyModes::default(),
    );
    assert_performable_forwarded(&result, crate::TerminalKeyModes::default());
}

#[cfg(feature = "terminal")]
#[test]
fn terminal_performable_ctrl_v_forwards_unknown_unsupported_format() {
    let result = dispatch_ctrl_v(
        ClassifiedClipboardProvider {
            content: crate::ClipboardPasteContent::Unavailable,
            text_fallback: None,
        },
        crate::TerminalPasteShortcutBehavior::Performable,
        crate::TerminalKeyModes::default(),
    );
    assert_performable_forwarded(&result, crate::TerminalKeyModes::default());
}

#[cfg(feature = "terminal")]
#[test]
fn terminal_performable_ctrl_v_consumes_and_reports_provider_failure() {
    let result = dispatch_ctrl_v(
        FailingClipboardProvider,
        crate::TerminalPasteShortcutBehavior::Performable,
        crate::TerminalKeyModes::default(),
    );

    assert!(result.keys.borrow().is_empty());
    assert!(result.inputs.borrow().is_empty());
    assert!(!result.command_hit.get());
    assert_eq!(result.errors.borrow().len(), 1);
    assert!(
        result.errors.borrow()[0]
            .to_string()
            .contains("clipboard unavailable")
    );
}

#[cfg(feature = "terminal")]
#[test]
fn terminal_performable_ctrl_v_forwards_through_negotiated_key_encoder() {
    let modes = crate::TerminalKeyModes {
        kitty_keyboard: crate::KittyKeyboardFlags {
            disambiguate_escape_codes: true,
            ..crate::KittyKeyboardFlags::default()
        },
        ..crate::TerminalKeyModes::default()
    };
    let result = dispatch_ctrl_v(
        ClassifiedClipboardProvider {
            content: crate::ClipboardPasteContent::Rich,
            text_fallback: Some("image fallback"),
        },
        crate::TerminalPasteShortcutBehavior::Performable,
        modes,
    );

    assert_performable_forwarded(&result, modes);
    assert_ne!(result.inputs.borrow()[0].bytes.as_ref(), &[0x16]);
}

#[cfg(feature = "terminal")]
#[test]
fn terminal_forward_behavior_leaves_ctrl_v_to_the_existing_app_command() {
    let result = dispatch_ctrl_v(
        ClassifiedClipboardProvider {
            content: crate::ClipboardPasteContent::Text("plain text".into()),
            text_fallback: Some("plain text"),
        },
        crate::TerminalPasteShortcutBehavior::Forward,
        crate::TerminalKeyModes::default(),
    );

    assert!(result.keys.borrow().is_empty());
    assert!(result.inputs.borrow().is_empty());
    assert!(result.command_hit.get());
    assert!(result.errors.borrow().is_empty());
}

#[test]
fn non_terminal_focus_keeps_normal_app_command_routing_for_ctrl_v() {
    let command_hit = Rc::new(Cell::new(false));
    let app = App::new()
        .mouse(false)
        .key_dispatch_policy(crate::KeyDispatchPolicy::AppCommandsFirst);
    let mut backend = crate::TestBackend::new_with_app(app, RunnerKeymapSmoke, ());
    backend.runner.core.ctx.command_registry().register(
        crate::CommandEntry::builder("app.paste")
            .shortcut(crate::KeyBinding::from_str("ctrl-v").expect("binding"))
            .handler(Callback::new({
                let command_hit = command_hit.clone();
                move |_| command_hit.set(true)
            }))
            .build(),
    );
    backend.set_focused(node_id_by_key(&backend.runner.core.tree, "input"));

    assert!(backend.send_key(ctrl_char('v')).expect("send_key succeeds"));
    assert!(command_hit.get());
}

#[cfg(feature = "terminal")]
#[test]
fn terminal_only_forwards_ctrl_q_and_f12_without_framework_actions() {
    let keys = Rc::new(RefCell::new(Vec::new()));
    let inputs = Rc::new(RefCell::new(Vec::new()));
    let app = App::new()
        .mouse(false)
        .terminal_key_policy(crate::TerminalKeyPolicy::TerminalOnly);
    let mut backend = crate::TestBackend::new_with_app(
        app,
        TerminalDispatchSmoke {
            keys: keys.clone(),
            inputs,
        },
        (),
    );
    let terminal_id = node_id_by_key(&backend.runner.core.tree, "terminal");
    backend.set_focused(terminal_id);

    assert!(backend.send_key(ctrl_char('q')).expect("ctrl-q succeeds"));
    assert!(
        backend
            .send_key(KeyEvent::new(KeyCode::F(12), KeyMods::default()))
            .expect("f12 succeeds")
    );
    assert!(!backend.runner.core.ctx.should_quit());
    assert_eq!(
        keys.borrow().as_slice(),
        &[
            ctrl_char('q'),
            KeyEvent::new(KeyCode::F(12), KeyMods::default())
        ]
    );
}

#[cfg(feature = "terminal")]
#[test]
fn a_held_repeat_follows_focus_into_a_terminal_only_terminal_without_running() {
    let keys = Rc::new(RefCell::new(Vec::new()));
    let app = App::new()
        .mouse(false)
        .terminal_key_policy(crate::TerminalKeyPolicy::TerminalOnly);
    let smoke = TerminalDispatchSmoke {
        keys: keys.clone(),
        inputs: Rc::new(RefCell::new(Vec::new())),
    };
    let mut backend = crate::TestBackend::new_with_app(app, smoke, ());
    let runs = Rc::new(Cell::new(0));
    backend.runner.core.ctx.command_registry().register(
        crate::CommandEntry::builder("app.zoom")
            .shortcut(crate::KeyBinding::from_str("ctrl-g").expect("binding"))
            .handler(Callback::new({
                let runs = runs.clone();
                move |_| runs.set(runs.get() + 1)
            }))
            .build(),
    );
    backend.blur();

    backend.send_key(ctrl_char('g')).expect("press");
    backend.set_focused(node_id_by_key(&backend.runner.core.tree, "terminal"));
    assert!(backend.send_key_repeat(ctrl_char('g')).expect("repeat"));

    assert_eq!(runs.get(), 1, "TerminalOnly never runs app commands");
    assert!(
        keys.borrow().is_empty(),
        "nor does the repeat reach the terminal"
    );
}

/// Component with two focusables, so focus stepping has somewhere to land.
struct HeadlessSnapshotSmoke;

impl Component for HeadlessSnapshotSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        VStack::new()
            .child(Text::new("headless capture"))
            .child(Input::new("").key("first"))
            .child(Input::new("").key("second"))
            .into()
    }
}

fn headless_snapshot_config(
    path: std::path::PathBuf,
    focus_steps: usize,
) -> super::headless_snapshot::HeadlessSnapshotConfig {
    super::headless_snapshot::HeadlessSnapshotConfig {
        format: crate::ui_snapshot::UiSnapshotFileFormat::from_path(&path),
        path,
        viewports: vec![Rect {
            x: 0,
            y: 0,
            w: 48,
            h: 12,
        }],
        suffix_viewports: false,
        frames: 1,
        focus_steps,
        actions: Vec::new(),
        diagnostic: false,
        advance: Duration::ZERO,
        settle: Duration::ZERO,
    }
}

#[test]
fn headless_snapshot_writes_markdown_at_the_requested_viewport() {
    let dir = std::env::temp_dir().join(format!("tui-lipan-headless-md-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("snapshot.md");

    let runner = AppRunner::new(App::new(), HeadlessSnapshotSmoke, ());
    runner
        .run_headless_snapshot(headless_snapshot_config(path.clone(), 0))
        .expect("headless snapshot succeeds");

    let written = std::fs::read_to_string(&path).expect("snapshot file exists");
    assert!(
        written.contains("headless capture"),
        "rendered text should reach the report: {written}"
    );
    assert!(
        written.contains("48x12") || written.contains("w: 48"),
        "report should record the requested viewport: {written}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn headless_snapshot_focus_steps_move_focus_off_the_first_widget() {
    let dir = std::env::temp_dir().join(format!("tui-lipan-headless-focus-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");

    let first = dir.join("first.md");
    AppRunner::new(App::new(), HeadlessSnapshotSmoke, ())
        .run_headless_snapshot(headless_snapshot_config(first.clone(), 0))
        .expect("headless snapshot succeeds");

    let stepped = dir.join("stepped.md");
    AppRunner::new(App::new(), HeadlessSnapshotSmoke, ())
        .run_headless_snapshot(headless_snapshot_config(stepped.clone(), 1))
        .expect("headless snapshot succeeds");

    let first = std::fs::read_to_string(&first).expect("first report");
    let stepped = std::fs::read_to_string(&stepped).expect("stepped report");
    assert_ne!(
        first, stepped,
        "advancing focus should change the captured focus state"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[cfg(feature = "ui-snapshot-png")]
#[test]
fn headless_snapshot_writes_a_real_png() {
    let dir = std::env::temp_dir().join(format!("tui-lipan-headless-png-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("snapshot.png");

    AppRunner::new(App::new(), HeadlessSnapshotSmoke, ())
        .run_headless_snapshot(headless_snapshot_config(path.clone(), 0))
        .expect("headless snapshot succeeds");

    let bytes = std::fs::read(&path).expect("png file exists");
    assert!(
        bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]),
        "expected a PNG signature, got {} bytes",
        bytes.len()
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// Appends typed characters to state, so a key script's effect is observable.
struct KeyScriptSmoke;

impl Component for KeyScriptSmoke {
    type Message = ();
    type Properties = ();
    type State = String;

    fn create_state(&self, _props: &Self::Properties) -> Self::State {
        String::new()
    }

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> crate::KeyUpdate {
        if let KeyCode::Char(ch) = key.code {
            ctx.state.push(ch);
            return crate::KeyUpdate::handled(Update::full());
        }
        crate::KeyUpdate::unhandled(Update::none())
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        Text::new(format!("typed:{}", ctx.state)).into()
    }
}

fn key_script_config(
    path: std::path::PathBuf,
    keys: Vec<KeyEvent>,
) -> super::headless_snapshot::HeadlessSnapshotConfig {
    let actions = keys
        .into_iter()
        .map(crate::automation::AutomationStep::key)
        .collect();
    super::headless_snapshot::HeadlessSnapshotConfig {
        format: crate::ui_snapshot::UiSnapshotFileFormat::from_path(&path),
        path,
        viewports: vec![Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 6,
        }],
        suffix_viewports: false,
        frames: 1,
        focus_steps: 0,
        actions,
        diagnostic: false,
        advance: Duration::ZERO,
        settle: Duration::ZERO,
    }
}

fn char_key(ch: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(ch), KeyMods::default())
}

#[test]
fn headless_snapshot_key_script_reaches_the_component() {
    let dir = std::env::temp_dir().join(format!("tui-lipan-keyscript-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("typed.md");

    AppRunner::new(App::new(), KeyScriptSmoke, ())
        .run_headless_snapshot(key_script_config(
            path.clone(),
            vec![char_key('h'), char_key('i')],
        ))
        .expect("headless snapshot succeeds");

    let written = std::fs::read_to_string(&path).expect("snapshot file exists");
    assert!(
        written.contains("typed:hi"),
        "every scripted key should reach the component in order: {written}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn headless_snapshot_key_script_settles_between_keys() {
    // Regression guard: dispatching the whole script before re-rendering makes
    // each key act on a stale tree, collapsing typed text to its last character.
    let dir = std::env::temp_dir().join(format!("tui-lipan-keysettle-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("typed.md");

    AppRunner::new(App::new(), KeyScriptSmoke, ())
        .run_headless_snapshot(key_script_config(
            path.clone(),
            "abcd".chars().map(char_key).collect(),
        ))
        .expect("headless snapshot succeeds");

    let written = std::fs::read_to_string(&path).expect("snapshot file exists");
    assert!(
        written.contains("typed:abcd"),
        "expected the full typed string, not just the last key: {written}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// A single-column shell: the shown pane follows both focus callbacks and a pane-switch key, so a
/// focus callback left over from startup would switch it back.
struct PaneSwitchSnapshotSmoke;

impl Component for PaneSwitchSnapshotSmoke {
    type Message = &'static str;
    type Properties = ();
    type State = &'static str;

    fn create_state(&self, _props: &Self::Properties) -> Self::State {
        "first"
    }

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        ctx.request_focus("first");
        Update::none()
    }

    fn update(&mut self, pane: Self::Message, ctx: &mut Context<Self>) -> Update {
        ctx.state = pane;
        Update::full()
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> crate::KeyUpdate {
        if key.code == KeyCode::Char('n') {
            ctx.state = "second";
            ctx.request_focus("second");
            return crate::KeyUpdate::handled(Update::full());
        }
        crate::KeyUpdate::unhandled(Update::none())
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let pane = ctx.state;
        List::new()
            .items([ListItem::new(format!("pane:{pane}"))])
            .on_focus(ctx.link().callback(move |()| pane))
            .key(pane)
    }
}

#[test]
fn headless_snapshot_key_script_runs_after_startup_messages() {
    let dir = std::env::temp_dir().join(format!("tui-lipan-paneswitch-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("switch.md");

    AppRunner::new(App::new(), PaneSwitchSnapshotSmoke, ())
        .run_headless_snapshot(key_script_config(path.clone(), vec![char_key('n')]))
        .expect("headless snapshot succeeds");

    let written = std::fs::read_to_string(&path).expect("snapshot file exists");
    assert!(
        written.contains("pane:second") && written.contains("focus_key: `second`"),
        "startup focus callbacks must land before the script, not undo it: {written}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

struct ChordRevealSnapshotSmoke;

impl Component for ChordRevealSnapshotSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        Text::new(if ctx.command_chord_revealed() {
            "REVEALED"
        } else if ctx.command_chord_pending() {
            "PENDING"
        } else {
            "IDLE"
        })
        .into()
    }
}

fn chord_reveal_snapshot_config(
    path: std::path::PathBuf,
    advance: Duration,
) -> super::headless_snapshot::HeadlessSnapshotConfig {
    super::headless_snapshot::HeadlessSnapshotConfig {
        format: crate::ui_snapshot::UiSnapshotFileFormat::from_path(&path),
        path,
        viewports: vec![Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 4,
        }],
        suffix_viewports: false,
        frames: 1,
        focus_steps: 0,
        actions: vec![crate::automation::AutomationStep::key(KeyEvent::new(
            KeyCode::Char('x'),
            KeyMods::CTRL,
        ))],
        diagnostic: false,
        advance,
        settle: Duration::ZERO,
    }
}

fn chord_reveal_snapshot_runner() -> AppRunner<ChordRevealSnapshotSmoke> {
    let runner = AppRunner::new(
        App::new()
            .key_dispatch_policy(crate::KeyDispatchPolicy::AppCommandsFirst)
            .command_chord_reveal_delay(Duration::from_millis(300)),
        ChordRevealSnapshotSmoke,
        (),
    );
    runner.core.ctx.command_registry().register(
        crate::CommandEntry::builder("test.chord")
            .shortcut(crate::KeyBinding::from_str("ctrl-x q").expect("binding"))
            .handler(Callback::new(|_| {}))
            .build(),
    );
    runner
}

#[test]
fn headless_snapshot_advance_reveals_a_time_gated_chord() {
    let dir =
        std::env::temp_dir().join(format!("tui-lipan-headless-advance-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");

    let pending_path = dir.join("pending.md");
    chord_reveal_snapshot_runner()
        .run_headless_snapshot(chord_reveal_snapshot_config(
            pending_path.clone(),
            Duration::ZERO,
        ))
        .expect("pending capture succeeds");
    let pending = std::fs::read_to_string(&pending_path).expect("pending report");
    assert!(
        pending.contains("PENDING"),
        "without a clock advance the reveal delay must still hide the panel: {pending}"
    );
    assert!(!pending.contains("REVEALED"), "{pending}");

    let revealed_path = dir.join("revealed.md");
    chord_reveal_snapshot_runner()
        .run_headless_snapshot(chord_reveal_snapshot_config(
            revealed_path.clone(),
            Duration::from_millis(400),
        ))
        .expect("revealed capture succeeds");
    let revealed = std::fs::read_to_string(&revealed_path).expect("revealed report");
    assert!(
        revealed.contains("REVEALED"),
        "advancing the virtual clock must rebuild the view with the panel: {revealed}"
    );

    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn headless_snapshot_viewports_write_suffixed_files() {
    let dir = std::env::temp_dir().join(format!(
        "tui-lipan-headless-viewports-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("shot.md");

    AppRunner::new(App::new(), HeadlessSnapshotSmoke, ())
        .run_headless_snapshot(super::headless_snapshot::HeadlessSnapshotConfig {
            format: crate::ui_snapshot::UiSnapshotFileFormat::from_path(&path),
            path: path.clone(),
            viewports: vec![
                Rect {
                    x: 0,
                    y: 0,
                    w: 40,
                    h: 8,
                },
                Rect {
                    x: 0,
                    y: 0,
                    w: 60,
                    h: 10,
                },
            ],
            suffix_viewports: true,
            frames: 1,
            focus_steps: 0,
            actions: Vec::new(),
            diagnostic: false,
            advance: Duration::ZERO,
            settle: Duration::ZERO,
        })
        .expect("multi-viewport snapshot succeeds");

    let first = std::fs::read_to_string(dir.join("shot-40x8.md")).expect("40x8 capture");
    let second = std::fs::read_to_string(dir.join("shot-60x10.md")).expect("60x10 capture");
    assert!(
        first.contains("40x8") || first.contains("w: 40"),
        "first capture should record 40x8: {first}"
    );
    assert!(
        second.contains("60x10") || second.contains("w: 60"),
        "second capture should record 60x10: {second}"
    );
    assert!(!path.exists(), "the unsuffixed path must not be written");

    std::fs::remove_dir_all(&dir).ok();
}

/// Component with a clickable button, for exercising control commands.
struct ControlSmoke;

impl Component for ControlSmoke {
    type Message = ();
    type Properties = ();
    type State = bool;

    fn create_state(&self, _props: &Self::Properties) -> Self::State {
        false
    }

    fn update(&mut self, _msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        ctx.state = true;
        Update::full()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let label = if ctx.state { "clicked" } else { "idle" };
        VStack::new()
            .child(Text::new(label).automation_id("label").key("label"))
            .child(
                crate::widgets::Button::new("Go")
                    .on_click(ctx.link().callback(|_| ()))
                    .automation_id("go")
                    .key("go"),
            )
            .into()
    }
}

/// Drive one control command against a laid-out runner and return the reply.
fn control_exchange<C: Component>(
    runner: &mut AppRunner<C>,
    command: &str,
) -> std::result::Result<String, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    runner.handle_control(super::control::ControlRequest {
        id: "test".into(),
        command: command.to_owned(),
        deadline: std::time::Instant::now() + Duration::from_secs(5),
        cancelled: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        reply: tx,
    });
    match rx.recv().expect("a reply is always sent") {
        super::control::ControlReply::Ok(payload) => {
            Ok(String::from_utf8(payload).expect("test replies are text"))
        }
        super::control::ControlReply::Err { message, .. } => Err(message),
    }
}

/// A runner with an initialised, laid-out tree, as the live loop would have.
fn control_runner() -> AppRunner<ControlSmoke> {
    let mut runner = AppRunner::new(App::new(), ControlSmoke, ());
    let bounds = Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 8,
    };
    runner.core.ctx.set_viewport(bounds);
    runner.last_bounds = bounds;
    runner.core.init();
    runner.lay_out(bounds);
    runner
}

#[cfg(all(unix, feature = "mcp"))]
#[test]
fn control_mcp_local_approval_is_single_use_and_origin_follows_each_message() {
    use crate::{McpDecision, McpPolicy, SemanticAction};

    struct Review(Rc<Cell<bool>>);

    impl Component for Review {
        type Properties = ();
        type State = Vec<bool>;
        type Message = bool;

        fn create_state(&self, _: &()) -> Vec<bool> {
            Vec::new()
        }

        fn update(&mut self, approve: bool, ctx: &mut Context<Self>) -> Update {
            let agent = ctx.is_agent_action();
            ctx.state.push(agent);
            if approve && !agent {
                self.0.set(true);
            }
            Update::render()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            VStack::new()
                .child(
                    Button::new("Approve")
                        .on_click(ctx.link().callback(|_| true))
                        .automation_id("approve"),
                )
                .child(
                    Button::new("Apply")
                        .on_click(ctx.link().callback(|_| false))
                        .automation_id("apply"),
                )
                .into()
        }
    }

    let grant = Rc::new(Cell::new(false));
    let mut runner = AppRunner::new(
        App::new().focus_policy(FocusPolicy::Auto),
        Review(grant.clone()),
        (),
    );
    let bounds = Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 12,
    };
    runner.mount(bounds);
    runner.lay_out(bounds);
    let local = runner.core.ctx.link().clone();
    runner.mcp = Some(
        McpPolicy::new()
            .allow("apply", SemanticAction::Click)
            .approve_with(move |_| {
                if grant.replace(false) {
                    // Queued in the same drain as the agent click.
                    local.send(false);
                    McpDecision::Allow
                } else {
                    McpDecision::RequireApproval
                }
            }),
    );
    let act = r#"mcp act {"name":"Apply","action":"click"}"#;
    assert!(control_exchange(&mut runner, act).is_err());
    assert!(control_exchange(&mut runner, r#"mcp act {"id":"approve","action":"click"}"#).is_err());
    assert!(runner.core.ctx.state.is_empty());

    runner
        .headless_dispatch_key(KeyEvent::new(KeyCode::Enter, KeyMods::NONE), bounds)
        .unwrap();
    assert_eq!(runner.core.ctx.state, [false]);
    control_exchange(&mut runner, act).unwrap();
    assert!(control_exchange(&mut runner, act).is_err());
    runner
        .headless_dispatch_key(KeyEvent::new(KeyCode::Enter, KeyMods::NONE), bounds)
        .unwrap();
    assert_eq!(runner.core.ctx.state, [false, false, true, false]);
}

/// A client acts on the control directly, so what a click would hit first does not matter. Only an
/// overlay that keeps the focus shuts out what is behind it.
#[cfg(all(unix, feature = "mcp"))]
#[test]
fn control_mcp_acts_beside_an_open_popup_but_not_behind_one_that_keeps_focus() {
    use crate::{InputEvent, McpPolicy, Popover, SemanticAction, Toast};

    struct Search {
        keeps_focus: Option<bool>,
        toast: bool,
        log: Rc<RefCell<Vec<String>>>,
    }

    impl Component for Search {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _: &()) {}

        fn init(&mut self, ctx: &mut Context<Self>) -> Update {
            if self.toast {
                ctx.toast()
                    .push(Toast::new("Saved the file").duration(60.0));
            }
            Update::full()
        }

        fn update(&mut self, (): (), _: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, _: &Context<Self>) -> Element {
            let [typed, pressed, closed] = [0; 3].map(|_| Rc::clone(&self.log));
            let input = Input::new("").on_change(Callback::new(move |event: InputEvent| {
                typed.borrow_mut().push(event.value.to_string());
            }));
            let popover = Popover::new()
                .trigger(input.automation_id("q"))
                .content(Text::new("suggestion"))
                .open(self.keeps_focus.is_some())
                .capture_focus(self.keeps_focus == Some(true))
                .on_close(Callback::new(move |_| {
                    closed.borrow_mut().push("closed".into())
                }));
            let other = Button::new("Other")
                .width(Length::Flex(1))
                .on_click(Callback::new(move |_| {
                    pressed.borrow_mut().push("pressed".into())
                }));
            VStack::new()
                .child(popover)
                .child(Spacer::new().height(Length::Flex(1)))
                .child(Element::from(other).automation_id("other"))
                .child(Spacer::new().height(Length::Px(2)))
                .into()
        }
    }

    let set_text = r#"mcp act {"id":"q","action":"set_text","text":"lipan"}"#;
    let focus = r#"mcp act {"id":"q","action":"focus"}"#;
    let click = r#"mcp act {"id":"other","action":"click"}"#;
    for (keeps_focus, toast) in [
        (None, false),
        (Some(false), false),
        (None, true),
        (Some(true), false),
    ] {
        let log = Rc::new(RefCell::new(Vec::new()));
        let root = Search {
            keeps_focus,
            toast,
            log: Rc::clone(&log),
        };
        // The button is as wide as the screen and the toast lies over its centre.
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 20,
            h: 9,
        };
        let mut runner = AppRunner::new(App::new(), root, ());
        runner.mount(bounds);
        runner.lay_out(bounds);
        let covered = |runner: &AppRunner<Search>| {
            let tree = runner.core.semantic_tree(None);
            let is_other = |node: &&crate::SemanticNode| node.automation_id == Some("other".into());
            tree.nodes().find(is_other).unwrap().covered
        };
        assert_eq!(covered(&runner), keeps_focus.is_some() || toast);
        let grants = [SemanticAction::SetValue, SemanticAction::Focus];
        let policy = grants
            .into_iter()
            .fold(McpPolicy::new(), |policy, grant| policy.allow("q", grant));
        runner.mcp = Some(policy.allow("other", SemanticAction::Click));

        let shut_out = keeps_focus == Some(true);
        let listed = control_exchange(&mut runner, "mcp inspect").unwrap();
        for action in ["set_text", "focus", "click"] {
            let action = format!("\"{action}\"");
            assert_eq!(!listed.contains(&action), shut_out, "{action}: {listed}");
        }
        let answers = [set_text, focus, click].map(|act| control_exchange(&mut runner, act));
        let expected: &[&str] = if shut_out { &[] } else { &["lipan", "pressed"] };
        assert_eq!(*log.borrow(), expected, "{answers:?}");
        for answer in answers {
            assert_eq!(answer.is_err(), shut_out, "{answer:?}");
        }
    }
}

/// "Picked up" says what of, which must not carry private text out of the content it names.
#[cfg(all(unix, feature = "mcp", feature = "ui-snapshot-json"))]
#[test]
fn control_never_moves_private_content_into_the_name_of_what_is_dragged() {
    use crate::{DragPayload, DragSource, DropTarget, McpPolicy};

    struct Vault;
    impl Component for Vault {
        type Message = ();
        type Properties = ();
        type State = ();
        fn create_state(&self, _: &()) {}
        fn update(&mut self, (): (), _: &mut Context<Self>) -> Update {
            Update::none()
        }
        fn view(&self, _: &Context<Self>) -> Element {
            let secret = |text| Element::from(VStack::new().child(Text::new(text)));
            let card = DragSource::new()
                .focusable(true)
                .on_drag_start(|_| Some(Box::new(1_u32) as Box<dyn DragPayload>))
                .child(secret("ACCT-4417").sensitive_value(true));
            let safe = VStack::new()
                .child(secret("PIN-9999").sensitive_value(true))
                .child(Text::new("Unlisted"));
            let target = DropTarget::new().on_drop(Callback::new(|_| ()));
            VStack::new()
                .child(Element::from(card).automation_id("card"))
                .child(Element::from(target.child(safe)).automation_id("safe"))
                .into()
        }
    }

    let bounds = Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 8,
    };
    let mut runner = AppRunner::new(App::new().focus_policy(FocusPolicy::Auto), Vault, ());
    runner.mount(bounds);
    runner.lay_out(bounds);
    let written = |runner: &mut AppRunner<Vault>| {
        ["snapshot json", "snapshot"].map(|command| {
            let text = control_exchange(runner, command).unwrap();
            ["ACCT-4417", "PIN-9999", "Picked up"].map(|part| text.matches(part).count())
        })
    };
    let at_rest = written(&mut runner);
    control_exchange(&mut runner, "act focus:#card;key:space").unwrap();

    let tree = runner.core.semantic_tree(runner.focus.focused);
    let said = |id: &'static str| {
        let has_id = |node: &&crate::SemanticNode| node.automation_id == Some(id.into());
        let node = tree.nodes().find(has_id).unwrap();
        let value = node.value.as_ref().and_then(|value| value.text.clone());
        (node.name.clone(), value.unwrap())
    };
    assert_eq!(said("card"), (None, "Picked up".to_owned()));
    let unlisted = Some("Unlisted".to_owned());
    assert_eq!(said("safe"), (unlisted, "Insert before".to_owned()));

    // Each private text is still written only where it is drawn.
    for (rest, drag) in at_rest.into_iter().zip(written(&mut runner)) {
        assert!(rest[0] > 0 && rest[2] == 0 && drag[2] > 0);
        assert_eq!(rest[..2], drag[..2]);
    }

    runner.mcp = Some(McpPolicy::new().expose("card").expose("safe"));
    let listed = control_exchange(&mut runner, "mcp inspect").unwrap();
    for (value, private) in [("Picked up", "ACCT-4417"), ("Insert before", "Unlisted")] {
        assert!(listed.contains(value), "{listed}");
        assert!(!listed.contains(private), "{listed}");
    }
    assert!(!listed.contains("PIN-9999"), "{listed}");
}

#[test]
fn control_ping_answers_pong() {
    let mut runner = control_runner();
    assert_eq!(control_exchange(&mut runner, "ping"), Ok("pong".to_owned()));
}

#[test]
fn control_automation_errors_have_stable_codes() {
    assert_eq!(
        super::headless::automation_error_code(&crate::automation::AutomationError::Cancelled),
        "CANCELLED"
    );
    assert_eq!(
        super::headless::automation_error_code(&crate::automation::AutomationError::NotActionable),
        "NOT_ACTIONABLE"
    );
}

#[test]
fn control_keys_lists_rendered_automation_ids() {
    let mut runner = control_runner();
    let keys = control_exchange(&mut runner, "keys").expect("keys");
    let listed: Vec<&str> = keys.lines().collect();
    assert!(listed.contains(&"go"), "{keys}");
    assert!(listed.contains(&"label"), "{keys}");
}

#[test]
fn control_snapshot_reflects_the_live_viewport() {
    let mut runner = control_runner();
    let markdown = control_exchange(&mut runner, "snapshot").expect("snapshot");
    assert!(
        markdown.contains("40x8"),
        "snapshot should use the laid-out viewport, not 0x0: {markdown}"
    );
    assert!(markdown.contains("idle"), "{markdown}");
}

#[test]
fn control_act_clicks_a_widget_by_automation_id() {
    let mut runner = control_runner();
    assert_eq!(
        control_exchange(&mut runner, "act click:#go"),
        Ok(String::new())
    );

    let markdown = control_exchange(&mut runner, "snapshot").expect("snapshot");
    assert!(
        markdown.contains("clicked"),
        "the click should have reached the button: {markdown}"
    );
}

#[test]
fn control_act_uses_semantic_selectors_and_persistent_resize() {
    let mut runner = control_runner();
    assert_eq!(
        control_exchange(&mut runner, "act resize:52x11;click:@button=Go"),
        Ok(String::new())
    );

    assert_eq!(runner.core.viewport().w, 52);
    assert_eq!(runner.core.viewport().h, 11);
    let markdown = control_exchange(&mut runner, "snapshot").expect("snapshot");
    assert!(markdown.contains("clicked"), "{markdown}");
    assert!(markdown.contains("52x11"), "{markdown}");
}

#[test]
fn control_act_on_a_missing_automation_id_reports_an_error() {
    let mut runner = control_runner();
    let err = control_exchange(&mut runner, "act click:#nope").expect_err("must fail");
    assert!(err.contains("nope"), "{err}");
}

#[test]
fn control_rejects_unknown_commands_without_touching_the_ui() {
    let mut runner = control_runner();
    let err = control_exchange(&mut runner, "frobnicate").expect_err("must fail");
    assert!(err.contains("expected"), "{err}");
    // The UI must be untouched by a rejected command.
    let markdown = control_exchange(&mut runner, "snapshot").expect("snapshot");
    assert!(markdown.contains("idle"), "{markdown}");
}

#[test]
fn control_quit_asks_the_app_to_exit() {
    let mut runner = control_runner();
    assert!(!runner.core.ctx.should_quit());
    assert_eq!(control_exchange(&mut runner, "quit"), Ok(String::new()));
    assert!(runner.core.ctx.should_quit());
}

#[test]
fn control_highlight_by_key_reports_the_widget_rect() {
    let mut runner = control_runner();
    let rect = control_exchange(&mut runner, "highlight go").expect("highlight");
    assert!(rect.contains('x'), "should report a rect, got {rect}");
    assert!(runner.highlight().is_some());
}

#[test]
fn control_highlight_by_id_marks_the_widget_that_replaced_an_exiting_one() {
    struct Pages;

    impl Component for Pages {
        type Message = ();
        type Properties = ();
        type State = usize;

        fn create_state(&self, _: &()) -> usize {
            0
        }

        fn update(&mut self, (): (), ctx: &mut Context<Self>) -> Update {
            ctx.state += 1;
            Update::full()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            let page = Text::new(["Old", "Successor"][ctx.state]).automation_id("page");
            let exit = crate::ExitAnimation::new(500);
            let page = crate::Animated::new(page).auto_exit(exit);
            VStack::new()
                .child(Element::from(page).key(ctx.state.to_string()))
                .into()
        }
    }

    let mut backend = crate::TestBackend::new_with_viewport(
        Pages,
        Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 8,
        },
    );
    backend.render();
    backend.dispatch(()).unwrap();
    backend.render();
    let runner = &mut backend.runner;
    let is_page = |node: &&crate::core::node::Node| node.automation_id == Some("page".into());
    assert_eq!(runner.core.tree.iter().filter(is_page).count(), 2);
    let tree = runner.core.semantic_tree(None);
    let has_id = |node: &&crate::SemanticNode| node.automation_id == Some("page".into());
    let live = tree.nodes().find(has_id).unwrap().bounds;
    control_exchange(runner, "highlight page").unwrap();
    assert_eq!(runner.highlight().map(|mark| mark.rect), Some(live));
}

#[test]
fn control_highlight_by_cell_picks_the_smallest_widget() {
    let mut runner = control_runner();
    // The button is a small leaf inside a full-width stack; an inspector should
    // land on the leaf, not the container that happens to contain the cell.
    let button = runner
        .rect_for_key(&crate::core::element::Key::from("go".to_owned()))
        .expect("button is rendered");
    let cell = format!("highlight {},{}", button.x, button.y);

    control_exchange(&mut runner, &cell).expect("highlight by cell");
    assert_eq!(
        runner.highlight().map(|highlight| highlight.rect),
        Some(button),
        "cell targeting should resolve to the smallest covering widget"
    );
}

#[test]
fn control_highlight_clear_removes_the_outline() {
    let mut runner = control_runner();
    control_exchange(&mut runner, "highlight go").expect("highlight");
    assert!(runner.highlight().is_some());

    control_exchange(&mut runner, "highlight clear").expect("clear");
    assert!(runner.highlight().is_none());
}

#[test]
fn control_highlight_on_a_missing_key_reports_an_error() {
    let mut runner = control_runner();
    let err = control_exchange(&mut runner, "highlight nope").expect_err("must fail");
    assert!(err.contains("nope"), "{err}");
    assert!(
        runner.highlight().is_none(),
        "a failed highlight sets nothing"
    );
}

#[test]
fn control_highlight_marks_cells_in_the_captured_frame() {
    // The outline has to reach captures, not just the live paint, or an agent
    // cannot see what it highlighted.
    let mut runner = control_runner();
    let plain = runner.capture_off_screen(runner.last_bounds);

    control_exchange(&mut runner, "highlight go").expect("highlight");
    let marked = runner.capture_off_screen(runner.last_bounds);

    assert_ne!(
        plain.cells, marked.cells,
        "highlighting should change the rendered frame"
    );
}

/// Esc cancels a pending chord, and a keystroke that cancels a chord must not also reach the pane.
/// A leaked `Esc` is not a harmless extra byte: terminals read `ESC` followed by a key as `Alt+key`,
/// so cancelling the prefix silently turns the *next* keystroke into a meta chord.
#[cfg(feature = "terminal")]
#[test]
fn esc_cancelling_a_pending_chord_is_not_forwarded_to_the_terminal() {
    let keys = Rc::new(RefCell::new(Vec::new()));
    let app = App::new()
        .mouse(false)
        .key_dispatch_policy(crate::KeyDispatchPolicy::AppCommandsFirst)
        .terminal_key_policy(crate::TerminalKeyPolicy::AppCommandsThenTerminal);
    let mut runner = AppRunner::new(
        app,
        TerminalDispatchSmoke {
            keys: keys.clone(),
            inputs: Rc::new(RefCell::new(Vec::new())),
        },
        (),
    );
    init_runner(
        &mut runner,
        TerminalDispatchSmoke {
            keys: keys.clone(),
            inputs: Rc::new(RefCell::new(Vec::new())),
        },
        Rect {
            x: 0,
            y: 0,
            w: 20,
            h: 5,
        },
    );
    runner.core.ctx.command_registry().register(
        crate::CommandEntry::builder("mux.detach")
            .shortcut(crate::KeyBinding::from_str("ctrl-a d").expect("binding"))
            .handler(Callback::new(|_| {}))
            .build(),
    );
    let terminal = node_id_by_key(&runner.core.tree, "terminal");
    runner.focus.focused = Some(terminal);

    assert!(runner.dispatch_layered_key(ctrl_char('a')).consumed);
    let cancel = runner.dispatch_layered_key(key(KeyCode::Esc));
    assert!(cancel.consumed, "the cancelling Esc is spent on the cancel");
    assert!(
        runner
            .core
            .ctx
            .env()
            .command_chord_pending_since
            .get()
            .is_none()
    );
    assert!(
        keys.borrow().is_empty(),
        "Esc must not reach the pane: {:?}",
        keys.borrow()
    );

    // With no chord pending, Esc is an ordinary key and must still reach the pane - a vim user in a
    // pane presses it constantly.
    let plain = runner.dispatch_layered_key(key(KeyCode::Esc));
    assert!(
        plain.consumed,
        "forwarded to the terminal counts as handled"
    );
    assert_eq!(keys.borrow().as_slice(), &[key(KeyCode::Esc)]);
}

/// `CancelOnly` must actually swallow the mismatching key, not merely stop replaying the prefix:
/// once the prefix has been pressed the user is in the app's command state, and an unbound key
/// there means "nothing", not "type this into the pane".
#[cfg(feature = "terminal")]
#[test]
fn cancel_only_swallows_an_unbound_key_after_the_prefix() {
    let keys = Rc::new(RefCell::new(Vec::new()));
    let app = App::new()
        .mouse(false)
        .key_dispatch_policy(crate::KeyDispatchPolicy::AppCommandsFirst)
        .terminal_key_policy(crate::TerminalKeyPolicy::AppCommandsThenTerminal)
        .chord_mismatch_policy(crate::ChordMismatchPolicy::CancelOnly);
    let mut runner = AppRunner::new(
        app,
        TerminalDispatchSmoke {
            keys: keys.clone(),
            inputs: Rc::new(RefCell::new(Vec::new())),
        },
        (),
    );
    init_runner(
        &mut runner,
        TerminalDispatchSmoke {
            keys: keys.clone(),
            inputs: Rc::new(RefCell::new(Vec::new())),
        },
        Rect {
            x: 0,
            y: 0,
            w: 20,
            h: 5,
        },
    );
    runner.core.ctx.command_registry().register(
        crate::CommandEntry::builder("mux.detach")
            .shortcut(crate::KeyBinding::from_str("ctrl-a d").expect("binding"))
            .handler(Callback::new(|_| {}))
            .build(),
    );
    let terminal = node_id_by_key(&runner.core.tree, "terminal");
    runner.focus.focused = Some(terminal);

    assert!(runner.dispatch_layered_key(ctrl_char('a')).consumed);
    runner.dispatch_layered_key(key(KeyCode::Char('x')));
    assert!(
        keys.borrow().is_empty(),
        "an unbound key after the prefix must not reach the pane: {:?}",
        keys.borrow()
    );
    assert!(
        runner
            .core
            .ctx
            .env()
            .command_chord_pending_since
            .get()
            .is_none(),
        "and the chord must end"
    );

    // The following key is ordinary again.
    runner.dispatch_layered_key(key(KeyCode::Char('x')));
    assert_eq!(keys.borrow().as_slice(), &[key(KeyCode::Char('x'))]);
}

/// Reveals itself only once a `Link::command_after` timer fires, the shape any app uses for a delayed
/// affordance: a spawn animation's opacity gate, a which-key panel, a debounced result.
struct DeferredRevealSmoke;

impl Component for DeferredRevealSmoke {
    type Message = ();
    type Properties = ();
    type State = bool;

    fn create_state(&self, _props: &Self::Properties) -> Self::State {
        false
    }

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        Update::command_only(
            ctx.link()
                .command_after(Duration::from_millis(120), |link| {
                    link.send(());
                }),
        )
    }

    fn update(&mut self, _msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        ctx.state = true;
        Update::full()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        Text::new(if ctx.state { "revealed" } else { "hidden" }).into()
    }
}

/// Content arrives from a background task that has to actually wait - the shape of a subprocess
/// answering, a socket delivering, or any thread the framework cannot fake with a clock.
///
/// It arrives after a while, or, held back, once the test lets it: then it has not arrived during
/// a capture however slow a loaded machine makes the capture.
struct AsyncArrivalSmoke(Option<std::sync::mpsc::Receiver<()>>);

impl AsyncArrivalSmoke {
    /// How long the task takes when it is not held back.
    const TAKES: Duration = Duration::from_millis(80);

    fn after_a_while() -> Self {
        Self(None)
    }

    /// The task, and what lets it arrive when it is dropped.
    fn held_back() -> (Self, std::sync::mpsc::Sender<()>) {
        let (release, held) = std::sync::mpsc::channel();
        (Self(Some(held)), release)
    }
}

impl Component for AsyncArrivalSmoke {
    type Message = ();
    type Properties = ();
    type State = bool;

    fn create_state(&self, _props: &Self::Properties) -> Self::State {
        false
    }

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        let held = self.0.take();
        Update::command_only(ctx.link().command(move |link| {
            match held {
                Some(held) => {
                    let _ = held.recv();
                }
                None => std::thread::sleep(Self::TAKES),
            }
            link.send(());
        }))
    }

    fn update(&mut self, _msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        ctx.state = true;
        Update::full()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        Text::new(if ctx.state { "arrived" } else { "waiting" }).into()
    }
}

fn settle_snapshot_config(
    path: std::path::PathBuf,
    advance: Duration,
    settle: Duration,
) -> super::headless_snapshot::HeadlessSnapshotConfig {
    super::headless_snapshot::HeadlessSnapshotConfig {
        format: crate::ui_snapshot::UiSnapshotFileFormat::from_path(&path),
        path,
        viewports: vec![Rect {
            x: 0,
            y: 0,
            w: 24,
            h: 3,
        }],
        suffix_viewports: false,
        frames: 2,
        focus_steps: 0,
        actions: Vec::new(),
        diagnostic: false,
        advance,
        settle,
    }
}

fn capture_to_string<C>(
    component: C,
    config: super::headless_snapshot::HeadlessSnapshotConfig,
) -> String
where
    C: Component<Properties = ()> + 'static,
{
    let path = config.path.clone();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("temp dir");
    }
    AppRunner::new(App::new(), component, ())
        .run_headless_snapshot(config)
        .expect("headless snapshot succeeds");
    std::fs::read_to_string(&path).expect("snapshot file exists")
}

fn snapshot_dir(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("tui-lipan-{name}-{}", std::process::id()))
}

#[test]
fn a_virtual_advance_fires_a_deferred_command_so_its_state_is_captured() {
    let dir = snapshot_dir("deferred-reveal");

    // Without an advance the timer's deadline never arrives: the capture loop is synchronous and
    // never sleeps, so the reveal is still pending.
    let pending = capture_to_string(
        DeferredRevealSmoke,
        settle_snapshot_config(dir.join("pending.md"), Duration::ZERO, Duration::ZERO),
    );
    assert!(
        pending.contains("hidden") && !pending.contains("revealed"),
        "expected the reveal still pending:\n{pending}"
    );

    // Advancing past the delay runs it, which is the gap this closes - an application cannot settle
    // a framework-owned timer itself, and the harness has no wall clock for it to wait on.
    let revealed = capture_to_string(
        DeferredRevealSmoke,
        settle_snapshot_config(
            dir.join("revealed.md"),
            Duration::from_millis(200),
            Duration::ZERO,
        ),
    );
    assert!(
        revealed.contains("revealed"),
        "expected the advance to fire the deferred command:\n{revealed}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_real_settle_lets_asynchronous_work_land_before_capture() {
    let dir = snapshot_dir("async-arrival");

    // A virtual clock cannot make a background task finish, however far it is advanced: it takes
    // no real time.
    let advance = Duration::from_secs(5);
    let (smoke, release) = AsyncArrivalSmoke::held_back();
    let started = std::time::Instant::now();
    let waiting = capture_to_string(
        smoke,
        settle_snapshot_config(dir.join("waiting.md"), advance, Duration::ZERO),
    );
    assert!(
        started.elapsed() < advance,
        "advancing a virtual clock must not wait in real time"
    );
    drop(release);
    assert!(
        waiting.contains("waiting") && !waiting.contains("arrived"),
        "advancing a virtual clock must not fake a background thread:\n{waiting}"
    );

    // Real time, pumped, does.
    let settle = Duration::from_millis(400);
    let started = std::time::Instant::now();
    let arrived = capture_to_string(
        AsyncArrivalSmoke::after_a_while(),
        settle_snapshot_config(dir.join("arrived.md"), Duration::ZERO, settle),
    );
    assert!(started.elapsed() >= settle, "the settle waits in real time");
    assert!(
        arrived.contains("arrived"),
        "expected the settle to let the background task land:\n{arrived}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn a_script_sleep_waits_in_real_time_where_the_author_put_it() {
    let dir = snapshot_dir("script-sleep");

    // `sleep:` exists so a wait can sit *between* scripted actions. The settle runs before the script
    // only, so it cannot serve this: an author who needs to wait after a key has nowhere else to say
    // so, and settling again afterwards would finish every animation the key started.
    let sleep = Duration::from_millis(400);
    let mut config = settle_snapshot_config(dir.join("slept.md"), Duration::ZERO, Duration::ZERO);
    config.actions = vec![crate::automation::AutomationStep::sleep(sleep)];
    let started = std::time::Instant::now();
    let slept = capture_to_string(AsyncArrivalSmoke::after_a_while(), config);
    assert!(
        started.elapsed() >= sleep,
        "a scripted sleep waits in real time"
    );
    assert!(
        slept.contains("arrived"),
        "a scripted sleep should let the background task land:\n{slept}"
    );

    // Same script with a virtual wait instead: the clock moves, the thread does not, and no real
    // time passes for it.
    let advance = Duration::from_secs(5);
    let mut config = settle_snapshot_config(dir.join("waited.md"), Duration::ZERO, Duration::ZERO);
    config.actions = vec![crate::automation::AutomationStep::advance(advance)];
    let (smoke, release) = AsyncArrivalSmoke::held_back();
    let started = std::time::Instant::now();
    let waited = capture_to_string(smoke, config);
    assert!(
        started.elapsed() < advance,
        "a virtual wait must not wait in real time"
    );
    drop(release);
    assert!(
        waited.contains("waiting"),
        "a virtual wait must not stand in for real time:\n{waited}"
    );
    std::fs::remove_dir_all(&dir).ok();
}

struct KeyCaptureRecorder {
    keys: Rc<RefCell<Vec<KeyEvent>>>,
}

impl Component for KeyCaptureRecorder {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        let keys = self.keys.clone();
        crate::widgets::KeyCapture::new()
            .on_key(crate::callback::KeyHandler::new(move |key| {
                keys.borrow_mut().push(key);
                true
            }))
            .key("capture")
    }
}

#[test]
fn key_capture_records_a_framework_chord_prefix_before_the_chord_claims_it() {
    let keys = Rc::new(RefCell::new(Vec::new()));
    let app = crate::App::new()
        .user_keymap_policy(crate::UserKeymapPolicy::Disabled)
        .framework_keymap(crate::FrameworkKeymap::default().bind(
            crate::FrameworkAction::Quit,
            crate::KeyBindings::from_str("ctrl-x b").expect("binding"),
        ));
    let mut runner = AppRunner::new(app, KeyCaptureRecorder { keys: keys.clone() }, ());
    init_runner(
        &mut runner,
        KeyCaptureRecorder { keys: keys.clone() },
        Rect {
            x: 0,
            y: 0,
            w: 20,
            h: 5,
        },
    );
    runner.focus.focused = Some(node_id_by_key(&runner.core.tree, "capture"));

    let prefix = runner.dispatch_layered_key(ctrl_char('x'));
    let second = runner.dispatch_layered_key(key(KeyCode::Char('b')));

    assert!(prefix.consumed && second.consumed);
    assert!(
        !second.quit,
        "the recorder spent both keys, so no chord completed"
    );
    assert_eq!(
        keys.borrow().as_slice(),
        &[ctrl_char('x'), key(KeyCode::Char('b'))]
    );
}

#[derive(Clone)]
struct ChordInputRecorder {
    values: Rc<RefCell<Vec<String>>>,
    anchor: Option<usize>,
}

impl Component for ChordInputRecorder {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _: &()) -> Self::State {}

    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _: &Context<Self>) -> Element {
        let values = self.values.clone();
        Input::new("helloworld")
            .cursor(5)
            .anchor(self.anchor)
            .on_change(Callback::new(move |event: crate::widgets::InputEvent| {
                values.borrow_mut().push(event.value.to_string());
            }))
            .key("input")
    }
}

fn chord_input_runner(
    action: crate::FrameworkAction,
    values: &Rc<RefCell<Vec<String>>>,
) -> AppRunner<ChordInputRecorder> {
    bound_input_runner(action, "ctrl-g u", None, values)
}

fn bound_input_runner(
    action: crate::FrameworkAction,
    keys: &str,
    anchor: Option<usize>,
    values: &Rc<RefCell<Vec<String>>>,
) -> AppRunner<ChordInputRecorder> {
    let app = crate::App::new()
        .user_keymap_policy(crate::UserKeymapPolicy::Disabled)
        .framework_keymap(
            crate::FrameworkKeymap::default()
                .bind(action, crate::KeyBindings::from_str(keys).expect("binding")),
        );
    let component = ChordInputRecorder {
        values: values.clone(),
        anchor,
    };
    let mut runner = AppRunner::new(app, component.clone(), ());
    init_runner(
        &mut runner,
        component,
        Rect {
            x: 0,
            y: 0,
            w: 20,
            h: 5,
        },
    );
    runner.focus.focused = Some(node_id_by_key(&runner.core.tree, "input"));
    runner
}

#[test]
fn chord_runs_a_text_action_on_the_focused_input_without_typing_its_final_key() {
    let values = Rc::new(RefCell::new(Vec::new()));
    let mut runner = chord_input_runner(crate::FrameworkAction::DeleteToLineStart, &values);

    let prefix = runner.dispatch_layered_key(ctrl_char('g'));
    let last = runner.dispatch_layered_key(key(KeyCode::Char('u')));

    assert!(prefix.consumed && last.consumed);
    assert_eq!(values.borrow().as_slice(), ["world"]);
}

#[derive(Clone)]
struct ClickableTextArea;

impl Component for ClickableTextArea {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _: &()) -> Self::State {}

    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _: &Context<Self>) -> Element {
        TextArea::new("abcdef")
            .cursor(3)
            .on_change(Callback::new(|_| {}))
            .key("area")
    }
}

#[test]
fn clicking_a_text_area_forgets_the_row_end_at_the_same_byte() {
    let mut runner = AppRunner::new(App::new(), ClickableTextArea, ());
    init_runner(
        &mut runner,
        ClickableTextArea,
        Rect {
            x: 0,
            y: 0,
            w: 20,
            h: 5,
        },
    );
    let id = node_id_by_key(&runner.core.tree, "area");
    runner.focus.focused = Some(id);
    let mut editor = TextEditor::new("abcdef");
    editor.set_cursor(3);
    editor.visual_row_end = Some(3);
    runner.widgets.textarea_history.insert(id, editor);

    let _ = runner.dispatch_mouse(MouseEvent {
        x: 3,
        y: 0,
        kind: MouseKind::Down(MouseButton::Left),
        mods: KeyMods::default(),
    });

    assert_eq!(runner.widgets.textarea_history[&id].visual_row_end, None);
}

#[test]
fn rust_binding_on_the_copy_key_edits_a_selected_input_instead_of_copying() {
    let values = Rc::new(RefCell::new(Vec::new()));
    let mut runner = bound_input_runner(
        crate::FrameworkAction::DeleteToLineStart,
        "ctrl-c",
        Some(2),
        &values,
    );

    let result = runner.dispatch_layered_key(ctrl_char('c'));

    assert!(result.consumed);
    assert_eq!(values.borrow().as_slice(), ["heworld"]);
}

#[test]
fn chord_ending_in_the_copy_key_completes_on_a_selected_input() {
    let values = Rc::new(RefCell::new(Vec::new()));
    let mut runner = bound_input_runner(
        crate::FrameworkAction::DeleteToLineStart,
        "ctrl-g ctrl-c",
        Some(2),
        &values,
    );

    runner.dispatch_layered_key(ctrl_char('g'));
    let last = runner.dispatch_layered_key(ctrl_char('c'));

    assert!(last.consumed);
    assert_eq!(values.borrow().as_slice(), ["heworld"]);
}

#[test]
fn copy_key_that_breaks_a_chord_copies_and_cancels_the_chord() {
    let values = Rc::new(RefCell::new(Vec::new()));
    let mut runner = bound_input_runner(
        crate::FrameworkAction::DeleteToLineStart,
        "ctrl-g u",
        Some(2),
        &values,
    );

    runner.dispatch_layered_key(ctrl_char('g'));
    assert!(runner.dispatch_layered_key(ctrl_char('c')).consumed);
    assert!(values.borrow().is_empty(), "copy edits nothing");
    runner.dispatch_layered_key(key(KeyCode::Char('u')));

    assert_eq!(
        values.borrow().as_slice(),
        ["heuworld"],
        "u is typed over the selection, not the end of a stale chord"
    );
}

#[test]
fn chord_for_a_non_text_action_does_not_type_its_final_key() {
    let values = Rc::new(RefCell::new(Vec::new()));
    let mut runner = chord_input_runner(crate::FrameworkAction::Copy, &values);

    runner.dispatch_layered_key(ctrl_char('g'));
    let last = runner.dispatch_layered_key(key(KeyCode::Char('u')));

    assert!(last.consumed);
    assert!(values.borrow().is_empty());
}

#[cfg(feature = "terminal")]
#[derive(Clone)]
struct TerminalFocusReportSmoke {
    views: Rc<Cell<usize>>,
    screens: [Rc<RefCell<crate::widgets::TerminalScreen>>; 2],
    reports: Rc<RefCell<Vec<(usize, crate::widgets::TerminalInputKind)>>>,
}

#[cfg(feature = "terminal")]
impl Component for TerminalFocusReportSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _: &()) -> Self::State {}

    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _: &Context<Self>) -> Element {
        self.views.set(self.views.get() + 1);
        VStack::new()
            .children(self.screens.iter().enumerate().map(|(index, screen)| {
                let reports = self.reports.clone();
                Terminal::new()
                    .screen(crate::widgets::TerminalScreenHandle::new(screen.clone()))
                    .on_input(Callback::new(
                        move |event: crate::widgets::TerminalInputEvent| {
                            reports.borrow_mut().push((index, event.kind));
                        },
                    ))
                    .key(format!("terminal-{index}"))
            }))
            .into()
    }
}

/// A session replay can enable reports after focus was assigned. Refreshing the live screen
/// must announce that focus once, without requiring a click or rebuilding the widget tree.
#[cfg(feature = "terminal")]
#[test]
fn terminal_focus_reports_follow_live_mode_and_window_changes() {
    use crate::widgets::{
        TerminalInputKind::{FocusIn, FocusOut},
        TerminalScreen,
    };

    let screens = std::array::from_fn(|_| Rc::new(RefCell::new(TerminalScreen::new(4, 20, 10))));
    let reports = Rc::new(RefCell::new(Vec::new()));
    let component = TerminalFocusReportSmoke {
        views: Rc::new(Cell::new(0)),
        screens: screens.clone(),
        reports: reports.clone(),
    };
    let mut runner = AppRunner::new(App::new().mouse(false), component.clone(), ());
    init_runner(
        &mut runner,
        component,
        Rect {
            x: 0,
            y: 0,
            w: 20,
            h: 8,
        },
    );
    let first = node_id_by_key(&runner.core.tree, "terminal-0");
    let second = node_id_by_key(&runner.core.tree, "terminal-1");
    runner.focus.focused = Some(first);
    runner.emit_terminal_focus_change();
    assert!(reports.borrow().is_empty());

    let refresh = |runner: &mut AppRunner<TerminalFocusReportSmoke>| {
        runner.core.tree.refresh_live_terminals_detailed();
        runner.emit_terminal_focus_change();
    };
    screens[0].borrow_mut().process_bytes(b"\x1b[?1004h");
    refresh(&mut runner);
    assert_eq!(*reports.borrow(), vec![(0, FocusIn)]);
    refresh(&mut runner);
    assert_eq!(
        reports.borrow().len(),
        1,
        "ordinary output must not repeat focus-in"
    );

    screens[1].borrow_mut().process_bytes(b"\x1b[?1004h");
    refresh(&mut runner);
    assert_eq!(
        reports.borrow().len(),
        1,
        "background panes must not receive focus-in"
    );
    runner.focus.focused = Some(second);
    refresh(&mut runner);
    assert_eq!(
        *reports.borrow(),
        vec![(0, FocusIn), (0, FocusOut), (1, FocusIn)]
    );

    runner.focus.window_focused = false;
    refresh(&mut runner);
    runner.focus.window_focused = true;
    refresh(&mut runner);
    assert_eq!(&reports.borrow()[3..], &[(1, FocusOut), (1, FocusIn)]);

    screens[1].borrow_mut().process_bytes(b"\x1b[?1004l");
    refresh(&mut runner);
    assert_eq!(
        reports.borrow().len(),
        5,
        "disabled reporting must stay silent"
    );
    screens[1].borrow_mut().process_bytes(b"\x1b[?1004h");
    refresh(&mut runner);
    assert_eq!(reports.borrow().last(), Some(&(1, FocusIn)));
}

/// A preview may replace the focused terminal in place or move it into a new subtree.
#[cfg(feature = "terminal")]
#[test]
fn terminal_focus_reports_pause_during_preview() {
    use crate::widgets::{
        TerminalInputEvent,
        TerminalInputKind::{FocusIn, FocusOut},
        TerminalScreen,
    };
    for replace_subtree in [false, true] {
        let screen = Rc::new(RefCell::new(TerminalScreen::new(4, 20, 0)));
        screen.borrow_mut().process_bytes(b"\x1b[?1004h");
        let scale = Rc::new(Cell::new(1.0));
        let reports = Rc::new(RefCell::new(Vec::new()));
        let component = || {
            let (screen, scale, reports) = (screen.clone(), scale.clone(), reports.clone());
            crate::Mockup::new(move || {
                let reports = reports.clone();
                let child = Terminal::new()
                    .screen(screen.clone())
                    .scale(scale.get())
                    .on_input(Callback::new(move |event: TerminalInputEvent| {
                        reports.borrow_mut().push(event.kind);
                    }))
                    .key("pane");
                if replace_subtree && scale.get() < 1.0 {
                    VStack::new().child(child).into()
                } else {
                    child
                }
            })
        };
        let viewport = Rect {
            x: 0,
            y: 0,
            w: 20,
            h: 4,
        };
        let mut runner = AppRunner::new(App::new(), component(), ());
        init_runner(&mut runner, component(), viewport);
        for factor in [1.0, 0.5, 1.0] {
            scale.set(factor);
            runner.core.render_element(viewport, None, None, None);
            runner.focus.focused =
                (factor == 1.0).then(|| node_id_by_key(&runner.core.tree, "pane"));
            runner.emit_terminal_focus_change();
            runner.emit_terminal_focus_change();
        }
        assert_eq!(*reports.borrow(), vec![FocusIn, FocusOut, FocusIn]);
    }
}

/// Exercise both production paint entry points. Neither should need reconciliation for a
/// reporting-mode change in an already-focused live screen.
#[cfg(feature = "terminal")]
#[test]
fn terminal_focus_reports_sync_in_ordinary_and_terminal_only_paints() {
    use crate::widgets::{TerminalInputKind::FocusIn, TerminalScreen};

    for terminal_only in [false, true] {
        let screens =
            std::array::from_fn(|_| Rc::new(RefCell::new(TerminalScreen::new(4, 20, 10))));
        let reports = Rc::new(RefCell::new(Vec::new()));
        let views = Rc::new(Cell::new(0));
        let component = TerminalFocusReportSmoke {
            views: views.clone(),
            screens: screens.clone(),
            reports: reports.clone(),
        };
        let mut runner = AppRunner::new(App::new().mouse(false), component.clone(), ());
        let viewport = Rect {
            x: 0,
            y: 0,
            w: 20,
            h: 8,
        };
        init_runner(&mut runner, component, viewport);
        let focused = node_id_by_key(&runner.core.tree, "terminal-0");
        runner.focus.focused = Some(focused);
        let mut terminal = crate::backend::create_test_terminal(20, 8).expect("in-memory terminal");
        let paint = |runner: &mut AppRunner<TerminalFocusReportSmoke>,
                     terminal: &mut crate::backend::Terminal| {
            if terminal_only {
                runner.render_terminal_paint_only(terminal)
            } else {
                runner.render_paint_only(terminal)
            }
            .expect("paint terminal");
        };
        paint(&mut runner, &mut terminal);
        assert!(reports.borrow().is_empty());
        let view_count = views.get();
        screens[0].borrow_mut().process_bytes(b"\x1b[?1004h");
        paint(&mut runner, &mut terminal);
        assert_eq!(
            *reports.borrow(),
            vec![(0, FocusIn)],
            "terminal_only={terminal_only}"
        );
        screens[0].borrow_mut().process_bytes(b"output");
        paint(&mut runner, &mut terminal);
        assert_eq!(reports.borrow().len(), 1);
        assert_eq!(
            views.get(),
            view_count,
            "paint must not rebuild the component tree"
        );
        assert_eq!(runner.focus.focused, Some(focused));
        assert_eq!(node_id_by_key(&runner.core.tree, "terminal-0"), focused);
    }
}

/// Reconciliation preserves a keyed node but can replace its screen and input callback. The
/// replacement child needs focus-in; it must not receive the previous child's focus-out.
#[cfg(feature = "terminal")]
#[test]
fn terminal_focus_reports_follow_a_replaced_live_recipient() {
    use crate::widgets::{TerminalInputKind::FocusIn, TerminalScreen};

    let screens = std::array::from_fn(|_| Rc::new(RefCell::new(TerminalScreen::new(4, 20, 10))));
    screens[0].borrow_mut().process_bytes(b"\x1b[?1004h");
    let old_reports = Rc::new(RefCell::new(Vec::new()));
    let component = TerminalFocusReportSmoke {
        views: Rc::new(Cell::new(0)),
        screens,
        reports: old_reports.clone(),
    };
    let mut runner = AppRunner::new(App::new().mouse(false), component.clone(), ());
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 8,
    };
    init_runner(&mut runner, component, viewport);
    let focused = node_id_by_key(&runner.core.tree, "terminal-0");
    runner.focus.focused = Some(focused);
    let mut terminal = crate::backend::create_test_terminal(20, 8).expect("in-memory terminal");
    runner
        .render_paint_only(&mut terminal)
        .expect("initial paint");
    assert_eq!(*old_reports.borrow(), vec![(0, FocusIn)]);

    let replacement = Rc::new(RefCell::new(TerminalScreen::new(4, 20, 10)));
    replacement.borrow_mut().process_bytes(b"\x1b[?1004h");
    let new_reports = Rc::new(RefCell::new(Vec::new()));
    runner.core.component.screens[0] = replacement;
    runner.core.component.reports = new_reports.clone();
    runner
        .core
        .render_element(viewport, Some(focused), None, None);
    assert_eq!(node_id_by_key(&runner.core.tree, "terminal-0"), focused);
    runner
        .render_paint_only(&mut terminal)
        .expect("replacement paint");
    assert_eq!(*new_reports.borrow(), vec![(0, FocusIn)]);
    assert_eq!(*old_reports.borrow(), vec![(0, FocusIn)]);

    // view() recreates callbacks on every pass. That alone must not announce focus again.
    runner
        .core
        .render_element(viewport, Some(focused), None, None);
    runner
        .render_paint_only(&mut terminal)
        .expect("ordinary reconciliation paint");
    assert_eq!(new_reports.borrow().len(), 1);
}

/// A modal over two buttons, opened and closed by messages the test sends through the root link.
struct ClosingModalHost {
    link: Rc<RefCell<Option<crate::callback::Link<bool>>>>,
}

impl Component for ClosingModalHost {
    type Message = bool;
    type Properties = ();
    type State = bool;

    fn create_state(&self, _props: &Self::Properties) -> Self::State {
        false
    }

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        *self.link.borrow_mut() = Some(ctx.link().clone());
        Update::none()
    }

    fn update(&mut self, open: bool, ctx: &mut Context<Self>) -> Update {
        ctx.state = open;
        Update::full()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let buttons = VStack::new()
            .child(Button::new("before").key("before"))
            .child(Button::new("after").key("after"));
        let mut root = crate::widgets::ZStack::new().child(buttons);
        if ctx.state {
            let modal: Element = crate::widgets::Modal::new()
                .width(Length::Px(20))
                .height(Length::Px(5))
                .animation(
                    crate::animation::VisibilityAnimation::new()
                        .enter(TransitionConfig {
                            duration: Duration::ZERO,
                            easing: Easing::Linear,
                        })
                        .exit(TransitionConfig {
                            duration: Duration::from_millis(200),
                            easing: Easing::Linear,
                        }),
                )
                .child(Button::new("inside").key("inside"))
                .into();
            root = root.child(modal.key("modal"));
        }
        root.into()
    }
}

const CLOSING_MODAL_VIEWPORT: Rect = Rect {
    x: 0,
    y: 0,
    w: 40,
    h: 12,
};

fn closing_modal_node(runner: &AppRunner<ClosingModalHost>, key: &'static str) -> NodeId {
    let key = crate::core::element::Key::from(key);
    runner
        .core
        .tree
        .iter()
        .find(|node| !node.inert && node.key.as_ref() == Some(&key))
        .map(|node| node.id)
        .expect("keyed widget exists")
}

fn closing_modal_focused_key(runner: &AppRunner<ClosingModalHost>) -> Option<String> {
    runner.focus.focused_key.as_ref().map(ToString::to_string)
}

/// Send `open` to the host and settle the frame, as the event loop would.
fn closing_modal_send(
    runner: &mut AppRunner<ClosingModalHost>,
    link: &Rc<RefCell<Option<crate::callback::Link<bool>>>>,
    open: bool,
) {
    link.borrow().as_ref().expect("host initialised").send(open);
    let mut dirty = DirtyTracker::default();
    runner
        .drain_messages_and_commands(&mut dirty)
        .expect("messages drain");
    runner.lay_out(CLOSING_MODAL_VIEWPORT);
}

/// A runner whose modal was opened over the focused `before` button and is now playing its exit
/// animation.
fn closing_modal_runner() -> AppRunner<ClosingModalHost> {
    let link = Rc::new(RefCell::new(None));
    let host = || ClosingModalHost { link: link.clone() };
    let mut runner = AppRunner::new(App::new().mouse(false), host(), ());
    init_runner(&mut runner, host(), CLOSING_MODAL_VIEWPORT);
    runner.lay_out(CLOSING_MODAL_VIEWPORT);
    let before = closing_modal_node(&runner, "before");
    runner.set_focus(before);

    closing_modal_send(&mut runner, &link, true);
    assert_eq!(
        closing_modal_focused_key(&runner).as_deref(),
        Some("inside")
    );
    closing_modal_send(&mut runner, &link, false);
    runner
}

#[test]
fn motion_preference_releases_the_modal_and_restores_focus_in_the_closing_frame() {
    for motion in [
        crate::MotionPreference::Reduced,
        crate::MotionPreference::Off,
    ] {
        let link = Rc::new(RefCell::new(None));
        let host = ClosingModalHost { link: link.clone() };
        let mut runner = AppRunner::new(App::new().motion(motion), host, ());
        runner.start_off_screen(CLOSING_MODAL_VIEWPORT);
        runner.set_focus(closing_modal_node(&runner, "before"));
        closing_modal_send(&mut runner, &link, true);
        assert_eq!(
            closing_modal_focused_key(&runner).as_deref(),
            Some("inside")
        );
        closing_modal_send(&mut runner, &link, false);
        assert_eq!(
            closing_modal_focused_key(&runner).as_deref(),
            Some("before")
        );
        assert!(runner.core.tree.overlay_roots().is_empty());
        assert!(!runner.core.tree.has_animated_widgets());
        runner.set_focus(closing_modal_node(&runner, "after"));
        finish_closing_modal(&mut runner);
        assert_eq!(closing_modal_focused_key(&runner).as_deref(), Some("after"));
    }
}

fn finish_closing_modal(runner: &mut AppRunner<ClosingModalHost>) {
    runner
        .headless_advance_clock(Duration::from_millis(250), CLOSING_MODAL_VIEWPORT)
        .expect("animation runs");
}

#[test]
fn closing_modal_without_a_focus_change_restores_its_saved_focus() {
    let mut runner = closing_modal_runner();
    finish_closing_modal(&mut runner);
    assert_eq!(
        closing_modal_focused_key(&runner).as_deref(),
        Some("before")
    );
}

#[test]
fn framework_focus_command_during_an_exit_animation_outlasts_it() {
    let mut runner = closing_modal_runner();
    let before = closing_modal_node(&runner, "before");
    runner.set_focus(before);

    runner
        .framework_command_queue
        .borrow_mut()
        .push(FrameworkCommandAction::FocusNext);
    assert!(runner.apply_framework_commands());
    assert_eq!(closing_modal_focused_key(&runner).as_deref(), Some("after"));

    finish_closing_modal(&mut runner);
    assert_eq!(closing_modal_focused_key(&runner).as_deref(), Some("after"));
}

#[test]
fn a_scripted_scroll_runs_the_command_of_the_wheel() {
    use crate::session::OperationHost;

    let mut runner = closing_modal_runner();
    finish_closing_modal(&mut runner);
    let runs = Rc::new(Cell::new(0));
    let counted = runs.clone();
    runner.core.ctx.command_registry().register(
        crate::CommandEntry::builder("up")
            .shortcut("alt-wheelup".parse().unwrap())
            .handler(Callback::new(move |()| counted.set(counted.get() + 1)))
            .build(),
    );
    let mut host = super::headless::HeadlessActionHost {
        runner: &mut runner,
        bounds: CLOSING_MODAL_VIEWPORT,
        deadline: None,
        cancelled: None,
        controlled_operations: true,
    };
    for (mods, expected) in [(KeyMods::NONE, 0), (KeyMods::ALT, 1)] {
        host.send_mouse(MouseEvent {
            kind: MouseKind::ScrollUp,
            x: 1,
            y: 1,
            mods,
        })
        .unwrap();
        assert_eq!(runs.get(), expected);
    }
}

#[test]
fn scripted_focus_during_an_exit_animation_outlasts_it() {
    use crate::session::OperationHost;

    let mut runner = closing_modal_runner();
    let after = closing_modal_node(&runner, "after");
    let focused = super::headless::HeadlessActionHost {
        runner: &mut runner,
        bounds: CLOSING_MODAL_VIEWPORT,
        deadline: None,
        cancelled: None,
        controlled_operations: true,
    }
    .focus_node(after)
    .expect("focus succeeds");
    assert!(focused);
    assert_eq!(closing_modal_focused_key(&runner).as_deref(), Some("after"));

    finish_closing_modal(&mut runner);
    assert_eq!(closing_modal_focused_key(&runner).as_deref(), Some("after"));
}

#[cfg(feature = "terminal")]
#[test]
fn notifying_live_terminals_do_not_poll_at_frame_cadence() {
    let screen = Rc::new(RefCell::new(crate::widgets::TerminalScreen::new(8, 20, 0)));
    let views = Rc::new(Cell::new(0));
    let component = || LiveScreenSmoke {
        screen: screen.clone(),
        views: views.clone(),
    };
    let mut runner = AppRunner::new(App::new().mouse(false).frame_rate(120), component(), ());
    init_runner(
        &mut runner,
        component(),
        Rect {
            x: 0,
            y: 0,
            w: 20,
            h: 8,
        },
    );
    runner.focus.focused = None;
    let wakes = Rc::new(Cell::new(0));
    let count = wakes.clone();
    let wake: Rc<dyn Fn()> = Rc::new(move || count.set(count.get() + 1));
    runner.core.tree.set_terminal_mutation_waker(wake.clone());
    let mut dirty = DirtyTracker::default();
    assert!(!runner.core.tree.has_polling_terminals());
    runner.advance_timers(&mut dirty);
    #[cfg(not(feature = "image"))]
    assert_eq!(until_deadline(&runner), None);
    screen.borrow_mut().process_bytes(b"x");
    assert_eq!(wakes.get(), 1);
    screen.borrow_mut().process_bytes(b"\x1b_G");
    assert_eq!(
        wakes.get(),
        1,
        "incomplete commands must not wake the runner"
    );
    drop(wake);
    assert!(
        runner.core.tree.has_polling_terminals(),
        "expired runners must restore polling"
    );
}

#[cfg(feature = "terminal")]
mod terminal_attachment_paste {
    use super::*;
    use crate::{ClipboardContent, ImageContent, ImageFormat, PasteOrigin, TerminalPasteEvent};

    struct Provider(Option<ClipboardContent>);
    impl ClipboardProvider for Provider {
        fn read_clipboard_text(&mut self) -> Result<String, ClipboardError> {
            Ok(match &self.0 {
                Some(ClipboardContent::Text(text)) => text.clone(),
                _ => "text fallback".into(),
            })
        }
        fn write_clipboard_text(&mut self, _: &str) -> Result<(), ClipboardError> {
            Ok(())
        }
        fn read_clipboard_files(&mut self) -> Result<Vec<std::path::PathBuf>, ClipboardError> {
            Ok(match &self.0 {
                Some(ClipboardContent::Files(files)) => files.clone(),
                _ => vec![],
            })
        }
        fn read_clipboard_image(&mut self) -> Result<ImageContent, ClipboardError> {
            match &self.0 {
                Some(ClipboardContent::Image(image)) => Ok(image.clone()),
                _ => Err(ClipboardError::unsupported(
                    crate::clipboard::error::ClipboardOperation::ReadImageClipboard,
                )),
            }
        }
    }
    struct PasteHost {
        pastes: Rc<RefCell<Vec<TerminalPasteEvent>>>,
        keys: Rc<Cell<usize>>,
        inputs: Rc<Cell<usize>>,
    }
    impl Component for PasteHost {
        type Message = ();
        type Properties = ();
        type State = ();
        fn create_state(&self, _: &()) {}
        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            Update::none()
        }
        fn view(&self, _: &Context<Self>) -> Element {
            let pastes = self.pastes.clone();
            let keys = self.keys.clone();
            let inputs = self.inputs.clone();
            Terminal::new()
                .paste_shortcut_behavior(crate::TerminalPasteShortcutBehavior::Performable)
                .on_paste(Callback::new(move |content| {
                    pastes.borrow_mut().push(content)
                }))
                .on_key(crate::KeyHandler::new(move |_| {
                    keys.set(keys.get() + 1);
                    true
                }))
                .on_input(Callback::new(move |_| inputs.set(inputs.get() + 1)))
                .key("attachment-terminal")
        }
    }
    #[test]
    fn rich_terminal_paste_delivers_content_once_and_preserves_text_pastes() {
        for content in [
            ClipboardContent::Text("/tmp/photo.png".into()),
            ClipboardContent::Files(vec!["/tmp/photo.png".into(), "/tmp/notes.txt".into()]),
            ClipboardContent::Image(ImageContent::from_bytes(b"png bytes", ImageFormat::Png)),
        ] {
            let pastes = Rc::new(RefCell::new(vec![]));
            let keys = Rc::new(Cell::new(0));
            let inputs = Rc::new(Cell::new(0));
            let app = App::new()
                .terminal_key_policy(crate::TerminalKeyPolicy::AppCommandsThenTerminal)
                .clipboard_provider(Provider(Some(content.clone())));
            let mut backend = crate::TestBackend::new_with_app(
                app,
                PasteHost {
                    pastes: pastes.clone(),
                    keys: keys.clone(),
                    inputs: inputs.clone(),
                },
                (),
            );
            let id = node_id_by_key(&backend.runner.core.tree, "attachment-terminal");
            backend.set_focused(id);
            backend.send_key(ctrl_char('v')).expect("clipboard paste");
            assert_eq!(
                pastes.borrow()[0],
                TerminalPasteEvent {
                    content: content.clone(),
                    origin: PasteOrigin::Clipboard
                }
            );
            backend
                .send_key(ctrl_shift_char('v'))
                .expect("explicit clipboard paste");
            backend.send_paste("").expect("empty host paste");
            assert_eq!(
                &*pastes.borrow(),
                &[
                    TerminalPasteEvent {
                        content: content.clone(),
                        origin: PasteOrigin::Clipboard
                    },
                    TerminalPasteEvent {
                        content: content.clone(),
                        origin: PasteOrigin::Clipboard
                    },
                    TerminalPasteEvent {
                        content,
                        origin: PasteOrigin::Terminal
                    },
                ]
            );
            backend
                .send_paste("/tmp/photo.png")
                .expect("terminal paste");
            assert_eq!(
                pastes.borrow()[3],
                TerminalPasteEvent {
                    content: ClipboardContent::Text("/tmp/photo.png".into()),
                    origin: PasteOrigin::Terminal
                }
            );
            assert!(
                backend
                    .runner
                    .paste_from_source(crate::PasteSource::Clipboard)
            );
            assert_eq!(
                pastes.borrow()[4],
                TerminalPasteEvent {
                    content: ClipboardContent::Text(match &pastes.borrow()[0].content {
                        ClipboardContent::Text(text) => text.clone(),
                        _ => "text fallback".into(),
                    }),
                    origin: PasteOrigin::Clipboard
                }
            );
            assert_eq!(keys.get(), 0);
            assert_eq!(inputs.get(), 0);
        }
    }
    #[test]
    fn empty_clipboard_forwards_ctrl_v_without_emitting_a_paste() {
        struct Empty;
        impl ClipboardProvider for Empty {
            fn read_clipboard_text(&mut self) -> Result<String, ClipboardError> {
                Ok(String::new())
            }
            fn write_clipboard_text(&mut self, _: &str) -> Result<(), ClipboardError> {
                Ok(())
            }
            fn read_clipboard_content(
                &mut self,
            ) -> Result<Option<ClipboardContent>, ClipboardError> {
                Ok(None)
            }
        }
        let pastes = Rc::new(RefCell::new(vec![]));
        let keys = Rc::new(Cell::new(0));
        let inputs = Rc::new(Cell::new(0));
        let app = App::new()
            .terminal_key_policy(crate::TerminalKeyPolicy::AppCommandsThenTerminal)
            .clipboard_provider(Empty);
        let mut backend = crate::TestBackend::new_with_app(
            app,
            PasteHost {
                pastes: pastes.clone(),
                keys: keys.clone(),
                inputs: inputs.clone(),
            },
            (),
        );
        let id = node_id_by_key(&backend.runner.core.tree, "attachment-terminal");
        backend.set_focused(id);
        backend
            .send_key(ctrl_char('v'))
            .expect("empty clipboard shortcut");
        assert!(pastes.borrow().is_empty());
        assert_eq!((keys.get(), inputs.get()), (1, 1));
    }

    #[test]
    fn image_limit_reports_failure_without_forwarding_to_child() {
        let pastes = Rc::new(RefCell::new(vec![]));
        let keys = Rc::new(Cell::new(0));
        let inputs = Rc::new(Cell::new(0));
        let errors = Rc::new(RefCell::new(vec![]));
        let error_sink = errors.clone();
        let app = App::new()
            .terminal_key_policy(crate::TerminalKeyPolicy::AppCommandsThenTerminal)
            .clipboard_provider(Provider(Some(ClipboardContent::Image(
                ImageContent::from_bytes(b"too large", ImageFormat::Png),
            ))))
            .clipboard_config(crate::ClipboardConfig {
                paste_max_image_bytes: 2,
                ..Default::default()
            })
            .clipboard_reporter(move |err| error_sink.borrow_mut().push(err));
        let mut backend = crate::TestBackend::new_with_app(
            app,
            PasteHost {
                pastes: pastes.clone(),
                keys: keys.clone(),
                inputs,
            },
            (),
        );
        let id = node_id_by_key(&backend.runner.core.tree, "attachment-terminal");
        backend.set_focused(id);
        backend.send_key(ctrl_char('v')).expect("oversized paste");
        assert!(pastes.borrow().is_empty());
        assert_eq!(keys.get(), 0);
        assert_eq!(errors.borrow().len(), 1);
    }
}

#[cfg(feature = "terminal")]
mod structured_mouse_contract_tests {
    use super::*;
    use crate::{ForwardedMouseEvent, MouseEncoding, MouseMode, MouseModeState};

    #[derive(Clone)]
    struct Probe {
        mode: MouseModeState,
        forwarded: Rc<RefCell<Vec<ForwardedMouseEvent>>>,
    }

    impl Component for Probe {
        type Message = ();
        type Properties = ();
        type State = ();
        fn create_state(&self, _: &()) {}
        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            Update::none()
        }
        fn view(&self, _: &Context<Self>) -> Element {
            let forwarded = self.forwarded.clone();
            Terminal::new()
                .snapshot(crate::TerminalRenderSnapshot {
                    mouse_mode: self.mode,
                    ..Default::default()
                })
                .on_mouse_forward_event(Callback::new(move |event| {
                    forwarded.borrow_mut().push(event);
                }))
                .into()
        }
    }

    fn runner(mode: MouseModeState) -> AppRunner<Probe> {
        let probe = Probe {
            mode,
            forwarded: Default::default(),
        };
        let mut runner = AppRunner::new(App::new().mouse(false), probe.clone(), ());
        init_runner(
            &mut runner,
            probe,
            Rect {
                x: 4,
                y: 6,
                w: 20,
                h: 5,
            },
        );
        runner
    }

    #[test]
    fn forwarding_modes_filter_semantics_before_the_structured_callback() {
        let kinds = [
            MouseKind::Down(MouseButton::Middle),
            MouseKind::Up(MouseButton::Middle),
            MouseKind::Drag(MouseButton::Left),
            MouseKind::Moved,
            MouseKind::ScrollUp,
            MouseKind::ScrollDown,
        ];
        for encoding in [
            MouseEncoding::X10,
            MouseEncoding::Utf8,
            MouseEncoding::Sgr,
            MouseEncoding::SgrPixels,
        ] {
            // Which of `kinds` each tracking mode reports, by DEC mode: none, 9, 1000, 1002, 1003.
            for (mode, reported) in [
                (MouseMode::None, [false, false, false, false, false, false]),
                (MouseMode::X10, [true, false, false, false, false, false]),
                (MouseMode::Normal, [true, true, false, false, true, true]),
                (
                    MouseMode::ButtonEvent,
                    [true, true, true, false, true, true],
                ),
                (MouseMode::AnyEvent, [true; 6]),
            ] {
                let state = MouseModeState {
                    mode,
                    encoding,
                    focus_events_enabled: false,
                };
                let runner = runner(state);
                for (kind, mode_accepts) in kinds.into_iter().zip(reported) {
                    for mods in [KeyMods::NONE, KeyMods::ALT, KeyMods::CTRL, KeyMods::SHIFT] {
                        let event = MouseEvent {
                            kind,
                            x: 5,
                            y: 7,
                            mods,
                        };
                        let plan = crate::app::runner::events::terminal_mouse_forward_plan(
                            &runner.core.tree,
                            event,
                            Some((1, 2)),
                        );
                        let expected = mode_accepts && !mods.shift;
                        assert_eq!(plan.is_some(), expected, "{state:?} {kind:?} {mods:?}");
                        if let Some(plan) = plan {
                            assert_eq!(plan.event.kind, kind);
                            // X10 reports predate modifier bits.
                            let sent_mods = if mode == MouseMode::X10 {
                                KeyMods::NONE
                            } else {
                                mods
                            };
                            assert_eq!(plan.event.mods, sent_mods);
                            assert_eq!(plan.event.cell, (1, 1));
                            assert!(plan.event.pixel.is_some());
                            assert_eq!(plan.event.mouse_mode, state);
                            plan.emit(1);
                            assert_eq!(
                                runner
                                    .core
                                    .component
                                    .forwarded
                                    .borrow()
                                    .last()
                                    .unwrap()
                                    .kind,
                                kind
                            );
                        }
                    }
                }
                let outside = MouseEvent {
                    kind: MouseKind::ScrollUp,
                    x: 0,
                    y: 0,
                    mods: KeyMods::NONE,
                };
                assert!(
                    crate::app::runner::events::terminal_mouse_forward_plan(
                        &runner.core.tree,
                        outside,
                        None
                    )
                    .is_none()
                );
            }
        }
    }

    #[test]
    fn runner_delivers_one_structured_wheel_event_with_all_raw_ticks() {
        let mode = MouseModeState {
            mode: MouseMode::Normal,
            encoding: MouseEncoding::Sgr,
            focus_events_enabled: false,
        };
        let mut runner = runner(mode);
        let event = MouseEvent {
            kind: MouseKind::ScrollDown,
            x: 5,
            y: 7,
            mods: KeyMods::CTRL,
        };
        assert!(runner.forward_terminal_mouse_ticks(event, 3));
        let forwarded = runner.core.component.forwarded.borrow();
        assert_eq!(forwarded.len(), 1);
        assert_eq!(forwarded[0].repeat_count, 3);
        assert_eq!(forwarded[0].bytes, b"\x1b[<81;2;2M".repeat(3));
        assert_eq!(forwarded[0].kind, MouseKind::ScrollDown);
        assert_eq!(forwarded[0].pixel, None);
    }
}

#[test]
fn click_only_checkbox_requests_pointer_motion_only_in_interactive_mode() {
    #[derive(Clone)]
    struct CheckboxMotion;
    impl Component for CheckboxMotion {
        type State = ();
        type Message = ();
        type Properties = ();
        fn create_state(&self, _: &()) {}
        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            Update::none()
        }
        fn view(&self, _: &Context<Self>) -> Element {
            crate::widgets::Checkbox::new(false)
                .on_toggle(Callback::new(|_| {}))
                .into()
        }
    }
    let mut runner = AppRunner::new(App::new().mouse(true), CheckboxMotion, ());
    init_runner(
        &mut runner,
        CheckboxMotion,
        Rect {
            x: 0,
            y: 0,
            w: 20,
            h: 3,
        },
    );
    assert!(!runner.core.tree.has_hoverables());
    assert!(!runner.core.tree.has_mouse_move_handlers());
    for (mode, needed) in [
        (crate::PointerMode::Explicit, false),
        (crate::PointerMode::Disabled, false),
        (crate::PointerMode::Terminal, false),
        (crate::PointerMode::Interactive, true),
        (crate::PointerMode::Explicit, false),
    ] {
        runner.core.ctx.set_pointer_mode(mode);
        assert_eq!(runner.needs_mouse_motion(), needed, "mode {mode:?}");
    }
}

#[derive(Clone)]
struct RunnerEffectScope(crate::style::VisualEffect);

impl Component for RunnerEffectScope {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        crate::widgets::EffectScope::new()
            .effect(self.0.clone())
            .child(Text::new("animated effect"))
            .into()
    }
}

/// An animated custom effect with a configurable phase interval.
#[derive(Debug)]
struct IntervalEffect(Duration);

impl crate::style::CellEffect for IntervalEffect {
    fn apply(&self, _cell: &mut crate::style::EffectCell, _ctx: &crate::style::EffectContext) {}

    fn is_animated(&self) -> bool {
        true
    }

    fn animation_interval(&self) -> Duration {
        self.0
    }
}

fn rainbow_wave() -> crate::style::VisualEffect {
    crate::style::VisualEffect::RainbowWave {
        blend: 1.0,
        frequency: 1.0,
        speed: 1.0,
        axis: crate::style::EffectAxis::Horizontal,
    }
}

// Production selects a controlled clock when TUI_LIPAN_RECORD is set.
// A realtime clock also counts setup time before the first synthetic tick.
fn recording_runner<C: Component<Properties = ()>>(component: C) -> AppRunner<C> {
    AppRunner::with_clock(
        App::new(),
        component,
        (),
        crate::automation::ClockMode::Controlled,
        #[cfg(feature = "devtools")]
        None,
    )
}

/// Record `total` of `effect` in headless frames of `step`, returning the runner and the first
/// captured frame.
fn record_effect_scope(
    effect: crate::style::VisualEffect,
    total: Duration,
    step: Duration,
) -> (AppRunner<RunnerEffectScope>, crate::capture::CapturedFrame) {
    let bounds = Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 2,
    };
    let mut runner = recording_runner(RunnerEffectScope(effect));
    runner.core.ctx.set_viewport(bounds);
    runner.last_bounds = bounds;
    runner.core.init();
    runner.lay_out(bounds);

    let first = runner.capture_off_screen(bounds);
    let mut cast = crate::capture::CastRecording::new(bounds.w, bounds.h);
    let mut frames = super::headless_record::FrameSink::new(None).expect("inert frame sink");
    let mut clock = Duration::ZERO;
    runner
        .headless_hold(&mut cast, &mut frames, &mut clock, total, step, bounds)
        .expect("hold records");
    (runner, first)
}

#[test]
fn headless_recording_advances_animated_effect_scopes() {
    // The env-var recorder once skipped the effect phase entirely and recorded animated
    // effects as a still image.
    let (runner, first) = record_effect_scope(
        rainbow_wave(),
        Duration::from_millis(200),
        Duration::from_millis(50),
    );
    assert!(runner.core.ctx.env().effect_phase.get() > 0);
    let bounds = runner.last_bounds;
    assert_ne!(runner.capture_off_screen(bounds).cells, first.cells);
}

#[test]
fn headless_recording_keeps_effect_cadence_across_frames() {
    // Neither cadence divides the frame step, so a recorder that restarts the effect interval at
    // every captured frame drops the remainder and steps the phase too rarely.
    let (runner, _) = record_effect_scope(
        crate::style::VisualEffect::Custom(Arc::new(IntervalEffect(Duration::from_millis(33)))),
        Duration::from_millis(200),
        Duration::from_millis(50),
    );
    // Steps at 33, 66, 99, 132, 165, and 198 ms.
    assert_eq!(runner.core.ctx.env().effect_phase.get(), 6);

    let (runner, _) = record_effect_scope(
        rainbow_wave(),
        Duration::from_secs(1),
        Duration::from_secs_f64(1.0 / 24.0),
    );
    // A built-in effect steps every 16 ms: 62 times in one second, as it does live.
    assert_eq!(runner.core.ctx.env().effect_phase.get(), 62);
}

/// Shows an animated effect scope only once `show` is set.
#[derive(Clone)]
struct RunnerLateEffectScope {
    show: Rc<Cell<bool>>,
}

impl Component for RunnerLateEffectScope {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        if self.show.get() {
            crate::widgets::EffectScope::new()
                .effect(rainbow_wave())
                .child(Text::new("animated effect"))
                .into()
        } else {
            Text::new("no effect yet").into()
        }
    }
}

#[test]
fn headless_recording_steps_a_newly_due_effect_before_advancing() {
    let bounds = Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 2,
    };
    let show = Rc::new(Cell::new(false));
    let mut runner = recording_runner(RunnerLateEffectScope { show: show.clone() });
    runner.core.ctx.set_viewport(bounds);
    runner.last_bounds = bounds;
    runner.core.init();
    runner.lay_out(bounds);

    // A second with no animated scope leaves the effect tick long overdue, so the scope that
    // appears next is due at once.
    runner.core.ctx.env().advance_clock(Duration::from_secs(1));
    show.set(true);
    runner.lay_out(bounds);

    let mut cast = crate::capture::CastRecording::new(bounds.w, bounds.h);
    let mut frames = super::headless_record::FrameSink::new(None).expect("inert frame sink");
    let mut clock = Duration::ZERO;
    runner
        .headless_hold(
            &mut cast,
            &mut frames,
            &mut clock,
            Duration::from_millis(100),
            Duration::from_secs_f64(1.0 / 30.0),
            bounds,
        )
        .expect("hold records");

    // Live steps at once, then every 16 ms: at 0, 16, 32, 48, 64, 80, and 96 ms.
    assert_eq!(runner.core.ctx.env().effect_phase.get(), 7);
}

#[test]
fn headless_recording_finishes_with_a_zero_interval_effect() {
    // A zero interval keeps the effect due at every tick; recording must still finish.
    let (runner, _) = record_effect_scope(
        crate::style::VisualEffect::Custom(Arc::new(IntervalEffect(Duration::ZERO))),
        Duration::from_millis(100),
        Duration::from_millis(50),
    );
    assert!(runner.core.ctx.env().effect_phase.get() > 0);
}

/// A focused input that moves on screen by a render-only offset: inside an `Animated` FLIP move,
/// or in a modal sliding in.
#[derive(Clone)]
struct CarriedCaretHost {
    shifted: Rc<Cell<bool>>,
    modal: bool,
}

impl Component for CarriedCaretHost {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        let transition = TransitionConfig {
            duration: Duration::from_millis(100),
            easing: Easing::Linear,
        };
        let input = Input::new("").width(Length::Px(10)).key("input");
        if self.modal {
            let modal: Element = crate::widgets::Modal::new()
                .width(Length::Px(20))
                .height(Length::Px(7))
                .animation(
                    crate::animation::VisibilityAnimation::new()
                        .enter(transition)
                        .slide(1.0, 0.0),
                )
                .child(input)
                .into();
            return crate::widgets::ZStack::new()
                .child(Text::new("under"))
                .child(modal.key("modal"))
                .into();
        }
        let leading = if self.shifted.get() { 21 } else { 1 };
        HStack::new()
            .child(
                Spacer::new()
                    .width(Length::Px(leading))
                    .height(Length::Px(1)),
            )
            .child(
                Animated::new(input)
                    .position_transition(true)
                    .transition(transition)
                    .key("moving"),
            )
            .into()
    }
}

/// Play the host's motion frame by frame with a `jump` trail on, returning where each full draw
/// that showed the caret left it. Every frame must leave the trail idle.
fn carried_caret_frames(modal: bool) -> Vec<(u16, u16)> {
    use crate::app::interaction_state::DirtyTracker;
    use crate::app::{CursorTrail, CursorTrailTrigger};

    const VIEWPORT: Rect = Rect {
        x: 0,
        y: 0,
        w: 60,
        h: 9,
    };
    let shifted = Rc::new(Cell::new(false));
    let host = CarriedCaretHost {
        shifted: shifted.clone(),
        modal,
    };
    let mut runner = AppRunner::new(App::new().mouse(false), host.clone(), ());
    init_runner(&mut runner, host, VIEWPORT);
    let env = runner.core.ctx.env().clone();
    env.cursor_trail
        .set(Some(CursorTrail::new().trigger(CursorTrailTrigger::jump())));
    let input = node_id_by_key(&runner.core.tree, "input");
    runner.set_focus(input);
    let mut terminal =
        crate::backend::create_test_terminal(VIEWPORT.w, VIEWPORT.h).expect("test terminal");
    let mut frames = Vec::new();
    let mut paint = |runner: &mut AppRunner<CarriedCaretHost>, label: &str| {
        runner.render_paint_only(&mut terminal).expect("paint");
        assert!(
            !runner.cursor_trail_requires_full_draw(),
            "{label}: a caret its widget carries started a trail"
        );
        // A modal at the very start of its entrance has not painted yet, so it shows no caret.
        if let Some(cursor) = runner.capture_painted_frame().cursor {
            frames.push((cursor.x, cursor.y));
        }
    };
    paint(&mut runner, "first frame");
    if !modal {
        shifted.set(true);
        runner.core.render_element(VIEWPORT, None, None, None);
        paint(&mut runner, "layout moved");
    }
    runner.animation.last_animated_tick = env.now();
    for step in 0..4 {
        env.advance_clock(Duration::from_millis(50));
        let mut dirty = DirtyTracker::default();
        runner.advance_timers(&mut dirty);
        paint(&mut runner, &format!("step {step}"));
    }
    assert!(
        frames.len() >= 3,
        "too few frames showed the caret: {frames:?}"
    );
    frames
}

#[test]
fn a_caret_an_animated_move_carries_does_not_start_a_jump_trail() {
    let frames = carried_caret_frames(false);
    // The layout move lands at once, but the paint starts where the input was.
    assert_eq!(frames[0], frames[1], "{frames:?}");
    assert_eq!(frames.last().unwrap().0, frames[0].0 + 20, "{frames:?}");
    assert!(
        frames.windows(2).any(|pair| pair[1].0 >= pair[0].0 + 8),
        "the caret moved as far as a jump in one frame: {frames:?}"
    );
}

#[test]
fn a_caret_in_a_sliding_overlay_does_not_start_a_jump_trail() {
    let frames = carried_caret_frames(true);
    assert!(
        frames.windows(2).any(|pair| pair[0].0 >= pair[1].0 + 8),
        "the caret slid as far as a jump in one frame: {frames:?}"
    );
}

/// A key queued behind a focus change must reach a terminal child after its focus-in. The
/// held-back frame skips the draw, and the draw is what normally announces the focus change.
#[cfg(all(feature = "terminal", not(target_arch = "wasm32")))]
#[test]
fn queued_key_reaches_a_terminal_after_its_focus_in() {
    use crate::widgets::{
        TerminalInputKind::{FocusIn, Key},
        TerminalScreen,
    };

    let screens = std::array::from_fn(|_| Rc::new(RefCell::new(TerminalScreen::new(4, 20, 10))));
    let reports = Rc::new(RefCell::new(Vec::new()));
    let component = TerminalFocusReportSmoke {
        views: Rc::new(Cell::new(0)),
        screens: screens.clone(),
        reports: reports.clone(),
    };
    let mut runner = AppRunner::new(App::new().mouse(false), component.clone(), ());
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 8,
    };
    init_runner(&mut runner, component, viewport);
    runner.focus.focused = Some(node_id_by_key(&runner.core.tree, "terminal-0"));
    screens[1].borrow_mut().process_bytes(b"\x1b[?1004h");
    let mut terminal = crate::backend::create_test_terminal(20, 8).unwrap();
    runner.render(&mut terminal).unwrap();
    assert!(
        reports.borrow().is_empty(),
        "the first pane reports nothing"
    );

    // What a focus-moving key leaves behind when another key is already queued after it.
    runner.focus.focused = Some(node_id_by_key(&runner.core.tree, "terminal-1"));
    runner
        .reconcile_for_queued_input(&mut terminal, DirtyLevel::Full)
        .unwrap();
    let HostEvent::Key(key) = c_key('x') else {
        unreachable!("c_key builds a key event");
    };
    runner.dispatch_layered_key(key);
    let mut dirty = DirtyTracker::default();
    runner.drain_messages_and_commands(&mut dirty).unwrap();

    assert_eq!(*reports.borrow(), vec![(1, FocusIn), (1, Key)]);
}

/// A focused terminal that asks for focus reports must hear focus-in before a key queued behind
/// that output. Its frame is paint-only, so nothing is reconciled, but the held-back pass still
/// has to read the live screen; having consumed its damage, it owes an ordinary paint.
#[cfg(all(feature = "terminal", not(target_arch = "wasm32")))]
#[test]
fn queued_key_reaches_a_terminal_after_it_enables_focus_reports() {
    use crate::widgets::{
        TerminalInputKind::{FocusIn, Key},
        TerminalScreen,
    };

    let screens = std::array::from_fn(|_| Rc::new(RefCell::new(TerminalScreen::new(4, 20, 10))));
    let reports = Rc::new(RefCell::new(Vec::new()));
    let component = TerminalFocusReportSmoke {
        views: Rc::new(Cell::new(0)),
        screens: screens.clone(),
        reports: reports.clone(),
    };
    let mut runner = AppRunner::new(App::new().mouse(false), component.clone(), ());
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 8,
    };
    init_runner(&mut runner, component, viewport);
    runner.focus.focused = Some(node_id_by_key(&runner.core.tree, "terminal-0"));
    let mut terminal = crate::backend::create_test_terminal(20, 8).unwrap();
    runner.render(&mut terminal).unwrap();
    assert!(reports.borrow().is_empty(), "reports are off so far");

    screens[0].borrow_mut().process_bytes(b"\x1b[?1004h");
    assert_eq!(
        runner
            .reconcile_for_queued_input(&mut terminal, DirtyLevel::TerminalPaintOnly)
            .unwrap(),
        DirtyLevel::PaintOnly,
        "a pass that read the live screen owes an ordinary paint"
    );
    assert_eq!(*reports.borrow(), vec![(0, FocusIn)]);
    assert_eq!(
        runner
            .reconcile_for_queued_input(&mut terminal, DirtyLevel::TerminalGraphicsOnly)
            .unwrap(),
        DirtyLevel::TerminalGraphicsOnly,
        "with nothing new to read, the owed frame keeps its level"
    );
    let HostEvent::Key(key) = c_key('x') else {
        unreachable!("c_key builds a key event");
    };
    runner.dispatch_layered_key(key);
    let mut dirty = DirtyTracker::default();
    runner.drain_messages_and_commands(&mut dirty).unwrap();
    runner.render_paint_only(&mut terminal).unwrap();

    assert_eq!(*reports.borrow(), vec![(0, FocusIn), (0, Key)]);
}

/// A controlled editor that counts its updates, to show what a burst of queued keys costs.
#[derive(Clone)]
struct QueuedTypingSmoke {
    updates: Rc<Cell<usize>>,
    layout_only: bool,
}

impl Component for QueuedTypingSmoke {
    type Message = TextAreaEvent;
    type Properties = ();
    type State = TextEditor;

    fn create_state(&self, _props: &Self::Properties) -> Self::State {
        TextEditor::new("")
    }

    fn update(&mut self, event: Self::Message, ctx: &mut Context<Self>) -> Update {
        self.updates.set(self.updates.get() + 1);
        event.apply_to(&mut ctx.state);
        if self.layout_only {
            Update::render()
        } else {
            Update::full()
        }
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        Element::from(TextArea::bound(&ctx.state).on_change(ctx.link().callback(|event| event)))
            .key("editor")
    }
}

/// Keys that are already queued when one is handled run the app's update one by one, but are
/// presented as a single frame. The tree is still reconciled after each key, because the next
/// key edits the value this one fed back through the controlled editor; skipping that collapses
/// the typed string to its last character.
#[test]
#[cfg(not(target_arch = "wasm32"))]
fn queued_keys_update_once_each_and_present_one_frame() {
    const TYPED: &str = "queued burst";
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 4,
    };
    for layout_only in [false, true] {
        let updates = Rc::new(Cell::new(0));
        let component = QueuedTypingSmoke {
            updates: updates.clone(),
            layout_only,
        };
        let mut runner = AppRunner::new(App::new().mouse(false), component.clone(), ());
        init_runner(&mut runner, component, viewport);
        runner.focus.focused = Some(node_id_by_key(&runner.core.tree, "editor"));
        let mut terminal = crate::backend::create_test_terminal(40, 4).unwrap();
        runner.render(&mut terminal).unwrap();

        // The whole string arrives in one read, as an unbracketed paste does.
        let mut input = super::input_queue::tests::queue(TYPED.chars().map(c_key));

        // The event loop's per-event steps: dispatch, drain the update, then draw unless more
        // keyboard input is already queued.
        let mut presented = 0;
        let mut reconciled_value = Vec::new();
        while let Some(event) = input.wait(Duration::ZERO).unwrap() {
            let super::RunnerEvent::Host(HostEvent::Key(k)) = event else {
                panic!("only keys were queued");
            };
            runner.dispatch_layered_key(k);
            let mut dirty = DirtyTracker::default();
            runner.drain_messages_and_commands(&mut dirty).unwrap();
            let level = dirty.level();
            assert!(level.is_dirty(), "every key changes the editor");

            runner.frame_rendered = false;
            runner.host_frame_presented = false;
            if input.keyboard_is_next().unwrap() {
                assert_eq!(
                    runner
                        .reconcile_for_queued_input(&mut terminal, level)
                        .unwrap(),
                    DirtyLevel::PaintOnly,
                    "the held-back frame still owes a paint"
                );
                assert!(!runner.frame_rendered, "nothing is drawn mid-burst");
                let editor = node_id_by_key(&runner.core.tree, "editor");
                let NodeKind::TextArea(node) = &runner.core.tree.node(editor).kind else {
                    panic!("the editor is a text area");
                };
                reconciled_value.push(node.value.to_string());
            } else {
                runner.render(&mut terminal).unwrap();
                presented += usize::from(runner.frame_rendered);
            }
        }

        assert_eq!(updates.get(), TYPED.len(), "layout_only={layout_only}");
        assert_eq!(presented, 1, "layout_only={layout_only}");
        let expected: Vec<String> = (1..TYPED.len()).map(|n| TYPED[..n].to_owned()).collect();
        assert_eq!(
            reconciled_value, expected,
            "each key sees the value the previous one produced"
        );
        let editor = node_id_by_key(&runner.core.tree, "editor");
        let NodeKind::TextArea(node) = &runner.core.tree.node(editor).kind else {
            panic!("the editor is a text area");
        };
        assert_eq!(&*node.value, TYPED);
    }
}

#[test]
fn palette_offers_devtools_only_when_the_feature_is_built() {
    let runner = AppRunner::new(App::new(), HeadlessSnapshotSmoke, ());
    let listed = runner
        .core
        .ctx
        .command_registry()
        .entries()
        .iter()
        .any(|entry| entry.id.as_str() == "app.toggle-devtools");
    assert_eq!(listed, cfg!(feature = "devtools"));
}

/// Switches the app theme from `update`, as a theme picker does.
struct ThemeSwitchSmoke;

impl Component for ThemeSwitchSmoke {
    type Message = Option<Theme>;
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, theme: Self::Message, ctx: &mut Context<Self>) -> Update {
        match theme {
            Some(theme) => ctx.set_theme(theme),
            None => ctx.follow_system_theme(),
        }
        Update::full()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        Text::new("themed").into()
    }
}

#[test]
fn components_switch_between_a_fixed_and_the_system_theme() {
    let mut runner = AppRunner::new(App::new().system_theme(), ThemeSwitchSmoke, ());
    let host = host_colors(Color::rgb(10, 11, 12));
    runner.apply_host_terminal_colors(host, false);
    let mut dirty = DirtyTracker::default();

    runner.core.ctx.link().send(Some(Theme::nord()));
    runner
        .drain_messages_and_commands(&mut dirty)
        .expect("drain");
    assert_eq!(runner.core.theme, Theme::nord());
    assert_eq!(runner.core.ctx.theme(), Theme::nord());
    assert!(runner.core.take_full_repaint_request());

    // A fixed theme stops following the host palette.
    let changed = host_colors(Color::rgb(40, 41, 42));
    runner.apply_host_terminal_colors(changed, true);
    assert_eq!(runner.core.theme, Theme::nord());

    runner.core.ctx.link().send(None);
    runner
        .drain_messages_and_commands(&mut dirty)
        .expect("drain");
    assert_eq!(runner.core.theme, Theme::from_host_colors(changed));
    assert_eq!(runner.core.ctx.theme(), Theme::from_host_colors(changed));
}

/// Switches the app theme while returning `Update::none()` to verify repaint requests drive renders.
struct QuietThemeSwitch;

impl Component for QuietThemeSwitch {
    type Message = Theme;
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, theme: Self::Message, ctx: &mut Context<Self>) -> Update {
        ctx.set_theme(theme);
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        Text::new("themed").into()
    }
}

#[test]
fn test_backend_pumps_a_render_on_set_theme_even_with_update_none() {
    let mut backend = crate::TestBackend::new(QuietThemeSwitch);
    backend.render();

    backend.runner.core.ctx.link().send(Theme::nord());
    assert!(backend.pump().expect("pump"));
    assert_eq!(backend.theme(), &Theme::nord());
    assert_eq!(backend.runner.core.ctx.theme(), Theme::nord());
}

struct InitThemeComponent {
    initial: Theme,
}

impl Component for InitThemeComponent {
    type Message = Theme;
    type Properties = ();
    type State = Vec<Theme>;

    fn create_state(&self, _props: &Self::Properties) -> Self::State {
        Vec::new()
    }

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        ctx.set_theme(self.initial.clone());
        let seen = ctx.with_theme(Clone::clone);
        ctx.state.push(seen);
        Update::none()
    }

    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        // Record the theme already in scope before switching, then verify `theme_ref()` reflects
        // the new theme synchronously inside the same update.
        let before = ctx.theme_ref().clone();
        ctx.state.push(before);
        ctx.set_theme(msg);
        let after = ctx.theme_ref().clone();
        ctx.state.push(after);
        Update::none()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let fg = ctx
            .theme_ref()
            .primary
            .resolved_fg()
            .unwrap_or(Color::White);
        Text::new("init").style(Style::new().fg(fg)).into()
    }
}

#[test]
fn set_theme_from_init_applies_to_first_frame_and_updates_theme_ref_synchronously() {
    let mut backend = crate::TestBackend::new(InitThemeComponent {
        initial: Theme::dracula(),
    });
    assert_eq!(backend.theme(), &Theme::dracula());
    assert_eq!(backend.state(), &[Theme::dracula()]);
    let frame = backend.capture_frame();
    assert_eq!(
        frame.cell(0, 0).fg,
        Theme::dracula().primary.resolved_fg().unwrap()
    );

    // Two queued messages in one drain: the second must see the theme the first installed.
    backend.runner.core.ctx.link().send(Theme::nord());
    backend.runner.core.ctx.link().send(Theme::tokyo_night());
    assert!(backend.pump().expect("pump"));
    assert_eq!(backend.theme(), &Theme::tokyo_night());
    assert_eq!(
        backend.state(),
        &[
            Theme::dracula(),
            Theme::dracula(),
            Theme::nord(),
            Theme::nord(),
            Theme::tokyo_night(),
        ]
    );
}

struct HostThemeObserver;

#[derive(Default)]
struct HostThemeObserverState {
    notifications: usize,
    last_scheme: Option<crate::style::ColorScheme>,
    last_bg: Option<Color>,
}

impl Component for HostThemeObserver {
    type Message = ();
    type Properties = ();
    type State = HostThemeObserverState;

    fn create_state(&self, _props: &Self::Properties) -> Self::State {
        Self::State::default()
    }

    fn on_host_theme_changed(&mut self, ctx: &mut Context<Self>) -> Update {
        ctx.state.notifications += 1;
        ctx.state.last_scheme = ctx.host_color_scheme();
        ctx.state.last_bg = ctx.host_terminal_colors().map(|c| c.bg);
        if ctx.host_color_scheme() == Some(crate::style::ColorScheme::Light) {
            ctx.set_theme(Theme::solarized_light());
        } else if let Some(colors) = ctx.host_terminal_colors() {
            let mut derived = Theme::from_host_colors(colors);
            derived.border_active = Color::rgb(123, 45, 67);
            ctx.set_theme(derived);
        }
        Update::full()
    }

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let fg = ctx.theme_ref().border_active;
        Text::new("host").style(Style::new().fg(fg)).into()
    }
}

#[test]
fn on_host_theme_changed_runs_for_colors_and_scheme_in_runner_and_test_backend() {
    use crate::style::ColorScheme;

    // AppRunner: does not fire before init(), fires once per distinct color or scheme report after.
    let mut runner = AppRunner::new(
        App::new().live_host_terminal_colors(true),
        HostThemeObserver,
        (),
    );
    let startup = host_colors(Color::rgb(10, 11, 12));
    assert!(runner.apply_host_terminal_colors(startup, false));
    assert_eq!(runner.core.ctx.state.notifications, 0);

    runner.core.init();
    runner.sync_runtime_config_after_init();

    let updated = host_colors(Color::rgb(20, 21, 22));
    assert!(runner.apply_host_terminal_colors(updated, true));
    assert_eq!(runner.core.ctx.state.notifications, 1);
    assert_eq!(runner.core.ctx.state.last_bg, Some(Color::rgb(20, 21, 22)));
    assert_eq!(runner.core.theme.border_active, Color::rgb(123, 45, 67));
    // Duplicate report does not re-fire.
    assert!(!runner.apply_host_terminal_colors(updated, true));
    assert_eq!(runner.core.ctx.state.notifications, 1);

    assert!(runner.apply_host_color_scheme(ColorScheme::Light));
    assert_eq!(runner.core.ctx.state.notifications, 2);
    assert_eq!(runner.core.ctx.state.last_scheme, Some(ColorScheme::Light));
    assert_eq!(runner.core.theme, Theme::solarized_light());
    assert!(!runner.apply_host_color_scheme(ColorScheme::Light));
    assert_eq!(runner.core.ctx.state.notifications, 2);

    // TestBackend: matching simulation helpers drive the same callback and re-render.
    let mut backend = crate::TestBackend::new_with_app(
        App::new().live_host_terminal_colors(true),
        HostThemeObserver,
        (),
    );
    assert!(
        backend
            .set_host_terminal_colors(updated)
            .expect("host colors")
    );
    assert_eq!(backend.state().notifications, 1);
    assert_eq!(backend.theme().border_active, Color::rgb(123, 45, 67));
    assert_eq!(
        backend.capture_frame().cell(0, 0).fg,
        Color::rgb(123, 45, 67)
    );
    assert!(
        !backend
            .set_host_terminal_colors(updated)
            .expect("unchanged host colors")
    );
    assert!(
        backend
            .set_host_color_scheme(ColorScheme::Light)
            .expect("host scheme")
    );
    assert_eq!(backend.state().notifications, 2);
    assert_eq!(backend.theme(), &Theme::solarized_light());
}

#[derive(Clone)]
struct SharedThemeLog(std::rc::Rc<std::cell::RefCell<Vec<Theme>>>);

impl PartialEq for SharedThemeLog {
    fn eq(&self, other: &Self) -> bool {
        std::rc::Rc::ptr_eq(&self.0, &other.0)
    }
}

struct NestedInitThemeChild;

impl Component for NestedInitThemeChild {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        ctx.set_theme(Theme::nord());
        Update::none()
    }

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let fg = ctx
            .theme_ref()
            .primary
            .resolved_fg()
            .unwrap_or(Color::White);
        Text::new("child").style(Style::new().fg(fg)).into()
    }
}

struct NestedInitSibling;

impl Component for NestedInitSibling {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let fg = ctx
            .theme_ref()
            .primary
            .resolved_fg()
            .unwrap_or(Color::White);
        Text::new("sib").style(Style::new().fg(fg)).into()
    }
}

struct NestedInitThemeRoot;

impl Component for NestedInitThemeRoot {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let fg = ctx
            .theme_ref()
            .primary
            .resolved_fg()
            .unwrap_or(Color::White);
        VStack::new()
            .child(Text::new("root").style(Style::new().fg(fg)))
            .child(crate::child(|| NestedInitSibling, ()))
            .child(crate::child(|| NestedInitThemeChild, ()))
            .into()
    }
}

#[test]
fn set_theme_from_nested_init_applies_to_first_frame_for_root_and_siblings() {
    let backend = crate::TestBackend::new(NestedInitThemeRoot);
    let expected_fg = Theme::nord().primary.resolved_fg().unwrap();
    assert_eq!(backend.theme(), &Theme::nord());

    let frame = backend.capture_frame();
    assert_eq!(frame.cell(0, 0).fg, expected_fg, "root row");
    assert_eq!(frame.cell(0, 1).fg, expected_fg, "earlier sibling row");
    assert_eq!(frame.cell(0, 2).fg, expected_fg, "nested init child row");
}

struct ChainThemeSetter {
    next: Theme,
}

impl Component for ChainThemeSetter {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        ctx.set_theme(self.next.clone());
        Update::none()
    }

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let fg = ctx
            .theme_ref()
            .primary
            .resolved_fg()
            .unwrap_or(Color::White);
        Text::new("step").style(Style::new().fg(fg)).into()
    }
}

struct FourStepThemeChainRoot;

impl Component for FourStepThemeChainRoot {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let active = ctx.theme_ref().clone();
        let fg = active.primary.resolved_fg().unwrap_or(Color::White);
        let child = if active == Theme::default() {
            crate::child(
                || ChainThemeSetter {
                    next: Theme::nord(),
                },
                (),
            )
            .key("step-1")
        } else if active == Theme::nord() {
            crate::child(
                || ChainThemeSetter {
                    next: Theme::dracula(),
                },
                (),
            )
            .key("step-2")
        } else if active == Theme::dracula() {
            crate::child(
                || ChainThemeSetter {
                    next: Theme::tokyo_night(),
                },
                (),
            )
            .key("step-3")
        } else if active == Theme::tokyo_night() {
            crate::child(
                || ChainThemeSetter {
                    next: Theme::solarized_light(),
                },
                (),
            )
            .key("step-4")
        } else {
            Text::new("final").style(Style::new().fg(fg)).into()
        };
        VStack::new()
            .child(Text::new("root").style(Style::new().fg(fg)))
            .child(child)
            .into()
    }
}

#[test]
fn four_step_nested_init_theme_chain_stabilizes_on_first_frame() {
    let backend = crate::TestBackend::new(FourStepThemeChainRoot);
    let expected = Theme::solarized_light();
    let expected_fg = expected.primary.resolved_fg().unwrap();
    assert_eq!(backend.theme(), &expected);
    assert!(
        !backend.runner.core.take_full_repaint_request(),
        "stabilized chain leaves no pending repaint request"
    );

    let frame = backend.capture_frame();
    assert_eq!(
        frame.cell(0, 0).fg,
        expected_fg,
        "root rendered in final theme"
    );
    assert_eq!(
        frame.cell(0, 1).fg,
        expected_fg,
        "final child rendered in final theme"
    );
    assert_eq!(
        frame.cell(0, 1).symbol,
        "f",
        "final branch mounted on frame 0"
    );
}

#[derive(Clone)]
enum NestedThemeMsg {
    SetFixed(Box<Theme>),
    FollowSystem,
    ReadTheme,
}

#[derive(Clone)]
struct NestedThemeChildProps {
    log: SharedThemeLog,
    link_slot: std::rc::Rc<std::cell::RefCell<Option<crate::Link<NestedThemeMsg>>>>,
}

impl PartialEq for NestedThemeChildProps {
    fn eq(&self, other: &Self) -> bool {
        self.log == other.log && std::rc::Rc::ptr_eq(&self.link_slot, &other.link_slot)
    }
}

struct NestedThemeChild;

impl Component for NestedThemeChild {
    type Message = NestedThemeMsg;
    type Properties = NestedThemeChildProps;
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        *ctx.props.link_slot.borrow_mut() = Some(ctx.link().clone());
        Update::none()
    }

    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        match msg {
            NestedThemeMsg::SetFixed(theme) => {
                ctx.set_theme(*theme);
                ctx.props.log.0.borrow_mut().push(ctx.theme_ref().clone());
            }
            NestedThemeMsg::FollowSystem => {
                ctx.follow_system_theme();
                ctx.props.log.0.borrow_mut().push(ctx.theme_ref().clone());
            }
            NestedThemeMsg::ReadTheme => {
                ctx.props.log.0.borrow_mut().push(ctx.theme_ref().clone());
            }
        }
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        Text::new("nested").into()
    }
}

struct NestedThemeHost {
    plain_props: NestedThemeChildProps,
    provider_props: NestedThemeChildProps,
}

impl Component for NestedThemeHost {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        VStack::new()
            .child(crate::child(|| NestedThemeChild, self.plain_props.clone()))
            .child(
                crate::widgets::ThemeProvider::new(Theme::dracula()).child(crate::child(
                    || NestedThemeChild,
                    self.provider_props.clone(),
                )),
            )
            .into()
    }
}

#[test]
fn queued_nested_messages_see_app_theme_while_theme_provider_stays_scoped() {
    let plain_log = SharedThemeLog(std::rc::Rc::new(std::cell::RefCell::new(Vec::new())));
    let plain_link = std::rc::Rc::new(std::cell::RefCell::new(None));
    let provider_log = SharedThemeLog(std::rc::Rc::new(std::cell::RefCell::new(Vec::new())));
    let provider_link = std::rc::Rc::new(std::cell::RefCell::new(None));

    let mut backend = crate::TestBackend::new_with_app(
        App::new().live_host_terminal_colors(true),
        NestedThemeHost {
            plain_props: NestedThemeChildProps {
                log: plain_log.clone(),
                link_slot: plain_link.clone(),
            },
            provider_props: NestedThemeChildProps {
                log: provider_log.clone(),
                link_slot: provider_link.clone(),
            },
        },
        (),
    );

    let host = host_colors(Color::rgb(12, 34, 56));
    backend
        .set_host_terminal_colors(host)
        .expect("seed host colors");

    let plain = plain_link.borrow().clone().expect("plain child link");
    let scoped = provider_link.borrow().clone().expect("scoped child link");

    // Two messages queued in one drain on the plain nested child: the second must see Nord.
    plain.send(NestedThemeMsg::SetFixed(Box::new(Theme::nord())));
    plain.send(NestedThemeMsg::ReadTheme);
    assert!(backend.pump().expect("pump plain child"));
    assert_eq!(backend.theme(), &Theme::nord());
    assert_eq!(
        *plain_log.0.borrow(),
        vec![Theme::nord(), Theme::nord()],
        "plain nested child sees Nord synchronously and on the next queued message"
    );

    // A child inside `ThemeProvider::new(Dracula)` calling `set_theme(TokyoNight)` updates the
    // app-wide theme without bypassing its own enclosing `ThemeProvider`.
    scoped.send(NestedThemeMsg::SetFixed(Box::new(Theme::tokyo_night())));
    scoped.send(NestedThemeMsg::ReadTheme);
    plain.send(NestedThemeMsg::ReadTheme);
    assert!(backend.pump().expect("pump scoped child"));
    assert_eq!(backend.theme(), &Theme::tokyo_night());
    assert_eq!(
        *provider_log.0.borrow(),
        vec![Theme::dracula(), Theme::dracula()],
        "scoped child keeps its ThemeProvider immediately and on the next queued message"
    );
    assert_eq!(
        plain_log.0.borrow().last(),
        Some(&Theme::tokyo_night()),
        "unscoped sibling sees the updated app theme in the same drain"
    );

    // Same for `follow_system_theme()` from inside a `ThemeProvider`.
    provider_log.0.borrow_mut().clear();
    scoped.send(NestedThemeMsg::FollowSystem);
    plain.send(NestedThemeMsg::ReadTheme);
    assert!(backend.pump().expect("pump follow_system_theme"));
    let expected_host = Theme::from_host_colors(host);
    assert_eq!(backend.theme(), &expected_host);
    assert_eq!(
        *provider_log.0.borrow(),
        vec![Theme::dracula()],
        "follow_system_theme inside ThemeProvider does not clobber scoped theme"
    );
    assert_eq!(
        plain_log.0.borrow().last(),
        Some(&expected_host),
        "unscoped sibling sees host system theme in the same drain"
    );
}

struct InlineAutoSelectDemo {
    top_spacer: u16,
    with_label: bool,
    list_height: u16,
}

#[derive(Clone, Debug)]
enum InlineAutoSelectMsg {
    SetExpanded(bool),
}

impl Component for InlineAutoSelectDemo {
    type Message = InlineAutoSelectMsg;
    type Properties = ();
    type State = bool;

    fn create_state(&self, _props: &Self::Properties) -> Self::State {
        false
    }

    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        match msg {
            InlineAutoSelectMsg::SetExpanded(expanded) => {
                ctx.state = expanded;
                Update::render()
            }
        }
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let mut stack = VStack::new();
        if self.top_spacer > 0 {
            stack = stack.child(Spacer::new().height(Length::Px(self.top_spacer)));
        }
        if self.with_label {
            stack = stack.child(Text::new("Target"));
        }
        stack
            .child(
                crate::widgets::Select::new()
                    .options(["Local sandbox", "Staging cluster", "Production canary"])
                    .placeholder("Choose target")
                    .expanded(ctx.state)
                    .list_height(Length::Px(self.list_height))
                    .on_toggle(ctx.link().callback(InlineAutoSelectMsg::SetExpanded))
                    .width(Length::Px(26)),
            )
            .into()
    }
}

fn settle_inline_auto_runner<C: Component>(
    runner: &mut AppRunner<C>,
    width: u16,
    screen_height: u16,
) -> (Rect, Rect, u16) {
    let mut bounds = runner.content_bounds(width, screen_height);
    let mut overlay_bounds = runner.overlay_bounds(width, screen_height);
    runner.sync_runtime_overlay_bounds(width, screen_height);
    runner
        .render_element_until_scroll_stable(bounds)
        .expect("initial inline reconcile should succeed");
    let mut viewport_rows = overlay_bounds.h;
    for _ in 0..4 {
        let Some(plan) =
            runner.resolve_inline_auto_height(width, screen_height, bounds, overlay_bounds)
        else {
            break;
        };
        viewport_rows = plan.viewport_rows;
        if !plan.bounds_changed {
            break;
        }
        bounds = plan.layout_bounds;
        overlay_bounds = plan.overlay_bounds;
        runner
            .render_element_until_scroll_stable(bounds)
            .expect("settled inline reconcile should succeed");
    }
    runner.core.finish_layout_frame();
    (bounds, overlay_bounds, viewport_rows)
}

#[test]
fn inline_auto_height_keeps_a_position_transition_until_the_host_resizes() {
    let shifted = Rc::new(Cell::new(false));
    let ended = Rc::new(Cell::new(0));
    let mut runner = AppRunner::new(
        App::new().inline_ephemeral(InlineHeight::auto()),
        AnimatedPositionSmoke {
            shifted: shifted.clone(),
            ended: ended.clone(),
            duration: Duration::from_millis(100),
            shifted_height: 3,
        },
        (),
    );
    runner.core.init();

    assert_eq!(settle_inline_auto_runner(&mut runner, 40, 24).2, 1);
    shifted.set(true);
    assert_eq!(settle_inline_auto_runner(&mut runner, 40, 24).2, 3);
    runner.update_animated_widgets(Duration::from_millis(50));
    assert_eq!(
        animated_node_by_key(&runner, "moving")
            .visual_position_offset_cells()
            .0,
        -5
    );
    assert_eq!(ended.get(), 0);

    // All layout and overlay bounds still match. Only the host gains a row.
    assert_eq!(settle_inline_auto_runner(&mut runner, 40, 25).2, 3);
    assert_eq!(
        animated_node_by_key(&runner, "moving").visual_position_offset_cells(),
        (0, 0)
    );
    assert_eq!(ended.get(), 1);
    settle_inline_auto_runner(&mut runner, 40, 25);
    runner.update_animated_widgets(Duration::from_millis(100));
    assert_eq!(ended.get(), 1);
}

#[cfg(feature = "devtools")]
#[test]
fn devtools_refresh_keeps_inline_position_transitions_running() {
    let shifted = Rc::new(Cell::new(false));
    let ended = Rc::new(Cell::new(0));
    let mut runner = AppRunner::new(
        App::new().inline_ephemeral(InlineHeight::Fixed(8)),
        AnimatedPositionSmoke {
            shifted: shifted.clone(),
            ended: ended.clone(),
            duration: Duration::from_millis(100),
            shifted_height: 1,
        },
        (),
    );
    assert!(runner.set_devtools_visible(true));
    runner.core.init();
    runner.skip_draw = true;
    let mut terminal = crate::backend::create_test_terminal(40, 24).unwrap();
    runner.render(&mut terminal).unwrap();
    assert!(runner.core.extra_root_scope().is_some());

    for (index, (is_shifted, offset)) in [(true, -10), (false, 10)].into_iter().enumerate() {
        shifted.set(is_shifted);
        runner.render(&mut terminal).unwrap();
        assert_eq!(
            animated_node_by_key(&runner, "moving").visual_position_offset_cells(),
            (offset, 0)
        );

        runner.render_devtools_panel_refresh(&mut terminal).unwrap();
        assert_eq!(
            animated_node_by_key(&runner, "moving").visual_position_offset_cells(),
            (offset, 0)
        );
        assert_eq!(ended.get() as usize, index);
        runner.update_animated_widgets(Duration::from_millis(100));
        assert_eq!(ended.get() as usize, index + 1);
    }
}

#[test]
fn inline_auto_height_expands_viewport_for_open_select_and_shrinks_on_close() {
    for app in [
        App::new().inline_ephemeral(InlineHeight::auto()),
        App::new().inline_transcript(InlineHeight::auto()),
    ] {
        let mut runner = AppRunner::new(
            app,
            InlineAutoSelectDemo {
                top_spacer: 0,
                with_label: true,
                list_height: 5,
            },
            (),
        );
        runner.core.init();

        // Closed: 1-row label + 3-row Select trigger = 4 rows.
        let (bounds, overlay_bounds, viewport_rows) =
            settle_inline_auto_runner(&mut runner, 80, 24);
        assert_eq!(bounds.h, 4);
        assert_eq!(overlay_bounds.h, 4);
        assert_eq!(viewport_rows, 4);
        assert!(runner.core.tree.overlay_roots().is_empty());

        // Open Select: base layout stays 4 rows; viewport and overlay bounds grow to 9 rows.
        runner.core.ctx.state = true;
        let (bounds, overlay_bounds, viewport_rows) =
            settle_inline_auto_runner(&mut runner, 80, 24);
        assert_eq!(
            bounds.h, 4,
            "opening a popover must not stretch the base layout"
        );
        assert_eq!(
            viewport_rows, 9,
            "auto-height viewport should grow to fit the 5-row dropdown below the 4-row base"
        );
        assert_eq!(overlay_bounds.h, 9);
        assert_eq!(runner.core.tree.overlay_roots().len(), 1);
        let overlay_rect = runner
            .core
            .tree
            .node(runner.core.tree.overlay_roots()[0].id)
            .rect;
        assert_eq!(overlay_rect.y, 4);
        assert_eq!(overlay_rect.h, 5);

        // Paint into a fixed viewport anchored at a non-zero terminal row (y = 6)
        // to verify inline frame-origin translation paints the popup in the right rows.
        let backend = TestBackend::new(80, 20);
        let mut terminal =
            NativeTerminal::fixed(backend, crate::render::layout::Rect::new(0, 6, 80, 9));
        let join_index = crate::render::tree::build_join_index(&runner.core.tree);
        let scrollbar_metrics_cache = RefCell::new(Default::default());
        let overlay_bg_snapshot = RefCell::new(Vec::new());
        let dnd_snapshot_cells = RefCell::new(None);
        let cursor_position = Cell::new(None);
        let ctx = crate::render::RenderContext {
            tree: &runner.core.tree,
            focused: None,
            static_caret_node: None,
            hovered: None,
            mouse_pos: None,
            suppress_pointer_item_hover_nodes: None,
            blink_visible: true,
            effect_phase: 0,
            images_enabled: false,
            contrast_policy: runner.contrast_policy,
            read_only_selection: None,
            scrollbar_metrics_cache: &scrollbar_metrics_cache,
            overlay_bg_snapshot: &overlay_bg_snapshot,
            join_index: &join_index,
            cursor_position: &cursor_position,
            terminal_bg: None,
            drag_preview_label: None,
            drag_preview_at_mouse: false,
            drag_preview_snapshot_rect: None,
            drag_preview_node: None,
            dnd_snapshot_cells: &dnd_snapshot_cells,
            drag_preview_max_width: None,
            drag_preview_max_height: None,
            drag_preview_grab_offset: None,
            drop_slot_source_preview_rect: None,
            paint_glyph_caches: None,
            copy_feedback: None,
            copy_feedback_style: Style::default(),
            images: Default::default(),
        };
        terminal
            .draw(|frame| {
                crate::render::render(frame, &ctx);
            })
            .expect("render inline popup at y=6");
        let buf = terminal.backend().buffer();
        let row_text = |row: u16| -> String {
            (0..80)
                .map(|x| buf.cell((x, row)).map_or(" ", |c| c.symbol()))
                .collect()
        };
        assert!(
            row_text(6).contains("Target"),
            "label should paint at inline origin y=6, got: {:?}",
            row_text(6)
        );
        assert!(
            (10..15).any(|row| row_text(row).contains("Local sandbox")),
            "dropdown option should paint inside rows 10..15"
        );
        assert!(
            (10..15).any(|row| row_text(row).contains("Staging cluster")),
            "second dropdown option should paint inside rows 10..15"
        );

        // Close Select: viewport shrinks cleanly back to 4 rows.
        runner.core.ctx.state = false;
        let (bounds, overlay_bounds, viewport_rows) =
            settle_inline_auto_runner(&mut runner, 80, 24);
        assert_eq!(bounds.h, 4);
        assert_eq!(overlay_bounds.h, 4);
        assert_eq!(viewport_rows, 4);
        assert!(runner.core.tree.overlay_roots().is_empty());
    }
}

#[test]
fn inline_auto_capped_flips_popover_above_without_adding_blank_rows() {
    let mut runner = AppRunner::new(
        App::new().inline_ephemeral(InlineHeight::auto_capped(12)),
        InlineAutoSelectDemo {
            top_spacer: 7,
            with_label: false,
            list_height: 5,
        },
        (),
    );
    runner.core.init();

    let (bounds, _, viewport_rows) = settle_inline_auto_runner(&mut runner, 80, 24);
    assert_eq!(bounds.h, 10);
    assert_eq!(viewport_rows, 10);

    // Trigger is at rows 7..10. Below only has 2 rows up to cap 12, while
    // above has 7 rows, so the 5-row popup flips above (rows 2..7) and the
    // viewport stays at 10 rows with no wasted blank rows beneath the base UI.
    runner.core.ctx.state = true;
    let (bounds, overlay_bounds, viewport_rows) = settle_inline_auto_runner(&mut runner, 80, 24);
    assert_eq!(bounds.h, 10);
    assert_eq!(viewport_rows, 10);
    assert_eq!(overlay_bounds.h, 10);
    let overlay_rect = runner
        .core
        .tree
        .node(runner.core.tree.overlay_roots()[0].id)
        .rect;
    assert_eq!(overlay_rect.y, 2);
    assert_eq!(overlay_rect.h, 5);
}

#[test]
fn inline_auto_capped_suppresses_popover_with_trigger_below_viewport() {
    let mut runner = AppRunner::new(
        App::new().inline_ephemeral(InlineHeight::auto_capped(8)),
        InlineAutoSelectDemo {
            top_spacer: 8,
            with_label: false,
            list_height: 5,
        },
        (),
    );
    runner.core.init();
    runner.core.ctx.state = true;

    let (bounds, overlay_bounds, _) = settle_inline_auto_runner(&mut runner, 80, 24);
    assert_eq!(bounds.h, 11);
    assert_eq!(overlay_bounds.h, 8);
    assert!(
        runner.core.tree.overlay_roots().is_empty(),
        "an open Select with its trigger below the viewport must not publish a popup"
    );
}

#[test]
fn inline_auto_height_respects_cap_when_popover_only_fits_below() {
    let mut runner = AppRunner::new(
        App::new().inline_ephemeral(InlineHeight::auto_capped(7)),
        InlineAutoSelectDemo {
            top_spacer: 0,
            with_label: false,
            list_height: 8,
        },
        (),
    );
    runner.core.init();

    let (bounds, _, viewport_rows) = settle_inline_auto_runner(&mut runner, 80, 24);
    assert_eq!(bounds.h, 3);
    assert_eq!(viewport_rows, 3);

    // Trigger is at rows 0..3 -> 0 rows above, 4 rows below within cap 7.
    // Viewport grows to the cap (7) and the popup shrinks to 4 rows below.
    runner.core.ctx.state = true;
    let (bounds, overlay_bounds, viewport_rows) = settle_inline_auto_runner(&mut runner, 80, 24);
    assert_eq!(bounds.h, 3);
    assert_eq!(viewport_rows, 7);
    assert_eq!(overlay_bounds.h, 7);
    let overlay_rect = runner
        .core
        .tree
        .node(runner.core.tree.overlay_roots()[0].id)
        .rect;
    assert_eq!(overlay_rect.y, 3);
    assert_eq!(overlay_rect.h, 4);
}

#[derive(Clone, Copy)]
struct DragDropAutoscrollPolicyApp {
    left_policy: crate::widgets::DragDropAutoscroll,
    right_policy: crate::widgets::DragDropAutoscroll,
}

impl Component for DragDropAutoscrollPolicyApp {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        let mut left = ScrollView::new()
            .width(Length::Px(20))
            .height(Length::Px(8))
            .drag_drop_autoscroll(self.left_policy);
        for i in 0..20 {
            let row = Text::new(format!("left-{i}")).height(Length::Px(1));
            if i == 0 {
                left = left.child(
                    crate::widgets::DragSource::new()
                        .child(row)
                        .drag_group("threads")
                        .threshold(1)
                        .on_drag_start(|_| {
                            Some(Box::new(0usize) as Box<dyn crate::widgets::DragPayload>)
                        }),
                );
            } else {
                left = left.child(row);
            }
        }

        let mut right = ScrollView::new()
            .width(Length::Px(20))
            .height(Length::Px(8))
            .drag_drop_autoscroll(self.right_policy);
        for i in 0..20 {
            right = right.child(Text::new(format!("right-{i}")).height(Length::Px(1)));
        }

        // Mirror t3-tui: outer DropTarget wraps the transcript pane, not rows inside ScrollView.
        let right_pane = crate::widgets::DropTarget::new()
            .accept_group("threads")
            .child(right);

        HStack::new().gap(0).child(left).child(right_pane).into()
    }
}

#[test]
fn scroll_view_drag_drop_autoscroll_policy_respects_auto_enabled_and_disabled() {
    use crate::widgets::DragDropAutoscroll;

    let viewport = Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 8,
    };

    let run_case = |left_policy, right_policy| -> (usize, usize, bool) {
        let app = DragDropAutoscrollPolicyApp {
            left_policy,
            right_policy,
        };
        let mut runner = AppRunner::new(App::new().mouse(false), app, ());
        init_runner(&mut runner, app, viewport);

        let scroll_views: Vec<NodeId> = runner
            .core
            .tree
            .iter()
            .filter(|node| matches!(node.kind, NodeKind::ScrollView(_)))
            .map(|node| node.id)
            .collect();
        assert_eq!(scroll_views.len(), 2);
        let (left_sv, right_sv) = (scroll_views[0], scroll_views[1]);

        let source_id = runner
            .core
            .tree
            .iter()
            .find(|node| matches!(node.kind, NodeKind::DragSource(_)))
            .map(|node| node.id)
            .expect("drag source exists");

        runner.drag.active =
            crate::app::runner::ActiveDrag::DragDrop(crate::app::input::drag::DragDropDrag {
                payload: std::sync::Arc::new(0usize),
                source_id,
                drag_group: Some("threads".into()),
                preview: crate::widgets::DragPreview::None,
                on_cancel: None,
                hovered_target: None,
                start_x: 2,
                start_y: 0,
                threshold: (1, 1),
                started: true,
                preview_snapshot_anchor: None,
            });

        // Hover bottom edge of the right ScrollView (x=25, y=7).
        runner.drag.remember_pointer(25, 7);
        let _ = runner.dispatch_active_drag(25, 7);
        let right_stationary = runner.stationary_drag_autoscroll_pending();
        let NodeKind::ScrollView(right_node) = &runner.core.tree.node(right_sv).kind else {
            unreachable!()
        };
        let right_offset = right_node.offset;

        // Hover bottom edge of the left ScrollView (x=5, y=7).
        runner.drag.remember_pointer(5, 7);
        let _ = runner.dispatch_active_drag(5, 7);
        let NodeKind::ScrollView(left_node) = &runner.core.tree.node(left_sv).kind else {
            unreachable!()
        };
        let left_offset = left_node.offset;

        (left_offset, right_offset, right_stationary)
    };

    // Auto: left (owns DragSource) scrolls; right (wrapped by outer DropTarget) does NOT.
    let (left_auto, right_auto, right_stationary_auto) =
        run_case(DragDropAutoscroll::Auto, DragDropAutoscroll::Auto);
    assert!(
        left_auto > 0,
        "Auto must scroll participating DragSource ScrollView"
    );
    assert_eq!(right_auto, 0, "Auto must not scroll unrelated ScrollView");
    assert!(
        !right_stationary_auto,
        "Auto must not schedule stationary autoscroll on unrelated ScrollView"
    );

    // Enabled on right: explicitly opts in.
    let (_, right_enabled, right_stationary_enabled) =
        run_case(DragDropAutoscroll::Auto, DragDropAutoscroll::Enabled);
    assert!(
        right_enabled > 0,
        "Enabled must opt in to drag-drop autoscroll"
    );
    assert!(right_stationary_enabled);

    // Disabled on left: explicitly opts out even when DragSource lives inside it.
    let (left_disabled, _, _) = run_case(DragDropAutoscroll::Disabled, DragDropAutoscroll::Auto);
    assert_eq!(
        left_disabled, 0,
        "Disabled must opt out of drag-drop autoscroll"
    );
}

#[derive(Clone, Copy)]
struct StationaryDragDropAutoscrollState {
    right_policy: crate::widgets::DragDropAutoscroll,
    /// Group each right ScrollView row's DropTarget accepts; `None` omits the targets.
    inner_target_group: Option<&'static str>,
    /// Changing this key replaces the row DropTarget nodes during reconciliation.
    inner_target_key: &'static str,
}

#[derive(Clone, Copy)]
struct StationaryDragDropAutoscrollApp;

impl Component for StationaryDragDropAutoscrollApp {
    type Message = ();
    type Properties = ();
    type State = StationaryDragDropAutoscrollState;

    fn create_state(&self, _props: &Self::Properties) -> Self::State {
        StationaryDragDropAutoscrollState {
            right_policy: crate::widgets::DragDropAutoscroll::Auto,
            inner_target_group: Some("threads"),
            inner_target_key: "a",
        }
    }

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let state = ctx.state;
        let left = ScrollView::new()
            .width(Length::Px(20))
            .height(Length::Px(8))
            .child(
                crate::widgets::DragSource::new()
                    .child(Text::new("source").height(Length::Px(1)))
                    .drag_group("threads")
                    .threshold(1)
                    .on_drag_start(|_| {
                        Some(Box::new(0usize) as Box<dyn crate::widgets::DragPayload>)
                    }),
            );

        let mut right = ScrollView::new()
            .width(Length::Px(20))
            .height(Length::Px(8))
            .drag_drop_autoscroll(state.right_policy);
        for i in 0..20 {
            // Rows are draggable themselves, so the pointer hits inside each DropTarget.
            let row = crate::widgets::DragSource::new()
                .child(Text::new(format!("right-{i}")).height(Length::Px(1)))
                .drag_group("threads")
                .on_drag_start(|_| None);
            right = right.child(match state.inner_target_group {
                Some(group) => Element::from(
                    crate::widgets::DropTarget::new()
                        .accept_group(group)
                        .child(row),
                )
                .key(format!("{}-{i}", state.inner_target_key)),
                None => row.into(),
            });
        }

        HStack::new().gap(0).child(left).child(right).into()
    }
}

fn start_stationary_drag_drop_runner() -> (AppRunner<StationaryDragDropAutoscrollApp>, NodeId, Rect)
{
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 8,
    };
    let app = StationaryDragDropAutoscrollApp;
    let mut runner = AppRunner::new(App::new().mouse(false), app, ());
    init_runner(&mut runner, app, viewport);

    let right_sv = runner
        .core
        .tree
        .iter()
        .filter(|node| matches!(node.kind, NodeKind::ScrollView(_)))
        .map(|node| node.id)
        .nth(1)
        .expect("right scroll view exists");
    let source_id = runner
        .core
        .tree
        .iter()
        .find(|node| matches!(node.kind, NodeKind::DragSource(_)))
        .map(|node| node.id)
        .expect("drag source exists");

    runner.drag.active =
        crate::app::runner::ActiveDrag::DragDrop(crate::app::input::drag::DragDropDrag {
            payload: std::sync::Arc::new(0usize),
            source_id,
            drag_group: Some("threads".into()),
            preview: crate::widgets::DragPreview::None,
            on_cancel: None,
            hovered_target: None,
            start_x: 2,
            start_y: 0,
            threshold: (1, 1),
            started: true,
            preview_snapshot_anchor: None,
        });
    (runner, right_sv, viewport)
}

fn scroll_view_offset<C: Component>(runner: &AppRunner<C>, id: NodeId) -> usize {
    let NodeKind::ScrollView(node) = &runner.core.tree.node(id).kind else {
        unreachable!()
    };
    node.offset
}

#[test]
fn auto_drag_drop_autoscroll_scrolls_foreign_view_with_compatible_descendant_target() {
    let (mut runner, right_sv, _) = start_stationary_drag_drop_runner();

    runner.drag.remember_pointer(21, 7);
    let _ = runner.dispatch_active_drag(21, 7);

    assert!(
        scroll_view_offset(&runner, right_sv) > 0,
        "Auto must scroll a ScrollView whose descendant DropTarget accepts the drag"
    );
    assert!(runner.stationary_drag_autoscroll_pending());
}

#[test]
fn stationary_drag_drop_autoscroll_follows_reconciled_tree() {
    use crate::widgets::DragDropAutoscroll;

    let (mut runner, right_sv, viewport) = start_stationary_drag_drop_runner();
    runner.core.ctx.state.right_policy = DragDropAutoscroll::Disabled;
    runner.core.render_element(viewport, None, None, None);

    runner.drag.remember_pointer(21, 7);
    let _ = runner.dispatch_active_drag(21, 7);
    assert_eq!(scroll_view_offset(&runner, right_sv), 0);
    assert!(!runner.stationary_drag_autoscroll_pending());

    // Policy flips to Enabled while the pointer stays put: autoscroll resumes without a move.
    runner.core.ctx.state.right_policy = DragDropAutoscroll::Enabled;
    runner.core.render_element(viewport, None, None, None);
    assert!(runner.stationary_drag_autoscroll_pending());
    assert!(runner.tick_stationary_drag_autoscroll());
    let after_enable = scroll_view_offset(&runner, right_sv);
    assert!(after_enable > 0);

    // Under Auto, a replaced (re-keyed) compatible DropTarget keeps autoscroll going.
    runner.core.ctx.state.right_policy = DragDropAutoscroll::Auto;
    runner.core.ctx.state.inner_target_key = "b";
    runner.core.render_element(viewport, None, None, None);
    assert!(runner.stationary_drag_autoscroll_pending());
    assert!(runner.tick_stationary_drag_autoscroll());
    let after_replace = scroll_view_offset(&runner, right_sv);
    assert!(after_replace > after_enable);

    // The target turning incompatible stops autoscroll on the very next tick.
    runner.core.ctx.state.inner_target_group = Some("other");
    runner.core.render_element(viewport, None, None, None);
    assert!(!runner.stationary_drag_autoscroll_pending());
    assert!(!runner.tick_stationary_drag_autoscroll());
    assert_eq!(scroll_view_offset(&runner, right_sv), after_replace);
}

/// A deadline the ticks leave behind at or before now would turn the loop without end.
#[test]
fn every_deadline_is_moved_past_by_the_tick_it_is_for() {
    use crate::Mockup;
    use crate::widgets::{Input, Spinner, VStack};

    let component = || {
        Mockup::new(|| {
            VStack::new()
                .child(Spinner::new())
                .child(
                    Input::new("text")
                        .caret_shape(crate::style::CaretShape::Bar)
                        .caret_blinking(true),
                )
                .into()
        })
    };
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 4,
    };
    let mut runner = AppRunner::new(App::new(), component(), ());
    init_runner(&mut runner, component(), viewport);
    let input = runner.core.tree.focusables()[0];
    runner.set_focus(input);
    runner
        .copy_feedback
        .trigger(input, crate::clipboard::CopyFeedback::default());
    // Ahead of the real clock, so that only the test moves time.
    runner
        .core
        .ctx
        .env()
        .advance_clock(Duration::from_secs(3600));

    let mut ticked = Vec::new();
    for _ in 0..40 {
        let mut dirty = DirtyTracker::default();
        runner.advance_timers(&mut dirty);
        ticked.push(dirty.is_dirty());
        let due = until_deadline(&runner).expect("a spinner always has another frame");
        assert!(!due.is_zero(), "a deadline was left behind");
        runner.core.ctx.env().advance_clock(due);
    }
    assert!(
        ticked.iter().filter(|dirty| **dirty).count() >= 30,
        "waking without anything to do: {ticked:?}"
    );
}

#[derive(Clone)]
struct AnimatedOpacityTimelineSmoke {
    dimmed: Rc<Cell<bool>>,
}

impl Component for AnimatedOpacityTimelineSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        Animated::new(Text::new("pane"))
            .opacity(if self.dimmed.get() { 0.5 } else { 1.0 })
            .transition(TransitionConfig {
                duration: Duration::ZERO,
                easing: Easing::Linear,
            })
            .opacity_transition(TransitionConfig {
                duration: Duration::from_millis(200),
                easing: Easing::Linear,
            })
            .key("pane")
    }
}

#[test]
fn opacity_transition_fades_on_its_own_timeline() {
    let dimmed = Rc::new(Cell::new(false));
    let app = AnimatedOpacityTimelineSmoke {
        dimmed: dimmed.clone(),
    };
    let mut runner = AppRunner::new(App::new().mouse(false), app.clone(), ());
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 4,
    };
    init_runner(&mut runner, app, viewport);

    dimmed.set(true);
    runner.core.render_element(viewport, None, None, None);
    runner.update_animated_widgets(Duration::from_millis(100));

    let id = node_id_by_key(&runner.core.tree, "pane");
    let NodeKind::Animated(node) = &runner.core.tree.node(id).kind else {
        panic!("expected an Animated node");
    };
    assert!(
        (node.opacity - 0.75).abs() < 0.02,
        "halfway through the opacity transition, got {}",
        node.opacity
    );
}

#[derive(Clone)]
struct AnimatedMotionFromSmoke {
    moved: Rc<Cell<bool>>,
}

impl Component for AnimatedMotionFromSmoke {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        let old = Rect {
            x: 2,
            y: 1,
            w: 10,
            h: 4,
        };
        let new = Rect {
            x: 20,
            y: 6,
            w: 6,
            h: 3,
        };
        let moved = self.moved.get();
        let layer = |rect: Rect, from: Option<Rect>| {
            crate::widgets::Canvas::new().child_at(
                rect,
                Animated::new(Text::new("pane"))
                    .position_transition(true)
                    .size_transition(true)
                    .motion_from(from)
                    .transition(TransitionConfig {
                        duration: Duration::from_millis(200),
                        easing: Easing::Linear,
                    })
                    .key("pane"),
            )
        };
        // The pane leaves the first layer for the second, so its wrapper mounts afresh there.
        crate::widgets::ZStack::new()
            .child(if moved {
                crate::widgets::Canvas::new().key("first")
            } else {
                layer(old, None).key("first")
            })
            .child(if moved {
                layer(new, Some(old)).key("second")
            } else {
                crate::widgets::Canvas::new().key("second")
            })
            .into()
    }
}

#[test]
fn motion_from_starts_a_remounted_wrapper_where_its_predecessor_was() {
    let moved = Rc::new(Cell::new(false));
    let app = AnimatedMotionFromSmoke {
        moved: moved.clone(),
    };
    let mut runner = AppRunner::new(App::new().mouse(false), app.clone(), ());
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 12,
    };
    init_runner(&mut runner, app, viewport);

    moved.set(true);
    runner.core.render_element(viewport, None, None, None);

    let id = node_id_by_key(&runner.core.tree, "pane");
    let NodeKind::Animated(node) = &runner.core.tree.node(id).kind else {
        panic!("expected an Animated node");
    };
    assert!(node.x_position_anim.is_some() && node.y_position_anim.is_some());
    assert_eq!(
        (node.current_x_offset, node.current_y_offset),
        (-18.0, -5.0)
    );
    assert_eq!(node.current_size_w, Some(10.0));
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn text_area_local_edit_rebinds_secondary_cursors_restored_by_undo() {
    use super::pass::{Pass, Turn};

    struct Editor;
    impl Component for Editor {
        type Message = TextAreaEvent;
        type Properties = ();
        type State = TextEditor;

        fn create_state(&self, _: &()) -> TextEditor {
            let mut editor = TextEditor::new("ab");
            editor.set_secondary_cursors([1]);
            editor
        }

        fn update(&mut self, event: TextAreaEvent, ctx: &mut Context<Self>) -> Update {
            event.apply_to(&mut ctx.state);
            ctx.text_area_edit("editor", &ctx.state)
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            TextArea::bound(&ctx.state)
                .width(Length::Percent(100))
                .on_change(ctx.link().callback(std::convert::identity))
                .key("editor")
        }
    }

    let mut runner = AppRunner::new(App::new().mouse(false), Editor, ());
    init_runner(
        &mut runner,
        Editor,
        Rect {
            x: 0,
            y: 0,
            w: 12,
            h: 4,
        },
    );
    runner.set_focus(node_id_by_key(&runner.core.tree, "editor"));
    let mut terminal = crate::backend::create_test_terminal(12, 4).unwrap();
    runner.render_paint_only(&mut terminal).unwrap();
    let mut turn = Turn::new(Duration::from_millis(16));
    for (event, text) in [
        (key(KeyCode::Delete), ""),
        (ctrl_char('z'), "ab"),
        (key(KeyCode::Char('x')), "xaxb"),
    ] {
        let mut pass = Pass::new();
        assert!(runner.press_key(event, &mut pass.dirty).handled);
        runner.process_pending_messages(&mut pass.dirty).unwrap();
        runner.draw_pass(&mut terminal, &pass, &mut turn).unwrap();
        assert_eq!(runner.core.ctx.state.text(), text);
    }
}

mod component_moves;
