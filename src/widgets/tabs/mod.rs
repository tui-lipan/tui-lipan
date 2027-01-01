//! Tabs widget.

mod layout;
mod node;
mod reconcile;

pub use layout::measure_tabs;
pub use node::TabsNode;
pub use reconcile::reconcile_tabs;

use super::item_ids::ItemIds;
use crate::ItemId;
use std::sync::Arc;

use crate::callback::{Callback, KeyHandler};
use crate::core::element::{Element, ElementKind};
use crate::core::event::MouseEvent;
use crate::style::{BorderStyle, Length, Padding, Style, StyleSlot};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Tab overflow policy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TabsOverflow {
    /// Current behavior: greedily pack tabs from the start.
    #[default]
    Clip,
    /// Keep all tabs visible by allocating per-tab budgets and ellipsizing labels.
    Ellipsis,
}

/// A tab change event.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct TabsEvent {
    /// Active tab index.
    pub index: usize,
}

/// A selection, action, close or context-menu request for an identified tab.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct TabIdEvent {
    /// Unique item identity in the strip.
    pub id: ItemId,
    /// Position when the interaction occurred.
    pub index: usize,
}

#[derive(Clone, Default)]
pub(super) struct TabSelection {
    pub by_index: bool,
    pub by_id: Option<Option<ItemId>>,
    pub callback: Option<Callback<TabIdEvent>>,
    pub on_context_menu: Option<Callback<(Option<TabIdEvent>, MouseEvent)>>,
    // An ID-only menu accepts blank space and uniquely identified tabs.
    pub menu_ids: Option<ItemIds>,
}

impl TabSelection {
    // Keep an empty-strip hit distinct from a tab lacking a unique ID.
    pub fn bind_context_menu(
        &mut self,
        callback: &mut Option<Callback<(Option<usize>, MouseEvent)>>,
        ids: &ItemIds,
    ) {
        let Some(identified) = self.on_context_menu.take() else {
            return;
        };
        let legacy = callback.take();
        if legacy.is_none() {
            self.menu_ids = Some(ids.clone());
        }
        let ids = ids.clone();
        *callback = Some(Callback::new(move |(target, mouse)| {
            if let Some(cb) = &legacy {
                cb.emit((target, mouse));
            }
            let tab = match target {
                Some(index) => {
                    let Some(id) = ids.get(index) else { return };
                    Some(TabIdEvent {
                        index,
                        id: id.clone(),
                    })
                }
                None => None,
            };
            identified.emit((tab, mouse));
        }));
    }

    pub fn resolve(&self, index: Option<usize>, ids: &ItemIds, len: usize) -> Option<usize> {
        if let Some(id) = &self.by_id {
            if self.by_index {
                crate::debug::internal_log!("[tui-lipan] selected_id overrides selected");
            }
            return ids.index(id.as_ref()?);
        }
        Some(index?.min(len.checked_sub(1)?))
    }
}

// Adapt once at conversion so mouse, keyboard and both drag modes share event routing.
pub(super) fn with_identity<E: 'static, I: 'static>(
    legacy: Option<Callback<E>>,
    identified: Option<Callback<I>>,
    ids: ItemIds,
    index: fn(&E) -> usize,
    map: fn(&E, ItemId) -> I,
) -> Option<Callback<E>> {
    let Some(identified) = identified else {
        return legacy;
    };
    Some(Callback::new(move |event| {
        if let Some(id) = ids.get(index(&event)) {
            identified.emit(map(&event, id.clone()));
        }
        if let Some(cb) = &legacy {
            cb.emit(event);
        }
    }))
}

/// A tab title.
#[derive(Clone, Debug)]
pub struct Tab {
    pub(crate) id: Option<ItemId>,
    pub(crate) disabled: bool,
    pub(crate) label: Arc<str>,
    pub(crate) style: Style,
    pub(crate) capped: bool,
    pub(crate) pointer_shape: Option<crate::PointerShape>,
    pub(crate) effects: Vec<crate::style::VisualEffect>,
}

impl Tab {
    /// Create a new tab.
    pub fn new(label: impl Into<Arc<str>>) -> Self {
        Self {
            id: None,
            disabled: false,
            label: label.into(),
            style: Style::default(),
            capped: false,
            pointer_shape: None,
            effects: Vec::new(),
        }
    }

    /// Identify this item across insertion, removal and reorder within its strip.
    pub fn id(mut self, id: impl Into<ItemId>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// Keep the item visible but prevent new interactions.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub(crate) fn selectable(&self) -> bool {
        !self.disabled
    }

    /// Set style.
    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    /// Request a mouse pointer only over this tab's visible label and padding.
    ///
    /// Divider cells and unused strip space retain the surrounding pointer. This is opt-in;
    /// registering a tab-change callback does not change the pointer.
    pub fn pointer_shape(mut self, shape: crate::PointerShape) -> Self {
        self.pointer_shape = Some(shape);
        self
    }

    /// Draw this tab's end caps even when it is neither active nor hovered.
    ///
    /// [`Tabs::caps`] normally shapes only the active and hovered tabs, because those are the two
    /// the widget knows are emphasized. A tab carrying its own background for an app-specific reason
    /// — an unsaved marker, an error state, a workspace waiting on input — is emphasized too, and
    /// without this reads as a flat colored block beside shaped peers.
    ///
    /// The remaining cap conditions still apply: the tab must be untruncated, its background must
    /// differ from the strip's (there has to be a color to fill the glyph with), and the caps must
    /// fit the padding cells they replace.
    pub fn capped(mut self, capped: bool) -> Self {
        self.capped = capped;
        self
    }

    /// Append a render-time visual post-processing effect to this tab.
    pub fn effect(mut self, effect: crate::style::VisualEffect) -> Self {
        self.effects.push(effect);
        self
    }

    /// Append a user-defined per-cell visual effect to this tab.
    ///
    /// Tabs pass the painted cell as the backdrop for effects that request it. Use an
    /// [`EffectScope`](crate::widgets::EffectScope) around the strip to capture a
    /// pre-paint backdrop.
    pub fn custom_effect(self, effect: impl crate::style::CellEffect) -> Self {
        self.effect(crate::style::VisualEffect::Custom(Arc::new(effect)))
    }

    /// Append visual effects to this tab from an iterator.
    pub fn effects<I>(mut self, effects: I) -> Self
    where
        I: IntoIterator<Item = crate::style::VisualEffect>,
    {
        self.effects.extend(effects);
        self
    }
}

impl From<&'static str> for Tab {
    fn from(value: &'static str) -> Self {
        Self::new(value)
    }
}

impl From<String> for Tab {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

impl From<Arc<str>> for Tab {
    fn from(value: Arc<str>) -> Self {
        Self::new(value)
    }
}

/// A horizontal tab bar.
#[derive(Clone)]
pub struct Tabs {
    pub(crate) tabs: Arc<[Tab]>,
    pub(crate) selected: Option<usize>,
    selection: TabSelection,
    pub(crate) style: Style,
    pub(crate) focus_style: StyleSlot,
    pub(crate) hover_style: StyleSlot,
    pub(crate) tab_hover_style: StyleSlot,
    pub(crate) active_style: StyleSlot,
    pub(crate) divider: char,
    pub(crate) caps: Option<(char, char)>,
    pub(crate) overflow: TabsOverflow,
    pub(crate) border: bool,
    pub(crate) border_style: BorderStyle,
    pub(crate) padding: Padding,
    pub(crate) width: Length,
    pub(crate) height: Length,
    pub(crate) on_select: Option<Callback<TabsEvent>>,
    pub(crate) on_click: Option<Callback<MouseEvent>>,
    pub(crate) on_context_menu: Option<Callback<(Option<usize>, crate::core::event::MouseEvent)>>,
    pub(crate) on_key: Option<KeyHandler>,
    pub(crate) disabled: bool,
    pub(crate) disabled_style: Style,
    pub(crate) focusable: bool,
    pub(crate) tab_stop: bool,
    pub(crate) on_focus: Option<Callback<()>>,
    pub(crate) on_blur: Option<Callback<()>>,
}

impl Default for Tabs {
    fn default() -> Self {
        Self {
            tabs: Arc::new([]),
            selected: Some(0),
            selection: TabSelection::default(),
            style: Style::default(),
            focus_style: StyleSlot::Inherit,
            hover_style: StyleSlot::Inherit,
            tab_hover_style: StyleSlot::Inherit,
            active_style: StyleSlot::Inherit,
            divider: '│',
            caps: None,
            overflow: TabsOverflow::Clip,
            border: false,
            border_style: BorderStyle::Plain,
            padding: Padding::default(),
            width: Length::Flex(1),
            height: Length::Auto,
            on_select: None,
            on_click: None,
            on_context_menu: None,
            on_key: None,
            disabled: false,
            disabled_style: Style::default(),
            focusable: false,
            tab_stop: true,
            on_focus: None,
            on_blur: None,
        }
    }
}

impl Tabs {
    /// Create an empty tab bar.
    pub fn new() -> Self {
        Self::default()
    }

    /// Replace tabs.
    pub fn tabs<I>(mut self, tabs: I) -> Self
    where
        I: IntoIterator<Item = Tab>,
    {
        self.tabs = tabs.into_iter().collect::<Vec<_>>().into();
        self
    }

    /// Set tabs from a shared slice.
    pub fn tabs_arc(mut self, tabs: Arc<[Tab]>) -> Self {
        self.tabs = tabs;
        self
    }

    /// Add a tab.
    pub fn tab(mut self, tab: impl Into<Tab>) -> Self {
        let mut tabs = self.tabs.to_vec();
        tabs.push(tab.into());
        self.tabs = tabs.into();
        self
    }

    /// Set selected tab index.
    ///
    /// Pass `None` for no highlighted tab. Bare integers still work via
    /// `From<T> for Option<T>` (`tabs.selected(0)`).
    pub fn selected(mut self, selected: impl Into<Option<usize>>) -> Self {
        self.selection.by_index = true;
        self.selected = selected.into();
        self
    }

    /// Control by ID, including explicit `None`. Takes precedence over `selected`.
    pub fn selected_id(mut self, id: impl Into<Option<ItemId>>) -> Self {
        self.selection.by_id = Some(id.into());
        self
    }

    /// Report a selection request with the item's unique ID and current index.
    pub fn on_select_id(mut self, cb: Callback<TabIdEvent>) -> Self {
        self.selection.callback = Some(cb);
        self
    }

    /// Set base style.
    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    /// Set style when the tabs widget is focused.
    pub fn focus_style(mut self, style: Style) -> Self {
        self.focus_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the active theme's focus style with additional fields.
    pub fn extend_focus_style(mut self, style: Style) -> Self {
        self.focus_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit focus style from the active theme.
    pub fn inherit_focus_style(mut self) -> Self {
        self.focus_style = StyleSlot::Inherit;
        self
    }

    /// Set the focus style slot directly.
    pub fn focus_style_slot(mut self, slot: StyleSlot) -> Self {
        self.focus_style = slot;
        self
    }

    /// Set style when tabs widget is hovered.
    pub fn hover_style(mut self, style: Style) -> Self {
        self.hover_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the active theme's hover style with additional fields.
    pub fn extend_hover_style(mut self, style: Style) -> Self {
        self.hover_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit hover style from the active theme.
    pub fn inherit_hover_style(mut self) -> Self {
        self.hover_style = StyleSlot::Inherit;
        self
    }

    /// Set the hover style slot directly.
    pub fn hover_style_slot(mut self, slot: StyleSlot) -> Self {
        self.hover_style = slot;
        self
    }

    /// Set style for hovered tab.
    pub fn tab_hover_style(mut self, style: Style) -> Self {
        self.tab_hover_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the active theme's tab hover style with additional fields.
    pub fn extend_tab_hover_style(mut self, style: Style) -> Self {
        self.tab_hover_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit tab hover style from the active theme.
    pub fn inherit_tab_hover_style(mut self) -> Self {
        self.tab_hover_style = StyleSlot::Inherit;
        self
    }

    /// Set the tab hover style slot directly.
    pub fn tab_hover_style_slot(mut self, slot: StyleSlot) -> Self {
        self.tab_hover_style = slot;
        self
    }

    /// Set active tab style.
    pub fn active_style(mut self, style: Style) -> Self {
        self.active_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the active theme's active-tab style with additional fields.
    pub fn extend_active_style(mut self, style: Style) -> Self {
        self.active_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit active-tab style from the active theme.
    pub fn inherit_active_style(mut self) -> Self {
        self.active_style = StyleSlot::Inherit;
        self
    }

    /// Set the active-tab style slot directly.
    pub fn active_style_slot(mut self, slot: StyleSlot) -> Self {
        self.active_style = slot;
        self
    }

    /// Set divider character.
    pub fn divider(mut self, ch: char) -> Self {
        self.divider = ch;
        self
    }

    /// Set the `(left, right)` end-cap glyphs drawn around the active and hovered tabs.
    ///
    /// Each cap replaces one of the tab's two padding cells, so the tab keeps its
    /// measured width and hit region. The glyphs are painted in the tab's own
    /// background color over the strip background, so the tab reads as a rounded or
    /// pointed pill (pass powerline separators for that look). `None` (the default)
    /// keeps flat space padding on every tab.
    ///
    /// A tab falls back to flat padding when it is truncated by the overflow policy,
    /// when its background matches the strip's (leaving nothing to fill the glyph
    /// with), or when either cap is not exactly one cell wide. Caps must be
    /// single-width because a wider glyph would push later tabs off the columns the
    /// widget hit-tests against.
    ///
    /// Named sets live on [`crate::widgets::CapStyle`]: `.caps(CapStyle::Round.chars())`
    /// for pills, `Arrow` for chevrons, `Half` for font-safe half-blocks. `Padded`
    /// is `None`.
    pub fn caps(mut self, caps: Option<(char, char)>) -> Self {
        self.caps = caps;
        self
    }

    /// Set overflow policy.
    pub fn overflow(mut self, overflow: TabsOverflow) -> Self {
        self.overflow = overflow;
        self
    }

    /// Draw a border.
    pub fn border(mut self, border: bool) -> Self {
        self.border = border;
        self
    }

    /// Set border style.
    pub fn border_style(mut self, border_style: BorderStyle) -> Self {
        self.border_style = border_style;
        self
    }

    /// Set padding.
    pub fn padding(mut self, padding: impl Into<Padding>) -> Self {
        self.padding = padding.into();
        self
    }

    /// Override requested width.
    pub fn width(mut self, width: Length) -> Self {
        self.width = width;
        self
    }

    /// Override requested height.
    pub fn height(mut self, height: Length) -> Self {
        self.height = height;
        self
    }

    /// Callback fired when the selected tab changes.
    pub fn on_select(mut self, cb: Callback<TabsEvent>) -> Self {
        self.on_select = Some(cb);
        self
    }

    /// Handle a right-button press without changing selection or focus.
    /// The handler owns the full gesture. Mouse coordinates anchor an application-owned popup.
    pub fn on_context_menu(
        mut self,
        cb: Callback<(Option<usize>, crate::core::event::MouseEvent)>,
    ) -> Self {
        self.on_context_menu = Some(cb);
        self
    }

    /// Report the hit tab's unique ID and index, or `None` on empty strip space or chrome.
    /// Tabs without a unique ID only trigger the original `on_context_menu` callback.
    pub fn on_context_menu_id(mut self, cb: Callback<(Option<TabIdEvent>, MouseEvent)>) -> Self {
        self.selection.on_context_menu = Some(cb);
        self
    }

    /// Set on-click handler.
    pub fn on_click(mut self, cb: Callback<MouseEvent>) -> Self {
        self.on_click = Some(cb);
        self
    }

    /// Set on-key handler.
    pub fn on_key(mut self, handler: KeyHandler) -> Self {
        self.on_key = Some(handler);
        self
    }

    /// Set disabled state.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Set disabled style.
    pub fn disabled_style(mut self, style: Style) -> Self {
        self.disabled_style = style;
        self
    }

    /// Control whether the node is focusable.
    pub fn focusable(mut self, focusable: bool) -> Self {
        self.focusable = focusable;
        self
    }

    /// Control whether the tabs participate in sequential focus navigation.
    pub fn tab_stop(mut self, tab_stop: bool) -> Self {
        self.tab_stop = tab_stop;
        self
    }

    /// Set the callback fired when the tabs receive focus.
    pub fn on_focus(mut self, cb: Callback<()>) -> Self {
        self.on_focus = Some(cb);
        self
    }

    /// Set the callback fired when the tabs lose focus.
    pub fn on_blur(mut self, cb: Callback<()>) -> Self {
        self.on_blur = Some(cb);
        self
    }

    pub(crate) fn tab_spans(
        tabs: &[Tab],
        divider: char,
        overflow: TabsOverflow,
        inner_w: usize,
    ) -> Vec<(usize, u16, u16)> {
        let budgets = tab_width_budgets(tabs, divider, inner_w, overflow);
        let mut used = 0usize;
        let mut spans = Vec::with_capacity(tabs.len());

        for (i, tab) in tabs.iter().enumerate() {
            if used >= inner_w {
                break;
            }
            let remaining = budgets.as_ref().map_or_else(
                || inner_w.saturating_sub(used).min(u16::MAX as usize),
                |budgets| budgets.get(i).copied().unwrap_or(0) as usize,
            );
            let tab_width = tab_segment_width(tab.label.as_ref(), remaining);
            spans.push((
                i,
                u16::try_from(used).unwrap_or(u16::MAX),
                u16::try_from(tab_width).unwrap_or(u16::MAX),
            ));
            used = used.saturating_add(tab_width);
            if used >= inner_w {
                break;
            }
            if i + 1 < tabs.len() {
                let remaining = inner_w.saturating_sub(used);
                used = used.saturating_add(tab_divider_width(divider, remaining));
            }
        }
        spans
    }

    pub(crate) fn index_at_col(
        tabs: &[Tab],
        divider: char,
        overflow: TabsOverflow,
        inner_w: usize,
        col: usize,
    ) -> Option<usize> {
        let budgets = tab_width_budgets(tabs, divider, inner_w, overflow);
        let mut used = 0usize;

        for (i, tab) in tabs.iter().enumerate() {
            if used >= inner_w {
                break;
            }

            let remaining = budgets.as_ref().map_or_else(
                || inner_w.saturating_sub(used).min(u16::MAX as usize),
                |budgets| budgets.get(i).copied().unwrap_or(0) as usize,
            );
            let tab_width = tab_segment_width(tab.label.as_ref(), remaining);
            if col < used.saturating_add(tab_width) {
                return Some(i);
            }
            used = used.saturating_add(tab_width);

            if used >= inner_w {
                break;
            }

            if i + 1 < tabs.len() {
                let remaining = inner_w.saturating_sub(used);
                let divider_width = tab_divider_width(divider, remaining);
                if col < used.saturating_add(divider_width) {
                    return None;
                }
                used = used.saturating_add(divider_width);
            }
        }

        None
    }
}

impl From<Tabs> for Element {
    fn from(mut value: Tabs) -> Self {
        let ids = ItemIds::new(value.tabs.iter().map(|tab| tab.id.as_ref()));
        value.selected = value
            .selection
            .resolve(value.selected, &ids, value.tabs.len());
        if value.selection.by_id.is_some()
            && value
                .tabs
                .iter()
                .enumerate()
                .any(|(i, _)| ids.get(i).is_none())
        {
            for (i, tab) in Arc::make_mut(&mut value.tabs).iter_mut().enumerate() {
                if ids.get(i).is_none() {
                    tab.disabled = true;
                }
            }
        }
        value
            .selection
            .bind_context_menu(&mut value.on_context_menu, &ids);
        value.on_select = with_identity(
            value.on_select,
            value.selection.callback.take(),
            ids,
            |event| event.index,
            |event, id| TabIdEvent {
                index: event.index,
                id,
            },
        );

        Element::new(ElementKind::Tabs(Box::new(value)))
    }
}

impl crate::layout::hash::LayoutHash for Tabs {
    fn layout_hash(
        &self,
        hasher: &mut impl std::hash::Hasher,
        _recurse: &dyn Fn(&Element) -> Option<u64>,
    ) -> Option<()> {
        use std::hash::Hash;
        self.width.hash(hasher);
        self.height.hash(hasher);
        self.border.hash(hasher);
        self.border_style.hash(hasher);
        self.padding.hash(hasher);
        self.tabs.len().hash(hasher);
        for tab in self.tabs.iter() {
            tab.label.hash(hasher);
            tab.effects.hash(hasher);
        }
        self.selected.hash(hasher);
        self.divider.hash(hasher);
        self.overflow.hash(hasher);
        Some(())
    }
}

/// Return rendered width budget per tab for the given available width.
///
/// For `TabsOverflow::Clip`, returns `None` so callers keep the greedy path.
pub(crate) fn tab_width_budgets(
    tabs: &[Tab],
    divider: char,
    max_w: usize,
    overflow: TabsOverflow,
) -> Option<Vec<u16>> {
    if overflow == TabsOverflow::Clip {
        return None;
    }

    if tabs.is_empty() {
        return Some(Vec::new());
    }

    let n = tabs.len();
    let div_w = UnicodeWidthChar::width(divider).unwrap_or(1);
    let divider_budget = div_w.saturating_mul(n.saturating_sub(1));
    let usable = max_w.saturating_sub(divider_budget);

    let nat: Vec<usize> = tabs
        .iter()
        .map(|tab| UnicodeWidthStr::width(tab.label.as_ref()).saturating_add(2))
        .collect();
    let nat_sum = nat.iter().copied().sum::<usize>();
    if nat_sum <= usable {
        return Some(
            nat.into_iter()
                .map(|w| w.min(u16::MAX as usize) as u16)
                .collect(),
        );
    }

    const MIN_TAB_CELLS: usize = 3;
    let min_total = MIN_TAB_CELLS.saturating_mul(n);
    if usable < min_total {
        let each = (usable / n).max(1).min(u16::MAX as usize) as u16;
        return Some(vec![each; n]);
    }

    let mut alloc = vec![MIN_TAB_CELLS; n];
    let mut caps: Vec<usize> = nat
        .iter()
        .map(|&w| w.saturating_sub(MIN_TAB_CELLS))
        .collect();
    let mut extra = usable.saturating_sub(min_total);

    let pass1 = allocate_proportional(&caps, &nat, extra);
    for i in 0..n {
        alloc[i] = alloc[i].saturating_add(pass1[i]);
        caps[i] = caps[i].saturating_sub(pass1[i]);
    }
    extra = extra.saturating_sub(pass1.iter().copied().sum::<usize>());

    if extra > 0 {
        let pass2 = allocate_proportional(&caps, &nat, extra);
        for i in 0..n {
            alloc[i] = alloc[i].saturating_add(pass2[i]);
        }
    }

    Some(
        alloc
            .into_iter()
            .map(|w| w.min(u16::MAX as usize) as u16)
            .collect(),
    )
}

fn allocate_proportional(caps: &[usize], weights: &[usize], budget: usize) -> Vec<usize> {
    let n = caps.len();
    if budget == 0 || n == 0 {
        return vec![0; n];
    }

    let active_weight_sum = caps
        .iter()
        .zip(weights.iter())
        .filter(|(cap, _)| **cap > 0)
        .map(|(_, w)| *w)
        .sum::<usize>();
    if active_weight_sum == 0 {
        return vec![0; n];
    }

    let mut out = vec![0usize; n];
    let mut fracs = Vec::with_capacity(n);

    for i in 0..n {
        if caps[i] == 0 {
            fracs.push((i, -1.0_f64));
            continue;
        }

        let exact = (budget as f64) * (weights[i] as f64) / (active_weight_sum as f64);
        let grant = (exact.floor() as usize).min(caps[i]);
        out[i] = grant;
        fracs.push((i, exact - (grant as f64)));
    }

    let mut leftover = budget
        .saturating_sub(out.iter().copied().sum::<usize>())
        .min(caps.iter().copied().sum::<usize>());

    fracs.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    while leftover > 0 {
        let mut progressed = false;
        for (idx, _) in &fracs {
            if leftover == 0 {
                break;
            }
            if out[*idx] < caps[*idx] {
                out[*idx] += 1;
                leftover -= 1;
                progressed = true;
            }
        }
        if !progressed {
            break;
        }
    }

    out
}

/// Width of the segment rendered from one tab label, without allocating its text.
pub(crate) fn tab_segment_width(label: &str, max_w: usize) -> usize {
    let full_w = UnicodeWidthStr::width(label).saturating_add(2);
    if full_w <= max_w {
        return full_w;
    }
    if max_w == 0 {
        return 0;
    }

    let ellipsis_w = UnicodeWidthChar::width('…').unwrap_or(1).max(1);
    if max_w <= ellipsis_w {
        return ellipsis_w;
    }

    let target = max_w.saturating_sub(ellipsis_w);
    let mut consumed: usize = 1; // The leading padding cell always fits because target is non-zero.
    let mut label_end = 0;
    let mut label_complete = true;
    for (offset, ch) in label.char_indices() {
        let char_w = crate::utils::text::char_visual_width(ch, None);
        if consumed.saturating_add(char_w) > target {
            label_complete = false;
            break;
        }
        consumed = consumed.saturating_add(char_w);
        label_end = offset.saturating_add(ch.len_utf8());
    }

    let trailing_padding = label_complete && consumed < target;
    1usize
        .saturating_add(UnicodeWidthStr::width(&label[..label_end]))
        .saturating_add(usize::from(trailing_padding))
        .saturating_add(ellipsis_w)
}

pub(crate) fn tab_divider_width(divider: char, max_w: usize) -> usize {
    let divider_w = UnicodeWidthChar::width(divider).unwrap_or(1);
    if divider_w <= max_w {
        return divider_w;
    }
    if max_w == 0 {
        return 0;
    }
    UnicodeWidthChar::width('…').unwrap_or(1).max(1)
}

#[cfg(test)]
mod tests {
    use super::{Tab, Tabs, TabsOverflow, tab_divider_width, tab_segment_width, tab_width_budgets};
    use unicode_width::UnicodeWidthStr;

    fn mk_tabs(labels: &[&str]) -> Vec<Tab> {
        labels.iter().map(|l| Tab::new(*l)).collect()
    }

    #[test]
    fn index_at_col_rejects_divider_cells_for_clip_and_ellipsis() {
        let tabs = mk_tabs(&["a", "b"]);

        // Each tab is three cells wide; the wide divider occupies columns 3 and 4.
        assert_eq!(
            Tabs::index_at_col(&tabs, '好', TabsOverflow::Clip, 8, 2),
            Some(0)
        );
        assert_eq!(
            Tabs::index_at_col(&tabs, '好', TabsOverflow::Clip, 8, 3),
            None
        );
        assert_eq!(
            Tabs::index_at_col(&tabs, '好', TabsOverflow::Clip, 8, 4),
            None
        );
        assert_eq!(
            Tabs::index_at_col(&tabs, '好', TabsOverflow::Clip, 8, 5),
            Some(1)
        );

        // With ellipsis budgets below the minimum tab width, the clipped divider remains inert.
        let tabs = mk_tabs(&["a", "b", "c"]);
        assert_eq!(
            Tabs::index_at_col(&tabs, '好', TabsOverflow::Ellipsis, 5, 0),
            Some(0)
        );
        assert_eq!(
            Tabs::index_at_col(&tabs, '好', TabsOverflow::Ellipsis, 5, 1),
            None
        );
        assert_eq!(
            Tabs::index_at_col(&tabs, '好', TabsOverflow::Ellipsis, 5, 2),
            None
        );
        assert_eq!(
            Tabs::index_at_col(&tabs, '好', TabsOverflow::Ellipsis, 5, 3),
            Some(1)
        );
        assert_eq!(
            Tabs::index_at_col(&tabs, '好', TabsOverflow::Ellipsis, 5, 4),
            None
        );
    }

    #[test]
    fn index_at_col_uses_actual_width_of_wide_segments() {
        let tabs = mk_tabs(&["你", "b"]);

        // Clip truncates the wide label to " …", leaving the divider at column 2.
        assert_eq!(
            Tabs::index_at_col(&tabs, '|', TabsOverflow::Clip, 3, 1),
            Some(0)
        );
        assert_eq!(
            Tabs::index_at_col(&tabs, '|', TabsOverflow::Clip, 3, 2),
            None
        );

        let tabs = mk_tabs(&["你好", "你好"]);

        // The first budget is five cells, but " 你好 " truncates to " 你…" at four cells.
        // The rendered divider is therefore at column 4, not at the nominal budget boundary 5.
        assert_eq!(
            Tabs::index_at_col(&tabs, '|', TabsOverflow::Ellipsis, 10, 4),
            None
        );
        assert_eq!(
            Tabs::index_at_col(&tabs, '|', TabsOverflow::Ellipsis, 10, 5),
            Some(1)
        );
    }

    #[test]
    fn allocation_free_segment_widths_match_materialized_truncation() {
        for label in ["a", "你", "你好", "e\u{301}", "👩‍💻"] {
            for width in 0..=8 {
                let full = format!(" {label} ");
                let rendered = crate::utils::text::truncate_end_with_ellipsis(&full, width);
                assert_eq!(
                    tab_segment_width(label, width),
                    UnicodeWidthStr::width(rendered.as_ref()),
                    "segment width mismatch for {label:?} at width {width}"
                );
            }
        }

        for divider in ['|', '好', '\u{301}'] {
            let text = divider.to_string();
            for width in 0..=3 {
                let rendered = crate::utils::text::truncate_end_with_ellipsis(&text, width);
                assert_eq!(
                    tab_divider_width(divider, width),
                    UnicodeWidthStr::width(rendered.as_ref()),
                    "divider width mismatch for {divider:?} at width {width}"
                );
            }
        }
    }

    #[test]
    fn budgets_equal_labels_exact_fit_under_and_over() {
        let tabs = mk_tabs(&["aa", "bb", "cc"]);

        assert_eq!(
            tab_width_budgets(&tabs, '|', 14, TabsOverflow::Ellipsis),
            Some(vec![4, 4, 4])
        );
        assert_eq!(
            tab_width_budgets(&tabs, '|', 11, TabsOverflow::Ellipsis),
            Some(vec![3, 3, 3])
        );
        assert_eq!(
            tab_width_budgets(&tabs, '|', 20, TabsOverflow::Ellipsis),
            Some(vec![4, 4, 4])
        );
    }

    #[test]
    fn budgets_long_label_eats_slack_first() {
        let tabs = mk_tabs(&["x", "super-long-label", "y"]);
        let budgets = tab_width_budgets(&tabs, '|', 20, TabsOverflow::Ellipsis).unwrap();

        assert_eq!(budgets.len(), 3);
        assert_eq!(budgets[0], 3);
        assert_eq!(budgets[2], 3);
        assert!(budgets[1] > budgets[0]);
    }

    #[test]
    fn budgets_single_tab() {
        let tabs = mk_tabs(&["hello"]);
        assert_eq!(
            tab_width_budgets(&tabs, '|', 7, TabsOverflow::Ellipsis),
            Some(vec![7])
        );
        assert_eq!(
            tab_width_budgets(&tabs, '|', 3, TabsOverflow::Ellipsis),
            Some(vec![3])
        );
    }

    #[test]
    fn budgets_zero_tabs_and_zero_width() {
        let tabs = mk_tabs(&[]);
        assert_eq!(
            tab_width_budgets(&tabs, '|', 0, TabsOverflow::Ellipsis),
            Some(vec![])
        );

        let one = mk_tabs(&["a", "b", "c"]);
        assert_eq!(
            tab_width_budgets(&one, '|', 0, TabsOverflow::Ellipsis),
            Some(vec![1, 1, 1])
        );
    }

    #[test]
    fn budgets_with_wide_divider() {
        let tabs = mk_tabs(&["aa", "bb"]);
        // Divider '好' has width 2, so max_w=8 leaves usable=6.
        assert_eq!(
            tab_width_budgets(&tabs, '好', 8, TabsOverflow::Ellipsis),
            Some(vec![3, 3])
        );
    }

    #[test]
    fn tabs_arc_preserves_shared_slice() {
        use super::Tabs;
        use std::sync::Arc;

        let tabs: Arc<[Tab]> = Arc::from([Tab::new("one"), Tab::new("two")]);
        let bar = Tabs::new().tabs_arc(Arc::clone(&tabs));
        assert!(Arc::ptr_eq(&bar.tabs, &tabs));
    }
}
