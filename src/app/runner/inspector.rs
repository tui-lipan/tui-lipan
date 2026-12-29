//! The runner's side of the DevTools Inspect tab: choosing a cell without the app noticing,
//! finding what owns it, and following each input through to its frame.

use crate::core::event::{KeyEvent, MouseEvent};

/// Input the app is about to be given.
#[cfg_attr(not(feature = "devtools"), allow(dead_code))]
pub(crate) enum AppInput<'a> {
    Key(&'a KeyEvent),
    Mouse(MouseEvent),
    Wheel(MouseEvent),
    Text,
    Paste,
}

#[cfg(feature = "devtools")]
mod on {
    use std::sync::Arc;
    use std::time::Duration;

    use web_time::Instant;

    use super::AppInput;
    use crate::app::input::keymap::Action;
    use crate::app::runner::AppRunner;
    use crate::app::runner::DirtyTracker;
    #[cfg(all(feature = "ui-snapshot-json", any(unix, test)))]
    use crate::app::runner::control::WidgetTarget;
    use crate::app::runner::key_dispatch::KeyHandler;
    use crate::callback::ScopeId;
    use crate::core::component::Component;
    use crate::core::element::Key;
    use crate::core::event::{KeyCode, KeyEvent, KeyEventKind, MouseButton, MouseEvent, MouseKind};
    use crate::core::node::{CellOwner, NodeId, NodeKind, OverlayRoot};
    use crate::devtools::inspect::{Inspection, OverlayLayer, key_label};
    use crate::devtools::state::PointerHold;
    use crate::devtools::trace::{InputTrace, MessageOrigin, TraceId, TraceScope};
    use crate::render::common::Highlight;
    use crate::style::Rect;

    fn with_key(name: String, key: Option<&Key>) -> String {
        match key {
            Some(key) => format!("{name} \"{}\"", key.as_ref() as &str),
            None => name,
        }
    }

    /// A trace of input being dispatched.
    pub(crate) struct PendingTrace {
        trace: InputTrace,
        messages_before: u64,
        /// It carries on a press already traced, which stays unless this sends something.
        continues: bool,
        _scope: TraceScope,
        /// What the framework runs for the key, if it was one.
        binding: Option<Action>,
    }

    /// An update running for traced input.
    pub(crate) struct TracedUpdate {
        origin: MessageOrigin,
        began: Instant,
        _scope: TraceScope,
    }

    impl<C: Component> AppRunner<C> {
        /// Whether the Inspect tab is open. Nothing is looked up or recorded while it is not.
        fn inspecting(&self) -> bool {
            let state = self.devtools_state.borrow();
            state.visible && state.is_inspect_tab_active()
        }

        /// Whether the app's input is followed, by the open tab or for a control client.
        fn following(&self) -> bool {
            self.inspecting() || self.devtools_state.borrow().inspector.followed_by_client
        }

        /// Whether input chooses a widget instead of reaching the app.
        pub(crate) fn picking(&self) -> bool {
            self.devtools_state.borrow().inspector.picking
        }

        /// Open the Inspect tab and start choosing a widget, or stop if one is being chosen.
        pub(crate) fn inspect_widget(&mut self) {
            if self.picking() {
                self.devtools_state.borrow_mut().inspector.cancel_picking();
            } else {
                self.set_devtools_visible(true);
                let start = self.start_cell();
                let mut state = self.devtools_state.borrow_mut();
                state.show_inspect_tab();
                state.inspector.start_picking(start);
            }
            self.inspection_changed();
        }

        /// Where choosing starts for someone without a mouse: the focused widget.
        fn start_cell(&self) -> Option<(u16, u16)> {
            let viewport = self.core.viewport();
            let rect = self
                .focus
                .focused
                .filter(|id| self.core.tree.is_valid(*id) && !self.devtools_panel_contains(*id))
                .map(|id| self.visible_part(id).0)
                .filter(|rect| !rect.is_empty())
                .unwrap_or(viewport);
            let x = i32::from(rect.x) + i32::from(rect.w / 2);
            let y = i32::from(rect.y) + i32::from(rect.h / 2);
            Some((u16::try_from(x).ok()?, u16::try_from(y).ok()?))
        }

        fn inspection_changed(&mut self) {
            self.refresh_inspection();
            self.devtools_panel_stale = true;
            self.devtools_panel_refresh_now = true;
        }

        /// Look the chosen cell up again. The panel is rebuilt when it has something else to show.
        pub(crate) fn refresh_inspection(&mut self) {
            if !self.inspecting() {
                return;
            }
            let (cell, parent) = {
                let inspector = &self.devtools_state.borrow().inspector;
                (inspector.cell, inspector.parent.clone())
            };
            let found = cell.and_then(|cell| self.inspect(cell, parent.as_deref()));
            let focus = self.focus_path();
            let mut state = self.devtools_state.borrow_mut();
            let inspector = &mut state.inspector;
            if inspector.found != found || inspector.focus != focus {
                inspector.found = found;
                inspector.focus = focus;
                self.devtools_panel_stale = true;
                self.devtools_panel_refresh_now = true;
            }
        }

        /// How the widget the Inspect tab shows is marked on the screen. It stays marked while the
        /// tab is open, and has a name tag while a widget is being chosen.
        pub(crate) fn inspector_mark(&self) -> Option<Highlight> {
            if !self.inspecting() {
                return None;
            }
            let state = self.devtools_state.borrow();
            let found = state.inspector.found.as_ref()?;
            if found.visible.is_empty() {
                return None;
            }
            let label = state.inspector.picking.then(|| {
                let bounds = found.bounds;
                format!(" {} {}x{} ", found.widget(), bounds.w, bounds.h).into()
            });
            Some(Highlight {
                label,
                except: self.devtools_panel_rect().unwrap_or_default(),
                ..Highlight::new(found.visible)
            })
        }

        /// What owns the cell, or the `parent` of it that was asked for, while it still is one.
        fn inspect(&self, (x, y): (u16, u16), parent: Option<&[String]>) -> Option<Inspection> {
            let tree = &self.core.tree;
            let viewport = self.core.viewport();
            if x >= viewport.w || y >= viewport.h || !tree.is_valid(tree.root) {
                return None;
            }
            let owner = tree.inspect_at(self.app_content_root_node(), x, y);
            let nodes = self.nodes_to(owner.node?);
            let path = self.path_labels(&nodes);
            let depth = parent
                .filter(|parent| parent.len() > 1 && path.starts_with(parent))
                .map_or(nodes.len(), |parent| parent.len() - 1);
            Some(self.describe(&nodes, path, depth, self.overlay_layer(&owner)))
        }

        /// The widget `depth` steps down `path`, which starts with the root component and goes on
        /// with `nodes`.
        fn describe(
            &self,
            nodes: &[NodeId],
            path: Vec<String>,
            depth: usize,
            overlay: Option<OverlayLayer>,
        ) -> Inspection {
            // The root component has no node.
            let id = nodes[depth - 1];
            let node = self.core.tree.node(id);
            let (visible, clipped_by) = self.visible_part(id);
            let owner = nodes[..depth]
                .iter()
                .rev()
                .find_map(|&node| match &self.core.tree.node(node).kind {
                    NodeKind::Group(group) => Some(group.scope),
                    _ => None,
                })
                .unwrap_or(ScopeId(1));
            Inspection {
                owner,
                owner_name: self.component_label(owner),
                layout: node.layout_sample,
                path,
                depth,
                automation_id: node.automation_id.as_ref().map(|id| id.to_string()),
                source: node.automation_id.as_ref().and_then(|id| id.source()),
                bounds: node.rect,
                visible,
                clipped_by,
                overlay,
            }
        }

        fn overlay_layer(&self, owner: &CellOwner) -> Option<OverlayLayer> {
            owner.overlay.map(|overlay| OverlayLayer {
                blocks_pointer: owner.blocks_pointer,
                name: self.widget_label(overlay),
                beneath: owner.beneath.map(|id| self.widget_label(id)),
            })
        }

        /// Describe the widget a control client points at, without opening the panel.
        #[cfg(all(feature = "ui-snapshot-json", any(unix, test)))]
        pub(crate) fn control_inspect(&self, target: &WidgetTarget) -> Result<Vec<u8>, String> {
            let tree = &self.core.tree;
            let (found, covered_by) = match target {
                WidgetTarget::Cell(x, y) => {
                    let found = self.inspect((*x, *y), None);
                    (found.ok_or(format!("no widget owns cell {x},{y}"))?, None)
                }
                WidgetTarget::AutomationId(name) => {
                    let id = tree
                        .iter()
                        .find(|node| {
                            let id = node.automation_id.as_ref();
                            !node.inert && id.is_some_and(|id| id.as_ref() == name.as_str())
                        })
                        .map(|node| node.id)
                        .ok_or(format!("no widget with automation ID `{name}` is rendered"))?;
                    let nodes = self.nodes_to(id);
                    let path = self.path_labels(&nodes);
                    let visible = self.visible_part(id).0;
                    let middle = |start: i16, size: u16| {
                        u16::try_from(i32::from(start) + i32::from(size / 2)).ok()
                    };
                    let centre = middle(visible.x, visible.w)
                        .zip(middle(visible.y, visible.h))
                        .filter(|_| !visible.is_empty());
                    let owner = centre
                        .map(|(x, y)| {
                            let app = self.app_content_root_node();
                            tree.as_plain_click(|| tree.inspect_at(app, x, y))
                        })
                        .unwrap_or_default();
                    let on_top = owner
                        .node
                        .is_none_or(|owner| self.nodes_to(owner).contains(&id));
                    let overlay = self.overlay_layer(&owner).filter(|_| on_top);
                    let covered_by = owner
                        .overlay
                        .or(owner.node)
                        .filter(|_| !on_top)
                        .or_else(|| {
                            let (x, y) = centre?;
                            self.popup_consuming_click(id, x as i16, y as i16)
                        })
                        .map(|id| self.widget_label(id));
                    let depth = nodes.len();
                    (self.describe(&nodes, path, depth, overlay), covered_by)
                }
            };
            Ok(crate::devtools::wire::inspection(
                &found,
                &self.devtools_state.borrow().view_profile(found.owner),
                covered_by.as_deref(),
                &self.focus_path(),
            ))
        }

        /// The open popup a click on `id` would close instead, when the snapshot calls `id` covered.
        #[cfg(all(feature = "ui-snapshot-json", any(unix, test)))]
        fn popup_consuming_click(&self, id: NodeId, x: i16, y: i16) -> Option<NodeId> {
            let tree = &self.core.tree;
            let popup = tree.overlay_consuming_click(id, MouseButton::Left, x, y)?;
            let semantics = self.core.semantic_tree(self.focus.focused);
            let reachable = semantics
                .nodes()
                .any(|node| node.pointer_node == Some(id) && node.actionable);
            (!reachable).then_some(popup)
        }

        /// Run `script` and describe where its last input went and what that took, once the
        /// commands it started have answered or the request is about to expire.
        #[cfg(all(feature = "ui-snapshot-json", any(unix, test)))]
        pub(crate) fn control_trace(
            &mut self,
            script: &str,
            deadline: std::time::Instant,
            cancelled: &std::sync::atomic::AtomicBool,
        ) -> Result<Vec<u8>, crate::automation::AutomationError> {
            /// Left of the request's time to send the answer in.
            const REPLY_TIME: Duration = Duration::from_millis(100);
            let refused = |message: &str| std::io::Error::other(message.to_string()).into();
            if self.picking() {
                return Err(refused("a widget is being picked in DevTools"));
            }
            let shown = {
                let inspector = &mut self.devtools_state.borrow_mut().inspector;
                inspector.followed_by_client = true;
                inspector.trace.take()
            };
            let ran = self.control_act(script, deadline, cancelled).and_then(|_| {
                let until = deadline.checked_sub(REPLY_TIME).unwrap_or(deadline);
                self.finish_commands(until, cancelled)
            });
            let inspecting = self.inspecting();
            let inspector = &mut self.devtools_state.borrow_mut().inspector;
            inspector.followed_by_client = false;
            let trace = if inspecting {
                if inspector.trace.is_none() {
                    inspector.trace = shown;
                    None
                } else {
                    inspector.trace.clone()
                }
            } else {
                inspector.trace.take()
            };
            let finished = ran?;
            let trace = trace.ok_or_else(|| refused("the script sent the app no input"))?;
            Ok(crate::devtools::wire::trace(&trace, finished))
        }

        /// Keep the app going until nothing the followed input started runs any more. Returns
        /// whether that was before `until`.
        #[cfg(all(feature = "ui-snapshot-json", any(unix, test)))]
        fn finish_commands(
            &mut self,
            until: std::time::Instant,
            cancelled: &std::sync::atomic::AtomicBool,
        ) -> Result<bool, crate::automation::AutomationError> {
            let bounds = self.core.viewport();
            loop {
                // Read first: what a command sent before it ended is taken up below.
                let running = self.core.ctx.env().activity.tracked_commands() > 0;
                self.core.drain_due_timers();
                let mut dirty = DirtyTracker::default();
                self.drain_messages_and_commands(&mut dirty)?;
                if dirty.is_dirty() {
                    self.lay_out(bounds);
                }
                if cancelled.load(std::sync::atomic::Ordering::Acquire) {
                    return Err(crate::automation::AutomationError::Cancelled);
                }
                let goes_on = {
                    let state = self.devtools_state.borrow();
                    let trace = state.inspector.trace.as_ref();
                    trace.is_some_and(InputTrace::goes_on)
                };
                if !goes_on || self.core.ctx.should_quit() {
                    return Ok(!goes_on);
                }
                if dirty.is_dirty() {
                    continue;
                }
                // Only a script moves a controlled clock, so a timer would never fire.
                let clock = self.core.ctx.env().clock.mode();
                let left = until.saturating_duration_since(std::time::Instant::now());
                if left.is_zero() || (!running && clock == crate::automation::ClockMode::Controlled)
                {
                    return Ok(false);
                }
                let _ = self
                    .core
                    .wait_for_command(left.min(Duration::from_millis(20)));
            }
        }

        /// From the root component to the focused widget.
        fn focus_path(&self) -> Vec<String> {
            self.focus
                .focused
                .filter(|id| self.core.tree.is_valid(*id))
                .map(|id| self.path_labels(&self.nodes_to(id)))
                .unwrap_or_default()
        }

        /// What the ancestors of `id` and the screen leave of it, and the closest one that cuts it.
        fn visible_part(&self, id: NodeId) -> (Rect, Option<String>) {
            let tree = &self.core.tree;
            let bounds = tree.node(id).rect;
            let mut visible = bounds;
            let mut clipped_by = None;
            // An overlay is placed on the screen, not inside whatever opened it.
            let is_overlay = |id: NodeId| tree.overlay_roots().iter().any(|root| root.id == id);
            let mut current = id;
            while !is_overlay(current)
                && let Some(parent) = tree.node(current).parent
            {
                let rect = tree.node(parent).rect;
                if clipped_by.is_none() && bounds.intersection(&rect) != bounds {
                    clipped_by = Some(self.widget_label(parent));
                }
                visible = visible.intersection(&rect);
                current = parent;
            }
            let on_screen = visible.intersection(&self.core.viewport());
            if clipped_by.is_none() && on_screen != visible {
                clipped_by = Some("the screen".to_string());
            }
            (on_screen, clipped_by)
        }

        /// The nodes from the root of the app to `id`.
        fn nodes_to(&self, id: NodeId) -> Vec<NodeId> {
            let tree = &self.core.tree;
            let wrapper = self.core.extra_root_element.is_some().then_some(tree.root);
            let up = std::iter::successors(Some(id), |id| tree.node(*id).parent);
            let mut nodes: Vec<_> = up.filter(|id| Some(*id) != wrapper).collect();
            nodes.reverse();
            nodes
        }

        /// The root component, then `nodes`, by name.
        fn path_labels(&self, nodes: &[NodeId]) -> Vec<String> {
            std::iter::once(self.component_label(ScopeId(1)))
                .chain(nodes.iter().map(|id| self.widget_label(*id)))
                .collect()
        }

        /// A widget by its type and key, or a component by its name.
        fn widget_label(&self, id: NodeId) -> String {
            let tree = &self.core.tree;
            if let Some(root) = tree.overlay_roots().iter().find(|root| root.id == id) {
                return self.overlay_label(root);
            }
            let node = tree.node(id);
            let name = match &node.kind {
                NodeKind::Group(group) => self.component_label(group.scope),
                _ => format!("{:?}", crate::layout::tag::tag_of_node(node)),
            };
            with_key(name, node.key.as_ref())
        }

        /// An overlay by what it is rather than by the widget it is made of. A modal's key is on
        /// the portal that places it.
        fn overlay_label(&self, root: &OverlayRoot) -> String {
            let node = self.core.tree.node(root.id);
            let key = node.key.as_ref().or_else(|| {
                let portal = self.core.tree.node(node.parent?);
                matches!(portal.kind, NodeKind::Portal(_)).then_some(portal.key.as_ref())?
            });
            with_key(format!("{:?}", root.layer), key)
        }

        fn component_label(&self, scope: ScopeId) -> String {
            if scope == ScopeId(1) {
                crate::core::nested::short_type_name(self.core.root_component_name())
                    .as_str()
                    .to_string()
            } else {
                self.core
                    .components
                    .display_name_for_scope(scope)
                    .map_or_else(|| "?".to_string(), |name| name.to_string())
            }
        }

        fn over_devtools_panel(&self, x: u16, y: u16) -> bool {
            let (Ok(x), Ok(y)) = (i16::try_from(x), i16::try_from(y)) else {
                return false;
            };
            self.devtools_state.borrow().visible
                && self
                    .devtools_panel_rect()
                    .is_some_and(|rect| rect.contains(x, y))
        }

        /// Whether the DevTools panel is what the pointer is on, rather than the app.
        pub(crate) fn devtools_has_pointer(&self, mouse: MouseEvent) -> bool {
            let (x, y) = self.to_content_coords(mouse.x, mouse.y);
            self.over_devtools_panel(x, y)
        }

        /// Remember who a held button was pressed on, for as long as its events go there.
        fn follow_hold(&mut self, mouse: MouseEvent) {
            let (x, y) = self.to_content_coords(mouse.x, mouse.y);
            let on_panel = self.over_devtools_panel(x, y);
            let state = &mut self.devtools_state.borrow_mut();
            let before = state.pointer_hold;
            state.pointer_hold = match mouse.kind {
                MouseKind::Down(_) if on_panel => PointerHold::Panel,
                MouseKind::Down(_) => PointerHold::App,
                MouseKind::Drag(_) => before,
                MouseKind::Up(_) if before == PointerHold::Panel => PointerHold::PanelReleased,
                MouseKind::Up(_) | MouseKind::Moved => PointerHold::Nobody,
                // The wheel turns under a held button too.
                _ => before,
            };
            // The panel may have waited for the release to grow.
            if before == PointerHold::App && state.pointer_hold != before {
                self.devtools_panel_stale = true;
            }
        }

        /// Take a pointer event that chooses a widget. Returns whether the app must not see it.
        pub(crate) fn pick_mouse(&mut self, mouse: MouseEvent) -> bool {
            if self.devtools_state.borrow().visible {
                self.follow_hold(mouse);
            }
            let (picking, holds) = {
                let state = self.devtools_state.borrow();
                (state.inspector.picking, state.inspector.holds_pointer)
            };
            if let Some(held) = holds {
                match mouse.kind {
                    MouseKind::Drag(button) if button == held => return true,
                    MouseKind::Up(button) if button == held => {
                        self.devtools_state.borrow_mut().inspector.holds_pointer = None;
                        return true;
                    }
                    // The release was lost.
                    MouseKind::Moved => {
                        self.devtools_state.borrow_mut().inspector.holds_pointer = None;
                    }
                    MouseKind::Down(button) if button == held => {
                        self.devtools_state.borrow_mut().inspector.holds_pointer = None;
                    }
                    _ => {}
                }
            }
            // A press ends picking, so what is dragged or released now was pressed before it began
            // and goes where the press went.
            let pressed_before = matches!(mouse.kind, MouseKind::Drag(_) | MouseKind::Up(_));
            let (x, y) = self.to_content_coords(mouse.x, mouse.y);
            if !picking || pressed_before || self.over_devtools_panel(x, y) {
                return false;
            }
            let picked = matches!(mouse.kind, MouseKind::Down(_));
            {
                let inspector = &mut self.devtools_state.borrow_mut().inspector;
                if inspector.cell == Some((x, y)) && !picked {
                    return true;
                }
                if inspector.cell != Some((x, y)) {
                    inspector.look_at((x, y));
                }
                if let MouseKind::Down(button) = mouse.kind {
                    inspector.pick();
                    inspector.holds_pointer = Some(button);
                }
            }
            self.inspection_changed();
            true
        }

        /// Take a key that chooses a widget. Returns whether the app must not see it.
        pub(crate) fn pick_key(&mut self, key: &KeyEvent, dirty: &mut DirtyTracker) -> bool {
            let picking = self.picking();
            {
                let held = &mut self.devtools_state.borrow_mut().inspector.held_keys;
                let taken = held.contains(&key.code);
                match key.kind {
                    // A key pressed before picking began is released where it was pressed.
                    KeyEventKind::Release => {
                        held.retain(|code| *code != key.code);
                        return taken;
                    }
                    // Repeats are part of the press, and one from before picking picks nothing.
                    KeyEventKind::Repeat if !(picking && taken) => return taken || picking,
                    _ if !picking => {
                        held.retain(|code| *code != key.code);
                        return false;
                    }
                    _ => {}
                }
            }
            // The ways out of DevTools and of the app stay open.
            let bound = |action| {
                let bindings = self.keymap.matches(*key);
                bindings.iter().any(|binding| binding.action == action)
            };
            let (hide, stop, quit) = (
                bound(Action::ToggleDevTools),
                bound(Action::InspectWidget),
                bound(Action::Quit),
            );
            if quit {
                // The app decides what its own shortcut does.
                self.devtools_state.borrow_mut().inspector.cancel_picking();
                self.inspection_changed();
                return false;
            }
            {
                let held = &mut self.devtools_state.borrow_mut().inspector.held_keys;
                if !held.contains(&key.code) {
                    held.push(key.code);
                }
            }
            if hide {
                self.set_devtools_visible(false);
                dirty.mark_full();
                return true;
            }
            if stop {
                self.inspect_widget();
                return true;
            }
            let step = match key.code {
                KeyCode::Up | KeyCode::Down if key.mods.shift => {
                    let inspector = &mut self.devtools_state.borrow_mut().inspector;
                    if let Some(depth) = inspector.found.as_ref().map(|found| found.depth) {
                        inspector.choose_depth(if key.code == KeyCode::Up {
                            depth.saturating_sub(1)
                        } else {
                            depth + 1
                        });
                    }
                    (0, 0)
                }
                KeyCode::Left => (-1, 0),
                KeyCode::Right => (1, 0),
                KeyCode::Up => (0, -1),
                KeyCode::Down => (0, 1),
                KeyCode::Enter | KeyCode::Esc => {
                    let inspector = &mut self.devtools_state.borrow_mut().inspector;
                    if key.code == KeyCode::Enter {
                        inspector.pick();
                    } else {
                        inspector.cancel_picking();
                    }
                    (0, 0)
                }
                _ => return true,
            };
            if step != (0, 0) {
                let viewport = self.core.viewport();
                let start = self.start_cell();
                let inspector = &mut self.devtools_state.borrow_mut().inspector;
                if let Some((x, y)) = inspector.cell.or(start) {
                    inspector.look_at((
                        x.saturating_add_signed(step.0)
                            .min(viewport.w.saturating_sub(1)),
                        y.saturating_add_signed(step.1)
                            .min(viewport.h.saturating_sub(1)),
                    ));
                }
            }
            self.inspection_changed();
            true
        }

        /// Start following `input` if the Inspect tab is open and the input is the app's.
        pub(crate) fn trace_input(&mut self, input: AppInput<'_>) -> Option<PendingTrace> {
            if !self.following() || self.picking() || TraceScope::is_active() {
                return None;
            }
            let to_panel = match input {
                AppInput::Mouse(mouse) | AppInput::Wheel(mouse) => {
                    let (x, y) = self.to_content_coords(mouse.x, mouse.y);
                    self.over_devtools_panel(x, y)
                        || self.devtools_state.borrow().pointer_hold.is_panel()
                }
                AppInput::Key(_) | AppInput::Text | AppInput::Paste => self.focus_in_devtools(),
            };
            let moved = matches!(&input, AppInput::Mouse(mouse) if mouse.kind == MouseKind::Moved);
            if to_panel || moved {
                return None;
            }
            let binding = match input {
                AppInput::Key(key) => self.framework_binding(*key),
                _ => None,
            };
            // Asking to inspect says nothing about the app, whose last trace stays.
            if binding == Some(Action::InspectWidget) {
                return None;
            }
            let (event, target) = match input {
                AppInput::Key(key) => (key_label(key), self.focused_label()),
                AppInput::Text => ("Text input".to_string(), self.focused_label()),
                AppInput::Paste => ("Paste".to_string(), self.focused_label()),
                AppInput::Mouse(mouse) => self.describe_mouse(mouse),
                AppInput::Wheel(mouse) => {
                    let (_, target) = self.describe_mouse(mouse);
                    (format!("Wheel at {},{}", mouse.x, mouse.y), target)
                }
            };
            let continues = matches!(&input, AppInput::Mouse(mouse)
                if matches!(mouse.kind, MouseKind::Drag(_) | MouseKind::Up(_)))
                && self.devtools_state.borrow().inspector.trace.is_some();
            let id = TraceId::default();
            let trace = InputTrace::start(&id, event, target);
            Some(PendingTrace {
                binding,
                messages_before: self.messages_queued_through(),
                continues,
                _scope: TraceScope::enter(id),
                trace,
            })
        }

        fn focused_label(&self) -> Option<String> {
            self.focus
                .focused
                .filter(|id| self.core.tree.is_valid(*id))
                .map(|id| self.widget_label(id))
        }

        /// The event, and who it is routed to.
        fn describe_mouse(&self, mouse: MouseEvent) -> (String, Option<String>) {
            let button = |button: MouseButton| format!("{button:?}");
            let what = match mouse.kind {
                MouseKind::Down(pressed) => format!("{} press", button(pressed)),
                MouseKind::Up(released) => format!("{} release", button(released)),
                MouseKind::Drag(held) => format!("{} drag", button(held)),
                MouseKind::Moved => "Move".to_string(),
                MouseKind::ScrollUp | MouseKind::ScrollDown => "Wheel".to_string(),
            };
            let tree = &self.core.tree;
            let (Ok(x), Ok(y)) = (i16::try_from(mouse.x), i16::try_from(mouse.y)) else {
                return (what, None);
            };
            let hit = match mouse.kind {
                MouseKind::ScrollUp | MouseKind::ScrollDown => tree.wheel_test(x, y),
                MouseKind::Down(button @ (MouseButton::Right | MouseButton::Middle))
                | MouseKind::Up(button @ (MouseButton::Right | MouseButton::Middle)) => {
                    tree.secondary_hit_test(x, y, button, mouse.mods)
                }
                _ => tree.hit_test(x, y),
            };
            let target = hit.or_else(|| {
                let owner = tree.inspect_at(self.app_content_root_node(), mouse.x, mouse.y);
                owner.overlay.filter(|_| owner.blocks_pointer)
            });
            (
                format!("{what} at {},{}", mouse.x, mouse.y),
                target.map(|id| self.widget_label(id)),
            )
        }

        /// Name who took a key, as it was before the key could move the focus.
        /// The action the framework itself runs for `key` when nothing else takes it.
        fn framework_binding(&self, key: KeyEvent) -> Option<Action> {
            self.keymap
                .matches(key)
                .iter()
                .map(|binding| binding.action)
                .find(|action| {
                    matches!(
                        action,
                        Action::DismissOverlay
                            | Action::FocusNext
                            | Action::FocusPrev
                            | Action::ToggleDevTools
                            | Action::InspectWidget
                            | Action::Quit
                    )
                })
        }

        fn key_handler_label(
            &self,
            handler: KeyHandler,
            focused: Option<String>,
            binding: Option<Action>,
        ) -> Option<String> {
            Some(match handler {
                KeyHandler::Nobody => return None,
                KeyHandler::KeyCapture => "a KeyCapture".to_string(),
                KeyHandler::HeldShortcut => "the held shortcut".to_string(),
                KeyHandler::Chord => "a key chord".to_string(),
                KeyHandler::Clipboard => "the clipboard".to_string(),
                KeyHandler::Dismissal => "overlay dismissal".to_string(),
                KeyHandler::BlockingOverlay => "an overlay with nothing focused".to_string(),
                KeyHandler::FocusedWidget => focused.unwrap_or_else(|| "a widget".to_string()),
                KeyHandler::Component(scope) => {
                    format!("{}::on_key", self.component_label(scope))
                }
                KeyHandler::Command(Some(id)) => format!("command {id}"),
                KeyHandler::Command(None) => "a command".to_string(),
                KeyHandler::Framework => match binding.and_then(Action::framework_action) {
                    Some(action) => format!("key binding {action}"),
                    None => "a framework key binding".to_string(),
                },
                KeyHandler::PageScroll => "ambient page scroll".to_string(),
            })
        }

        pub(crate) fn finish_key_trace(
            &mut self,
            pending: Option<PendingTrace>,
            handler: KeyHandler,
            dirty: bool,
        ) {
            if let Some(pending) = pending {
                let handler =
                    self.key_handler_label(handler, pending.trace.target.clone(), pending.binding);
                self.finish_trace(pending, handler, dirty);
            }
        }

        /// Finish pointer, text or paste input, which its target takes if anyone does.
        pub(crate) fn finish_target_trace(&mut self, pending: Option<PendingTrace>, taken: bool) {
            if let Some(pending) = pending {
                let taken = taken || self.messages_queued_through() > pending.messages_before;
                let handler = pending.trace.target.clone().filter(|_| taken);
                self.finish_trace(pending, handler, taken);
            }
        }

        /// Finish a wheel event `scrolled` took.
        pub(crate) fn finish_wheel_trace(
            &mut self,
            pending: Option<PendingTrace>,
            scrolled: Option<NodeId>,
            dirty: bool,
        ) {
            if let Some(pending) = pending {
                let handler = scrolled.map(|id| self.widget_label(id));
                self.finish_trace(pending, handler, dirty);
            }
        }

        fn finish_trace(&mut self, pending: PendingTrace, handler: Option<String>, dirty: bool) {
            let sent = self.messages_queued_through() > pending.messages_before;
            // The input itself may have closed the tab.
            if (pending.continues && !sent) || !self.following() {
                return;
            }
            let mut trace = pending.trace;
            trace.dispatched(Instant::now(), handler, dirty);
            self.devtools_state.borrow_mut().inspector.trace = Some(trace);
            self.devtools_panel_stale = true;
        }

        /// Start timing the update for a message, if it answers the input being followed.
        pub(crate) fn begin_traced_update(
            &self,
            origin: Option<MessageOrigin>,
        ) -> Option<TracedUpdate> {
            let origin = origin?;
            let state = self.devtools_state.borrow();
            let trace = state.inspector.trace.as_ref()?;
            trace.is_of(&origin.id).then(|| TracedUpdate {
                began: Instant::now(),
                _scope: TraceScope::enter(origin.id.clone()),
                origin,
            })
        }

        pub(crate) fn end_traced_update(
            &mut self,
            update: Option<TracedUpdate>,
            scope: ScopeId,
            dirty: bool,
        ) {
            let Some(update) = update else { return };
            let now = Instant::now();
            let component = Arc::from(self.component_label(scope));
            if let Some(trace) = &mut self.devtools_state.borrow_mut().inspector.trace {
                trace.updated(
                    component,
                    update.origin.command_started,
                    update.began,
                    now,
                    dirty,
                );
                self.devtools_panel_stale = true;
            }
        }

        /// Record the app frame that shows what the followed input did. Without `draw`, only the
        /// layout of one that is drawn later.
        pub(crate) fn trace_frame(&mut self, layout: Duration, draw: Option<Duration>) {
            let mut state = self.devtools_state.borrow_mut();
            let Some(trace) = &mut state.inspector.trace else {
                return;
            };
            if !trace.awaits_frame() {
                return;
            }
            let now = Instant::now();
            let laid_out = draw.and_then(|draw| now.checked_sub(draw)).unwrap_or(now);
            trace.laid_out(laid_out, layout);
            if let Some(draw) = draw {
                trace.painted(now, draw);
            }
            self.devtools_panel_stale = true;
        }

        /// Record the layout of an app that is only painted when it is captured.
        pub(crate) fn trace_off_screen_frame(&mut self, layout: Duration) {
            self.trace_frame(layout, None);
            if let Some(trace) = &mut self.devtools_state.borrow_mut().inspector.trace
                && trace.awaits_frame()
            {
                trace.settled();
                self.devtools_panel_refresh_now = true;
            }
        }
    }
}

#[cfg(not(feature = "devtools"))]
mod off {
    use super::AppInput;
    use crate::app::runner::key_dispatch::KeyHandler;
    use crate::app::runner::{AppRunner, DirtyTracker};
    use crate::core::component::Component;
    use crate::core::event::{KeyEvent, MouseEvent};
    use crate::core::node::NodeId;

    pub(crate) enum PendingTrace {}

    impl<C: Component> AppRunner<C> {
        pub(crate) fn picking(&self) -> bool {
            false
        }

        pub(crate) fn pick_mouse(&mut self, _mouse: MouseEvent) -> bool {
            false
        }

        pub(crate) fn pick_key(&mut self, _key: &KeyEvent, _dirty: &mut DirtyTracker) -> bool {
            false
        }

        pub(crate) fn devtools_has_pointer(&self, _mouse: MouseEvent) -> bool {
            false
        }

        pub(crate) fn trace_input(&mut self, _input: AppInput<'_>) -> Option<PendingTrace> {
            None
        }

        pub(crate) fn finish_key_trace(
            &mut self,
            _pending: Option<PendingTrace>,
            _handler: KeyHandler,
            _dirty: bool,
        ) {
        }

        pub(crate) fn finish_target_trace(&mut self, _pending: Option<PendingTrace>, _taken: bool) {
        }

        pub(crate) fn finish_wheel_trace(
            &mut self,
            _pending: Option<PendingTrace>,
            _scrolled: Option<NodeId>,
            _dirty: bool,
        ) {
        }
    }
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::{Arc, Barrier};
    use std::time::Duration;

    use crate::core::component::{Component, Context, KeyUpdate, Update};
    use crate::core::element::{Element, IntoElement};
    use crate::core::event::{KeyCode, KeyEvent, KeyMods, MouseButton, MouseEvent, MouseKind};
    use crate::devtools::inspect::Inspection;
    use crate::devtools::trace::{InputTrace, StepKind};
    use crate::style::{Length, Rect};
    use crate::test_backend::TestBackend;
    use crate::widgets::{Button, Input, Modal, ScrollView, Table, TableRow, VStack, ZStack};

    /// Everything the app was given.
    type Heard = Rc<RefCell<Vec<String>>>;

    struct Users {
        heard: Heard,
        /// Lets the save command answer.
        saved: Arc<Barrier>,
    }

    #[derive(Clone, Debug)]
    enum Msg {
        Picked,
        Save,
        Saved,
        Typed,
        Close,
    }

    impl Component for Users {
        type Message = Msg;
        type Properties = ();
        type State = bool;

        fn create_state(&self, _props: &()) -> bool {
            true
        }

        fn on_key(&mut self, key: KeyEvent, _ctx: &mut Context<Self>) -> KeyUpdate {
            self.heard.borrow_mut().push(key.to_string());
            KeyUpdate::unhandled(Update::none())
        }

        fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
            self.heard.borrow_mut().push(format!("{msg:?}"));
            match msg {
                Msg::Close => ctx.state = false,
                Msg::Save => {
                    let saved = Arc::clone(&self.saved);
                    return Update::command_only(ctx.link().command(move |link| {
                        saved.wait();
                        link.send(Msg::Saved);
                    }));
                }
                Msg::Picked | Msg::Saved | Msg::Typed => {}
            }
            Update::full()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            let table = Table::new()
                .rows((0..20).map(|row| TableRow::new([format!("user {row}")])))
                .on_select(ctx.link().callback(|_| Msg::Picked))
                .height(Length::Px(20))
                .key("users")
                .automation_id("users");
            let page = VStack::new()
                .child(
                    Button::new("Save")
                        .on_click(ctx.link().callback(|_| Msg::Save))
                        .key("save")
                        .automation_id("save"),
                )
                .child(ScrollView::new().height(Length::Flex(1)).child(table))
                .child(
                    Input::new("")
                        .on_change(ctx.link().callback(|_| Msg::Typed))
                        .key("name"),
                );
            let mut root = ZStack::new().child(page);
            if ctx.state {
                root = root.child(
                    Modal::new()
                        .width(Length::Px(20))
                        .height(Length::Px(6))
                        .on_close(ctx.link().callback(|_| Msg::Close))
                        .key("confirm"),
                );
            }
            root.into()
        }
    }

    fn screen(h: u16) -> Rect {
        Rect {
            x: 0,
            y: 0,
            w: 60,
            h,
        }
    }

    fn users() -> (TestBackend<Users>, Heard) {
        let heard = Heard::default();
        let component = Users {
            heard: Rc::clone(&heard),
            saved: Arc::new(Barrier::new(2)),
        };
        (TestBackend::new_with_viewport(component, screen(40)), heard)
    }

    fn inspect_key() -> KeyEvent {
        KeyEvent::new(
            KeyCode::F(12),
            KeyMods {
                shift: true,
                ..KeyMods::NONE
            },
        )
    }

    fn mouse(kind: MouseKind, x: u16, y: u16) -> MouseEvent {
        MouseEvent {
            x,
            y,
            kind,
            mods: KeyMods::NONE,
        }
    }

    fn click(backend: &mut TestBackend<Users>, x: u16, y: u16) {
        for kind in [
            MouseKind::Moved,
            MouseKind::Down(MouseButton::Left),
            MouseKind::Up(MouseButton::Left),
        ] {
            backend.send_mouse(mouse(kind, x, y)).unwrap();
        }
    }

    fn found(backend: &TestBackend<Users>) -> Inspection {
        let state = backend.runner.devtools_state.borrow();
        state.inspector.found.clone().expect("a widget is shown")
    }

    fn trace(backend: &TestBackend<Users>) -> InputTrace {
        let state = backend.runner.devtools_state.borrow();
        state.inspector.trace.clone().expect("the input was traced")
    }

    fn screen_text(backend: &mut TestBackend<Users>) -> String {
        backend.capture_frame().to_fixed_grid_lines().join("\n")
    }

    #[test]
    fn a_chosen_cell_follows_from_the_modal_to_the_clipped_table_and_past_it() {
        let (mut backend, heard) = users();
        let focused = backend.focused();
        backend.send_key(inspect_key()).unwrap();
        click(&mut backend, 30, 18);

        let modal = found(&backend);
        assert_eq!(modal.widget(), "Modal \"confirm\"");
        let overlay = modal.overlay.expect("the modal is an overlay");
        assert!(overlay.blocks_pointer);
        assert_eq!(overlay.beneath.as_deref(), Some("Table \"users\""));
        assert_eq!(heard.borrow().as_slice(), [] as [String; 0]);
        assert_eq!(backend.focused(), focused);
        assert_eq!(
            backend.runner.highlight().map(|highlight| highlight.rect),
            Some(modal.visible),
            "the chosen widget is marked"
        );
        assert!(screen_text(&mut backend).contains("blocks Table \"users\""));

        backend.dispatch(Msg::Close).unwrap();
        backend.set_viewport(screen(22));
        backend.render();
        backend.advance(Duration::from_secs(1));
        let table = found(&backend);
        assert_eq!(table.widget(), "Table \"users\"");
        assert_eq!(table.overlay, None);
        assert_eq!(table.bounds.h, 20);
        assert_eq!(table.layout.unwrap().requested.1, Length::Px(20));
        assert_eq!(table.owner_name, "Users");
        let text = screen_text(&mut backend);
        assert!(text.contains("Layout") && text.contains("Px(20)"), "{text}");
        assert!(table.visible.h < 20, "{table:?}");
        assert!(table.clipped_by.unwrap().starts_with("ScrollView"));

        // A parent is a click on the path away, for as long as the cell stays inside it.
        let text = screen_text(&mut backend);
        let step = |line: &str| {
            line.find("ScrollView \u{203a}")
                .map(|at| line[..at].chars().count())
        };
        let (row, column) = text
            .lines()
            .enumerate()
            .find_map(|(row, line)| Some((row, step(line)?)))
            .expect("the path leads through the scroll view");
        click(&mut backend, column as u16 + 1, row as u16);
        assert_eq!(found(&backend).widget(), "ScrollView");
        assert_eq!(heard.borrow().as_slice(), ["Close"]);

        backend.set_viewport(screen(20));
        backend.render();
        assert_eq!(found(&backend).widget(), "Input \"name\"");
    }

    #[test]
    fn choosing_with_the_keyboard_keeps_keys_from_the_app_until_it_ends() {
        let (mut backend, heard) = users();
        backend.dispatch(Msg::Close).unwrap();
        backend.advance(Duration::from_secs(1));
        assert!(backend.focus_key(&"name".into()));

        let key = |code| KeyEvent::new(code, KeyMods::NONE);
        backend.send_key(inspect_key()).unwrap();
        heard.borrow_mut().clear();
        assert_eq!(found(&backend).widget(), "Input \"name\"");
        for code in [KeyCode::Char('x'), KeyCode::Up, KeyCode::Up] {
            backend.send_key(key(code)).unwrap();
        }
        assert_eq!(found(&backend).widget(), "ScrollView");
        let parent = KeyMods {
            shift: true,
            ..KeyMods::NONE
        };
        backend
            .send_key(KeyEvent::new(KeyCode::Up, parent))
            .unwrap();
        backend.send_key(key(KeyCode::Enter)).unwrap();
        let chosen = found(&backend);
        assert_eq!(chosen.widget(), "VStack");
        assert_eq!(heard.borrow().as_slice(), [] as [String; 0]);

        backend.send_key(key(KeyCode::Char('x'))).unwrap();
        assert_eq!(heard.borrow().last().unwrap(), "Typed");
        let trace = trace(&backend);
        assert_eq!(trace.event, "Character key", "what is typed stays private");
        assert_eq!(trace.handler.as_deref(), Some("Input \"name\""));
        assert_eq!(
            backend.runner.highlight().map(|highlight| highlight.rect),
            Some(chosen.visible),
            "the mark stays while the app is used"
        );

        backend.send_key(inspect_key()).unwrap();
        assert_eq!(self::trace(&backend).event, "Character key");
    }

    // The barrier lets the worker send Saved. Drain that reply before
    // attributing anything else to a later key or pointer gesture.
    fn finish_save(backend: &mut TestBackend<Users>, heard: &Heard) {
        backend.runner.core.component.saved.wait();
        backend.runner.core.wait_for_command(Duration::from_secs(5));
        backend.pump().unwrap();
        assert_eq!(heard.borrow().as_slice(), ["Save", "Saved"]);
    }

    #[test]
    fn an_input_is_followed_through_its_command_to_both_frames() {
        let (mut backend, heard) = users();
        backend.dispatch(Msg::Close).unwrap();
        backend.advance(Duration::from_secs(1));
        backend.send_key(inspect_key()).unwrap();
        backend
            .send_key(KeyEvent::new(KeyCode::Esc, KeyMods::NONE))
            .unwrap();
        let save = backend.rect_of_key(&"save".into()).unwrap();
        heard.borrow_mut().clear();
        click(&mut backend, save.x as u16 + 1, save.y as u16);
        assert_eq!(heard.borrow().as_slice(), ["Save"]);
        finish_save(&mut backend, &heard);

        let trace = trace(&backend);
        assert_eq!(trace.target.as_deref(), Some("Button \"save\""));
        assert_eq!(trace.handler, trace.target);
        let users = || Arc::from("Users");
        let kinds: Vec<_> = trace.steps.iter().map(|step| step.kind.clone()).collect();
        assert_eq!(
            kinds,
            [
                StepKind::Dispatch,
                StepKind::Update(users()),
                StepKind::Layout,
                StepKind::Command(users()),
                StepKind::Update(users()),
                StepKind::Layout,
            ],
        );
        assert!(!trace.awaits_frame());

        let text = screen_text(&mut backend);
        let step = text.lines().find(|line| line.contains("Users command"));
        assert!(step.is_some_and(|line| line.contains("ms")), "{text}");

        // Leaving the tab ends it.
        backend
            .send_key(KeyEvent::new(KeyCode::F(12), KeyMods::NONE))
            .unwrap();
        click(&mut backend, 30, 5);
        assert_eq!(heard.borrow().last().unwrap(), "Picked");
        let state = backend.runner.devtools_state.borrow();
        assert_eq!(state.inspector.trace, None);
    }

    #[test]
    fn the_panel_grows_for_a_trace_after_the_release_and_follows_its_border() {
        let (mut backend, _) = users();
        backend.dispatch(Msg::Close).unwrap();
        backend.advance(Duration::from_secs(1));
        backend.send_key(inspect_key()).unwrap();
        backend
            .send_key(KeyEvent::new(KeyCode::Esc, KeyMods::NONE))
            .unwrap();
        let height = |backend: &TestBackend<Users>| backend.runner.devtools_panel_rect().unwrap().h;
        let mouse = |kind, y| MouseEvent {
            kind,
            x: 30,
            y,
            mods: KeyMods::NONE,
        };
        let left = MouseButton::Left;

        let idle = height(&backend);
        backend.send_mouse(mouse(MouseKind::Down(left), 5)).unwrap();
        backend.render();
        assert_eq!(
            height(&backend),
            idle,
            "the release must not meet the panel"
        );
        backend.send_mouse(mouse(MouseKind::Up(left), 5)).unwrap();
        backend.render();
        let fitted = height(&backend);
        assert!(fitted > idle);

        let traced = trace(&backend);
        let border = 40 - fitted;
        for kind in [
            MouseKind::Down(left),
            MouseKind::Drag(left),
            MouseKind::Up(left),
        ] {
            let y = if kind == MouseKind::Down(left) {
                border
            } else {
                border - 6
            };
            backend.send_mouse(mouse(kind, y)).unwrap();
            backend.render();
        }
        assert_eq!(height(&backend), fitted + 6);
        assert_eq!(trace(&backend), traced, "the app got none of the drag");

        click(&mut backend, 30, border - 6);
        backend.render();
        assert_eq!(height(&backend), fitted);
    }

    #[cfg(feature = "ui-snapshot-json")]
    fn ask<C: Component>(
        backend: &mut TestBackend<C>,
        command: &str,
        time: Duration,
    ) -> serde_json::Value {
        use crate::app::runner::control::{ControlReply, ControlRequest};
        let (reply, answer) = std::sync::mpsc::channel();
        backend.runner.handle_control(ControlRequest {
            id: "test".into(),
            command: command.into(),
            deadline: std::time::Instant::now() + time,
            cancelled: Default::default(),
            reply,
        });
        match answer.recv().unwrap() {
            ControlReply::Ok(payload) => serde_json::from_slice(&payload).unwrap(),
            ControlReply::Err { code, message } => serde_json::json!({ code: message }),
        }
    }

    #[cfg(feature = "ui-snapshot-json")]
    #[test]
    fn a_client_is_told_which_open_popup_takes_the_click() {
        use crate::callback::Callback;
        use crate::widgets::{Popover, Text};

        struct Menu;
        impl Component for Menu {
            type Message = ();
            type Properties = ();
            type State = ();

            fn create_state(&self, _: &()) {}

            fn update(&mut self, (): (), _: &mut Context<Self>) -> Update {
                Update::none()
            }

            fn view(&self, _: &Context<Self>) -> Element {
                let button = |id: &'static str| {
                    let button = Button::new(id).on_click(Callback::new(|_| ()));
                    button.key(id).automation_id(id)
                };
                let popover = Popover::new()
                    .trigger(button("open"))
                    .content(Text::new("Options"))
                    .open(true)
                    .on_close(Callback::new(|()| ()));
                VStack::new()
                    .child(popover)
                    .child(ScrollView::new().height(Length::Px(10)))
                    .child(button("other"))
                    .into()
            }
        }

        let mut backend = TestBackend::new_with_viewport(Menu, screen(24));
        backend.render();
        let time = Duration::from_secs(5);
        let other = ask(&mut backend, "inspect #other", time);
        assert_eq!(other["covered_by"], "Popover", "{other}");
        let trigger = ask(&mut backend, "inspect #open", time);
        assert!(trigger["covered_by"].is_null(), "{trigger}");
    }

    #[cfg(feature = "ui-snapshot-json")]
    #[test]
    fn a_client_inspects_and_traces_with_the_panel_closed() {
        let (mut backend, heard) = users();
        backend.set_viewport(screen(24));
        backend.render();
        let time = Duration::from_secs(5);

        let table = ask(&mut backend, "inspect #users", time);
        assert_eq!(table["widget"], "Table \"users\"");
        assert_eq!(table["layout"]["height"], "Px(20)");
        assert_eq!(table["owner"], "Users");
        assert!(table["view_profile"].is_null());
        assert_eq!(table["covered_by"], "Modal \"confirm\"");
        let cell = ask(&mut backend, "inspect 30,11", time);
        assert_eq!(cell["overlay"]["beneath"], "Table \"users\"");
        let missing = ask(&mut backend, "inspect #nobody", time);
        assert!(missing["TARGET_ERROR"].is_string(), "{missing}");

        backend.dispatch(Msg::Close).unwrap();
        backend.advance(Duration::from_secs(1));
        let table = ask(&mut backend, "inspect #users", time);
        assert!(table["covered_by"].is_null(), "{table}");

        let saved = Arc::clone(&backend.runner.core.component.saved);
        let answer = {
            let saved = Arc::clone(&saved);
            std::thread::spawn(move || saved.wait())
        };
        let trace = ask(&mut backend, "trace click:#save", time);
        answer.join().unwrap();
        assert_eq!(heard.borrow().as_slice(), ["Close", "Save", "Saved"]);
        assert_eq!(trace["handler"], "Button \"save\"");
        assert_eq!(trace["finished"], true);
        let steps: Vec<_> = trace["steps"].as_array().unwrap().iter().collect();
        let steps: Vec<_> = steps.iter().map(|step| step["step"].as_str()).collect();
        // A command that answers at once shares its frame with the click.
        assert_eq!(steps.first(), Some(&Some("dispatch")));
        assert_eq!(steps.last(), Some(&Some("layout")));
        assert!(steps.contains(&Some("command")), "{trace}");

        // A command that takes longer than the request is reported as it stands.
        let slow = ask(
            &mut backend,
            "trace click:#save",
            Duration::from_millis(150),
        );
        assert_eq!(slow["finished"], false);
        // It does not hold up what another input led to.
        let other = ask(&mut backend, "trace click:30,5", time);
        assert_eq!(other["finished"], true, "{other}");
        saved.wait();

        assert!(!backend.runner.devtools_state.borrow().visible);
        assert_eq!(backend.runner.devtools_state.borrow().inspector.trace, None);
    }

    #[test]
    fn a_press_and_its_release_go_to_the_same_side_when_choosing_begins_or_ends() {
        let (mut backend, heard) = users();
        backend.dispatch(Msg::Close).unwrap();
        backend.advance(Duration::from_secs(1));
        backend.render();
        heard.borrow_mut().clear();
        let left = MouseButton::Left;
        let save = backend.rect_of_key(&"save".into()).unwrap();
        let (x, y) = (save.x as u16 + 1, save.y as u16);

        // Pressed in the app before choosing began: the release follows it there.
        backend
            .send_mouse(mouse(MouseKind::Down(left), x, y))
            .unwrap();
        // Opening the panel keeps the widgets, or there would be no button left to click.
        backend.send_key(inspect_key()).unwrap();
        heard.borrow_mut().clear();
        backend
            .send_mouse(mouse(MouseKind::Up(left), x, y))
            .unwrap();
        assert_eq!(heard.borrow().as_slice(), ["Save"]);
        finish_save(&mut backend, &heard);
        assert!(backend.runner.picking());
        heard.borrow_mut().clear();

        // Pressed to choose: a wheel tick in between does not hand the release to the app.
        backend
            .send_mouse(mouse(MouseKind::Down(left), x, y))
            .unwrap();
        backend
            .send_mouse(mouse(MouseKind::ScrollDown, x, y))
            .unwrap();
        assert!(
            backend
                .runner
                .devtools_state
                .borrow()
                .inspector
                .holds_pointer
                .is_some()
        );
        backend
            .send_mouse(mouse(MouseKind::Up(left), x, y))
            .unwrap();
        assert!(!heard.borrow().iter().any(|msg| msg == "Save"));
        let held = backend
            .runner
            .devtools_state
            .borrow()
            .inspector
            .holds_pointer;
        assert_eq!(held, None);

        // The keys that leave DevTools are its own, release included.
        backend.send_key(inspect_key()).unwrap();
        heard.borrow_mut().clear();
        let hide = KeyEvent::new(KeyCode::F(12), KeyMods::NONE);
        backend.send_key(hide).unwrap();
        assert!(!backend.runner.devtools_state.borrow().visible);
        let mut release = hide;
        release.kind = crate::core::event::KeyEventKind::Release;
        assert!(
            backend
                .runner
                .pick_key(&release, &mut crate::app::runner::DirtyTracker::default())
        );
        assert_eq!(heard.borrow().as_slice(), [] as [String; 0]);
    }
}
