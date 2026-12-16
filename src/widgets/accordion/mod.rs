//! Accordion widget.

mod types;
pub use types::*;

use crate::animation::VisibilityAnimation;
use crate::callback::Callback;
use crate::core::element::Element;
use crate::core::event::MouseEvent;
use crate::style::{Align, BorderStyle, Length, Padding, Style, StyleSlot};
use crate::widgets::Animated;
use crate::widgets::{Button, Frame, VStack};
use std::sync::Arc;

/// An accordion widget.
#[derive(Clone)]
pub struct Accordion {
    pub(crate) animation: Option<VisibilityAnimation>,
    pub(crate) items: Vec<AccordionItem>,
    pub(crate) on_toggle: Option<Callback<usize>>,
    pub(crate) exclusive: Option<bool>,
    expansion: Option<AccordionExpansion>,
    on_expansion: Option<Callback<AccordionExpansionEvent>>,
    pub(crate) gap: u16,
    pub(crate) padding: Padding,
    pub(crate) border: bool,
    pub(crate) border_style: BorderStyle,
    pub(crate) style: Style,
    pub(crate) header_style: Style,
    pub(crate) header_hover_style: StyleSlot,
    pub(crate) header_focus_style: StyleSlot,
    pub(crate) header_padding: Padding,
    pub(crate) content_padding: Padding,
    pub(crate) content_border: bool,
    pub(crate) content_border_style: BorderStyle,
    pub(crate) content_style: Style,
    pub(crate) disabled_style: Style,
    pub(crate) expanded_icon: Arc<str>,
    pub(crate) collapsed_icon: Arc<str>,
    pub(crate) focusable: bool,
    pub(crate) tab_stop: bool,
    pub(crate) on_focus: Option<Callback<()>>,
    pub(crate) on_blur: Option<Callback<()>>,
    pub(crate) width: Length,
    pub(crate) height: Length,
}

impl Default for Accordion {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            on_toggle: None,
            exclusive: None,
            expansion: None,
            on_expansion: None,
            gap: 0,
            padding: Padding::default(),
            border: false,
            border_style: BorderStyle::Plain,
            style: Style::default(),
            header_style: Style::default(),
            header_hover_style: StyleSlot::Inherit,
            header_focus_style: StyleSlot::Inherit,
            header_padding: Padding::default(),
            content_padding: Padding::default(),
            content_border: false,
            content_border_style: BorderStyle::Plain,
            content_style: Style::default(),
            disabled_style: Style::default(),
            animation: None,
            expanded_icon: "▼ ".into(),
            collapsed_icon: "▶ ".into(),
            focusable: false,
            tab_stop: true,
            on_focus: None,
            on_blur: None,
            width: Length::Flex(1),
            height: Length::Auto,
        }
    }
}

impl Accordion {
    /// Animate section visibility and vertical reflow with reversible timing and custom effects.
    pub fn animation(mut self, animation: impl Into<Option<VisibilityAnimation>>) -> Self {
        self.animation = animation.into();
        self
    }

    /// Create a new accordion.
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a section.
    pub fn item(mut self, item: AccordionItem) -> Self {
        self.items.push(item);
        self
    }

    /// Set toggle callback.
    pub fn on_toggle(mut self, cb: Callback<usize>) -> Self {
        self.on_toggle = Some(cb);
        self
    }

    /// Control expansion by ID. Takes precedence over individual flags and `exclusive`.
    pub fn expansion(mut self, value: AccordionExpansion) -> Self {
        self.expansion = Some(value);
        self
    }

    /// Receive proposed updates to the controlled expansion.
    pub fn on_expansion(mut self, cb: Callback<AccordionExpansionEvent>) -> Self {
        self.on_expansion = Some(cb);
        self
    }

    /// Display only the first expanded section. The app still commits toggle requests.
    pub fn exclusive(mut self, exclusive: bool) -> Self {
        self.exclusive = Some(exclusive);
        self
    }

    /// Set gap between sections.
    pub fn gap(mut self, gap: u16) -> Self {
        self.gap = gap;
        self
    }

    /// Set padding around the accordion.
    pub fn padding(mut self, padding: impl Into<Padding>) -> Self {
        self.padding = padding.into();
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

    /// Set base style.
    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    /// Set header style.
    pub fn header_style(mut self, style: Style) -> Self {
        self.header_style = style;
        self
    }

    /// Set header hover style.
    pub fn header_hover_style(mut self, style: Style) -> Self {
        self.header_hover_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the themed header hover style.
    pub fn extend_header_hover_style(mut self, style: Style) -> Self {
        self.header_hover_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit the themed header hover style.
    pub fn inherit_header_hover_style(mut self) -> Self {
        self.header_hover_style = StyleSlot::Inherit;
        self
    }

    /// Set header hover style slot directly for composite forwarding.
    pub fn header_hover_style_slot(mut self, slot: StyleSlot) -> Self {
        self.header_hover_style = slot;
        self
    }

    /// Set header focus style.
    pub fn header_focus_style(mut self, style: Style) -> Self {
        self.header_focus_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the themed header focus style.
    pub fn extend_header_focus_style(mut self, style: Style) -> Self {
        self.header_focus_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit the themed header focus style.
    pub fn inherit_header_focus_style(mut self) -> Self {
        self.header_focus_style = StyleSlot::Inherit;
        self
    }

    /// Set header focus style slot directly for composite forwarding.
    pub fn header_focus_style_slot(mut self, slot: StyleSlot) -> Self {
        self.header_focus_style = slot;
        self
    }

    /// Set header padding.
    pub fn header_padding(mut self, padding: impl Into<Padding>) -> Self {
        self.header_padding = padding.into();
        self
    }

    /// Set content padding.
    pub fn content_padding(mut self, padding: impl Into<Padding>) -> Self {
        self.content_padding = padding.into();
        self
    }

    /// Draw a border around expanded content.
    pub fn content_border(mut self, border: bool) -> Self {
        self.content_border = border;
        self
    }

    /// Set content border style.
    pub fn content_border_style(mut self, border_style: BorderStyle) -> Self {
        self.content_border_style = border_style;
        self
    }

    /// Set content style.
    pub fn content_style(mut self, style: Style) -> Self {
        self.content_style = style;
        self
    }

    /// Set disabled style.
    pub fn disabled_style(mut self, style: Style) -> Self {
        self.disabled_style = style;
        self
    }

    /// Set expanded icon.
    pub fn expanded_icon(mut self, icon: impl Into<Arc<str>>) -> Self {
        self.expanded_icon = icon.into();
        self
    }

    /// Set collapsed icon.
    pub fn collapsed_icon(mut self, icon: impl Into<Arc<str>>) -> Self {
        self.collapsed_icon = icon.into();
        self
    }

    /// Control whether section headers are focusable.
    pub fn focusable(mut self, focusable: bool) -> Self {
        self.focusable = focusable;
        self
    }

    /// Control whether section headers participate in tab traversal.
    pub fn tab_stop(mut self, tab_stop: bool) -> Self {
        self.tab_stop = tab_stop;
        self
    }

    /// Set the callback fired when a section header gains focus.
    pub fn on_focus(mut self, cb: Callback<()>) -> Self {
        self.on_focus = Some(cb);
        self
    }

    /// Set the callback fired when a section header loses focus.
    pub fn on_blur(mut self, cb: Callback<()>) -> Self {
        self.on_blur = Some(cb);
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
}

impl From<Accordion> for Element {
    fn from(accordion: Accordion) -> Self {
        let mut stack = VStack::new()
            .gap(accordion.gap)
            .padding(accordion.padding)
            .border(accordion.border)
            .border_style(accordion.border_style)
            .style(accordion.style)
            .width(accordion.width)
            .height(accordion.height);

        let ids =
            super::item_ids::ItemIds::new(accordion.items.iter().map(|item| item.id.as_ref()));
        if accordion.expansion.is_some()
            && (accordion.exclusive.is_some()
                || accordion.items.iter().any(|item| item.expanded.is_some()))
        {
            crate::debug::internal_log!(
                "[tui-lipan] expansion overrides exclusive and section expanded flags"
            );
        }
        let expansion = accordion.expansion.map(std::rc::Rc::new);
        let mut already_open = false;
        for (i, item) in accordion.items.into_iter().enumerate() {
            let id = ids.get(i).cloned();
            let disabled = item.disabled || (expansion.is_some() && id.is_none());
            let expanded = match &expansion {
                Some(value) => id.as_ref().is_some_and(|id| value.contains(id)),
                None => {
                    item.expanded.unwrap_or(false)
                        && !(accordion.exclusive.unwrap_or(false) && already_open)
                }
            };
            already_open |= expanded;
            let key = match &id {
                Some(crate::ItemId::Text(text)) => format!("text-{text}"),
                Some(crate::ItemId::Number(n)) => format!("number-{n}"),
                None => i.to_string(),
            };
            let icon = if expanded {
                accordion.expanded_icon.clone()
            } else {
                accordion.collapsed_icon.clone()
            };
            let title = format!("{}{}", icon, item.title);

            let mut header = Button::filled(title)
                .width(Length::Flex(1))
                .align(Align::Start)
                .padding(accordion.header_padding)
                .style(accordion.header_style)
                .hover_style_slot(accordion.header_hover_style)
                .focus_style_slot(accordion.header_focus_style)
                .focusable(accordion.focusable)
                .tab_stop(accordion.tab_stop)
                .disabled(disabled)
                .disabled_style(accordion.disabled_style);

            if let Some(cb) = accordion.on_focus.clone() {
                header = header.on_focus(cb);
            }
            if let Some(cb) = accordion.on_blur.clone() {
                header = header.on_blur(cb);
            }

            let proposal = expansion
                .clone()
                .zip(id)
                .zip(accordion.on_expansion.clone());
            let toggle = accordion.on_toggle.clone();
            if !disabled && (proposal.is_some() || toggle.is_some()) {
                header = header.on_click(Callback::new(move |_: MouseEvent| {
                    if let Some(((value, id), cb)) = &proposal {
                        cb.emit(AccordionExpansionEvent {
                            id: id.clone(),
                            index: i,
                            next: value.toggled(id),
                        });
                    }
                    if let Some(cb) = &toggle {
                        cb.emit(i);
                    }
                }));
            }

            let header: Element = header.into();
            stack = stack.child(
                header
                    .semantic_expanded(expanded)
                    .key(format!("accordion-header-{key}")),
            );

            if expanded || accordion.animation.is_some() {
                let content = Frame::new()
                    .border(accordion.content_border)
                    .border_style(accordion.content_border_style)
                    .padding(accordion.content_padding)
                    .style(accordion.content_style)
                    .width(Length::Flex(1))
                    .height(Length::Auto)
                    .child(item.content);
                let content: Element = match &accordion.animation {
                    Some(animation) => Animated::new(content)
                        .visibility(expanded, animation.clone())
                        .collapse_visibility(true)
                        .into(),
                    None => content.into(),
                };
                // Retained exits still paint, but only live bodies belong in the semantic tree.
                let content = if expanded {
                    content
                } else {
                    content.semantic_hidden()
                };
                stack = stack.child(content.key(format!("accordion-content-{key}")));
            }
        }

        stack.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accordion_headers_are_not_focusable_by_default() {
        assert!(!Accordion::new().focusable);
    }

    #[test]
    fn accordion_focusable_builder_updates_header_focusability() {
        assert!(Accordion::new().focusable(true).focusable);
    }
}
