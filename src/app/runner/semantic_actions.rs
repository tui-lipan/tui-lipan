//! Routes host accessibility / semantic actions back into the app as real input.

use std::sync::Arc;

use super::input_queue::{EventSource, InputQueue};
use super::pointer_burst::CoalescedPointer;
use super::{AppRunner, DirtyTracker};
use crate::Result;
use crate::app::input::mouse::Wheel;
use crate::automation::{SemanticAction, SemanticNode, SemanticRole, SemanticTree, click_point};
use crate::core::component::Component;
use crate::core::event::{KeyCode, KeyEvent, KeyMods, MouseButton};
use crate::core::node::{NodeId, NodeKind, OverlayClick, PointerUse};
use crate::host::{
    HostPointer, HostPointerKind, HostSemanticAction, HostSemanticActionKind,
    SemanticScrollDirection,
};
use crate::text::input::TextInput;
use crate::widgets::{DraggableTabActionEvent, InputEvent, ListEvent, ProgressEvent, TabsEvent};

impl<C: Component> AppRunner<C> {
    pub(super) fn handle_semantic_action<S: EventSource>(
        &mut self,
        action: HostSemanticAction,
        input: &mut InputQueue<S>,
        dirty: &mut DirtyTracker,
    ) -> Result<()> {
        #[cfg(feature = "native-pane")]
        let from_pane = action.pane_generation.is_some();
        #[cfg(not(feature = "native-pane"))]
        let from_pane = false;
        let tree = self.core.table_projection(self.focus.focused, from_pane);
        #[cfg(all(feature = "native-pane", unix))]
        // The input queue can read ahead across a commit which reuses the control.
        if let Some(generation) = action.pane_generation
            && (generation != tree.generation
                || !crate::automation::PaneNode::outline(&tree, true)
                    .is_some_and(|nodes| crate::automation::PaneNode::allows(&nodes, &action)))
        {
            return Ok(());
        }
        let Some(node) = tree.node(action.target) else {
            #[cfg(all(feature = "terminal", feature = "native-pane"))]
            if !from_pane
                && let Some(id) = self
                    .presentation
                    .send_pane_action(&self.core.tree, tree, action)
            {
                self.focus_semantic_node(id, dirty);
            }
            return Ok(());
        };
        if !node.enabled {
            return Ok(());
        }

        match action.kind {
            HostSemanticActionKind::Focus => {
                if let Some(runtime_id) = node.runtime_node
                    && self.core.tree.can_take_focus(runtime_id)
                {
                    self.focus_semantic_node(runtime_id, dirty);
                }
            }
            HostSemanticActionKind::Activate => {
                self.activate_semantic_node(&tree, node, input, dirty)?;
            }
            HostSemanticActionKind::Expand => {
                if node.expanded != Some(true) {
                    self.activate_semantic_node(&tree, node, input, dirty)?;
                }
            }
            HostSemanticActionKind::Collapse => {
                if node.expanded != Some(false) {
                    self.activate_semantic_node(&tree, node, input, dirty)?;
                }
            }
            HostSemanticActionKind::SetTextValue(value) => {
                if !node.read_only
                    && let Some(runtime_id) = node.runtime_node
                {
                    self.focus_semantic_node(runtime_id, dirty);
                    self.set_semantic_text_value(runtime_id, value, dirty);
                }
            }
            HostSemanticActionKind::ReplaceSelectedText(replacement) => {
                if !node.read_only
                    && let Some(runtime_id) = node.runtime_node
                {
                    self.replace_semantic_selected_text(runtime_id, &replacement, dirty);
                }
            }
            HostSemanticActionKind::SetNumericValue(value) => {
                if value.is_finite()
                    && let Some(runtime_id) = node.runtime_node
                {
                    self.set_semantic_numeric_value(runtime_id, value, dirty);
                }
            }
            HostSemanticActionKind::Increment => {
                if node.actions.contains(&SemanticAction::Increment)
                    && let Some(runtime_id) = node.runtime_node
                {
                    self.step_semantic_control(runtime_id, KeyCode::Right, dirty);
                }
            }
            HostSemanticActionKind::Decrement => {
                if node.actions.contains(&SemanticAction::Decrement)
                    && let Some(runtime_id) = node.runtime_node
                {
                    self.step_semantic_control(runtime_id, KeyCode::Left, dirty);
                }
            }
            HostSemanticActionKind::Scroll(direction) => {
                self.scroll_semantic_node(node, direction, dirty);
            }
            HostSemanticActionKind::SetTextSelection { anchor, focus } => {
                if let Some(runtime_id) = node.runtime_node {
                    self.set_semantic_text_selection(node, runtime_id, anchor, focus, dirty);
                }
            }
        }
        Ok(())
    }

    pub(super) fn focus_semantic_node(&mut self, runtime_id: NodeId, dirty: &mut DirtyTracker) {
        if !self.core.tree.is_valid(runtime_id) || !self.core.tree.node(runtime_id).is_focusable() {
            return;
        }
        self.reveal_focus(dirty);
        self.move_focus(runtime_id);
        self.notify_focus_change();
        self.animation.reset_blink();
        if self.drain_framework_effects() {
            dirty.mark_full();
        } else {
            dirty.mark_paint();
        }
    }

    fn activate_semantic_node<S: EventSource>(
        &mut self,
        tree: &SemanticTree,
        node: &SemanticNode,
        input: &mut InputQueue<S>,
        dirty: &mut DirtyTracker,
    ) -> Result<()> {
        if node.in_view
            && !node.covered
            && let (Ok(col), Ok(row)) = {
                let (x, y) = click_point(node.clipped_bounds);
                (u16::try_from(x), u16::try_from(y))
            }
        {
            self.handle_pointer(
                HostPointer::new(HostPointerKind::Down(MouseButton::Left), col, row),
                input,
                dirty,
            )?;
            self.handle_pointer(
                HostPointer::new(HostPointerKind::Up(MouseButton::Left), col, row),
                input,
                dirty,
            )?;
            // Assistive activation uses a synthetic click, not a pointer gesture.
            self.reveal_focus(dirty);
            return Ok(());
        }
        if node.id.is_item() {
            // Enter would activate the item the keyboard is on, which is another one.
            self.click_hidden_item(tree, node, dirty);
            return Ok(());
        }
        if let Some(runtime_id) = node.runtime_node
            && self.core.tree.can_take_focus(runtime_id)
        {
            self.focus_semantic_node(runtime_id, dirty);
            let code = if node.role == SemanticRole::Checkbox {
                KeyCode::Char(' ')
            } else {
                KeyCode::Enter
            };
            self.press_key(KeyEvent::new(code, KeyMods::NONE), dirty);
        }
        Ok(())
    }

    /// Do what a click on a row, header or tab does when it is scrolled out of view or covered.
    fn click_hidden_item(
        &mut self,
        tree: &SemanticTree,
        item: &SemanticNode,
        dirty: &mut DirtyTracker,
    ) {
        let Some(id) = item.runtime_node.filter(|&id| self.core.tree.is_valid(id)) else {
            return;
        };
        let overlay = self.core.tree.top_capturing_overlay().map(|root| root.id);
        if overlay.is_some_and(|root| !self.core.tree.is_descendant(root, id)) {
            return;
        }
        let Some(place) = tree.sibling_index(item.id) else {
            return;
        };
        match &mut self.core.tree.node_mut(id).kind {
            NodeKind::List(list) => {
                // Rows above the first visible one are not in the tree.
                let index = list.offset + place;
                if !crate::widgets::List::is_selectable_index(&list.items, index) {
                    return;
                }
                list.scroll_override = None;
                let activate = list.on_activate.as_ref().filter(|_| list.activate_on_click);
                for callback in [
                    list.on_item_click.as_ref(),
                    list.on_select.as_ref(),
                    activate,
                ]
                .into_iter()
                .flatten()
                {
                    callback.emit(ListEvent::click(index, KeyMods::NONE, 1));
                }
            }
            NodeKind::Table(table) => {
                let Some(position) = &item.table else {
                    return;
                };
                match (position.row, position.column) {
                    (None, Some(column)) if item.role == SemanticRole::ColumnHeader => {
                        table.grid.header(column);
                    }
                    (Some(row), column) if table.row_enabled(row) => {
                        table.awaiting = None;
                        table.scroll_override = None;
                        table.emit_row(row, false);
                        if let Some(column) = column {
                            table.emit_cell(row, column, item.clipped_bounds, false);
                        }
                    }
                    _ => return,
                }
            }
            NodeKind::Tabs(tabs) => {
                if tabs.selected != Some(place)
                    && let Some(callback) = &tabs.on_select
                {
                    callback.emit(TabsEvent { index: place });
                }
            }
            NodeKind::DraggableTabBar(tabs) => {
                if item.role == SemanticRole::Button {
                    if let Some(callback) = &tabs.on_action {
                        callback.emit(DraggableTabActionEvent { index: place });
                    }
                } else if tabs.selected != Some(place)
                    && let Some(callback) = &tabs.on_select
                {
                    callback.emit(TabsEvent { index: place });
                }
            }
            _ => return,
        }
        self.focus_for_node(id);
        dirty.mark_layout();
    }

    /// Scroll `node` itself, past any command the wheel is bound to.
    fn scroll_semantic_node(
        &mut self,
        node: &SemanticNode,
        direction: SemanticScrollDirection,
        dirty: &mut DirtyTracker,
    ) {
        let (x, y) = click_point(node.clipped_bounds);
        if !node.in_view || !self.is_reached_by(node, PointerUse::Wheel, (x, y)) {
            return;
        }
        let (Ok(col), Ok(row)) = (u16::try_from(x), u16::try_from(y)) else {
            return;
        };
        let kind = match direction {
            SemanticScrollDirection::Up => HostPointerKind::ScrollUp,
            SemanticScrollDirection::Down => HostPointerKind::ScrollDown,
            // One notch of a horizontal wheel scrolls nothing.
            SemanticScrollDirection::Left | SemanticScrollDirection::Right => return,
        };
        let pointer = HostPointer::new(kind, col, row);
        self.mouse.sub_cell.set(None);
        self.mouse.pointer_outside.set(false);
        if let CoalescedPointer::Inside(mouse) = self.convert_pointer(pointer) {
            self.forget_scroll(dirty);
            self.scroll_wheel(mouse, Wheel::notches(1), dirty);
        }
        self.sync_pointer_modifiers(dirty);
    }

    /// Whether the event `pointer` sends to `cell` in `node` does what it does there, instead of
    /// going to something else.
    pub(crate) fn is_reached_by(
        &self,
        node: &SemanticNode,
        pointer: PointerUse,
        (x, y): (i16, i16),
    ) -> bool {
        let tree = &self.core.tree;
        let Some(id) = node.pointer_node.filter(|id| tree.is_valid(*id)) else {
            return true;
        };
        let taken = tree.is_pointer_taken_from(id, pointer, x, y);
        match pointer {
            PointerUse::Click(button) if button != MouseButton::Left => {
                // What the click finds can also lie under `node`, which then has no part in it.
                let lands = || {
                    let hit = tree.secondary_hit_test(x, y, button, KeyMods::NONE);
                    hit.is_some_and(|hit| {
                        tree.is_descendant(id, hit) || tree.is_descendant(hit, id)
                    })
                };
                // A toast is copied before the hit test.
                let copies = || {
                    let click = tree.overlay_click_at(button, x, y, KeyMods::NONE);
                    matches!(click, Some((overlay, OverlayClick::Copy))
                        if tree.is_descendant(overlay.id, id))
                };
                button == MouseButton::Right && node.right_click_closes
                    || !taken && (lands() || copies())
            }
            _ => !taken,
        }
    }

    fn step_semantic_control(
        &mut self,
        runtime_id: NodeId,
        key_code: KeyCode,
        dirty: &mut DirtyTracker,
    ) {
        if !self.core.tree.is_valid(runtime_id) {
            return;
        }
        if self.core.tree.node(runtime_id).is_focusable() {
            self.focus_semantic_node(runtime_id, dirty);
            let forward = key_code == KeyCode::Right;
            let key_code = match &self.core.tree.node(runtime_id).kind {
                NodeKind::Splitter(split)
                    if split.orientation == crate::Orientation::Horizontal =>
                {
                    if forward {
                        KeyCode::Down
                    } else {
                        KeyCode::Up
                    }
                }
                NodeKind::Input(_) => {
                    if forward {
                        KeyCode::Up
                    } else {
                        KeyCode::Down
                    }
                }
                _ => key_code,
            };
            self.press_key(KeyEvent::new(key_code, KeyMods::NONE), dirty);
            return;
        }
        let NodeKind::Slider(slider) = &self.core.tree.node(runtime_id).kind else {
            return;
        };
        if slider.disabled {
            return;
        }
        let delta = if key_code == KeyCode::Right {
            slider.step
        } else {
            -slider.step
        };
        let next = (slider.value + delta).clamp(slider.min, slider.max);
        if (next - slider.value).abs() >= f64::EPSILON
            && let Some(cb) = slider.on_change.clone()
        {
            cb.emit(next);
            dirty.mark_layout();
        }
    }

    fn set_semantic_numeric_value(
        &mut self,
        runtime_id: NodeId,
        value: f64,
        dirty: &mut DirtyTracker,
    ) {
        if !self.core.tree.is_valid(runtime_id) {
            return;
        }
        let node = self.core.tree.node(runtime_id);
        match &node.kind {
            // Typing the number and pressing Enter, so limits and validation apply.
            NodeKind::Input(input)
                if node.numeric_range().is_some() && !input.disabled && !input.read_only =>
            {
                if let Some(cb) = input.on_submit.clone() {
                    let text = value.to_string();
                    cb.emit(InputEvent {
                        cursor: text.len(),
                        value: text.into(),
                        anchor: None,
                    });
                    dirty.mark_layout();
                }
            }
            NodeKind::Slider(slider) if !slider.disabled => {
                let next = value.clamp(slider.min, slider.max);
                if (next - slider.value).abs() >= f64::EPSILON
                    && let Some(cb) = slider.on_change.clone()
                {
                    cb.emit(next);
                    dirty.mark_layout();
                }
            }
            NodeKind::ProgressBar(progress) => {
                let next = value.clamp(0.0, 1.0);
                if (next - progress.progress).abs() >= f64::EPSILON
                    && let Some(cb) = progress.on_change.clone()
                {
                    cb.emit(ProgressEvent { progress: next });
                    dirty.mark_layout();
                }
            }
            _ => {}
        }
    }

    pub(super) fn set_semantic_text_value(
        &mut self,
        runtime_id: NodeId,
        new_value: String,
        dirty: &mut DirtyTracker,
    ) {
        if !self.core.tree.is_valid(runtime_id) {
            return;
        }
        let Some(kind_tag) = (match &self.core.tree.node(runtime_id).kind {
            NodeKind::Input(input) if !input.disabled && !input.read_only => Some(true),
            NodeKind::TextArea(ta) if !ta.disabled && !ta.read_only => Some(false),
            _ => None,
        }) else {
            return;
        };

        if kind_tag {
            let (value, cursor, anchor, history_scope, on_change, on_edit) = {
                let NodeKind::Input(node) = &self.core.tree.node(runtime_id).kind else {
                    return;
                };
                (
                    node.value.clone(),
                    node.cursor,
                    node.anchor,
                    node.history_scope.clone(),
                    node.on_change.clone(),
                    node.on_edit.clone(),
                )
            };
            let Some(on_change) = on_change else {
                return;
            };
            let input = self
                .widgets
                .input_history
                .entry(runtime_id)
                .or_insert_with(|| {
                    let mut ti = TextInput::new(value.as_ref().to_string());
                    ti.set_cursor(cursor);
                    ti.set_anchor(anchor);
                    ti
                });
            input.sync_history_scope(history_scope.as_ref());
            input.sync_from(value.as_ref(), cursor, anchor);
            input.set_text(new_value);
            let reported_value: Arc<str> = Arc::from(input.text().to_owned());
            let reported_cursor = input.cursor();
            let reported_anchor = input.anchor();
            let edit = input.take_last_edit();
            if let NodeKind::Input(node) = &mut self.core.tree.node_mut(runtime_id).kind {
                node.uncontrolled.record_reported(
                    reported_value.clone(),
                    reported_cursor,
                    reported_anchor,
                );
            }
            on_change.emit(InputEvent {
                value: reported_value,
                cursor: reported_cursor,
                anchor: reported_anchor,
            });
            if let (Some(cb), Some(edit)) = (on_edit, edit) {
                cb.emit(edit);
            }
            self.animation.reset_blink();
            dirty.mark_layout();
        } else {
            let set_value = match &self.core.tree.node(runtime_id).kind {
                NodeKind::TextArea(node) => node.dispatch.set_semantic_value,
                _ => return,
            };
            if set_value(
                &mut self.core.tree,
                &mut self.widgets.textarea_history,
                runtime_id,
                new_value,
            ) {
                self.animation.reset_blink();
                dirty.mark_layout();
            }
        }
    }

    fn replace_semantic_selected_text(
        &mut self,
        runtime_id: NodeId,
        replacement: &str,
        dirty: &mut DirtyTracker,
    ) {
        if !self.core.tree.is_valid(runtime_id) {
            return;
        }
        if self.core.tree.node(runtime_id).is_focusable() {
            self.focus_semantic_node(runtime_id, dirty);
        }
        if replacement.is_empty() {
            self.press_key(KeyEvent::new(KeyCode::Delete, KeyMods::NONE), dirty);
        } else {
            self.animation.reset_blink();
            super::apply_dirty_level(dirty, self.type_text(replacement));
        }
    }

    fn set_semantic_text_selection(
        &mut self,
        #[cfg_attr(not(feature = "terminal"), allow(unused_variables))] semantic: &SemanticNode,
        runtime_id: NodeId,
        anchor: usize,
        focus: usize,
        dirty: &mut DirtyTracker,
    ) {
        if !self.core.tree.is_valid(runtime_id) {
            return;
        }
        if self.core.tree.node(runtime_id).is_focusable() {
            self.focus_semantic_node(runtime_id, dirty);
        }

        enum TargetKind {
            Input,
            TextArea,
            #[cfg(feature = "terminal")]
            Terminal,
        }
        let kind = match &self.core.tree.node(runtime_id).kind {
            NodeKind::Input(input) if !input.disabled => TargetKind::Input,
            NodeKind::TextArea(ta) if !ta.disabled => TargetKind::TextArea,
            #[cfg(feature = "terminal")]
            NodeKind::Terminal(_) => TargetKind::Terminal,
            _ => return,
        };

        match kind {
            TargetKind::Input => {
                let (value, history_scope, on_change, read_only) = {
                    let NodeKind::Input(node) = &self.core.tree.node(runtime_id).kind else {
                        return;
                    };
                    (
                        node.value.clone(),
                        node.history_scope.clone(),
                        node.on_change.clone(),
                        node.read_only,
                    )
                };
                let focus_byte = char_index_to_byte_offset(&value, focus);
                let anchor_byte = char_index_to_byte_offset(&value, anchor);
                let anchor_opt = (anchor_byte != focus_byte).then_some(anchor_byte);
                if let Some(on_change) = on_change.filter(|_| !read_only) {
                    let input = self
                        .widgets
                        .input_history
                        .entry(runtime_id)
                        .or_insert_with(|| TextInput::new(value.as_ref().to_string()));
                    input.sync_history_scope(history_scope.as_ref());
                    input.sync_from(value.as_ref(), focus_byte, anchor_opt);
                    input.set_cursor(focus_byte);
                    input.set_anchor(anchor_opt);
                    if let NodeKind::Input(node) = &mut self.core.tree.node_mut(runtime_id).kind {
                        node.uncontrolled
                            .record_reported(value.clone(), focus_byte, anchor_opt);
                    }
                    on_change.emit(InputEvent {
                        value,
                        cursor: focus_byte,
                        anchor: anchor_opt,
                    });
                } else {
                    self.widgets
                        .read_only_selection
                        .insert(runtime_id, (focus_byte, anchor_opt));
                    if let NodeKind::Input(node) = &mut self.core.tree.node_mut(runtime_id).kind {
                        node.cursor = focus_byte;
                        node.anchor = anchor_opt;
                    }
                }
                dirty.mark_paint();
            }
            TargetKind::TextArea => {
                let set_selection = match &self.core.tree.node(runtime_id).kind {
                    NodeKind::TextArea(node) => node.dispatch.set_semantic_selection,
                    _ => return,
                };
                if set_selection(
                    &mut self.core.tree,
                    &mut self.widgets.textarea_history,
                    runtime_id,
                    anchor,
                    focus,
                ) {
                    dirty.mark_layout();
                }
                dirty.mark_paint();
            }
            #[cfg(feature = "terminal")]
            TargetKind::Terminal => {
                let Some(text) = &semantic.text else {
                    return;
                };
                let anchor_pos = text.position_for_flat_char_offset(anchor);
                let focus_pos = text.position_for_flat_char_offset(focus);
                let anchor_col = char_index_to_display_col(
                    text.lines
                        .get(anchor_pos.line)
                        .map_or("", |line| line.text.as_str()),
                    anchor_pos.character,
                );
                let focus_col = char_index_to_display_col(
                    text.lines
                        .get(focus_pos.line)
                        .map_or("", |line| line.text.as_str()),
                    focus_pos.character,
                );
                let (proposed, selected_text, host_focus, on_selection) = {
                    let NodeKind::Terminal(terminal) =
                        &mut self.core.tree.node_mut(runtime_id).kind
                    else {
                        return;
                    };
                    let selection = crate::widgets::from_viewport(
                        crate::utils::GridPos {
                            row: anchor_pos.line,
                            col: anchor_col,
                        },
                        crate::utils::GridPos {
                            row: focus_pos.line,
                            col: focus_col,
                        },
                        terminal.scrollback_offset,
                        terminal.total_scrollback_rows,
                    );
                    let proposed = (anchor_pos != focus_pos).then_some(selection);
                    let selected_text = proposed.as_ref().map(|sel| {
                        crate::widgets::internal::terminal_node_selection_text(
                            terminal,
                            sel,
                            crate::utils::SelectionEnd::Exclusive,
                            true,
                        )
                    });
                    crate::widgets::internal::apply_terminal_selection_input(
                        &mut terminal.selection,
                        terminal.selection_controlled,
                        proposed,
                    );
                    (
                        proposed,
                        selected_text,
                        selection.cursor,
                        terminal.on_selection.clone(),
                    )
                };
                if let Some(cb) = on_selection {
                    cb.emit(crate::widgets::TerminalSelectionEvent {
                        selection: proposed,
                        text: selected_text,
                        pointer: None,
                        host_focus: Some(host_focus),
                    });
                }
                dirty.mark_paint();
            }
        }
    }
}

fn char_index_to_byte_offset(text: &str, char_index: usize) -> usize {
    text.char_indices()
        .nth(char_index)
        .map_or(text.len(), |(byte_idx, _)| byte_idx)
}

pub(crate) fn set_text_area_semantic_value(
    tree: &mut crate::core::node::NodeTree,
    textarea_history: &mut std::collections::HashMap<NodeId, crate::text::editor::TextEditor>,
    runtime_id: NodeId,
    new_value: String,
) -> bool {
    let (value, cursor, anchor, on_change, on_edit, on_state) = {
        let NodeKind::TextArea(node) = &tree.node(runtime_id).kind else {
            return false;
        };
        (
            node.value.clone(),
            node.cursor,
            node.anchor,
            node.on_change.clone(),
            node.on_edit.clone(),
            node.on_editor_state_change.clone(),
        )
    };
    let Some(on_change) = on_change else {
        return false;
    };
    let editor = textarea_history.entry(runtime_id).or_insert_with(|| {
        let mut ed = crate::text::editor::TextEditor::new(value.as_ref().to_string());
        ed.set_cursor(cursor);
        ed.set_anchor(anchor);
        ed
    });
    editor.sync_from(value.as_ref(), cursor, anchor);
    editor.set_text(new_value);
    let reported_value: Arc<str> = Arc::from(editor.text().to_owned());
    let reported_cursor = editor.cursor();
    let reported_anchor = editor.anchor();
    let edit = editor.take_last_edit();
    if let NodeKind::TextArea(node) = &mut tree.node_mut(runtime_id).kind {
        node.uncontrolled
            .record_reported(reported_value.clone(), reported_cursor, reported_anchor);
    }
    on_change.emit(crate::widgets::TextAreaEvent {
        value: reported_value.clone(),
        cursor: reported_cursor,
        anchor: reported_anchor,
    });
    if let Some(cb) = on_state {
        cb.emit(crate::widgets::TextAreaStateChangeEvent {
            reason: crate::widgets::TextAreaStateChangeReason::Edit,
            value: reported_value,
            cursor: reported_cursor,
            anchor: reported_anchor,
            edit: edit.clone(),
            vim_mode: None,
        });
    }
    if let (Some(cb), Some(edit)) = (on_edit, edit) {
        cb.emit(edit);
    }
    true
}

pub(crate) fn set_text_area_semantic_selection(
    tree: &mut crate::core::node::NodeTree,
    textarea_history: &mut std::collections::HashMap<NodeId, crate::text::editor::TextEditor>,
    runtime_id: NodeId,
    anchor: usize,
    focus: usize,
) -> bool {
    let (value, on_change, on_state, read_only) = {
        let NodeKind::TextArea(node) = &tree.node(runtime_id).kind else {
            return false;
        };
        (
            node.value.clone(),
            node.on_change.clone(),
            node.on_editor_state_change.clone(),
            node.read_only,
        )
    };
    let focus_byte = char_index_to_byte_offset(&value, focus);
    let anchor_byte = char_index_to_byte_offset(&value, anchor);
    let anchor_opt = (anchor_byte != focus_byte).then_some(anchor_byte);
    if let Some(on_change) = on_change.filter(|_| !read_only) {
        let editor = textarea_history
            .entry(runtime_id)
            .or_insert_with(|| crate::text::editor::TextEditor::new(value.as_ref().to_string()));
        editor.sync_from(value.as_ref(), focus_byte, anchor_opt);
        editor.set_cursor(focus_byte);
        editor.set_anchor(anchor_opt);
        if let NodeKind::TextArea(node) = &mut tree.node_mut(runtime_id).kind {
            node.uncontrolled
                .record_reported(value.clone(), focus_byte, anchor_opt);
        }
        on_change.emit(crate::widgets::TextAreaEvent {
            value: value.clone(),
            cursor: focus_byte,
            anchor: anchor_opt,
        });
        if let Some(cb) = on_state {
            cb.emit(crate::widgets::TextAreaStateChangeEvent {
                reason: if anchor_opt.is_some() {
                    crate::widgets::TextAreaStateChangeReason::SelectionChange
                } else {
                    crate::widgets::TextAreaStateChangeReason::CursorMove
                },
                value,
                cursor: focus_byte,
                anchor: anchor_opt,
                edit: None,
                vim_mode: None,
            });
        }
        false
    } else {
        crate::app::input::handlers::text_area::place_view_caret(
            tree,
            runtime_id,
            focus_byte,
            anchor_opt,
            crate::app::input::handlers::text_area::Follow::Caret { page: 0 },
        );
        true
    }
}

#[cfg(feature = "terminal")]
fn char_index_to_display_col(line: &str, char_index: usize) -> usize {
    use unicode_width::UnicodeWidthChar;

    line.chars()
        .take(char_index)
        .map(|ch| ch.width().unwrap_or(0))
        .sum()
}
