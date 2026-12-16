//! Browser-hosted runner (wasm32 + `web` feature): `TestBackend` + xterm.js repaint.
//!
//! # Keyboard and browser shortcuts
//!
//! [`WebTerminal::dispatch_key_event`] delegates to [`TestBackend::send_key`], which uses the
//! same layered key dispatch pipeline as the native [`AppRunner`](crate::AppRunner) event loop.
//! The return value indicates whether a widget, command shortcut, framework action, or bubbling
//! `on_key` consumed the key (not unrelated [`TestBackend::pump`] work). Call
//! [`KeyboardEvent.preventDefault`](https://developer.mozilla.org/en-US/docs/Web/API/Event/preventDefault)
//! **only when that return value is `true`** so unhandled keys can keep their default browser
//! behaviour (find, devtools, etc.) *when the browser actually delivers those events to the page*.
//!
//! ## xterm.js (required wiring)
//!
//! Do **not** rely on `Terminal.onKey` alone for passthrough - it runs after xterm has already
//! decided to consume the key. Use
//! [`attachCustomKeyEventHandler`](https://xtermjs.org/docs/api/terminal/classes/terminal/#attachcustomkeyeventhandler):
//! the handler must return whether **xterm** should process the event. For a WASM-driven terminal
//! (`disableStdin: true` + ANSI `write`), use **`return false` for `keydown`** so xterm never runs
//! its own key-to-input pipeline, call `dispatch_key_event`, then `preventDefault` only when WASM
//! reports handled. See `examples/web/xterm-wasm-host.example.html` in this repo.
//!
//! Set [`disableStdin: true`](https://xtermjs.org/docs/api/terminal/interfaces/iterminaloptions/).
//!
//! ## What cannot be fixed from Rust
//!
//! Many browser UI shortcuts (new tab, close tab, etc.) are handled by the **browser chrome** and
//! **never** surface as `keydown` on your page, no matter what xterm or WASM does. Behaviour
//! differs by browser and OS. Rust can only report “we used this key” vs “we did not”; it cannot
//! force the browser to expose a shortcut it does not deliver to JavaScript.
//!
//! # Resize / CPU
//!
//! [`WebTerminal::set_viewport`] runs a full layout and repaint (ANSI stream to xterm, often a
//! full clear when the grid size changes). **`window.resize` fires many times while dragging** a
//! window edge, so CPU spikes are expected unless the host **debounces** (e.g. `requestAnimationFrame`)
//! and **skips** calls when `term.cols` / `term.rows` are unchanged after `fit.fit()`.
#![allow(missing_docs)]

use std::cell::RefCell;
use std::rc::Rc;

#[cfg(target_arch = "wasm32")]
use wasm_bindgen::JsCast;
use wasm_bindgen::JsValue;

use crate::Result;
use crate::capture::CapturedFrame;
#[cfg(all(target_arch = "wasm32", feature = "web"))]
use crate::clipboard::WebClipboardProvider;
use crate::core::component::Component;
use crate::core::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyLocks, KeyMods, KeyText, MouseEvent, PhysicalKey,
};
use crate::style::Rect;
use crate::test_backend::TestBackend;

pub fn mount_web<C: Component>(
    component: C,
    props: C::Properties,
    term: JsValue,
    cols: u16,
    rows: u16,
) -> Result<WebTerminal<C>> {
    WebTerminal::new(component, props, term, cols, rows)
}

pub struct WebTerminal<C: Component> {
    runtime: Rc<WebRuntime<C>>,
}

struct WebRuntime<C: Component> {
    backend: RefCell<TestBackend<C>>,
    term: JsValue,
    frames: RefCell<WebFrames>,
    #[cfg(target_arch = "wasm32")]
    timer: std::cell::Cell<Option<i32>>,
    #[cfg(target_arch = "wasm32")]
    timer_wake: wasm_bindgen::closure::Closure<dyn FnMut()>,
}

#[derive(Default)]
struct WebFrames {
    prev_frame: Option<CapturedFrame>,
    spare_cells: Vec<crate::capture::CapturedCell>,
    effect_phase: u64,
}

impl<C: Component> WebTerminal<C> {
    pub fn new(
        component: C,
        props: C::Properties,
        term: JsValue,
        cols: u16,
        rows: u16,
    ) -> Result<Self> {
        Self::new_with_app(crate::App::new(), component, props, term, cols, rows)
    }

    /// Mount with app settings, including the shared motion preference.
    pub fn new_with_app(
        app: crate::App,
        component: C,
        props: C::Properties,
        term: JsValue,
        cols: u16,
        rows: u16,
    ) -> Result<Self> {
        #[cfg(target_arch = "wasm32")]
        console_error_panic_hook::set_once();
        let viewport = Rect {
            x: 0,
            y: 0,
            w: cols.max(1),
            h: rows.max(1),
        };
        let mut backend = TestBackend::new_with_app_clock(
            app,
            component,
            props,
            crate::automation::ClockMode::Realtime,
            viewport,
        );
        #[cfg(all(target_arch = "wasm32", feature = "web"))]
        {
            backend
                .runner
                .core
                .ctx
                .env()
                .clipboard
                .replace_provider(Box::new(WebClipboardProvider::new()));
        }
        // A page shows frames and no more.
        backend
            .runner
            .core
            .ctx
            .env()
            .host
            .set_services(Box::new(()));
        let _ = backend.pump()?;
        #[cfg(target_arch = "wasm32")]
        let wake = backend.runner.core.command_wake.clone();
        let runtime = Rc::new(WebRuntime {
            #[cfg(target_arch = "wasm32")]
            timer: std::cell::Cell::new(None),
            #[cfg(target_arch = "wasm32")]
            timer_wake: wasm_bindgen::closure::Closure::new(move || wake.notify()),
            backend: RefCell::new(backend),
            term,
            frames: RefCell::default(),
        });
        runtime.paint_now()?;
        // Enable SGR mouse reporting: button + drag + extended coordinates.
        xterm_write(&runtime.term, "\x1b[?1000h\x1b[?1002h\x1b[?1006h");
        #[cfg(target_arch = "wasm32")]
        runtime.listen();
        Ok(Self { runtime })
    }

    /// Returns `true` if the focused widget or a bubbling `on_key` scope consumed the key (overlay
    /// dismiss counts as handled). **Not** keyed to queued-message drains: those may repaint without
    /// the key being “yours”, so the embedding page can omit `preventDefault` and keep F12 / Ctrl+F
    /// etc. See the module docs above.
    ///
    /// The terminal frame is refreshed after every dispatch so flushes from [`TestBackend::pump`]
    /// still reach xterm even when the return value is `false`.
    pub fn dispatch_key_event(&mut self, ev: &web_sys::KeyboardEvent) -> Result<bool> {
        let Some(key) = keyboard_event_to_key_event(ev) else {
            return Ok(false);
        };
        self.dispatch_key(key)
    }

    fn dispatch_key(&mut self, key: KeyEvent) -> Result<bool> {
        // The converted key already carries its repeat kind. TestBackend drains
        // messages and lays out dirty input. Consumption only controls the
        // browser shortcut, so present the resulting frame either way.
        let handled = self.runtime.backend.borrow_mut().send_key(key)?;
        self.runtime.paint_now()?;
        Ok(handled)
    }

    #[cfg(target_arch = "wasm32")]
    pub fn prime_clipboard_text(&mut self, text: String) {
        self.runtime
            .backend
            .borrow()
            .runner
            .core
            .ctx
            .env()
            .clipboard
            .set_clipboard_text_cache(text);
    }

    pub fn set_viewport(&mut self, cols: u16, rows: u16) -> Result<()> {
        let viewport = Rect {
            x: 0,
            y: 0,
            w: cols.max(1),
            h: rows.max(1),
        };
        let mut backend = self.runtime.backend.borrow_mut();
        if backend.viewport() == viewport {
            return Ok(());
        }
        self.runtime.frames.borrow_mut().prev_frame = None;
        backend.set_viewport(viewport);
        backend.render();
        backend.pump()?;
        drop(backend);
        self.runtime.paint_now()
    }

    pub fn dispatch_mouse_event(&mut self, event: MouseEvent) -> Result<()> {
        self.runtime.backend.borrow_mut().send_mouse(event)?;
        self.runtime.paint_now()
    }

    pub fn dispatch_message(&mut self, msg: C::Message) -> Result<()> {
        if self.runtime.backend.borrow_mut().dispatch(msg)? {
            self.runtime.paint_now()?;
        }
        Ok(())
    }

    pub fn set_effect_phase(&mut self, phase: u64) {
        self.runtime.frames.borrow_mut().effect_phase = phase;
        self.runtime
            .backend
            .borrow_mut()
            .runner
            .core
            .set_effect_phase(phase);
    }
}

impl<C: Component> WebRuntime<C> {
    #[cfg(target_arch = "wasm32")]
    fn listen(self: &Rc<Self>) {
        use std::sync::Arc;
        use std::task::Poll;

        // The task's waker schedules a browser microtask. It can be shared with command
        // senders without sending the single-threaded backend or re-entering dispatch.
        let runtime = Rc::downgrade(self);
        wasm_bindgen_futures::spawn_local(std::future::poll_fn(move |cx| {
            let Some(runtime) = runtime.upgrade() else {
                return Poll::Ready(());
            };
            {
                let backend = runtime.backend.borrow();
                let core = &backend.runner.core;
                if !core.wake_on_dispatch.replace(true) {
                    let waker = cx.waker().clone();
                    core.command_wake
                        .set_hook(Some(Arc::new(move || waker.wake_by_ref())));
                }
            }
            // Also drain anything queued between mounting and this task's first poll.
            if let Err(error) = runtime.pump() {
                web_sys::console::error_1(&error.to_string().into());
            }
            Poll::Pending
        }));
    }

    // Animation completions may post messages, just like input callbacks.
    fn pump(&self) -> Result<()> {
        let changed = {
            let mut backend = self.backend.borrow_mut();
            let mut dirty = crate::app::runner::DirtyTracker::default();
            backend.runner.advance_timers(&mut dirty);
            if dirty.is_dirty() {
                backend.runner.refresh_after_key(dirty.level())?;
            }
            backend.pump()? || dirty.is_dirty()
        };
        if changed {
            return self.paint_now();
        }
        #[cfg(target_arch = "wasm32")]
        self.schedule();
        Ok(())
    }

    /// Keep a single browser timer for the next runtime deadline. A timer only wakes
    /// the task, so page callbacks cannot reenter a borrowed backend.
    #[cfg(target_arch = "wasm32")]
    fn schedule(&self) {
        let Some(window) = web_sys::window() else {
            return;
        };
        if let Some(old) = self.timer.take() {
            window.clear_timeout_with_handle(old);
        }
        let backend = self.backend.borrow();
        let now = backend.runner.core.ctx.env().now();
        if let Some(due) = backend.runner.next_deadline(now) {
            let ms = due
                .saturating_duration_since(now)
                .as_millis()
                .clamp(1, i32::MAX as u128) as i32;
            self.timer.set(
                window
                    .set_timeout_with_callback_and_timeout_and_arguments_0(
                        self.timer_wake.as_ref().unchecked_ref(),
                        ms,
                    )
                    .ok(),
            );
        }
    }

    fn paint_now(&self) -> Result<()> {
        // Release both borrows before calling into the page.
        let diff = self
            .frames
            .borrow_mut()
            .capture(&mut self.backend.borrow_mut())?;
        #[cfg(target_arch = "wasm32")]
        self.schedule();
        xterm_write(&self.term, &diff);
        Ok(())
    }
}

#[cfg(target_arch = "wasm32")]
impl<C: Component> Drop for WebRuntime<C> {
    fn drop(&mut self) {
        if let Some(timer) = self.timer.take()
            && let Some(window) = web_sys::window()
        {
            window.clear_timeout_with_handle(timer);
        }
        // Give the waiting task one last poll to observe the dropped runtime and exit.
        let wake = &self.backend.get_mut().runner.core.command_wake;
        wake.notify();
        wake.set_hook(None);
    }
}

impl WebFrames {
    fn capture<C: Component>(&mut self, backend: &mut TestBackend<C>) -> Result<String> {
        self.effect_phase = self.effect_phase.wrapping_add(1);
        backend.runner.core.set_effect_phase(self.effect_phase);
        backend.runner.core.ensure_valid_commit()?;
        if backend.runner.core.tree.has_spinners() {
            backend.runner.update_spinner_frames();
        }
        // Capture always repaints the whole cell grid.
        backend.runner.animation.paint_damage.clear();
        backend.runner.animation.motion_only_nodes.clear();
        backend.runner.animation.motion_only_overlays.clear();
        let frame = backend
            .runner
            .capture_reusing(backend.viewport(), std::mem::take(&mut self.spare_cells));
        let diff = frame.to_ansi_diff(self.prev_frame.as_ref());
        if let Some(previous) = self.prev_frame.replace(frame) {
            self.spare_cells = previous.cells;
        }
        Ok(diff)
    }
}

// Native tests inspect the captured frame before the browser boundary.
#[cfg(not(target_arch = "wasm32"))]
fn xterm_write(_: &JsValue, _: &str) {}

#[cfg(target_arch = "wasm32")]
fn xterm_write(term: &JsValue, data: &str) {
    if let Ok(v) = js_sys::Reflect::get(term, &JsValue::from_str("write")) {
        if let Ok(f) = v.dyn_into::<js_sys::Function>() {
            let _ = f.call1(term, &JsValue::from_str(data));
        }
    }
}

fn keyboard_event_to_key_event(ev: &web_sys::KeyboardEvent) -> Option<KeyEvent> {
    let mods = KeyMods {
        ctrl: ev.ctrl_key(),
        alt: ev.alt_key(),
        shift: ev.shift_key(),
        super_key: ev.meta_key(),
        ..KeyMods::NONE
    };
    let key = ev.key();
    let code = match key.as_str() {
        "Enter" => KeyCode::Enter,
        "Escape" | "Esc" => KeyCode::Esc,
        "Tab" => KeyCode::Tab,
        "Backspace" => KeyCode::Backspace,
        "Delete" => KeyCode::Delete,
        "Insert" => KeyCode::Insert,
        "Home" => KeyCode::Home,
        "End" => KeyCode::End,
        "PageUp" => KeyCode::PageUp,
        "PageDown" => KeyCode::PageDown,
        "ArrowUp" => KeyCode::Up,
        "ArrowDown" => KeyCode::Down,
        "ArrowLeft" => KeyCode::Left,
        "ArrowRight" => KeyCode::Right,
        " " => KeyCode::Char(' '),
        k if k.chars().count() == 1 => {
            let mut ch = k.chars().next()?;
            if mods.ctrl && ch.is_ascii_alphabetic() {
                ch = ch.to_ascii_lowercase();
            }
            KeyCode::Char(ch)
        }
        k if k.starts_with('F') && k.len() > 1 => {
            let n: u8 = k[1..].parse().ok()?;
            if (1..=35).contains(&n) {
                KeyCode::F(n)
            } else {
                return None;
            }
        }
        _ => return None,
    };
    let text = match code {
        KeyCode::Char(ch) if !mods.ctrl && !mods.alt && !mods.super_key => KeyText::from_char(ch),
        _ => KeyText::EMPTY,
    };
    let kind = if ev.repeat() {
        KeyEventKind::Repeat
    } else {
        KeyEventKind::Press
    };
    Some(
        KeyEvent::new(code, mods)
            .with_kind(kind)
            .with_physical(PhysicalKey::from_code(&ev.code()))
            .with_text(text)
            .with_locks(KeyLocks {
                caps_lock: ev.get_modifier_state("CapsLock"),
                num_lock: ev.get_modifier_state("NumLock"),
            }),
    )
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::core::event::{MouseButton, MouseKind};
    use crate::prelude::{Button, Context, Element, IntoElement, KeyUpdate, Update};
    use std::cell::Cell;

    struct Counter(Cell<u32>);

    impl Component for Counter {
        type Properties = ();
        type State = u32;
        type Message = ();

        fn create_state(&self, _: &()) -> u32 {
            0
        }

        fn update(&mut self, _: (), ctx: &mut Context<Self>) -> Update {
            ctx.state += 1;
            Update::render()
        }

        fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
            if key.code == KeyCode::Char('x') {
                return KeyUpdate::handled(self.update((), ctx));
            }
            KeyUpdate::unhandled(Update::none())
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            self.0.set(self.0.get() + 1);
            Button::new(format!("count {}", ctx.state))
                .on_click(ctx.link().callback(|_| ()))
                .key("counter")
        }
    }

    #[test]
    fn motion_preference_controls_web_frames_and_effect_phase() {
        use crate::{App, Mockup, MotionPreference, Spinner};
        for motion in [
            MotionPreference::Full,
            MotionPreference::Reduced,
            MotionPreference::Off,
        ] {
            let view = Mockup::new(|| Spinner::new().frames(["a", "b"]).label("Sync").into());
            let backend = TestBackend::new_with_app(App::new().motion(motion), view, ());
            let mut web = WebTerminal {
                runtime: Rc::new(WebRuntime {
                    backend: RefCell::new(backend),
                    term: JsValue::NULL,
                    frames: RefCell::default(),
                }),
            };
            web.runtime.paint_now().unwrap();
            web.set_effect_phase(9);
            {
                let backend = web.runtime.backend.borrow();
                let env = backend.runner.core.ctx.env();
                assert_eq!(env.effect_phase.get(), if motion.full() { 9 } else { 0 });
                env.advance_clock(std::time::Duration::from_millis(100));
            }
            web.runtime.pump().unwrap();
            let frames = web.runtime.frames.borrow();
            let text = frames.prev_frame.as_ref().unwrap().plain_text();
            assert!(
                text.contains(if motion.full() { "b Sync" } else { "a Sync" }),
                "{text}"
            );
        }
    }

    #[test]
    fn input_presents_the_backend_update_without_a_second_layout() {
        let mut web = mount_web(Counter(Cell::new(0)), (), JsValue::NULL, 30, 5).unwrap();
        let views = |web: &WebTerminal<Counter>| web.runtime.backend.borrow().component().0.get();
        let text = |web: &WebTerminal<Counter>| {
            web.runtime
                .frames
                .borrow()
                .prev_frame
                .as_ref()
                .unwrap()
                .plain_text()
        };
        let start = views(&web);
        assert!(
            web.dispatch_key(KeyEvent::new(KeyCode::Char('x'), KeyMods::NONE))
                .unwrap()
        );
        assert!(text(&web).contains("count 1"));
        assert_eq!(views(&web), start + 1);

        let button = web
            .runtime
            .backend
            .borrow()
            .rect_of_key(&"counter".into())
            .unwrap();
        for kind in [
            MouseKind::Moved,
            MouseKind::Down(MouseButton::Left),
            MouseKind::Up(MouseButton::Left),
        ] {
            let start = views(&web);
            web.dispatch_mouse_event(MouseEvent {
                kind,
                x: button.x as u16 + button.w / 2,
                y: button.y as u16 + button.h / 2,
                mods: KeyMods::NONE,
            })
            .unwrap();
            assert!(views(&web) <= start + 1);
        }
        assert!(text(&web).contains("count 2"), "{button:?} {}", text(&web));
        {
            let backend = web.runtime.backend.borrow();
            assert!(backend.focused().is_some());
            assert_eq!(backend.hovered(), backend.focused());

            // A queued update can change the frame even when the page keeps the key.
            backend.enqueue(());
        }
        assert!(
            !web.dispatch_key(KeyEvent::new(KeyCode::Char('z'), KeyMods::NONE))
                .unwrap()
        );
        assert!(text(&web).contains("count 3"));
    }
}
