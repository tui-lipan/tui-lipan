//! Low-level host and engine contracts.
//!
//! Use [`crate::Terminal`] for a single headless emulator. For a host that
//! needs ordered notifications or supports several engines, create a
//! [`NativeEngine`] with [`TerminalEngine::new`]. Feed bytes in stream order
//! with [`TerminalEngine::feed`] and collect replies in [`EngineObserver`].
//! Row indices start at the oldest retained row. Keep the [`RowRead`]
//! value alive while using its cells. An engine can borrow dense cells
//! directly and decode compressed rows into temporary owned storage.

pub use crate::engine::{
    AnchorKind, Cell, CellAttrs, CellColor, CellRead, Charsets, CursorAnchor, CursorTemplate,
    DamageAccumulator, DecodedHistorySnapshot, EngineAnchor, EngineConfig, EngineCursorShape,
    EngineCursorStyle, EngineObserver, EngineStop, GridPoint, GridStep, LinkRead, LogicalTextCell,
    ModeFlags, NamedColor, NativeEngine, PRIMARY_DEVICE_ATTRIBUTES, Palette, PromptAnchor,
    ReplayPatch, ReplayPosition, ReplayState, ResizeOutcome, ResizeRequest, Row, RowRead,
    SGR_PIXELS_MOUSE, TerminalEngine, TextCache, TrackedPoint, URXVT_MOUSE, absolute_line,
    needs_scalar_layout, push_cell_text, push_cell_text_str, push_mapped_line_text,
    push_plain_line_text, query_color, semantic, viewport_line,
};

/// Write replay streams from an engine's grid, cursor and terminal modes.
pub mod replay {
    pub use crate::replay::{write_cursor, write_dec_mode, write_grid_repaint, write_protection};
}
