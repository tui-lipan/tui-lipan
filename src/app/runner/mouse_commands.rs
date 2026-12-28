//! App commands run by the wheel and by mouse buttons.
//!
//! A bound input runs its command before any widget or terminal program sees it: nearly everything
//! under the pointer scrolls, so a binding offered the wheel last would never run. Input no binding
//! takes goes on as if there were no bindings.

use super::inspector::AppInput;
use super::key_dispatch::KeyHandler;
use super::pointer_burst::CoalescedPointer;
use super::{AppRunner, DirtyTracker};
use crate::app::focus_service;
use crate::app::input::command_registry::CommandShortcutResult;
use crate::app::input::handlers::key_capture;
use crate::app::input::runtime_dispatch::focus_allows_commands;
use crate::core::component::Component;
use crate::core::event::{KeyMods, MouseEvent, MouseKind};
use crate::host::{HostPointer, HostPointerKind, HostScroll, PixelSize, ScrollDelta};
use crate::input::{KeyBinding, KeyStep, MouseTrigger};

/// How many lines of smooth scrolling run a wheel command once. A trackpad reports pixels rather
/// than notches, and a notch usually scrolls three lines.
const LINES_PER_NOTCH: f64 = 3.0;

/// Smooth scrolling over a bound wheel that has yet to come to a notch.
#[derive(Debug, Default)]
pub(super) struct BoundWheel {
    mods: KeyMods,
    x: f64,
    y: f64,
}

impl BoundWheel {
    fn forget(&mut self, horizontal: bool) {
        if horizontal {
            self.x = 0.0;
        } else {
            self.y = 0.0;
        }
    }

    /// Add part of a notch and take the whole ones. Turning back starts over.
    fn add(&mut self, mods: KeyMods, horizontal: bool, notches: f64) -> u16 {
        if self.mods != mods {
            *self = Self {
                mods,
                ..Self::default()
            };
        }
        let left = if horizontal { &mut self.x } else { &mut self.y };
        if *left * notches < 0.0 {
            *left = 0.0;
        }
        let sum = *left + notches;
        *left = sum.fract();
        sum.abs() as u16
    }
}

/// What a shortcut took of a mouse event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MouseCommand {
    /// Nothing: the event goes on to widgets.
    None,
    /// All of it. `repaint` says a pending chord's chrome changed.
    Taken { repaint: bool },
}

impl<C: Component> AppRunner<C> {
    /// Whether app commands run where the focus is.
    pub(super) fn commands_allowed(&self, is_esc: bool) -> bool {
        let focused_terminal = self
            .focus
            .focused
            .is_some_and(|id| self.core.tree.is_valid(id) && self.focused_is_terminal(id));
        focus_allows_commands(
            focused_terminal,
            self.key_dispatch_config.terminal_key_policy,
        ) && !focus_service::overlay_blocks_commands(&self.core.tree, self.focus.focused, is_esc)
    }

    /// Whether `step`, made at `mouse`, is recorded, runs a command or goes on with a chord.
    fn takes_mouse_step(&mut self, step: KeyStep, mouse: MouseEvent) -> bool {
        if self.picking() || self.devtools_has_pointer(mouse) {
            return false;
        }
        if key_capture::mouse_recorder(&self.core.tree, self.focus.focused).is_some() {
            return true;
        }
        let registry = self.core.ctx.command_registry();
        let runtime = &mut self.key_dispatch_state.command_runtime;
        runtime.sync_registry(&registry);
        runtime.accepts(step) && self.commands_allowed(false)
    }

    fn run_mouse_step(&mut self, step: KeyStep, mouse: MouseEvent) -> MouseCommand {
        if !self.takes_mouse_step(step, mouse) {
            return MouseCommand::None;
        }
        let trace = self.trace_input(AppInput::Mouse(mouse));
        if let Some(recorder) = key_capture::mouse_recorder(&self.core.tree, self.focus.focused) {
            recorder.emit(KeyBinding::from_step(step));
            let repaint = self.reset_command_chord();
            self.finish_key_trace(trace, KeyHandler::KeyCapture, repaint);
            return MouseCommand::Taken { repaint };
        }
        let registry = self.core.ctx.command_registry();
        let state = &mut self.key_dispatch_state;
        let result = state.command_runtime.feed_step(step, &registry);
        // Only keys are replayed when a chord is abandoned.
        state.pending_command_prefix = None;
        let started = state.command_runtime.take_started();
        let prefix = state.command_runtime.pending_prefix();
        let handler = match result {
            CommandShortcutResult::Matched(id) => {
                let handler = KeyHandler::Command(Some(id.as_str().into()));
                registry.execute(id);
                handler
            }
            _ => KeyHandler::Chord,
        };
        let repaint = self.core.ctx.env().set_command_chord(prefix, started);
        self.finish_key_trace(trace, handler, repaint);
        MouseCommand::Taken { repaint }
    }

    /// Offer a press or one notch of the wheel to app shortcuts. A press that ran one keeps its
    /// drag and release from widgets too.
    pub(super) fn dispatch_mouse_command(&mut self, mouse: MouseEvent) -> MouseCommand {
        let bound = &mut self.mouse.bound_presses;
        let command = match mouse.kind {
            MouseKind::Drag(button) if bound.contains(&button) => {
                MouseCommand::Taken { repaint: false }
            }
            MouseKind::Up(button) if bound.contains(&button) => {
                bound.retain(|held| *held != button);
                MouseCommand::Taken { repaint: false }
            }
            MouseKind::Down(button) => {
                // Still held only if its release was lost.
                bound.retain(|held| *held != button);
                let Some(step) = KeyStep::from_mouse_event(&mouse) else {
                    return MouseCommand::None;
                };
                let command = self.run_mouse_step(step, mouse);
                if command != MouseCommand::None {
                    self.mouse.bound_presses.push(button);
                }
                command
            }
            MouseKind::ScrollUp | MouseKind::ScrollDown => KeyStep::from_mouse_event(&mouse)
                .map_or(MouseCommand::None, |step| self.run_mouse_step(step, mouse)),
            _ => MouseCommand::None,
        };
        if command != MouseCommand::None {
            self.note_pointer(mouse);
        }
        command
    }

    /// Offer `notches` of the wheel to app shortcuts, one at a time. Returns how many are left for
    /// widgets.
    pub(super) fn run_wheel_commands(
        &mut self,
        mouse: MouseEvent,
        notches: u16,
        dirty: &mut DirtyTracker,
    ) -> u16 {
        for left in (1..=notches).rev() {
            match self.dispatch_mouse_command(mouse) {
                MouseCommand::None => return left,
                MouseCommand::Taken { repaint: true } => dirty.mark_full(),
                MouseCommand::Taken { repaint: false } => {}
            }
        }
        0
    }

    /// Whether a horizontal wheel may be recorded or run a command. Within a burst the notches
    /// before it have yet to run, and they may start the chord it goes on with.
    fn may_take_wheel(&mut self, step: KeyStep) -> bool {
        if key_capture::mouse_recorder(&self.core.tree, self.focus.focused).is_some() {
            return true;
        }
        let registry = self.core.ctx.command_registry();
        let runtime = &mut self.key_dispatch_state.command_runtime;
        runtime.sync_registry(&registry);
        runtime.mentions(step)
    }

    /// A pointer report in app coordinates, with its modifiers noted, or the shortcut a horizontal
    /// wheel may run. Widgets are not told of a horizontal wheel.
    pub(super) fn receive_pointer(&mut self, pointer: HostPointer) -> CoalescedPointer {
        let trigger = match pointer.kind {
            HostPointerKind::ScrollLeft => MouseTrigger::WheelLeft,
            HostPointerKind::ScrollRight => MouseTrigger::WheelRight,
            _ => return self.convert_pointer(pointer),
        };
        let vertical = HostPointer {
            kind: HostPointerKind::ScrollDown,
            ..pointer
        };
        match self.convert_pointer(vertical) {
            CoalescedPointer::Inside(mouse)
                if self.may_take_wheel(KeyStep::mouse(trigger, mouse.mods)) =>
            {
                CoalescedPointer::BoundWheel(trigger, mouse)
            }
            _ => CoalescedPointer::Ignored,
        }
    }

    pub(super) fn run_wheel_step(
        &mut self,
        trigger: MouseTrigger,
        mouse: MouseEvent,
        dirty: &mut DirtyTracker,
    ) -> bool {
        match self.run_mouse_step(KeyStep::mouse(trigger, mouse.mods), mouse) {
            MouseCommand::None => false,
            MouseCommand::Taken { repaint } => {
                if repaint {
                    dirty.mark_full();
                }
                self.note_pointer(mouse);
                true
            }
        }
    }

    /// Take from `scroll` what is bound, running the commands of the notches it comes to. Returns
    /// whether anything is left to scroll.
    pub(super) fn take_bound_scroll(
        &mut self,
        scroll: &mut HostScroll,
        mouse: MouseEvent,
        dirty: &mut DirtyTracker,
    ) -> bool {
        let mouse = MouseEvent {
            mods: scroll.modifiers,
            ..mouse
        };
        let (x, y, line) = match scroll.delta {
            ScrollDelta::Notches { x, y } => (x, y, None),
            ScrollDelta::Pixels { x, y } => {
                let cell = self.core.ctx.env().host_cell.get().unwrap_or(PixelSize {
                    width: 8,
                    height: 16,
                });
                (x, y, Some(f64::from(cell.height.max(1))))
            }
        };
        let mut left = (x, y);
        // A finger never moves quite straight, so of smooth scrolling only the main direction counts.
        let main_is_horizontal = x.abs() > y.abs();
        for (horizontal, delta) in [(false, y), (true, x)] {
            if delta == 0.0 || !delta.is_finite() {
                continue;
            }
            let trigger = match (horizontal, delta > 0.0) {
                (false, true) => MouseTrigger::WheelUp,
                (false, false) => MouseTrigger::WheelDown,
                (true, true) => MouseTrigger::WheelLeft,
                (true, false) => MouseTrigger::WheelRight,
            };
            if !self.takes_mouse_step(KeyStep::mouse(trigger, scroll.modifiers), mouse) {
                self.bound_wheel.forget(horizontal);
                continue;
            }
            if horizontal {
                left.0 = 0.0;
            } else {
                left.1 = 0.0;
            }
            let notches = match line {
                None => delta,
                Some(_) if horizontal != main_is_horizontal => continue,
                Some(line) => {
                    left = (0.0, 0.0);
                    delta / (line * LINES_PER_NOTCH)
                }
            };
            let whole = self.bound_wheel.add(scroll.modifiers, horizontal, notches);
            for rest in (1..=whole).rev() {
                if self.run_wheel_step(trigger, mouse, dirty) {
                    continue;
                }
                // The chord is over, so the other notches scroll.
                if line.is_none() {
                    let rest = f64::from(rest).copysign(delta);
                    if horizontal {
                        left.0 = rest;
                    } else {
                        left.1 = rest;
                    }
                }
                break;
            }
        }
        let (x, y) = left;
        scroll.delta = match scroll.delta {
            ScrollDelta::Notches { .. } => ScrollDelta::Notches { x, y },
            ScrollDelta::Pixels { .. } => ScrollDelta::Pixels { x, y },
        };
        x != 0.0 || y != 0.0
    }

    /// Remember where the pointer is when no widget is told of an event.
    fn note_pointer(&mut self, mouse: MouseEvent) {
        let at = self.to_content_coords(mouse.x, mouse.y);
        self.mouse.last_mouse.set(Some(at));
        #[cfg(feature = "terminal")]
        {
            self.mouse.last_pointer_mods = mouse.mods;
        }
    }
}
