use crate::callback::{Callback, KeyHandler};
use crate::core::event::KeyMods;
use crate::style::{
    BorderStyle, CaretShape, Color, Length, Padding, ScrollbarVariant, Span, Style, StyleSlot,
};
use crate::widgets::ScrollEvent;
use std::sync::Arc;

use super::events::{
    MouseModeState, TerminalInputEvent, TerminalLinkEvent, TerminalPasteShortcutBehavior,
};
#[cfg(feature = "terminal-images")]
use super::graphics::TerminalImagePlacement;
use super::keys::TerminalKeyModes;
use super::screen::{
    TerminalDecoration, TerminalHyperlink, TerminalScreenHandle, TerminalUnderline,
    TerminalViewport,
};
use super::selection::{TerminalSelection, TerminalSelectionEvent};

/// Terminal-like widget backed by a read-only `TextArea`.
#[derive(Clone)]
pub struct Terminal {
    #[cfg(feature = "native-pane")]
    pub(crate) pane_frame: Option<crate::host::PaneFrameHandle>,
    pub(crate) scale: f32,
    pub(crate) content: Arc<str>,
    pub(crate) cursor_row: u16,
    pub(crate) cursor_col: u16,
    pub(crate) show_cursor: bool,
    pub(crate) cursor_shape: CaretShape,
    pub(crate) pointer_shape: Option<crate::style::PointerShape>,
    pub(crate) cursor_blinking: bool,
    pub(crate) cursor_blinking_override: Option<bool>,
    pub(crate) cursor_position_override: Option<(u16, u16)>,
    pub(crate) caret_color: Option<Color>,
    pub(crate) color_lines: Option<Arc<[Vec<Span>]>>,
    pub(crate) color_cache_key: u64,
    pub(crate) wrapped_rows: Arc<[bool]>,
    pub(crate) hyperlinks: Arc<[TerminalHyperlink]>,
    pub(crate) underlines: Arc<[TerminalUnderline]>,
    /// Set by [`Terminal::screen`](super::Terminal::screen): the widget reads this screen itself
    /// instead of being handed a snapshot, so output can repaint without a rebuild.
    pub(crate) screen: Option<TerminalScreenHandle>,
    /// Overlays applied on top of whatever the live screen reports. Only meaningful with `screen`;
    /// a caller passing a snapshot decorates it themselves.
    pub(crate) decorations: Arc<[TerminalDecoration]>,
    pub(crate) scrollback_offset: usize,
    pub(crate) total_scrollback_rows: usize,
    pub(crate) mouse_mode: MouseModeState,
    pub(crate) key_modes: TerminalKeyModes,
    /// Images from a handed-in snapshot. The live-screen path refreshes these per draw
    /// instead, so this stays empty there.
    #[cfg(feature = "terminal-images")]
    pub(crate) images: Arc<[TerminalImagePlacement]>,
    pub(crate) paste_shortcut_behavior: TerminalPasteShortcutBehavior,
    pub(crate) selection: Option<TerminalSelection>,
    pub(crate) selection_controlled: bool,
    pub(crate) selection_style: StyleSlot,
    pub(crate) on_selection: Option<Callback<TerminalSelectionEvent>>,
    pub(crate) on_resize: Option<Callback<TerminalViewport>>,
    pub(crate) mouse_input_target: Option<crate::core::element::Key>,
    pub(crate) on_mouse_forward: Option<super::TerminalMouseCallback>,
    pub(crate) context_menu_policy: super::TerminalContextMenuPolicy,
    pub(crate) on_context_menu: Option<Callback<crate::core::event::MouseEvent>>,
    pub(crate) link_activation_mods: KeyMods,
    pub(crate) link_hover_style: StyleSlot,
    pub(crate) on_link_activate: Option<Callback<TerminalLinkEvent>>,
    pub(crate) on_link_hover: Option<Callback<Option<TerminalLinkEvent>>>,
    pub(crate) link_paths: Option<super::TerminalPathFilter>,
    pub(crate) link_patterns: Vec<super::TerminalLinkPattern>,
    pub(crate) scroll_wheel: bool,
    pub(crate) scroll_wheel_multiplier: Option<u16>,
    pub(crate) on_scroll: Option<Callback<ScrollEvent>>,
    pub(crate) on_scroll_to: Option<Callback<usize>>,
    pub(crate) style: Style,
    pub(crate) hover_style: StyleSlot,
    pub(crate) focus_style: StyleSlot,
    pub(crate) focus_content_style: Style,
    pub(crate) border: bool,
    pub(crate) border_style: BorderStyle,
    pub(crate) padding: Padding,
    pub(crate) scrollbar: bool,
    pub(crate) scrollbar_variant: ScrollbarVariant,
    pub(crate) scrollbar_gap: u16,
    pub(crate) scrollbar_thumb: Option<char>,
    pub(crate) scrollbar_thumb_style: Option<Style>,
    pub(crate) scrollbar_thumb_focus_style: Option<Style>,
    pub(crate) scrollbar_track_style: Option<Style>,
    pub(crate) h_scrollbar: bool,
    pub(crate) h_scrollbar_variant: ScrollbarVariant,
    pub(crate) width: Length,
    pub(crate) height: Length,
    pub(crate) focusable: bool,
    pub(crate) tab_stop: bool,
    pub(crate) on_focus: Option<Callback<()>>,
    pub(crate) on_blur: Option<Callback<()>>,
    pub(crate) on_key: Option<KeyHandler>,
    pub(crate) on_paste: Option<Callback<crate::widgets::TerminalPasteEvent>>,
    pub(crate) on_input: Option<Callback<TerminalInputEvent>>,
    pub(crate) encode_keys: bool,
}
