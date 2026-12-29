//! What the Inspect tab knows about the widget at one cell.

use std::cell::Cell;

use crate::core::event::{KeyCode, KeyEvent, MouseButton};
use crate::style::Rect;

use super::source::Source;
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

/// Geometry known at reconciliation. No second measurement or access to content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LayoutSample {
    pub slot: Rect,
    pub requested: (crate::Length, crate::Length),
    pub min: (u16, u16),
    pub max: (Option<u16>, Option<u16>),
}

impl LayoutSample {
    pub(crate) fn describe(&self) -> String {
        let (w, h) = self.requested;
        let mut line = format!("{w:?} × {h:?} · slot {}x{}", self.slot.w, self.slot.h);
        if self.min != (0, 0) {
            line.push_str(&format!(" · min {}x{}", self.min.0, self.min.1));
        }
        if self.max != (None, None) {
            let cap = |n: Option<u16>| n.map_or_else(|| "∞".into(), |n| n.to_string());
            line.push_str(&format!(" · max {}x{}", cap(self.max.0), cap(self.max.1)));
        }
        line
    }
}

/// The widget that owns a cell, by the same hit test input goes through, or a parent of it.
///
/// Names, keys and geometry only: a widget's value may be sensitive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Inspection {
    /// From the root component to the widget that owns the cell.
    pub(crate) path: Vec<String>,
    /// Which of `path` this describes. Never the root component, which is not a widget.
    pub(crate) depth: usize,
    pub(crate) automation_id: Option<String>,
    /// Where the app assigned `automation_id`.
    pub(crate) source: Option<Source>,
    pub(crate) owner: crate::callback::ScopeId,
    pub(crate) owner_name: String,
    pub(crate) layout: Option<LayoutSample>,
    pub(crate) bounds: Rect,
    /// What is left of `bounds` once its ancestors and the screen clip it.
    pub(crate) visible: Rect,
    pub(crate) clipped_by: Option<String>,
    pub(crate) overlay: Option<OverlayLayer>,
}

impl Inspection {
    pub(crate) fn widget(&self) -> &str {
        &self.path[self.depth]
    }
}

/// The Inspect tab's state.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Inspector {
    /// The next click or Enter chooses a cell. Nothing else reaches the app meanwhile.
    pub(crate) picking: bool,
    /// The cell looked at. It stays put, so what it shows follows scrolling, dismissals and resizes.
    pub(crate) cell: Option<(u16, u16)>,
    /// The parent looked at instead of the widget that owns the cell, by its path. It lasts for as
    /// long as the cell stays inside it.
    pub(crate) parent: Option<Vec<String>>,
    /// The widget there, or `None` when nothing is.
    pub(crate) found: Option<Inspection>,
    /// From the root component to the focused widget.
    pub(crate) focus: Vec<String>,
    pub(crate) trace: Option<InputTrace>,
    /// A control client follows input with the tab closed.
    pub(crate) followed_by_client: bool,
    /// The button press that chose the cell: its drag and release are not the app's either.
    pub(crate) holds_pointer: Option<MouseButton>,
    /// The keys pressed while picking, until they are released: the app never saw the press.
    pub(crate) held_keys: Vec<KeyCode>,
    /// Rows the trace has been given. A longer trace takes more, but a shorter one gives none back:
    /// the panel would jump with every input.
    trace_rows: Cell<u16>,
    /// The cell and parent chosen before picking began, restored on cancel.
    previous: (Option<(u16, u16)>, Option<Vec<String>>),
}

impl Inspector {
    pub(crate) fn start_picking(&mut self, cell: Option<(u16, u16)>) {
        if !self.picking {
            self.previous = (self.cell, self.parent.clone());
        }
        self.picking = true;
        self.cell = self.cell.or(cell);
    }

    pub(crate) fn cancel_picking(&mut self) {
        if std::mem::take(&mut self.picking) {
            (self.cell, self.parent) = std::mem::take(&mut self.previous);
        }
    }

    pub(crate) fn pick(&mut self) {
        self.picking = false;
        self.fit();
        self.previous = Default::default();
    }

    /// Look at another cell, at the widget that owns it.
    pub(crate) fn look_at(&mut self, cell: (u16, u16)) {
        self.cell = Some(cell);
        self.parent = None;
    }

    /// Look at the widget `depth` steps down the path to the cell.
    pub(crate) fn choose_depth(&mut self, depth: usize) {
        if let Some(found) = &self.found
            && (1..found.path.len()).contains(&depth)
        {
            self.parent = (depth + 1 < found.path.len()).then(|| found.path[..=depth].to_vec());
        }
    }

    pub(crate) fn clear(&mut self) {
        self.cell = None;
        self.parent = None;
        self.fit();
    }

    /// Give back the rows an earlier trace took.
    pub(crate) fn fit(&mut self) {
        self.trace_rows.take();
    }

    /// The rows the tab's body needs. It gets no taller while the app `holds_pointer`, as the
    /// release could then land on the panel instead of on what was pressed.
    pub(crate) fn rows(&self, app_holds_pointer: bool) -> u16 {
        if self.picking {
            // The hint and the widget under the pointer.
            return 2;
        }
        if !app_holds_pointer {
            let trace = self
                .trace
                .as_ref()
                .map_or(0, |trace| trace.steps.len() + usize::from(trace.truncated));
            let trace = u16::try_from(trace).unwrap_or(u16::MAX);
            self.trace_rows.set(self.trace_rows.get().max(trace));
        }
        // Actions, widget path, size, layout, owning view, focus and input.
        let head = 4
            + u16::from(self.cell.is_some())
            + u16::from(self.found.is_some())
            + u16::from(self.found.as_ref().is_some_and(|f| f.layout.is_some()));
        head.saturating_add(self.trace_rows.get())
    }

    /// The tab was left: follow nothing more. The cell is kept for coming back.
    pub(crate) fn stop(&mut self) {
        self.cancel_picking();
        self.trace = None;
        self.fit();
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
