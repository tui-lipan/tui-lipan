//! Breadcrumb widget.

use std::ops::Range;
use std::sync::Arc;
use unicode_width::UnicodeWidthStr;

use crate::{Component, Context, ContextMenu, ContextMenuEntry, SemanticRole, Update};

use crate::callback::Callback;
use crate::core::element::Element;
use crate::core::event::MouseEvent;
use crate::style::{Align, Justify, Length, Padding, Style, StyleSlot};
use crate::widgets::{Button, HStack, Text};

/// A breadcrumb navigation widget.
#[derive(Clone)]
pub struct Breadcrumb {
    segments: Vec<Arc<str>>,
    overflow_width: Option<u16>,
    separator: Arc<str>,
    gap: u16,
    width: Length,
    height: Length,
    padding: Padding,
    align: Align,
    justify: Justify,
    style: Style,
    active: Option<usize>,
    on_select: Option<Callback<usize>>,
    active_style: Style,
    inactive_style: Style,
    hover_style: StyleSlot,
    separator_style: Style,
}

impl Default for Breadcrumb {
    fn default() -> Self {
        Self {
            segments: Vec::new(),
            overflow_width: None,
            separator: "/".into(),
            gap: 1,
            width: Length::Flex(1),
            height: Length::Auto,
            padding: Padding::default(),
            align: Align::Center,
            justify: Justify::Start,
            style: Style::default(),
            active: None,
            on_select: None,
            active_style: Style::default(),
            inactive_style: Style::default(),
            hover_style: StyleSlot::Inherit,
            separator_style: Style::default(),
        }
    }
}

impl Breadcrumb {
    /// Create a new breadcrumb.
    pub fn new() -> Self {
        Self::default()
    }

    /// Set segments.
    pub fn segments(mut self, segments: impl IntoIterator<Item = impl Into<Arc<str>>>) -> Self {
        self.segments = segments.into_iter().map(Into::into).collect();
        self
    }

    /// Collapse ancestors into a keyboard-accessible menu to fit this many cells,
    /// including padding. Pass the available row width on each render. The leaf
    /// stays visible and selections retain their original segment indices.
    pub fn overflow_menu(mut self, available: u16) -> Self {
        self.overflow_width = Some(available);
        self
    }

    /// Set separator text.
    pub fn separator(mut self, separator: impl Into<Arc<str>>) -> Self {
        self.separator = separator.into();
        self
    }

    /// Set gap between segments.
    pub fn gap(mut self, gap: u16) -> Self {
        self.gap = gap;
        self
    }

    /// Set width.
    pub fn width(mut self, width: Length) -> Self {
        self.width = width;
        self
    }

    /// Set height.
    pub fn height(mut self, height: Length) -> Self {
        self.height = height;
        self
    }

    /// Set padding.
    pub fn padding(mut self, padding: impl Into<Padding>) -> Self {
        self.padding = padding.into();
        self
    }

    /// Set cross-axis alignment.
    pub fn align(mut self, align: Align) -> Self {
        self.align = align;
        self
    }

    /// Set main-axis alignment.
    pub fn justify(mut self, justify: Justify) -> Self {
        self.justify = justify;
        self
    }

    /// Set base style for the breadcrumb container.
    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    /// Set active segment index.
    pub fn active(mut self, active: Option<usize>) -> Self {
        self.active = active;
        self
    }

    /// Set selection callback.
    pub fn on_select(mut self, cb: Callback<usize>) -> Self {
        self.on_select = Some(cb);
        self
    }

    /// Set active segment style.
    pub fn active_style(mut self, style: Style) -> Self {
        self.active_style = style;
        self
    }

    /// Set inactive segment style.
    pub fn inactive_style(mut self, style: Style) -> Self {
        self.inactive_style = style;
        self
    }

    /// Set hover style.
    pub fn hover_style(mut self, style: Style) -> Self {
        self.hover_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the themed hover style.
    pub fn extend_hover_style(mut self, style: Style) -> Self {
        self.hover_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit the themed hover style.
    pub fn inherit_hover_style(mut self) -> Self {
        self.hover_style = StyleSlot::Inherit;
        self
    }

    /// Set hover style slot directly for composite forwarding.
    pub fn hover_style_slot(mut self, slot: StyleSlot) -> Self {
        self.hover_style = slot;
        self
    }

    /// Set separator style.
    pub fn separator_style(mut self, style: Style) -> Self {
        self.separator_style = style;
        self
    }
}

#[derive(Clone, PartialEq)]
struct Ancestors {
    first: usize,
    labels: Vec<Arc<str>>,
    active: usize,
    style: Style,
    hover_style: StyleSlot,
    on_select: Option<Callback<usize>>,
}

struct OverflowMenu;

impl Component for OverflowMenu {
    type Properties = Ancestors;
    type State = bool;
    type Message = bool;

    fn create_state(&self, _: &Ancestors) -> bool {
        false
    }

    fn on_props_changed(&mut self, old: &Ancestors, ctx: &mut Context<Self>) -> Update {
        if old.first != ctx.props.first || old.labels != ctx.props.labels {
            ctx.state = false;
        }
        Update::render()
    }

    fn update(&mut self, open: bool, ctx: &mut Context<Self>) -> Update {
        ctx.state = open;
        Update::render()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let props = &ctx.props;
        let trigger: Element = Button::filled("…")
            .padding(0)
            .style(props.style)
            .hover_style_slot(props.hover_style)
            .on_click(ctx.link().callback(|_| true))
            .into();
        let trigger = trigger
            .semantic_name("Hidden ancestors")
            .semantic_expanded(ctx.state);
        let entries = props.labels.iter().enumerate().map(|(offset, label)| {
            let index = props.first + offset;
            let entry = ContextMenuEntry::action(index.to_string(), label.clone());
            if index == props.active {
                entry.checked(true)
            } else {
                entry
            }
        });
        let mut menu = ContextMenu::new(trigger)
            .entries(entries)
            .open(ctx.state)
            .on_close(ctx.link().callback(|_| false));
        if let Some(select) = props.on_select.clone() {
            menu = menu.on_action(Callback::new(move |id: Arc<str>| {
                if let Ok(index) = id.parse() {
                    select.emit(index);
                }
            }));
        }
        menu.into()
    }
}

impl Breadcrumb {
    // Budget the whole path first. On overflow prefer the root, then as many
    // contiguous ancestors next to the leaf as possible.
    fn collapse(&self, available: usize, leaf: usize) -> Option<Range<usize>> {
        let separator = self.separator.width() + 2 * usize::from(self.gap);
        let cost = |i: usize| self.segments[i].width() + separator;
        let leaf_width = self.segments[leaf].width();
        if leaf_width + (0..leaf).map(cost).sum::<usize>() <= available {
            return None;
        }
        let mut spare = available.saturating_sub(leaf_width + 1 + separator);
        let mut first = 0;
        if leaf > 1 && cost(0) <= spare {
            first = 1;
            spare -= cost(0);
        }
        let mut end = leaf;
        while end > first + 1 && cost(end - 1) <= spare {
            end -= 1;
            spare -= cost(end);
        }
        Some(first..end)
    }
}

impl From<Breadcrumb> for Element {
    fn from(breadcrumb: Breadcrumb) -> Self {
        let leaf = breadcrumb.segments.len().saturating_sub(1);
        let active = breadcrumb.active.unwrap_or(leaf);
        let available = breadcrumb.overflow_width.map(|width| {
            let width = breadcrumb.width.resolve(width, width).min(width);
            usize::from(width.saturating_sub(breadcrumb.padding.horizontal()))
        });
        let leaf_only = available.is_some_and(|w| w <= 1);
        let hidden = available
            .filter(|&w| leaf > 0 && w > 1)
            .and_then(|w| breadcrumb.collapse(w, leaf));
        let tight = available.is_some_and(|w| {
            hidden.is_some()
                && w < 1
                    + breadcrumb.separator.width()
                    + 2 * usize::from(breadcrumb.gap)
                    + breadcrumb.segments[leaf].width()
        });
        let mut stack = HStack::new()
            .gap(if tight { 0 } else { breadcrumb.gap })
            .width(breadcrumb.width)
            .height(breadcrumb.height)
            .padding(breadcrumb.padding)
            .align(breadcrumb.align)
            .justify(breadcrumb.justify)
            .style(breadcrumb.style);

        for (i, segment) in breadcrumb.segments.iter().enumerate() {
            if leaf_only && i != leaf {
                continue;
            }
            let collapsed = hidden.as_ref().filter(|range| range.contains(&i));
            if collapsed.is_some_and(|range| i != range.start) {
                continue;
            }
            if i > 0 && !tight && !leaf_only {
                stack = stack.child(
                    Text::new(breadcrumb.separator.clone()).style(breadcrumb.separator_style),
                );
            }
            if let Some(range) = collapsed {
                let props = Ancestors {
                    first: range.start,
                    labels: breadcrumb.segments[range.clone()].to_vec(),
                    active,
                    style: if range.contains(&active) {
                        breadcrumb.active_style
                    } else {
                        breadcrumb.inactive_style
                    },
                    hover_style: breadcrumb.hover_style,
                    on_select: breadcrumb.on_select.clone(),
                };
                stack =
                    stack.child(crate::child(|| OverflowMenu, props).key("breadcrumb-overflow"));
                continue;
            }
            let style = if i == active {
                breadcrumb.active_style
            } else {
                breadcrumb.inactive_style
            };
            let mut label = segment.clone();
            if i == leaf
                && let Some(width) = available
            {
                let budget = width.saturating_sub(usize::from(tight));
                if segment.width() > budget {
                    label = crate::utils::text::truncate_end_with_ellipsis(segment, budget).into();
                }
            }
            let mut item: Element = if let Some(cb) = breadcrumb.on_select.clone() {
                Button::filled(label)
                    .padding(0)
                    .style(style)
                    .hover_style_slot(breadcrumb.hover_style)
                    .on_click(Callback::new(move |_: MouseEvent| cb.emit(i)))
                    .into()
            } else {
                Text::new(label).style(style).into()
            };
            if available.is_some() {
                item = item
                    .key(format!("breadcrumb-{i}"))
                    .semantic_name(segment.clone())
                    .semantic_selected(i == active);
            }
            stack = stack.child(item);
        }
        let row: Element = stack.into();
        row.semantic_role(SemanticRole::Group)
            .semantic_name("Breadcrumb")
    }
}
