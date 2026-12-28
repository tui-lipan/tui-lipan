use std::sync::Arc;

use crate::callback::{Callback, KeyHandler};
use crate::core::node::SecondaryPress;
use crate::core::node::{
    NodeId, ScrollbarZone, ScrollbarZonesParams, WidgetNode, compute_scrollbar_zones,
};
use crate::style::{
    BorderStyle, CaretShape, Color, Padding, Rect, ScrollbarVariant, Span, Style, StyleSlot, Theme,
    ThemeRole,
};
use crate::utils::hints::HintSpan;
use crate::widgets::ScrollEvent;

use super::damage::TerminalDamage;
use super::events::{
    MouseModeState, TerminalInputEvent, TerminalLinkEvent, TerminalPasteShortcutBehavior,
};
#[cfg(feature = "terminal-images")]
use super::graphics::TerminalImagePlacement;
use super::keys::TerminalKeyModes;
use super::layout::terminal_content_layout;
use super::screen::{
    TerminalDecoration, TerminalHyperlink, TerminalRenderSnapshot, TerminalScreenHandle,
    TerminalUnderline,
};
use super::selection::{
    ScrollbackLineage, TerminalSelection, TerminalSelectionEvent, rebase_selection,
};

/// Runtime node for terminal rendering.
#[derive(Clone)]
pub(crate) struct TerminalNode {
    #[cfg(feature = "native-pane")]
    pub pane_frame: Option<crate::host::PaneFrameHandle>,
    pub scale: f32,
    pub text: Arc<str>,
    pub lines: Arc<[Vec<Span>]>,
    pub wrapped_rows: Arc<[bool]>,
    pub hyperlinks: Arc<[TerminalHyperlink]>,
    pub underlines: Arc<[TerminalUnderline]>,
    pub link_hover: Option<TerminalLinkHover>,
    pub cursor_row: u16,
    pub cursor_col: u16,
    pub cursor_visible: bool,
    pub cursor_shape: CaretShape,
    pub pointer_shape: Option<crate::style::PointerShape>,
    pub cursor_blinking: bool,
    pub cursor_blinking_override: Option<bool>,
    /// Caret the app placed over the live screen's own, from [`crate::widgets::Terminal::cursor_override`].
    pub cursor_position_override: Option<(u16, u16)>,
    pub caret_color: Option<Color>,
    pub selection: Option<TerminalSelection>,
    pub selection_controlled: bool,
    pub lineage: ScrollbackLineage,
    pub selection_style: StyleSlot,
    pub mouse_mode: MouseModeState,
    pub key_modes: TerminalKeyModes,
    /// Images to paint over the content rect, back to front.
    #[cfg(feature = "terminal-images")]
    pub images: Arc<[TerminalImagePlacement]>,
    /// Present when the app handed over a live screen rather than a snapshot. The runtime refreshes
    /// the fields above from it before every draw, which is what lets terminal output be a repaint.
    pub screen: Option<TerminalScreenHandle>,
    /// Overlays re-applied on each refresh from `screen`.
    pub decorations: Arc<[TerminalDecoration]>,
    /// Sequence of the snapshot the fields above were last filled from, so a refresh that finds the
    /// screen unmoved does nothing.
    pub live_sequence: Option<u64>,
    pub has_cell_layout: bool,
    pub live_cell_generation: u64,
    pub live_graphics_generation: u64,
    pub presentation: Option<super::presentation::PresentedTerminal>,
    /// Cursor visibility the app asked for, ANDed with what the live screen reports. A pane that is
    /// exited or wearing hint labels hides its caret no matter what the child program wants.
    pub show_cursor_requested: bool,
    pub paste_shortcut_behavior: TerminalPasteShortcutBehavior,
    pub on_selection: Option<Callback<TerminalSelectionEvent>>,
    pub mouse_input_target: Option<crate::core::element::Key>,
    pub on_mouse_forward: Option<super::TerminalMouseCallback>,
    pub context_menu_policy: super::TerminalContextMenuPolicy,
    pub on_context_menu: Option<Callback<crate::core::event::MouseEvent>>,
    pub link_activation_mods: crate::core::event::KeyMods,
    pub link_hover_style: StyleSlot,
    pub on_link_activate: Option<Callback<TerminalLinkEvent>>,
    pub on_link_hover: Option<Callback<Option<TerminalLinkEvent>>>,
    pub link_paths: Option<crate::widgets::TerminalPathFilter>,
    pub link_patterns: Vec<crate::widgets::TerminalLinkPattern>,
    pub style: Style,
    pub hover_style: StyleSlot,
    pub focus_style: StyleSlot,
    pub focus_content_style: Style,
    pub border: bool,
    pub border_style: BorderStyle,
    pub padding: Padding,
    pub scrollback_offset: usize,
    pub snapshot_scrollback_offset: usize,
    pub total_scrollback_rows: usize,
    pub viewport_rows: usize,
    pub viewport_cols: usize,
    /// Last viewport size emitted via `Terminal::on_resize` (kept at pre-motion size while an
    /// ancestor `Animated` motion transition is active).
    pub reported_viewport: Option<super::screen::TerminalViewport>,
    /// Set while a resize was held back during an ancestor `Animated` motion transition.
    pub deferred_resize: bool,
    pub scroll_wheel: bool,
    pub scroll_wheel_multiplier: Option<u16>,
    pub scroll_override: Option<usize>,
    pub scrollbar: bool,
    pub scrollbar_variant: ScrollbarVariant,
    pub scrollbar_gap: u16,
    pub scrollbar_thumb: Option<char>,
    pub scrollbar_thumb_style: Option<Style>,
    pub scrollbar_thumb_focus_style: Option<Style>,
    pub scrollbar_track_style: Option<Style>,
    pub on_scroll: Option<Callback<ScrollEvent>>,
    pub on_scroll_to: Option<Callback<usize>>,
    pub focusable: bool,
    pub tab_stop: bool,
    pub on_focus: Option<Callback<()>>,
    pub on_blur: Option<Callback<()>>,
    pub on_key: Option<KeyHandler>,
    pub on_paste: Option<Callback<crate::widgets::TerminalPasteEvent>>,
    pub on_input: Option<Callback<TerminalInputEvent>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TerminalLinkHover {
    pub uri: Arc<str>,
    pub kind: crate::widgets::TerminalLinkKind,
    pub spans: Arc<[HintSpan]>,
}

impl TerminalNode {
    /// Whether this terminal shows a caret at all, before focus and blink. A selection hides the
    /// child's caret; one the app placed (`cursor_override`) stays through it. Scrolled back, the
    /// snapshot places the child's caret, so it hides while a pending scroll shows another offset.
    pub(crate) fn shows_caret(&self) -> bool {
        self.cursor_visible
            && (self.cursor_position_override.is_some()
                || (self.scrollback_offset == self.snapshot_scrollback_offset
                    && self
                        .selection
                        .as_ref()
                        .is_none_or(|selection| selection.is_empty())))
    }

    fn context_menu_content_rect(&self, press: SecondaryPress) -> Rect {
        terminal_content_layout(
            press.rect.inner(self.border, self.padding),
            self.border,
            self.scrollbar,
            self.scrollbar_variant,
            self.scrollbar_gap,
            self.total_scrollback_rows,
            press.parent_border_x.is_some(),
        )
        .content_rect
    }

    pub(crate) fn input_key_modes(&self) -> TerminalKeyModes {
        self.screen
            .as_ref()
            .map_or(self.key_modes, TerminalScreenHandle::key_modes)
    }

    pub(crate) fn input_mouse_mode(&self) -> MouseModeState {
        self.screen
            .as_ref()
            .map_or(self.mouse_mode, TerminalScreenHandle::mouse_mode)
    }

    /// Pull the live screen's current snapshot into this node, if it has moved since the last pull.
    ///
    /// Returns whether anything changed, so a caller can tell a repaint is warranted. Terminal
    /// output is node-local state in exactly the way a scroll offset is: the element that produced
    /// this node says nothing about it, so refreshing here — rather than by re-running `view()` —
    /// is what keeps a streaming pane from rebuilding the whole window on every chunk.
    /// Pull this node up to date with its live screen, reporting which viewport rows moved.
    ///
    /// `None` means the screen has taken no output since the last refresh. Damage is consumed
    /// here and only here, so a later consumer - the snapshot rebuild, an incremental repaint -
    /// takes it from the returned value rather than asking the screen again and starving whoever
    /// asks second.
    pub(crate) fn refresh_from_live_screen(
        &mut self,
        host_cursor_style: Option<crate::style::TerminalCursorStyle>,
    ) -> Option<(TerminalDamage, bool, bool)> {
        let screen = self.screen.clone()?;
        if let Some(style) = host_cursor_style {
            screen.set_host_cursor_style(style);
        }
        let snapshot = screen.snapshot();
        let snapshot = if self.decorations.is_empty() {
            snapshot
        } else {
            snapshot.decorated(&self.decorations)
        };
        self.presentation = snapshot.presentation;
        if self.live_sequence == Some(snapshot.sequence) {
            return None;
        }
        let cells_changed = self.live_cell_generation != snapshot.cell_generation;
        let graphics_changed = self.live_graphics_generation != snapshot.graphics_generation;
        let visual_changed = cells_changed || graphics_changed;
        let graphics_only = !cells_changed && graphics_changed && self.decorations.is_empty();
        self.live_graphics_generation = snapshot.graphics_generation;
        self.live_cell_generation = snapshot.cell_generation;
        self.live_sequence = Some(snapshot.sequence);
        // Decorations are painted over the snapshot after the fact, so the rows they touch are not
        // in the emulator's damage. Rather than reconcile the two, a decorated terminal reports
        // full damage and takes the ordinary path.
        let damage = if self.decorations.is_empty() {
            screen.take_damage()
        } else {
            let _ = screen.take_damage();
            TerminalDamage::Full
        };
        self.has_cell_layout = screen.has_cell_layout();
        self.apply_snapshot(&snapshot);
        // Preview rows have no one-to-one mapping to the screen. A cursor move alone
        // can shift the entire fallback view, and the pixel host needs a new image.
        if self.scale < 1.0 {
            return Some((TerminalDamage::Full, false, true));
        }
        Some((damage, graphics_only, visual_changed))
    }

    /// One-column glyphs can be clipped to the paint area directly. Wide
    /// clusters need both clips to keep a later span from moving left.
    pub(crate) fn narrow_line_width(line: &[Span]) -> Option<usize> {
        use unicode_width::UnicodeWidthChar;
        let mut width = 0;
        for span in line {
            let text = &span.content;
            if crate::utils::spans::is_printable_ascii(text) {
                width += text.len();
            } else {
                let ch = text.chars().next()?;
                if text.len() != ch.len_utf8() || ch.width() != Some(1) {
                    return None;
                }
                width += 1;
            }
        }
        Some(width)
    }

    /// Are the styled lines the sole source of this pane's painted cells?
    pub(crate) fn comparable_lines(&self) -> bool {
        self.scale == 1.0
            && !self.has_cell_layout
            && !self.border
            && !self.scrollbar
            && self.padding == Padding::default()
            && self.selection.is_none()
            && self.link_hover.is_none()
            && self.decorations.is_empty()
            && self.hyperlinks.is_empty()
            && self.underlines.is_empty()
            && self.scrollback_offset == 0
    }

    /// Even a full scroll often leaves the right side of the pane untouched. Use
    /// only suffixes that paint in the same columns with exactly the same style.
    pub(crate) fn damage_width(
        &self,
        previous: &[Vec<Span>],
        damage: &TerminalDamage,
        budget: u16,
    ) -> Option<u16> {
        if previous.len() != self.lines.len() || !self.comparable_lines() {
            return None;
        }
        let mut width = self.cursor_col.saturating_add(1);
        let mut include = |i: usize| {
            let old: &[Span] = previous.get(i)?;
            let new: &[Span] = self.lines.get(i)?;
            let a = old.last()?;
            let b = new.last()?;
            if a.style != b.style
                || Self::narrow_line_width(old)? != self.viewport_cols
                || Self::narrow_line_width(new)? != self.viewport_cols
            {
                return None;
            }
            let left = a.content.as_bytes();
            let right = b.content.as_bytes();
            let mut same = 0;
            for (x, y) in left.rchunks_exact(16).zip(right.rchunks_exact(16)) {
                if x != y {
                    break;
                }
                same += 16;
            }
            for (x, y) in left[..left.len() - same]
                .iter()
                .rev()
                .zip(right[..right.len() - same].iter().rev())
            {
                if x != y {
                    break;
                }
                same += 1;
            }
            if same == 0 || !left[left.len() - same..].is_ascii() {
                return None;
            }
            width = width.max(u16::try_from(self.viewport_cols.checked_sub(same)?).ok()?);
            (width <= budget).then_some(())
        };
        match damage {
            TerminalDamage::None => return None,
            TerminalDamage::Rows(rows) => {
                for row in rows {
                    include(usize::from(row.row))?;
                }
            }
            TerminalDamage::Full => {
                for row in 0..self.lines.len() {
                    include(row)?;
                }
            }
        }
        Some(width)
    }

    /// Fill the snapshot-derived fields, keeping the scroll rules `reconcile_terminal` establishes:
    /// a moved snapshot offset is authoritative and retires an input-driven override.
    fn apply_snapshot(&mut self, snapshot: &TerminalRenderSnapshot) {
        let to = ScrollbackLineage {
            evicted_lines: snapshot.evicted_lines,
            history_epoch: snapshot.history_epoch,
        };
        self.selection = rebase_selection(self.selection, self.lineage, to);
        self.lineage = to;
        self.presentation = snapshot.presentation;
        self.text = snapshot.text.clone();
        self.lines = snapshot.color_lines.clone();
        self.wrapped_rows = snapshot.wrapped_rows.clone();
        self.hyperlinks = snapshot.hyperlinks.clone();
        self.underlines = snapshot.underlines.clone();
        (self.cursor_row, self.cursor_col) = self
            .cursor_position_override
            .unwrap_or((snapshot.cursor_row, snapshot.cursor_col));
        self.cursor_visible = (snapshot.cursor_visible || self.cursor_position_override.is_some())
            && self.show_cursor_requested;
        self.cursor_shape = snapshot.cursor_shape;
        self.pointer_shape = snapshot.pointer_shape;
        self.cursor_blinking = self
            .cursor_blinking_override
            .unwrap_or(snapshot.cursor_blinking);
        self.mouse_mode = snapshot.mouse_mode;
        self.key_modes = snapshot.key_modes;
        #[cfg(feature = "terminal-images")]
        {
            self.images = snapshot.images.clone();
        }
        self.total_scrollback_rows = snapshot.total_scrollback_rows;
        if snapshot.scrollback_offset != self.snapshot_scrollback_offset {
            self.snapshot_scrollback_offset = snapshot.scrollback_offset;
            self.scroll_override = None;
        }
        self.scrollback_offset = self.scroll_override.unwrap_or(snapshot.scrollback_offset);
    }
}

pub(crate) fn apply_terminal_selection_input(
    selection: &mut Option<TerminalSelection>,
    controlled: bool,
    proposed: Option<TerminalSelection>,
) {
    if !controlled {
        *selection = proposed;
    }
}

impl WidgetNode for TerminalNode {
    fn secondary_hit_test_refinement(&self, press: SecondaryPress) -> Option<bool> {
        Some(
            self.context_menu_content_rect(press)
                .contains(press.mouse.x as i16, press.mouse.y as i16),
        )
    }

    fn has_secondary_click(
        &self,
        button: crate::core::event::MouseButton,
        _mods: crate::core::event::KeyMods,
    ) -> bool {
        button == crate::core::event::MouseButton::Right && self.on_context_menu.is_some()
    }

    fn dispatch_context_menu(&self, press: SecondaryPress) -> bool {
        crate::widgets::context_menu::emit_mouse_context_menu(
            self.on_context_menu.as_ref(),
            press.mouse,
            self.context_menu_content_rect(press),
        )
    }

    fn is_focusable(&self) -> bool {
        self.focusable
    }

    fn is_tab_stop(&self) -> bool {
        self.focusable && self.tab_stop
    }

    fn on_focus_callback(&self) -> Option<&Callback<()>> {
        self.on_focus.as_ref()
    }

    fn on_blur_callback(&self) -> Option<&Callback<()>> {
        self.on_blur.as_ref()
    }

    fn has_on_click(&self) -> bool {
        self.on_scroll.is_some()
            || self.on_scroll_to.is_some()
            || self.scrollbar
            || self.scroll_wheel
    }

    fn is_hoverable(&self) -> bool {
        self.hover_style.has_explicit_style()
    }

    fn is_hoverable_for_theme(&self, theme: &Theme) -> bool {
        self.hover_style.resolves_non_empty(theme, ThemeRole::Hover)
    }

    fn scrollbar_zones(
        &self,
        id: NodeId,
        rect: Rect,
        parent_border_x: Option<i16>,
        _parent_border_y: Option<i16>,
    ) -> Vec<ScrollbarZone> {
        if !self.scrollbar {
            return Vec::new();
        }

        let inner = rect.inner(self.border, self.padding);
        if inner.w == 0 || inner.h == 0 {
            return Vec::new();
        }

        let layout = terminal_content_layout(
            inner,
            self.border,
            self.scrollbar,
            self.scrollbar_variant,
            self.scrollbar_gap,
            self.total_scrollback_rows,
            parent_border_x.is_some(),
        );
        if !layout.scrollbar_visible {
            return Vec::new();
        }

        compute_scrollbar_zones(ScrollbarZonesParams {
            id,
            rect,
            inner,
            border: self.border,
            scrollbar: self.scrollbar,
            scrollbar_variant: self.scrollbar_variant,
            scrollbar_gap: self.scrollbar_gap,
            h_scrollbar: false,
            h_scrollbar_variant: ScrollbarVariant::default(),
            content_x: inner.x,
            content_width: inner.w,
            max_content_width: 0,
            wrap: false,
            parent_border_x,
            parent_border_y: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widgets::terminal::selection::TerminalPos;

    fn selection(col: usize) -> TerminalSelection {
        TerminalSelection {
            anchor: TerminalPos { line: 1, col },
            cursor: TerminalPos { line: 1, col },
        }
    }

    #[test]
    fn controlled_selection_ignores_mouse_selection_input() {
        let original = selection(4);
        let mut current = Some(original);

        apply_terminal_selection_input(&mut current, true, None);
        assert_eq!(current, Some(original));

        apply_terminal_selection_input(&mut current, true, Some(selection(8)));
        assert_eq!(current, Some(original));
    }

    #[test]
    fn uncontrolled_selection_accepts_mouse_selection_input() {
        let mut current = Some(selection(4));
        apply_terminal_selection_input(&mut current, false, None);
        assert_eq!(current, None);
    }
}
