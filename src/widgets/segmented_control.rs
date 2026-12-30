//! Single-choice controls with automatic or explicit activation.

use std::sync::Arc;

use unicode_width::UnicodeWidthStr;

use crate::automation::SemanticRole;
use crate::render::common::resolve_interactive_style_raw;
use crate::style::{StyleSlot, ThemeRole};
use crate::utils::text::truncate_end_with_ellipsis;
use crate::widgets::choice::{Choice, IdControl, IdIndex};
use crate::{
    Callback, Component, Context, CustomCanvas, CustomWidget, Element, HStack, IntoElement, ItemId,
    Key, KeyCode, KeyEventKind, KeyHandler, Length, SemanticChecked, Style, Update,
};

/// When keyboard navigation commits a segment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SegmentedActivation {
    /// Select each segment as the highlight moves.
    #[default]
    Automatic,
    /// Preview until Enter, Space or a click.
    Manual,
}

/// A segment highlighted or selected in a [`SegmentedControl`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct SegmentedEvent {
    /// Application ID, if supplied.
    pub id: Option<ItemId>,
    /// Position in the source options, including disabled choices.
    pub index: usize,
    /// Original label, before truncation.
    pub label: Arc<str>,
}

/// A controlled, single-row choice with one Tab stop.
///
/// Left and Right wrap across enabled segments by default. Home and End jump to the
/// first and last. Feed [`on_select`](Self::on_select) back into
/// [`selected`](Self::selected) or [`selected_id`](Self::selected_id).
#[derive(Clone, PartialEq)]
pub struct SegmentedControl {
    options: Vec<Choice>,
    identity: IdControl,
    selected: Option<usize>,
    activation: SegmentedActivation,
    wrap: bool,
    on_select: Option<Callback<SegmentedEvent>>,
    on_highlight: Option<Callback<SegmentedEvent>>,
    disabled: bool,
    width: Length,
    focus_key: Option<Arc<str>>,
    style: Style,
    checked_style: StyleSlot,
    unchecked_style: StyleSlot,
    disabled_style: StyleSlot,
    hover_style: StyleSlot,
    focus_style: StyleSlot,
}

impl SegmentedControl {
    /// Create a row of equally sized segments from labels.
    pub fn new(options: impl IntoIterator<Item = impl Into<Arc<str>>>) -> Self {
        Self {
            options: options.into_iter().map(Choice::plain).collect(),
            identity: Default::default(),
            selected: None,
            activation: SegmentedActivation::Automatic,
            wrap: true,
            on_select: None,
            on_highlight: None,
            disabled: false,
            width: Length::Flex(1),
            focus_key: None,
            style: Style::default(),
            checked_style: StyleSlot::Inherit,
            unchecked_style: StyleSlot::Inherit,
            disabled_style: StyleSlot::Inherit,
            hover_style: StyleSlot::Inherit,
            focus_style: StyleSlot::Extend(Style::new().underline()),
        }
    }

    /// Create segments with stable IDs, accessible descriptions and disabled states.
    pub fn choices(choices: impl IntoIterator<Item = Choice>) -> Self {
        let mut control = Self::new(std::iter::empty::<&str>());
        control.options = choices.into_iter().collect();
        control
    }

    /// Choose whether keyboard movement also selects.
    pub fn activation(mut self, activation: SegmentedActivation) -> Self {
        self.activation = activation;
        self
    }

    /// Wrap Left and Right between the first and last enabled segments (default: true).
    /// With wrapping off, arrows at either end stay handled without moving focus.
    /// Home and End still jump to the first and last enabled segments.
    pub fn wrap(mut self, wrap: bool) -> Self {
        self.wrap = wrap;
        self
    }

    /// Report keyboard moves before automatic selection. When a manual preview
    /// loses focus, report the fallback if it exists and differs from the preview.
    /// Clicks, Enter, Space and app-supplied changes do not emit highlights.
    pub fn on_highlight(mut self, cb: Callback<SegmentedEvent>) -> Self {
        self.on_highlight = Some(cb);
        self
    }

    /// Control the committed option by ID. Even `None` overrides an index.
    pub fn selected_id(mut self, id: impl Into<Option<ItemId>>) -> Self {
        self.identity.by_id = Some(id.into());
        self
    }

    /// Set selected index.
    ///
    /// Pass `None` for no selected option. Bare integers still work via
    /// `From<T> for Option<T>` (`control.selected(0)`).
    pub fn selected(mut self, selected: impl Into<Option<usize>>) -> Self {
        self.identity.index_set = true;
        self.selected = selected.into();
        self
    }

    /// Report a committed segment, including explicit activation of the current value.
    pub fn on_select(mut self, cb: Callback<SegmentedEvent>) -> Self {
        self.on_select = Some(cb);
        self
    }

    /// Stable key on the active segment. Defaults to a key unique to this mount.
    pub fn focus_key(mut self, key: impl Into<Arc<str>>) -> Self {
        self.focus_key = Some(key.into());
        self
    }

    /// Set disabled state.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Set base style.
    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    /// Set hover style.
    pub fn hover_style(mut self, style: Style) -> Self {
        self.hover_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the themed hover style with the given style.
    pub fn extend_hover_style(mut self, style: Style) -> Self {
        self.hover_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit hover style from the active theme.
    pub fn inherit_hover_style(mut self) -> Self {
        self.hover_style = StyleSlot::Inherit;
        self
    }

    /// Set hover style slot directly for composite forwarding.
    pub fn hover_style_slot(mut self, slot: StyleSlot) -> Self {
        self.hover_style = slot;
        self
    }

    /// Set focus style.
    pub fn focus_style(mut self, style: Style) -> Self {
        self.focus_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the themed focus style with the given style.
    pub fn extend_focus_style(mut self, style: Style) -> Self {
        self.focus_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit focus style from the active theme.
    pub fn inherit_focus_style(mut self) -> Self {
        self.focus_style = StyleSlot::Inherit;
        self
    }

    /// Set focus style slot directly for composite forwarding.
    pub fn focus_style_slot(mut self, slot: StyleSlot) -> Self {
        self.focus_style = slot;
        self
    }

    /// Set checked style.
    pub fn checked_style(mut self, style: Style) -> Self {
        self.checked_style = StyleSlot::Replace(style);
        self
    }

    /// Patch the default checked segment style.
    pub fn extend_checked_style(mut self, style: Style) -> Self {
        self.checked_style = StyleSlot::Extend(style);
        self
    }

    /// Restore the default checked segment style.
    pub fn inherit_checked_style(mut self) -> Self {
        self.checked_style = StyleSlot::Inherit;
        self
    }

    /// Forward a checked style slot.
    pub fn checked_style_slot(mut self, slot: StyleSlot) -> Self {
        self.checked_style = slot;
        self
    }

    /// Set unchecked style.
    pub fn unchecked_style(mut self, style: Style) -> Self {
        self.unchecked_style = StyleSlot::Replace(style);
        self
    }

    /// Patch the default unchecked segment style.
    pub fn extend_unchecked_style(mut self, style: Style) -> Self {
        self.unchecked_style = StyleSlot::Extend(style);
        self
    }

    /// Restore the default unchecked segment style.
    pub fn inherit_unchecked_style(mut self) -> Self {
        self.unchecked_style = StyleSlot::Inherit;
        self
    }

    /// Forward an unchecked style slot.
    pub fn unchecked_style_slot(mut self, slot: StyleSlot) -> Self {
        self.unchecked_style = slot;
        self
    }

    /// Set the width of the whole row.
    pub fn width(mut self, width: Length) -> Self {
        self.width = width;
        self
    }

    /// Set disabled style.
    pub fn disabled_style(mut self, style: Style) -> Self {
        self.disabled_style = StyleSlot::Replace(style);
        self
    }

    /// Patch the default disabled segment style.
    pub fn extend_disabled_style(mut self, style: Style) -> Self {
        self.disabled_style = StyleSlot::Extend(style);
        self
    }

    /// Restore the default disabled segment style.
    pub fn inherit_disabled_style(mut self) -> Self {
        self.disabled_style = StyleSlot::Inherit;
        self
    }

    /// Forward a disabled style slot.
    pub fn disabled_style_slot(mut self, slot: StyleSlot) -> Self {
        self.disabled_style = slot;
        self
    }
}

// Resolve at paint time so both the scoped theme and the allocated width are known.
struct Segment {
    label: Arc<str>,
    checked: bool,
    base: Style,
    state: StyleSlot,
    focus: StyleSlot,
    hover: StyleSlot,
    disabled: StyleSlot,
}

impl Segment {
    fn draw(&self, canvas: &mut CustomCanvas<'_>) {
        let theme = canvas.theme();
        let mut surface = theme.role(ThemeRole::Base);
        let element = theme.surface.element;
        surface.bg = (!element.is_sentinel()).then(|| element.into());
        let decoration = if self.checked {
            theme.role(ThemeRole::Selection).bold()
        } else {
            Style::default()
        };
        let base = surface
            .patch(self.base)
            .patch(segment_overlay(self.state, decoration));

        // In a 16-color palette the focus foreground can be the selection
        // background. Preserve the selected pair, including on pointer hover.
        let overlay = |slot: StyleSlot, role| {
            let mut inherited = theme.role(role);
            if self.checked {
                inherited.fg = None;
                inherited.bg = None;
            }
            segment_overlay(slot, inherited)
        };
        let style = resolve_interactive_style_raw(
            base,
            overlay(self.focus, ThemeRole::Focus),
            overlay(self.hover, ThemeRole::Accent),
            segment_overlay(self.disabled, theme.muted.dim()),
            canvas.focus_visible(),
            canvas.hovered(),
            canvas.disabled(),
        );
        canvas.fill(style);
        let width = usize::from(canvas.width());
        let mark = if !self.checked {
            ""
        } else if self.label.width() + 2 <= width {
            "✓ "
        } else {
            "✓"
        };
        let mark_width = mark.width();
        let label = truncate_end_with_ellipsis(&self.label, width.saturating_sub(mark_width));
        let x = width.saturating_sub(mark_width + label.width()) / 2;
        if self.checked {
            canvas.text(x as u16, 0, mark, style);
        }
        canvas.text((x + mark_width) as u16, 0, &label, style);
    }
}

fn segment_overlay(slot: StyleSlot, default: Style) -> Style {
    match slot {
        StyleSlot::Inherit => default,
        StyleSlot::Extend(style) => default.patch(style),
        StyleSlot::Replace(style) => style,
    }
}

#[derive(Clone, PartialEq, Hash)]
enum SegmentId {
    Id(ItemId),
    Index(usize),
}

#[derive(Clone, PartialEq)]
struct Props {
    control: SegmentedControl,
    identities: Vec<SegmentId>,
}

impl From<SegmentedControl> for Element {
    fn from(mut control: SegmentedControl) -> Self {
        let ids = IdIndex::choices(
            "SegmentedControl",
            &mut control.options,
            control.identity.by_id.is_some(),
        );
        control.selected = control.identity.resolve(&ids, control.selected);
        let identities = control
            .options
            .iter()
            .enumerate()
            .map(|(index, option)| match &option.id {
                Some(id) if ids.get(id) == Some(index) => SegmentId::Id(id.clone()),
                _ => SegmentId::Index(index),
            })
            .collect();
        crate::child(
            || Segments,
            Props {
                control,
                identities,
            },
        )
        .semantic_role(SemanticRole::RadioGroup)
    }
}

impl Props {
    fn selected(&self) -> Option<&SegmentId> {
        self.identities.get(self.control.selected?)
    }

    fn preview_index(&self, preview: Option<&SegmentId>) -> Option<usize> {
        let id = preview?;
        self.identities
            .iter()
            .position(|item| item == id)
            .filter(|&i| !self.control.options[i].disabled)
    }

    fn active(&self, preview: Option<&SegmentId>) -> Option<usize> {
        let control = &self.control;
        if control.disabled {
            return None;
        }
        self.preview_index(preview)
            .or_else(|| super::choice::active_index(&control.options, control.selected))
    }

    fn event(&self, index: usize) -> SegmentedEvent {
        let option = &self.control.options[index];
        SegmentedEvent {
            index,
            id: option.id.clone(),
            label: option.label.clone(),
        }
    }
}

struct Segments;

enum Msg {
    Key(KeyCode),
    Blur,
}

impl Component for Segments {
    type Properties = Props;
    type Message = Msg;
    type State = Option<SegmentId>;

    fn create_state(&self, _: &Props) -> Self::State {
        None
    }

    fn on_props_changed(&mut self, old: &Props, ctx: &mut Context<Self>) -> Update {
        if ctx.props.control.disabled
            || ctx.props.control.activation != SegmentedActivation::Manual
            || old.selected() != ctx.props.selected()
            || ctx.props.preview_index(ctx.state.as_ref()).is_none()
        {
            ctx.state = None;
        }
        Update::none()
    }

    fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
        let Msg::Key(code) = msg else {
            let Some(preview) = ctx.state.take() else {
                return Update::none();
            };
            if let Some(index) = ctx.props.active(None)
                && ctx.props.identities[index] != preview
                && let Some(cb) = &ctx.props.control.on_highlight
            {
                cb.emit(ctx.props.event(index));
            }
            return Update::render();
        };
        let Some(current) = ctx.props.active(ctx.state.as_ref()) else {
            return Update::none();
        };
        let control = &ctx.props.control;
        let index = if matches!(code, KeyCode::Enter | KeyCode::Char(' ')) {
            current
        } else {
            let Some(next) = super::choice::navigate(&control.options, current, code, control.wrap)
                .filter(|&next| next != current)
            else {
                return Update::none();
            };
            if let Some(cb) = &control.on_highlight {
                cb.emit(ctx.props.event(next));
            }
            if control.activation == SegmentedActivation::Manual {
                ctx.state = Some(ctx.props.identities[next].clone());
                return Update::render();
            }
            next
        };
        if let Some(cb) = &control.on_select {
            cb.emit(ctx.props.event(index));
        }
        Update::none()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let control = &ctx.props.control;
        let active = ctx.props.active(ctx.state.as_ref());
        let mut row = HStack::new().height(Length::Px(1)).width(control.width);
        // Keep equal columns stable as the check moves, including in auto-sized dialogs.
        let natural = control
            .options
            .iter()
            .map(|o| o.label.width())
            .max()
            .unwrap_or(0)
            .saturating_add(4)
            .min(u16::MAX as usize) as u16;
        for (index, option) in control.options.iter().enumerate() {
            let checked = control.selected == Some(index);
            let disabled = control.disabled || option.disabled;
            let is_active = active == Some(index);
            let face = Segment {
                label: option.label.clone(),
                checked,
                base: control.style,
                state: if checked {
                    control.checked_style
                } else {
                    control.unchecked_style
                },
                focus: control.focus_style,
                hover: control.hover_style,
                disabled: control.disabled_style,
            };
            let mut segment = CustomWidget::new(move |canvas| face.draw(canvas))
                .width(Length::Flex(1))
                .height(Length::Px(1))
                .measure(move |_, _| (natural, 1))
                .focusable(is_active)
                .disabled(disabled)
                .semantic_role(SemanticRole::Radio)
                .semantic_name(option.label.clone())
                .semantic_selected(checked)
                .semantic_checked(if checked {
                    SemanticChecked::True
                } else {
                    SemanticChecked::False
                });
            if let Some(detail) = &option.description {
                segment = segment.semantic_description(detail.clone());
            }
            if !disabled && let Some(select) = control.on_select.clone() {
                let event = ctx.props.event(index);
                segment = segment.on_click(Callback::new(move |_| select.emit(event.clone())));
            }
            let element = if is_active {
                let link = ctx.link().clone();
                let key =
                    control.focus_key.clone().map(Key::from).unwrap_or_else(|| {
                        Key::from(format!("__tui_lipan_segment:{}", link.scope.0))
                    });
                let can_select = control.on_select.is_some();
                segment
                    .on_blur(link.callback(|_| Msg::Blur))
                    .on_key(KeyHandler::new(move |key| {
                        if !key.mods.is_empty() {
                            return false;
                        }
                        match key.code {
                            KeyCode::Left | KeyCode::Right | KeyCode::Home | KeyCode::End => {}
                            KeyCode::Enter | KeyCode::Char(' ') if can_select => {
                                if key.kind != KeyEventKind::Press {
                                    return true;
                                }
                            }
                            _ => return false,
                        }
                        link.send(Msg::Key(key.code));
                        true
                    }))
                    .key(key)
            } else {
                segment.into()
            };
            // The one focus key moves between siblings. Semantic identity stays with the choice.
            row = row.child(
                element
                    .min_width(Length::Px(1))
                    .semantic_item(&ctx.props.identities[index]),
            );
        }
        row.into()
    }
}
