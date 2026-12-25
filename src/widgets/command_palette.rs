use crate::animation::VisibilityAnimation;
use std::sync::Arc;

use crate::app::input::command_registry::{CommandEntry, CommandId, CommandRegistry};
use crate::callback::Callback;
use crate::core::component::{Component, Context, Update};
use crate::core::element::{Element, Key};
use crate::overlay::OverlayScope;
use crate::style::{Align, BorderStyle, Length, OverlayChrome, Padding, RichText, Style};
use crate::widgets::{
    CaseMatching, ItemDescription, Modal, Normalization, SearchEntry, SearchMatchMode,
    SearchPalette,
};

#[derive(Clone, PartialEq)]
struct CommandPaletteProps {
    on_close: Option<Callback<()>>,
    show_disabled: bool,
    match_mode: SearchMatchMode,
    typo_tolerance: bool,
    case_matching: CaseMatching,
    normalization: Normalization,
    preserve_groups: bool,
    match_style: Style,
    placeholder: Arc<str>,
    input_prefix: Option<Arc<str>>,
    input_style: Style,
    input_padding: Padding,
    input_border: bool,
    input_divider: bool,
    width: Length,
    height: Length,
    backdrop_style: Style,
    backdrop_spotlight: Vec<Key>,
    frame_style: Style,
    border: bool,
    border_style: BorderStyle,
    padding: Padding,
    title: Option<RichText>,
    title_style: Style,
    title_alignment: Align,
    scope: OverlayScope,
    animation: Option<VisibilityAnimation>,
    chrome: Option<OverlayChrome>,
}

struct CommandPaletteComponent;

impl Component for CommandPaletteComponent {
    type Message = ();
    type Properties = CommandPaletteProps;
    type State = ();

    fn create_state(&self, _: &Self::Properties) {}

    fn memo_key(&self, _: &Self::Properties, ctx: &Context<Self>) -> Option<u64> {
        Some(ctx.command_registry().generation())
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let registry = ctx.command_registry();
        let entries = build_palette_entries(&registry, ctx.props.show_disabled);
        let on_close_for_activate = ctx.props.on_close.clone();
        let on_activate = Callback::new(move |event: crate::widgets::SearchEvent<CommandId>| {
            if registry.execute(event.item.value.clone())
                && let Some(on_close) = &on_close_for_activate
            {
                on_close.emit(());
            }
        });

        let mut palette = SearchPalette::<CommandId>::new()
            .entries(entries)
            .item_key(|item| Arc::from(item.value.as_str()))
            .height(Length::Flex(1))
            .match_mode(ctx.props.match_mode)
            .typo_tolerance(ctx.props.typo_tolerance)
            .case_matching(ctx.props.case_matching)
            .normalization(ctx.props.normalization)
            .preserve_groups(ctx.props.preserve_groups)
            .match_style(ctx.props.match_style)
            .placeholder(ctx.props.placeholder.clone())
            .input_style(ctx.props.input_style)
            .input_padding(ctx.props.input_padding)
            .input_border(ctx.props.input_border)
            .input_divider(ctx.props.input_divider)
            .list_border(false)
            .list_selection_full_width(true)
            .on_activate(on_activate);
        if let Some(prefix) = &ctx.props.input_prefix {
            palette = palette.input_prefix(prefix.clone());
        }

        let mut modal = Modal::new()
            .animation(ctx.props.animation.clone())
            .chrome(ctx.props.chrome)
            .child(palette)
            .width(ctx.props.width)
            .height(ctx.props.height)
            .backdrop_style(ctx.props.backdrop_style)
            .spotlight(ctx.props.backdrop_spotlight.iter().cloned())
            .frame_style(ctx.props.frame_style)
            .border(ctx.props.border)
            .border_style(ctx.props.border_style)
            .padding(ctx.props.padding)
            .title_style(ctx.props.title_style)
            .title_alignment(ctx.props.title_alignment)
            .scope(ctx.props.scope);

        if let Some(title) = ctx.props.title.clone() {
            modal = modal.title(title);
        }
        if let Some(on_close) = ctx.props.on_close.clone() {
            modal = modal.on_close(on_close);
        }

        modal.into()
    }

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }
}

#[cfg(test)]
thread_local! {
    static ENTRY_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn build_palette_entries(
    registry: &CommandRegistry,
    show_disabled: bool,
) -> Vec<SearchEntry<CommandId>> {
    #[cfg(test)]
    ENTRY_BUILDS.set(ENTRY_BUILDS.get() + 1);

    let mut commands: Vec<CommandEntry> = registry.entries();
    commands.sort_by(|left, right| {
        let left_category = left.category.as_deref().unwrap_or("General");
        let right_category = right.category.as_deref().unwrap_or("General");
        left_category
            .cmp(right_category)
            .then_with(|| left.label.cmp(&right.label))
            .then_with(|| left.id.as_str().cmp(right.id.as_str()))
    });

    let mut entries = Vec::new();
    let mut active_category: Option<Arc<str>> = None;

    for command in commands {
        if !command.enabled && !show_disabled {
            continue;
        }

        let hint = registry.display_hint(&command);
        let category = command.category.unwrap_or_else(|| Arc::from("General"));
        if active_category.as_ref() != Some(&category) {
            entries.push(SearchEntry::header(category.clone()));
            active_category = Some(category);
        }

        let mut entry =
            SearchEntry::item(command.label.clone(), command.id.clone()).disabled(!command.enabled);
        if command.description.is_some() || hint.is_some() {
            let mut description = ItemDescription::new();
            if let Some(left) = command.description {
                description = description.left(left);
            }
            if let Some(right) = hint {
                description = description.right(right);
            }
            entry = entry.description(description);
        }
        entries.push(entry);
    }

    entries
}

/// Composite command palette built from the runtime [`CommandRegistry`].
#[derive(Clone)]
pub struct CommandPalette {
    props: CommandPaletteProps,
}

impl CommandPalette {
    /// Animate the complete palette frame with shared visibility timing and effects.
    pub fn animation(mut self, animation: impl Into<Option<VisibilityAnimation>>) -> Self {
        self.props.animation = animation.into();
        self
    }

    /// Opt in to host-drawn rounded corners and/or a soft drop shadow for this palette.
    ///
    /// Defaults to `None` (inherit `Theme::overlay_chrome.modal`). Ignored by terminal frontends.
    pub fn chrome(mut self, chrome: impl Into<Option<OverlayChrome>>) -> Self {
        self.props.chrome = chrome.into();
        self
    }

    /// Create a command palette with modal defaults.
    pub fn new() -> Self {
        Self::default()
    }

    /// Set close callback fired for both modal close and command activation.
    pub fn on_close(mut self, cb: Callback<()>) -> Self {
        self.props.on_close = Some(cb);
        self
    }

    /// Include disabled commands in search results.
    pub fn show_disabled(mut self, show: bool) -> Self {
        self.props.show_disabled = show;
        self
    }

    /// Set the search strategy. External shows all eligible commands without filtering.
    pub fn match_mode(mut self, value: SearchMatchMode) -> Self {
        self.props.match_mode = value;
        self
    }

    /// Allow a single typo per eligible fuzzy term.
    pub fn typo_tolerance(mut self, value: bool) -> Self {
        self.props.typo_tolerance = value;
        self
    }

    /// Set case matching for fuzzy and hybrid search.
    pub fn case_matching(mut self, value: CaseMatching) -> Self {
        self.props.case_matching = value;
        self
    }

    /// Set normalization for fuzzy matching.
    pub fn normalization(mut self, value: Normalization) -> Self {
        self.props.normalization = value;
        self
    }

    /// Keep category headers and category order while filtering.
    pub fn preserve_groups(mut self, value: bool) -> Self {
        self.props.preserve_groups = value;
        self
    }

    /// Style matched text.
    pub fn match_style(mut self, value: Style) -> Self {
        self.props.match_style = value;
        self
    }

    /// Set the empty search field hint.
    pub fn placeholder(mut self, value: impl Into<Arc<str>>) -> Self {
        self.props.placeholder = value.into();
        self
    }

    /// Set text shown before the query.
    pub fn input_prefix(mut self, value: impl Into<Arc<str>>) -> Self {
        self.props.input_prefix = Some(value.into());
        self
    }

    /// Set the search field base style.
    pub fn input_style(mut self, value: Style) -> Self {
        self.props.input_style = value;
        self
    }

    /// Set padding inside the search field.
    pub fn input_padding(mut self, value: impl Into<Padding>) -> Self {
        self.props.input_padding = value.into();
        self
    }

    /// Draw a border around the search field.
    pub fn input_border(mut self, value: bool) -> Self {
        self.props.input_border = value;
        self
    }

    /// Separate the search field and results with a divider.
    pub fn input_divider(mut self, value: bool) -> Self {
        self.props.input_divider = value;
        self
    }

    /// Set modal width.
    pub fn width(mut self, width: Length) -> Self {
        self.props.width = width;
        self
    }

    /// Set modal height.
    pub fn height(mut self, height: Length) -> Self {
        self.props.height = height;
        self
    }

    /// Set modal backdrop style.
    pub fn backdrop_style(mut self, style: Style) -> Self {
        self.props.backdrop_style = style;
        self
    }

    /// Exclude widgets matching `keys` beneath the palette from `backdrop_style`.
    ///
    /// Forwarded directly to [`Modal::spotlight`].
    pub fn spotlight(mut self, keys: impl IntoIterator<Item = impl Into<Key>>) -> Self {
        self.props.backdrop_spotlight = keys.into_iter().map(Into::into).collect();
        self
    }

    /// Set modal frame style.
    pub fn frame_style(mut self, style: Style) -> Self {
        self.props.frame_style = style;
        self
    }

    /// Enable or disable modal border.
    pub fn border(mut self, border: bool) -> Self {
        self.props.border = border;
        self
    }

    /// Set modal border style.
    pub fn border_style(mut self, border_style: BorderStyle) -> Self {
        self.props.border_style = border_style;
        self
    }

    /// Set modal content padding.
    pub fn padding(mut self, padding: impl Into<Padding>) -> Self {
        self.props.padding = padding.into();
        self
    }

    /// Set modal title.
    pub fn title(mut self, title: impl Into<RichText>) -> Self {
        self.props.title = Some(title.into());
        self
    }

    /// Set modal title style.
    pub fn title_style(mut self, style: Style) -> Self {
        self.props.title_style = style;
        self
    }

    /// Set modal title alignment.
    pub fn title_alignment(mut self, alignment: Align) -> Self {
        self.props.title_alignment = alignment;
        self
    }

    /// Set overlay scope.
    pub fn scope(mut self, scope: OverlayScope) -> Self {
        self.props.scope = scope;
        self
    }
}

impl Default for CommandPalette {
    fn default() -> Self {
        Self {
            props: CommandPaletteProps {
                on_close: None,
                show_disabled: false,
                match_mode: SearchMatchMode::Fuzzy,
                typo_tolerance: false,
                case_matching: CaseMatching::Smart,
                normalization: Normalization::Smart,
                preserve_groups: false,
                match_style: Style::default(),
                placeholder: "Search...".into(),
                input_prefix: None,
                input_style: Style::default(),
                input_padding: (0, 1).into(),
                input_border: false,
                input_divider: true,
                width: Length::Px(80),
                height: Length::Px(20),
                backdrop_style: Style::default(),
                backdrop_spotlight: Vec::new(),
                frame_style: Style::default(),
                border: true,
                border_style: BorderStyle::Plain,
                padding: 0.into(),
                title: None,
                title_style: Style::default(),
                title_alignment: Align::Start,
                scope: OverlayScope::RootPortal,
                animation: None,
                chrome: None,
            },
        }
    }
}

impl From<CommandPalette> for Element {
    fn from(palette: CommandPalette) -> Self {
        crate::child(|| CommandPaletteComponent, palette.props)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::element::ElementKind;

    #[test]
    fn command_palette_rebuilds_entries_only_when_the_registry_changes() {
        struct Commands;
        impl Component for Commands {
            type Properties = ();
            type State = ();
            type Message = ();
            fn create_state(&self, _: &()) {}
            fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
                Update::none()
            }
            fn view(&self, _: &Context<Self>) -> Element {
                CommandPalette::new().into()
            }
        }

        let mut backend = crate::TestBackend::new(Commands);
        let registry = backend.runner.core.ctx.command_registry();
        let register = |name| registry.register(CommandEntry::builder("save").label(name).build());
        register("Save");
        backend.render();
        let builds = || ENTRY_BUILDS.get();
        let before = builds();
        assert!(backend.capture_frame().plain_text().contains("Save"));
        backend.render();
        assert_eq!(builds(), before);
        register("Write");
        backend.render();
        assert_eq!(builds(), before + 1);
        let frame = backend.capture_frame().plain_text();
        assert!(frame.contains("Write") && !frame.contains("Save"));
    }

    #[test]
    fn spotlight_forwards_to_modal_portal() {
        let palette = CommandPalette::new()
            .backdrop_style(Style::new().dim_by(0.5))
            .spotlight([Key::from("pane-12"), Key::from("pane-40")]);
        assert_eq!(
            palette.props.backdrop_spotlight,
            vec![Key::from("pane-12"), Key::from("pane-40")]
        );
        let modal: Element = Modal::new()
            .backdrop_style(palette.props.backdrop_style)
            .spotlight(palette.props.backdrop_spotlight.iter().cloned())
            .into();
        let ElementKind::Portal(portal) = modal.kind else {
            panic!("root modal must be a portal");
        };
        assert_eq!(
            portal.backdrop_spotlight,
            vec![Key::from("pane-12"), Key::from("pane-40")]
        );
    }
}
