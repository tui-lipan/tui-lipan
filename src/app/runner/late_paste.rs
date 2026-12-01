//! Pasting what a host's clipboard has when the host says so.

use std::rc::Rc;
use std::time::Duration;

use web_time::Instant;

use super::{AppRunner, DirtyTracker, LastPaste};
use crate::app::input::handlers::KeyCtx;
use crate::app::input::keyboard;
use crate::app::input::text_area_vim::TextAreaVimState;
use crate::clipboard::asking::ClipboardReads;
use crate::core::component::Component;
use crate::core::node::NodeId;
use crate::host::{HostEvent, HostKey};

/// How long later keys wait for a paste before them. A host has its own limit, which is shorter.
const PATIENCE: Duration = Duration::from_secs(5);

/// Input that read the clipboard before it had been answered.
pub(super) struct LatePaste {
    input: Input,
    focused: Option<NodeId>,
    vim: Option<TextAreaVimState>,
    pub(super) given_up: Instant,
}

#[derive(Clone, Copy)]
enum Input {
    Key(HostKey),
    Chord(crate::app::input::keymap::Action),
    Source(crate::clipboard::PasteSource),
}

/// What has to be known of input before it is handled, to handle it again.
pub(super) struct Before {
    key: Option<HostKey>,
    focused: Option<NodeId>,
    vim: Option<TextAreaVimState>,
}

impl<C: Component> AppRunner<C> {
    /// Let the input about to be handled ask the clipboard.
    pub(super) fn before_late_paste(
        &mut self,
        event: &HostEvent,
        reads: &ClipboardReads,
    ) -> Before {
        self.last_paste = None;
        reads.set_open(true);
        let focused = self.focus.focused;
        Before {
            key: match event {
                HostEvent::Key(key) => Some(*key),
                _ => None,
            },
            focused,
            vim: focused.and_then(|id| self.widgets.text_area_vim_state.get(&id).cloned()),
        }
    }

    /// The paste the input just handled waits for, when it asked for one.
    pub(super) fn after_late_paste(
        &mut self,
        before: Before,
        reads: &ClipboardReads,
        now: Instant,
    ) -> Option<LatePaste> {
        reads.set_open(false);
        if !reads.is_waiting() {
            reads.finish();
            return None;
        }
        let input = match (self.last_paste.take(), before.key) {
            (Some(LastPaste::Source(source)), _) => Input::Source(source),
            (Some(LastPaste::Chord(action)), _) => Input::Chord(action),
            (None, Some(key)) => Input::Key(key),
            (None, None) => {
                reads.finish();
                return None;
            }
        };
        // A click pastes into what it focused, a key into what had the focus.
        let focused = match input {
            Input::Source(_) => self.focus.focused,
            Input::Key(_) | Input::Chord(_) => before.focused,
        };
        self.restore_vim(focused, before.vim.as_ref());
        Some(LatePaste {
            input,
            focused,
            vim: before.vim,
            given_up: now + PATIENCE,
        })
    }

    /// Handle the input again, now that the clipboard has answered. Returns it when it asked for
    /// more. Nothing is pasted into another widget than the one that asked.
    pub(super) fn finish_late_paste(
        &mut self,
        late: LatePaste,
        reads: &Rc<ClipboardReads>,
        dirty: &mut DirtyTracker,
    ) -> Option<LatePaste> {
        if self.focus.focused != late.focused {
            reads.finish();
            return None;
        }
        reads.set_open(true);
        match late.input {
            Input::Key(key) => self.handle_key(key, dirty),
            Input::Chord(action) => {
                self.dispatch_late_chord(action);
                dirty.mark_full();
            }
            Input::Source(source) => {
                if self.paste_from_source(source) {
                    dirty.mark_full();
                }
            }
        }
        reads.set_open(false);
        if reads.is_waiting() {
            self.restore_vim(late.focused, late.vim.as_ref());
            return Some(late);
        }
        reads.finish();
        None
    }

    fn restore_vim(&mut self, focused: Option<NodeId>, vim: Option<&TextAreaVimState>) {
        if let (Some(id), Some(vim)) = (focused, vim) {
            self.widgets.text_area_vim_state.insert(id, vim.clone());
        }
    }

    fn dispatch_late_chord(&mut self, action: crate::app::input::keymap::Action) {
        let focused = self.focus.focused;
        let mut key_ctx = KeyCtx {
            read_only_selection: Some(&self.widgets.read_only_selection),
            input_history: &mut self.widgets.input_history,
            textarea_history: &mut self.widgets.textarea_history,
            text_area_vim_state: &mut self.widgets.text_area_vim_state,
            hex_history: &mut self.widgets.hex_history,
            hex_pending_edit: &mut self.widgets.hex_pending_edit,
            keymap: &self.keymap,
            text_area_newline_binding: self.text_area_newline_binding,
            clipboard: &self.clipboard,
            clipboard_config: &self.clipboard_config,
            copy_feedback: &mut self.copy_feedback,
            dirty_override: None,
            chord_action: None,
        };
        keyboard::dispatch_chord_action(&mut self.core.tree, focused, action, &mut key_ctx);
    }
}
