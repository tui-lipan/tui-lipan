//! Pasting what a host's clipboard has when the host says so.

use std::time::Duration;

use web_time::Instant;

use super::AppRunner;
use crate::app::input::keyboard;
use crate::app::input::runtime_dispatch::make_key_ctx;
use crate::clipboard::asking::{ClipboardReads, Wanted};
use crate::core::component::Component;
use crate::core::node::NodeId;

/// How long later keys wait for a paste before them. A host has its own limit, which is shorter.
const PATIENCE: Duration = Duration::from_secs(5);

/// A paste that read the clipboard before it had been answered.
pub(super) struct LatePaste {
    wanted: Wanted,
    focused: Option<NodeId>,
    pub(super) given_up: Instant,
}

impl<C: Component> AppRunner<C> {
    /// The paste that waits since the input just handled.
    pub(super) fn begin_late_paste(&self, reads: &ClipboardReads) -> Option<LatePaste> {
        Some(LatePaste {
            wanted: reads.take_wanted()?,
            focused: self.focus.focused,
            given_up: self.clock_now() + PATIENCE,
        })
    }

    /// Do the paste, now that the clipboard has answered. Nothing is pasted into another widget than
    /// the one that asked. It may wait for more.
    pub(super) fn finish_late_paste(&mut self, late: &LatePaste) {
        if self.focus.focused != late.focused {
            return;
        }
        if let Wanted::Source(source) = late.wanted {
            self.paste_from_source(source);
            return;
        }
        let Some(id) = late.focused.filter(|id| self.core.tree.is_valid(*id)) else {
            return;
        };
        let mut key_ctx = make_key_ctx(
            Some(&self.widgets.read_only_selection),
            &mut self.widgets.input_history,
            &mut self.widgets.textarea_history,
            &mut self.widgets.text_area_vim_state,
            &mut self.widgets.hex_history,
            &mut self.widgets.hex_pending_edit,
            &self.keymap,
            self.text_area_newline_binding,
            &self.clipboard,
            &self.clipboard_config,
            &mut self.copy_feedback,
        );
        keyboard::dispatch_late_paste(&mut self.core.tree, id, late.wanted, &mut key_ctx);
    }
}
