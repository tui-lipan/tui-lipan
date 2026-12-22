//! What the Inspect tab knows about the widget at one cell.

use crate::core::event::{KeyCode, KeyEvent};
use crate::style::Rect;

use super::trace::InputTrace;

/// The overlay a cell belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OverlayLayer {
    pub(crate) name: String,
    /// Pointer input at the cell stops here instead of reaching what is beneath.
    pub(crate) blocks_pointer: bool,
    /// What the cell would belong to without the overlay.
    pub(crate) beneath: Option<String>,
}

/// The widget that owns a cell, by the same hit test input goes through.
///
/// Names, keys and geometry only: a widget's value may be sensitive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Inspection {
    pub(crate) widget: String,
    /// The component whose view built it.
    pub(crate) component: String,
    pub(crate) automation_id: Option<String>,
    pub(crate) bounds: Rect,
    /// What is left of `bounds` once its ancestors and the screen clip it.
    pub(crate) visible: Rect,
    pub(crate) clipped_by: Option<String>,
    pub(crate) overlay: Option<OverlayLayer>,
    /// From the root to the widget.
    pub(crate) path: Vec<String>,
}

/// The Inspect tab's state.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Inspector {
    /// The next click or Enter chooses a cell. Nothing else reaches the app meanwhile.
    pub(crate) picking: bool,
    /// The cell looked at. It stays put, so what it shows follows scrolling, dismissals and resizes.
    pub(crate) cell: Option<(u16, u16)>,
    /// The widget there, or `None` when nothing is.
    pub(crate) found: Option<Inspection>,
    /// From the root to the focused widget.
    pub(crate) focus: Vec<String>,
    /// Outline the widget. Off while the app is being used, as an outline rules out the partial
    /// repaints whose cost the trace should show.
    pub(crate) outlined: bool,
    pub(crate) trace: Option<InputTrace>,
    /// The button press that chose the cell: its drag and release are not the app's either.
    pub(crate) holds_pointer: bool,
    /// The key press that ended picking, until it is released.
    pub(crate) held_key: Option<KeyCode>,
    /// The cell chosen before picking began, restored on cancel.
    previous: Option<(u16, u16)>,
}

impl Inspector {
    pub(crate) fn start_picking(&mut self, cell: Option<(u16, u16)>) {
        if !self.picking {
            self.previous = self.cell;
        }
        self.picking = true;
        self.outlined = true;
        self.cell = self.cell.or(cell);
    }

    pub(crate) fn cancel_picking(&mut self) {
        if std::mem::take(&mut self.picking) {
            self.cell = self.previous.take();
            self.outlined = false;
        }
    }

    pub(crate) fn pick(&mut self) {
        self.picking = false;
        self.previous = None;
        self.outlined = true;
    }

    /// The tab was left: follow nothing more. The cell is kept for coming back.
    pub(crate) fn stop(&mut self) {
        self.cancel_picking();
        self.outlined = false;
        self.trace = None;
    }

    /// Where to outline the widget looked at.
    pub(crate) fn outline(&self) -> Option<Rect> {
        self.found
            .as_ref()
            .filter(|_| self.outlined)
            .map(|found| found.visible)
            .filter(|rect| !rect.is_empty())
    }
}

/// Name a key without telling what is typed.
pub(crate) fn key_label(key: &KeyEvent) -> String {
    let typed = matches!(key.code, KeyCode::Char(_) | KeyCode::Unidentified)
        && !(key.mods.ctrl || key.mods.alt || key.mods.super_key);
    if typed {
        "Character key".to_string()
    } else {
        key.to_string()
    }
}
