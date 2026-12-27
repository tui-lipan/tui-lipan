mod catalog;
mod registry_view;
mod themes;

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use tui_lipan::SlotRegistry;
use tui_lipan::prelude::*;

use crate::guide::RegistryReturn;
use crate::widgets::registry::LoadedRegistries;
use catalog::{
    CATALOG, PreviewHooks, PropControl, PropSpec, WidgetConfig, build_preview_element,
    emit_builder_code,
};
use themes::{THEMES, ThemeEntry};

const HELP: &str = "lipan playground [--registry PATH]...

Explore built-in widgets interactively, edit properties, try themes and sizes,
and copy Rust builder code.

Pass --registry PATH (repeatable) to also browse and search an offline JSON
widget catalog (read-only docs, examples and compatibility; no code executed).

Options:
  --registry PATH   Load an offline JSON widget catalog (repeatable)";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewSize {
    Auto,
    Fixed { w: u16, h: u16 },
}

const SIZE_PRESETS: &[PreviewSize] = &[
    PreviewSize::Auto,
    PreviewSize::Fixed { w: 28, h: 6 },
    PreviewSize::Fixed { w: 40, h: 8 },
    PreviewSize::Fixed { w: 54, h: 11 },
    PreviewSize::Fixed { w: 72, h: 16 },
];

impl PreviewSize {
    fn label(self) -> String {
        match self {
            Self::Auto => "Auto".to_owned(),
            Self::Fixed { w, h } => format!("{w}×{h}"),
        }
    }

    fn fit(self, available: (u16, u16)) -> (u16, u16) {
        match self {
            Self::Auto => available,
            Self::Fixed { w, h } => (
                w.min(available.0.saturating_sub(2)),
                h.min(available.1.saturating_sub(2)),
            ),
        }
    }

    fn next_preset(self) -> Self {
        let idx = SIZE_PRESETS
            .iter()
            .position(|preset| *preset == self)
            .map_or(0, |i| (i + 1) % SIZE_PRESETS.len());
        SIZE_PRESETS[idx]
    }

    fn adjust(self, dw: i16, dh: i16, fallback: (u16, u16)) -> Self {
        let (base_w, base_h) = match self {
            Self::Auto => fallback,
            Self::Fixed { w, h } => (w, h),
        };
        let w = (i32::from(base_w) + i32::from(dw)).clamp(12, 120) as u16;
        let h = (i32::from(base_h) + i32::from(dh)).clamp(3, 40) as u16;
        Self::Fixed { w, h }
    }
}

pub struct Playground {
    slots: SlotRegistry<usize>,
    registries: LoadedRegistries,
}

impl Playground {
    #[cfg(test)]
    pub fn new() -> Self {
        Self::with_registries(LoadedRegistries::default())
    }

    pub(crate) fn with_registries(registries: LoadedRegistries) -> Self {
        let mut slots = SlotRegistry::new();
        slots.register("toolbar", "index", 0, |index: &usize| {
            Some(Text::new(format!("{:02} / {:02}", index + 1, CATALOG.len())).into())
        });
        Self { slots, registries }
    }

    fn has_registries(&self) -> bool {
        !self.registries.widgets.is_empty()
    }
}

pub struct State {
    page: crate::guide::Page,
    index: usize,
    configs: Vec<WidgetConfig>,
    theme_idx: usize,
    preview_size: PreviewSize,
    copy_notice: Option<String>,
}

impl State {
    fn active_config(&self) -> &WidgetConfig {
        &self.configs[self.index]
    }

    fn active_config_mut(&mut self) -> &mut WidgetConfig {
        &mut self.configs[self.index]
    }

    fn active_theme(&self) -> ThemeEntry {
        THEMES[self.theme_idx]
    }

    fn current_code(&self) -> String {
        emit_builder_code(self.active_config(), self.active_theme())
    }
}

#[derive(Clone, Copy)]
struct PreviewLayout {
    roomy: bool,
    sidebar_width: u16,
    slim: bool,
    preview_w: u16,
    preview_h: u16,
    props_rows: Option<u16>,
    code_height: Length,
}

impl State {
    // The preview and Copy must use the same cell budget, including the outline
    // around fixed presets. The fit argument never changes the source line count.
    fn preview_layout(&self, viewport: Rect, properties: usize) -> (PreviewLayout, String) {
        let source = self.current_code();
        let layout = self.layout(viewport, properties, &source);
        let source = catalog::code_for_stage(
            self.active_config(),
            self.active_theme(),
            self.preview_size.fit((layout.preview_w, layout.preview_h)),
        )
        .unwrap_or(source);
        (layout, source)
    }

    fn layout(&self, viewport: Rect, properties: usize, source: &str) -> PreviewLayout {
        let preferred = self.active_config().preferred_preview_height();
        if is_compact(viewport) {
            // Four single-line labels and one outer frame.
            let (preview_h, props, code) =
                stacked_rows(viewport.h.saturating_sub(6), properties, source, preferred);
            return PreviewLayout {
                roomy: false,
                sidebar_width: 0,
                slim: false,
                preview_w: viewport.w.saturating_sub(4),
                preview_h,
                props_rows: Some(props),
                code_height: Length::Px(code),
            };
        }
        // The tallest property pane needs 16 rows including borders. Leave
        // three for code, two for its border and three for toolbars and gap.
        let roomy = viewport.w >= 108 && viewport.h >= 24;
        let sidebar_width = if roomy { 24 } else { 22 };
        // Toolbar and shortcuts occupy one row each. The preview, property
        // and code frames share the rest, including their borders.
        let workspace_w = viewport.w.saturating_sub(sidebar_width + 3);
        let auto = self.preview_size == PreviewSize::Auto;
        // With two rows each for properties and code, a framed stack uses
        // twelve rows outside the stage. Reuse compact controls to save three.
        let slim = auto && !roomy && preferred > viewport.h.saturating_sub(12);
        let (preview_w, preview_h, props_rows, code_height) = if roomy {
            // Leave a one-cell gap around the 34-column property pane and code.
            let mut top = (u32::from(viewport.h.saturating_sub(3)) * 3 / 5) as u16;
            if auto {
                top = top.max(preferred + 2).min(viewport.h - 7);
            }
            (
                workspace_w.saturating_sub(35 + 4),
                top - 2,
                None,
                Length::Flex(1),
            )
        } else {
            let (preview, props, code) = stacked_rows(
                viewport.h.saturating_sub(if slim { 5 } else { 8 }),
                properties,
                source,
                preferred,
            );
            (
                workspace_w.saturating_sub(4),
                preview,
                Some(props),
                Length::Px(if slim { code } else { code + 2 }),
            )
        };
        PreviewLayout {
            roomy,
            sidebar_width,
            slim,
            preview_w,
            preview_h,
            props_rows,
            code_height,
        }
    }
}

pub enum Message {
    Read {
        body: &'static str,
        return_to_search: bool,
    },
    OpenWidgetSearch,
    OpenThemeSearch,
    OpenDocsSearch,
    OpenWidgetDocs,
    OpenRegistrySearch,
    OpenRegistryWidget {
        index: usize,
        return_to: RegistryReturn,
    },
    CopyRegistrySnippet(usize),
    SelectWidget(usize),
    SelectTheme(usize),
    CycleTheme(isize),
    CycleSize,
    AdjustSize(i16, i16),
    SetBool(&'static str, bool),
    SetRange(&'static str, i32),
    SetIndices(&'static str, Vec<usize>),
    SetPathExpanded(&'static str, String, bool),
    CycleChoice(&'static str, isize),
    SetText(&'static str, String),
    TogglePrimaryVariant,
    Step(i32),
    PreviewClicked,
    EscapePreview,
    ResetProps,
    #[cfg(test)]
    UseStarterCommands,
    CopyCode,
}

impl Component for Playground {
    type Properties = ();
    type State = State;
    type Message = Message;

    fn create_state(&self, _: &()) -> State {
        State {
            page: crate::guide::Page::Demo,
            index: 0,
            configs: CATALOG
                .iter()
                .map(|meta| WidgetConfig::default_for(meta.id))
                .collect(),
            theme_idx: 0,
            preview_size: PreviewSize::Auto,
            copy_notice: None,
        }
    }

    fn update(&mut self, msg: Message, ctx: &mut Context<Self>) -> Update {
        match msg {
            #[cfg(test)]
            Message::UseStarterCommands => {
                let registry = ctx.command_registry();
                registry.unregister("app.inspect-widget");
                registry.unregister("app.toggle-devtools");
            }
            Message::Read {
                body,
                return_to_search,
            } => {
                ctx.state.page = crate::guide::Page::Article {
                    body,
                    return_to_search,
                };
                ctx.request_focus("guide");
            }
            Message::OpenWidgetSearch => {
                ctx.state.page = crate::guide::Page::WidgetSearch;
                ctx.request_focus("widget-search");
            }
            Message::OpenThemeSearch => {
                ctx.state.page = crate::guide::Page::ThemeSearch;
                ctx.request_focus("theme-search");
            }
            Message::OpenDocsSearch => {
                ctx.state.page = crate::guide::Page::Search;
                ctx.request_focus("topic");
            }
            Message::OpenWidgetDocs => {
                let name = CATALOG[ctx.state.index].name;
                if let Some(body) = crate::guide::article_for_widget(name) {
                    ctx.state.page = crate::guide::Page::Article {
                        body,
                        return_to_search: false,
                    };
                    ctx.request_focus("guide");
                } else {
                    ctx.state.page = crate::guide::Page::Search;
                    ctx.request_focus("topic");
                }
            }
            Message::OpenRegistrySearch => {
                if self.has_registries() {
                    ctx.state.page = crate::guide::Page::RegistrySearch;
                    ctx.state.copy_notice = None;
                    ctx.request_focus("registry-search");
                }
            }
            Message::OpenRegistryWidget { index, return_to } => {
                if index < self.registries.widgets.len() {
                    ctx.state.active_config_mut().collapse_transient_overlays();
                    ctx.state.page = crate::guide::Page::RegistryDetail { index, return_to };
                    ctx.state.copy_notice = None;
                    ctx.request_focus("registry-detail");
                }
            }
            Message::CopyRegistrySnippet(index) => {
                if let Some(widget) = self.registries.widgets.get(index) {
                    let snippet = registry_view::copy_snippet(widget);
                    let line_count = snippet.lines().count();
                    match ctx.clipboard().copy(&snippet) {
                        Ok(()) => {
                            let msg = format!(
                                "Copied {line_count} {} for {}",
                                if line_count == 1 { "line" } else { "lines" },
                                widget.name
                            );
                            ctx.toast().push(Toast::new(msg.clone()).duration(2.5));
                            ctx.state.copy_notice = Some(msg);
                        }
                        Err(err) => {
                            let msg = format!("Copy failed: {err}");
                            ctx.toast().push(Toast::new(msg.clone()).duration(3.5));
                            ctx.state.copy_notice = Some(msg);
                        }
                    }
                }
            }
            Message::SelectWidget(index) => {
                ctx.state.active_config_mut().collapse_transient_overlays();
                ctx.state.index = index.min(CATALOG.len().saturating_sub(1));
                let leaving_overlay = !matches!(ctx.state.page, crate::guide::Page::Demo);
                ctx.state.page = crate::guide::Page::Demo;
                ctx.state.copy_notice = None;
                if leaving_overlay {
                    restore_demo_focus(ctx);
                }
            }
            Message::SelectTheme(index) => {
                ctx.state.theme_idx = index.min(THEMES.len().saturating_sub(1));
                let leaving_overlay = !matches!(ctx.state.page, crate::guide::Page::Demo);
                ctx.state.page = crate::guide::Page::Demo;
                ctx.state.copy_notice = None;
                if leaving_overlay {
                    restore_demo_focus(ctx);
                }
            }
            Message::CycleTheme(delta) => {
                let len = THEMES.len() as isize;
                ctx.state.theme_idx =
                    (ctx.state.theme_idx as isize + delta).rem_euclid(len) as usize;
                ctx.state.copy_notice = None;
            }
            Message::CycleSize => {
                ctx.state.preview_size = ctx.state.preview_size.next_preset();
            }
            Message::AdjustSize(dw, dh) => {
                let fallback = default_fixed_size(ctx.viewport());
                ctx.state.preview_size = ctx.state.preview_size.adjust(dw, dh, fallback);
            }
            Message::SetBool(prop_id, value) => {
                ctx.state.active_config_mut().set_bool(prop_id, value);
                ctx.state.copy_notice = None;
            }
            Message::SetRange(prop_id, value) => {
                ctx.state.active_config_mut().set_range(prop_id, value);
                ctx.state.copy_notice = None;
            }
            Message::SetIndices(prop_id, values) => {
                ctx.state.active_config_mut().set_indices(prop_id, values);
                ctx.state.copy_notice = None;
            }
            Message::SetPathExpanded(prop_id, path, expanded) => {
                ctx.state
                    .active_config_mut()
                    .set_path_expanded(prop_id, path, expanded);
                ctx.state.copy_notice = None;
            }
            Message::CycleChoice(prop_id, delta) => {
                ctx.state.active_config_mut().cycle_choice(prop_id, delta);
                ctx.state.copy_notice = None;
            }
            Message::SetText(prop_id, value) => {
                ctx.state.active_config_mut().set_text(prop_id, value);
                ctx.state.copy_notice = None;
            }
            Message::PreviewClicked => {
                ctx.toast().push(Toast::new("Button clicked"));
            }
            Message::EscapePreview => {
                restore_demo_focus(ctx);
            }
            Message::Step(delta) => {
                ctx.state.active_config_mut().step_primary_value(delta);
                ctx.state.copy_notice = None;
            }
            Message::TogglePrimaryVariant => {
                ctx.state.active_config_mut().toggle_primary_variant();
                ctx.state.copy_notice = None;
            }
            Message::ResetProps => {
                let id = CATALOG[ctx.state.index].id;
                ctx.state.configs[ctx.state.index].reset(id);
                ctx.state.copy_notice = None;
            }
            Message::CopyCode => {
                let (_, code) = ctx
                    .state
                    .preview_layout(ctx.viewport(), ctx.state.active_config().prop_specs().len());
                let line_count = code.lines().count();
                match ctx.clipboard().copy(&code) {
                    Ok(()) => {
                        let msg = format!(
                            "Copied {line_count} {} for {}",
                            if line_count == 1 { "line" } else { "lines" },
                            CATALOG[ctx.state.index].name
                        );
                        ctx.toast().push(Toast::new(msg.clone()).duration(2.5));
                        ctx.state.copy_notice = Some(msg);
                    }
                    Err(err) => {
                        let msg = format!("Copy failed: {err}");
                        ctx.toast().push(Toast::new(msg.clone()).duration(3.5));
                        ctx.state.copy_notice = Some(msg);
                    }
                }
            }
        }
        Update::render()
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        use crate::guide::Page;
        let message = match (&ctx.state.page, key.code) {
            (Page::Demo, KeyCode::Char('k' | 'p')) if key.mods == KeyMods::CTRL => {
                Message::OpenWidgetSearch
            }
            _ if key.mods != KeyMods::NONE && key.mods != KeyMods::SHIFT => {
                return KeyUpdate::unhandled(Update::none());
            }
            (
                Page::Article {
                    return_to_search: true,
                    ..
                },
                KeyCode::Esc,
            ) => Message::OpenDocsSearch,
            (Page::RegistryDetail { return_to, .. }, KeyCode::Esc) => match return_to {
                RegistryReturn::Demo => Message::SelectWidget(ctx.state.index),
                RegistryReturn::WidgetSearch => Message::OpenWidgetSearch,
                RegistryReturn::RegistrySearch => Message::OpenRegistrySearch,
                RegistryReturn::DocsSearch => Message::OpenDocsSearch,
            },
            (Page::RegistryDetail { index, .. }, KeyCode::Char('c')) => {
                Message::CopyRegistrySnippet(*index)
            }
            (Page::RegistryDetail { .. }, KeyCode::Char('R')) => Message::OpenRegistrySearch,
            (Page::RegistryDetail { .. }, KeyCode::Char('f')) => Message::OpenWidgetSearch,
            (Page::RegistryDetail { .. }, KeyCode::Char('/')) => Message::OpenDocsSearch,
            (
                Page::Article { .. }
                | Page::Search
                | Page::WidgetSearch
                | Page::ThemeSearch
                | Page::RegistrySearch,
                KeyCode::Esc,
            ) => Message::SelectWidget(ctx.state.index),
            (Page::Demo, code) => match code {
                KeyCode::Esc
                    if text_prop_has_focus(ctx) || ctx.has_focus_within_key("preview-stage") =>
                {
                    restore_demo_focus(ctx);
                    return KeyUpdate::handled(Update::render());
                }
                KeyCode::Char('q') | KeyCode::Esc => {
                    ctx.quit();
                    return KeyUpdate::handled(Update::none());
                }
                KeyCode::Char(c @ '1'..='6') => Message::SelectWidget(c as usize - '1' as usize),
                KeyCode::Char('/') => Message::OpenDocsSearch,
                KeyCode::Char('f') => Message::OpenWidgetSearch,
                KeyCode::Char('t') => Message::OpenThemeSearch,
                KeyCode::Char('T') => Message::CycleTheme(1),
                KeyCode::Char('s') => Message::CycleSize,
                KeyCode::Char('[') => Message::AdjustSize(-4, 0),
                KeyCode::Char(']') => Message::AdjustSize(4, 0),
                KeyCode::Char('{') => Message::AdjustSize(0, -2),
                KeyCode::Char('}') => Message::AdjustSize(0, 2),
                KeyCode::Char('c') => Message::CopyCode,
                KeyCode::Char('r') => Message::ResetProps,
                KeyCode::Char('R') if self.has_registries() => Message::OpenRegistrySearch,
                KeyCode::Char('g') => Message::OpenWidgetDocs,
                KeyCode::Char('v') => Message::TogglePrimaryVariant,
                KeyCode::Char('+' | '=') => Message::Step(1),
                KeyCode::Char('-') => Message::Step(-1),
                _ => return KeyUpdate::unhandled(Update::none()),
            },
            _ => return KeyUpdate::unhandled(Update::none()),
        };
        KeyUpdate::handled(self.update(message, ctx))
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        match ctx.state.page {
            crate::guide::Page::WidgetSearch => {
                return widget_search_view(ctx, &self.registries);
            }
            crate::guide::Page::ThemeSearch => return theme_search_view(ctx),
            crate::guide::Page::Search => return crate::guide::search(ctx, &self.registries),
            crate::guide::Page::Article {
                body,
                return_to_search,
            } => return crate::guide::article(body, return_to_search),
            crate::guide::Page::RegistrySearch => {
                return registry_view::search_view(ctx, &self.registries);
            }
            crate::guide::Page::RegistryDetail { index, return_to } => {
                if let Some(widget) = self.registries.widgets.get(index) {
                    return registry_view::detail_view(
                        widget,
                        return_to,
                        ctx.state.copy_notice.as_deref(),
                    );
                }
            }
            crate::guide::Page::Demo => {}
        }

        let viewport = ctx.viewport();
        let compact = is_compact(viewport);

        let accent = Style::new().fg(Color::Rgb(92, 220, 192));
        let code_style = Style::new().fg(Color::Rgb(255, 195, 120));
        let muted = Style::new().dim();
        let link = ctx.link();

        let meta = CATALOG[ctx.state.index];
        let theme = ctx.state.active_theme();
        let specs = ctx.state.active_config().prop_specs();
        let (layout, source) = ctx.state.preview_layout(viewport, specs.len());
        let PreviewLayout {
            roomy,
            sidebar_width,
            slim,
            preview_w,
            preview_h,
            props_rows,
            code_height,
        } = layout;

        let hooks = PreviewHooks {
            stage_size: ctx.state.preview_size.fit((preview_w, preview_h)),
            on_range: Some(link.callback(|(id, value)| Message::SetRange(id, value))),
            on_bool: Some(link.callback(|(id, value)| Message::SetBool(id, value))),
            on_text: Some(link.callback(|(id, value)| Message::SetText(id, value))),
            on_indices: Some(link.callback(|(id, values)| Message::SetIndices(id, values))),
            on_path_toggle: Some(
                link.callback(|(id, path, expanded)| Message::SetPathExpanded(id, path, expanded)),
            ),
            on_button_click: Some(link.callback(|_| Message::PreviewClicked)),
            on_escape_preview: Some(link.callback(|_| Message::EscapePreview)),
        };
        let preview_element = build_preview_element(ctx.state.active_config(), theme, &hooks);

        if compact {
            return self.compact_view(
                ctx,
                meta,
                theme,
                preview_element,
                layout,
                &specs,
                &source,
                accent,
                code_style,
                muted,
            );
        }

        // Top toolbar: action buttons skip sequential Tab so Tab #1 lands on the widget list.
        let mut toolbar = HStack::new()
            .height(Length::Px(1))
            .gap(1)
            .child(Text::new("LIPAN   /   Playground").style(accent.bold()))
            .child(Spacer::new())
            .child(
                Button::new("Find f")
                    .tab_stop(false)
                    .on_click(link.callback(|_| Message::OpenWidgetSearch))
                    .key("find-widget")
                    .automation_id("find-widget"),
            );
        if viewport.w >= 96 {
            toolbar = toolbar
                .child(
                    Button::new("Theme t")
                        .tab_stop(false)
                        .on_click(link.callback(|_| Message::OpenThemeSearch))
                        .key("theme-button")
                        .automation_id("theme-button"),
                )
                .child(
                    Button::new("Size s")
                        .tab_stop(false)
                        .on_click(link.callback(|_| Message::CycleSize))
                        .key("size-button")
                        .automation_id("size-button"),
                );
        }
        toolbar = toolbar.child(
            Button::new("Copy c")
                .tab_stop(false)
                .on_click(link.callback(|_| Message::CopyCode))
                .key("copy-code")
                .automation_id("copy-code"),
        );
        if viewport.w >= 96 {
            if self.has_registries() {
                toolbar = toolbar.child(
                    Button::new("Registry R")
                        .tab_stop(false)
                        .on_click(link.callback(|_| Message::OpenRegistrySearch))
                        .key("registry-catalog")
                        .automation_id("registry-catalog"),
                );
            }
            toolbar = toolbar.child(
                Button::new("Docs /")
                    .tab_stop(false)
                    .on_click(link.callback(|_| Message::OpenDocsSearch))
                    .key("open-docs")
                    .automation_id("open-docs"),
            );
        }
        for child in self.slots.render("toolbar", &ctx.state.index) {
            toolbar = toolbar.child(child);
        }

        // Left sidebar: scrollable widget list (built-ins, plus read-only registry entries if loaded).
        let builtin_count = CATALOG.len();
        let sidebar_items = CATALOG.iter().map(|entry| ListItem::new(entry.name)).chain(
            self.registries
                .widgets
                .iter()
                .map(|widget| ListItem::new(widget.name.clone())),
        );
        let menu = List::new()
            .items(sidebar_items)
            .selected(ctx.state.index)
            .on_select(link.callback(move |e: ListEvent| {
                if e.index < builtin_count {
                    Message::SelectWidget(e.index)
                } else {
                    Message::OpenRegistryWidget {
                        index: e.index - builtin_count,
                        return_to: RegistryReturn::Demo,
                    }
                }
            }))
            .render_rows(move |row| {
                let prefix = if row.selected { "›" } else { " " };
                let badge = if row.index < 6 {
                    format!("{}", row.index + 1)
                } else if row.index >= builtin_count {
                    "R".to_owned()
                } else {
                    "·".to_owned()
                };
                Text::new(format!("{prefix} {badge} {}", row.label()[0].content))
                    .style(if row.selected {
                        accent.bold()
                    } else {
                        row.style
                    })
                    .into()
            })
            .key("widget-list")
            .automation_id("widget-list");
        let sidebar = Frame::new()
            .width(Length::Px(sidebar_width))
            .title("Widgets")
            .footer_left("f find · g docs")
            .border(true)
            .padding((0, 0))
            .child(menu);

        let (stage_el, size_note) = build_preview_stage(
            preview_element,
            ctx.state.preview_size,
            (preview_w, preview_h),
        );
        let preview_frame = Frame::new()
            .title(format!("{} · {}", meta.name, meta.category))
            .footer_left(format!(
                "{size_note} · Theme: {} ({})",
                theme.name, theme.kind
            ))
            .border(true)
            .padding((0, 1))
            .child(stage_el);

        let props_panel = if slim && let Some(rows) = props_rows {
            inline_props(ctx, &specs, accent, rows)
        } else {
            build_props_panel(
                ctx,
                &specs,
                theme,
                ctx.state.preview_size,
                accent,
                props_rows,
            )
        };

        let code = code_scroll(&source, code_style)
            .height(if slim { code_height } else { Length::Flex(1) })
            .key(format!("code-scroll-{}", meta.name))
            .automation_id("code-scroll");
        let notice = ctx.state.copy_notice.as_deref();
        let code_frame: Element = if slim {
            VStack::new()
                .height(Length::Auto)
                .child(
                    Text::new(notice.unwrap_or("Builder (c copy)"))
                        .height(Length::Px(1))
                        .style(muted),
                )
                .child(code)
                .into()
        } else {
            Frame::new()
                .height(code_height)
                .title("Builder Code")
                .footer_left(notice.unwrap_or(meta.summary).to_owned())
                .footer_right("c copy")
                .border(true)
                .padding((0, 1))
                .child(code)
                .into()
        };

        let workspace = if roomy {
            let top = HStack::new()
                .height(Length::Px(preview_h + 2))
                .gap(1)
                .child(preview_frame)
                .child(props_panel);
            VStack::new().gap(1).child(top).child(code_frame)
        } else {
            VStack::new()
                .gap(0)
                .child(preview_frame)
                .child(props_panel)
                .child(code_frame)
        };

        let body = HStack::new().gap(1).child(sidebar).child(workspace);
        let hint = match (roomy, self.has_registries()) {
            (true, true) => {
                "f find · R registry · t theme · s size ([/]{/}) · v · +/- · r reset · c copy · g docs · / ref · q"
            }
            (true, false) => {
                "f find · t theme · s size ([/]{/}) · v toggle · +/- step · r reset · c copy · g docs · / ref · q quit"
            }
            (false, true) => "f find · R registry · t theme · s size · c copy · g docs · / ref · q",
            (false, false) => {
                "f find · t theme · s size · v · +/- · c copy · g docs · / ref · q quit"
            }
        };

        VStack::new()
            .padding((0, 1))
            .gap(0)
            .child(toolbar)
            .child(body)
            .child(Text::new(hint).height(Length::Px(1)).style(muted))
            .into()
    }
}

impl Playground {
    #[allow(clippy::too_many_arguments)]
    fn compact_view(
        &self,
        ctx: &Context<Self>,
        meta: catalog::WidgetMeta,
        theme: ThemeEntry,
        preview_element: Element,
        layout: PreviewLayout,
        specs: &[PropSpec],
        source: &str,
        accent: Style,
        code_style: Style,
        muted: Style,
    ) -> Element {
        let mut toolbar = HStack::new()
            .height(Length::Px(1))
            .child(Text::new("LIPAN / Playground").style(accent.bold()))
            .child(Spacer::new())
            .child(Text::new(format!("{} · ", theme.name)).style(muted));
        for child in self.slots.render("toolbar", &ctx.state.index) {
            toolbar = toolbar.child(child);
        }

        let props_rows = layout.props_rows.unwrap_or_default();
        let (stage_el, size_note) = build_preview_stage(
            preview_element,
            ctx.state.preview_size,
            (layout.preview_w, layout.preview_h),
        );

        let code_header = ctx
            .state
            .copy_notice
            .as_deref()
            .unwrap_or("Builder (c copy)");
        let panel = VStack::new()
            .padding((0, 1))
            .child(
                HStack::new()
                    .height(Length::Px(1))
                    .child(Text::new(meta.name).style(accent.bold()))
                    .child(Spacer::new())
                    .child(Text::new(size_note).style(muted)),
            )
            .child(stage_el)
            .child(inline_props(ctx, specs, accent, props_rows))
            .child(Text::new(code_header).height(Length::Px(1)).style(muted))
            .child(
                code_scroll(source, code_style)
                    .height(layout.code_height)
                    .key(format!("code-scroll-{}", meta.name))
                    .automation_id("code-scroll"),
            );

        let body = Frame::new()
            .title("Preview")
            .border(true)
            .padding((0, 0))
            .child(panel);

        VStack::new()
            .padding(0)
            .gap(0)
            .child(toolbar)
            .child(body)
            .child(
                Text::new(if self.has_registries() {
                    "f find · R registry · t theme · c copy · / docs · q"
                } else {
                    "f find · t theme · s size · c copy · / docs · q"
                })
                .height(Length::Px(1))
                .style(muted),
            )
            .into()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WidgetChoice {
    BuiltIn(usize),
    Registry(usize),
}

fn widget_search_view(ctx: &Context<Playground>, registries: &LoadedRegistries) -> Element {
    let active_idx = ctx.state.index;
    let builtin_items = CATALOG.iter().enumerate().map(|(index, entry)| {
        let mut item = SearchItem::new(entry.name, WidgetChoice::BuiltIn(index))
            .description(format!("{} — {}", entry.category, entry.summary))
            .active(index == active_idx);
        for word in entry.keywords.split_whitespace() {
            item = item.alias(word);
        }
        item.alias(entry.category)
    });
    let registry_items = registries
        .widgets
        .iter()
        .enumerate()
        .map(|(index, widget)| {
            let badge = match &widget.registry_name {
                Some(name) => format!("[registry: {name}]"),
                None => "[registry]".to_owned(),
            };
            let mut item = SearchItem::new(widget.name.clone(), WidgetChoice::Registry(index))
                .description(format!(
                    "{badge} {}",
                    registry_view::compact_summary(widget)
                ))
                .alias(widget.category.clone())
                .alias("registry");
            if let Some(crate_name) = &widget.crate_name {
                item = item.alias(crate_name.clone());
            }
            if let Some(reg_name) = &widget.registry_name {
                item = item.alias(reg_name.clone());
            }
            for feature in &widget.features {
                item = item.alias(feature.clone());
            }
            for tag in &widget.tags {
                item = item.alias(tag.clone());
            }
            item
        });
    Frame::new()
        .border(true)
        .title("Find widget")
        .padding((0, 1))
        .footer_left("Enter select · Esc return")
        .child(
            SearchPalette::new()
                .input_key("widget-search")
                .sync_match_limit(usize::MAX)
                .activate_on_click(true)
                .items(builtin_items.chain(registry_items))
                .placeholder("Search widgets by name, category or keyword")
                .on_activate(ctx.link().callback(|event: SearchEvent<WidgetChoice>| {
                    match event.item.value {
                        WidgetChoice::BuiltIn(index) => Message::SelectWidget(index),
                        WidgetChoice::Registry(index) => Message::OpenRegistryWidget {
                            index,
                            return_to: RegistryReturn::WidgetSearch,
                        },
                    }
                }))
                .automation_id("widget-search"),
        )
        .into()
}

fn theme_search_view(ctx: &Context<Playground>) -> Element {
    let active_idx = ctx.state.theme_idx;
    let items = THEMES.iter().enumerate().map(|(index, entry)| {
        SearchItem::new(entry.name, index)
            .description(format!("{} · {}", entry.kind, entry.ctor))
            .alias(entry.id)
            .alias(entry.kind)
            .active(index == active_idx)
    });
    Frame::new()
        .border(true)
        .title("Select preview theme")
        .padding((0, 1))
        .footer_left("Enter apply · Esc return")
        .child(
            SearchPalette::new()
                .input_key("theme-search")
                .sync_match_limit(usize::MAX)
                .activate_on_click(true)
                .items(items)
                .placeholder("Search themes (e.g. dracula, nord, light)")
                .on_activate(
                    ctx.link().callback(|event: SearchEvent<usize>| {
                        Message::SelectTheme(event.item.value)
                    }),
                )
                .automation_id("theme-search"),
        )
        .into()
}

fn build_props_panel(
    ctx: &Context<Playground>,
    specs: &[PropSpec],
    theme: ThemeEntry,
    preview_size: PreviewSize,
    accent: Style,
    props_rows: Option<u16>,
) -> Element {
    let link = ctx.link();
    let muted = Style::new().dim();

    if let Some(rows) = props_rows {
        Frame::new()
            .height(Length::Px(rows + 2))
            .title("Properties")
            .footer_right("r reset")
            .border(true)
            .padding((0, 1))
            .child(inline_props(ctx, specs, accent, rows))
            .into()
    } else {
        let mut content = VStack::new().gap(0).height(Length::Auto);
        for spec in specs {
            content = content.child(render_prop_control(spec, link, accent, false));
        }

        content = content
            .child(Divider::horizontal())
            .child(Text::new("Environment").style(muted))
            .child(
                HStack::new()
                    .height(Length::Px(1))
                    .gap(1)
                    .child(
                        Button::new("◂")
                            .padding((0, 0))
                            .on_click(link.callback(|_| Message::CycleTheme(-1)))
                            .key("theme-prev")
                            .automation_id("theme-prev"),
                    )
                    .child(
                        Button::new(theme.name)
                            .width(Length::Flex(1))
                            .on_click(link.callback(|_| Message::OpenThemeSearch))
                            .key("theme-pick")
                            .automation_id("theme-pick"),
                    )
                    .child(
                        Button::new("▸")
                            .padding((0, 0))
                            .on_click(link.callback(|_| Message::CycleTheme(1)))
                            .key("theme-next")
                            .automation_id("theme-next"),
                    ),
            )
            .child(
                HStack::new()
                    .height(Length::Px(1))
                    .gap(1)
                    .child(Text::new("Size").style(muted))
                    .child(Spacer::new())
                    .child(
                        Button::new(preview_size.label())
                            .on_click(link.callback(|_| Message::CycleSize))
                            .key("size-cycle")
                            .automation_id("size-cycle"),
                    ),
            )
            .child(
                HStack::new()
                    .height(Length::Px(1))
                    .gap(1)
                    .child(
                        Button::new("W-")
                            .on_click(link.callback(|_| Message::AdjustSize(-4, 0)))
                            .key("size-w-dec")
                            .automation_id("size-w-dec"),
                    )
                    .child(
                        Button::new("W+")
                            .on_click(link.callback(|_| Message::AdjustSize(4, 0)))
                            .key("size-w-inc")
                            .automation_id("size-w-inc"),
                    )
                    .child(
                        Button::new("H-")
                            .on_click(link.callback(|_| Message::AdjustSize(0, -2)))
                            .key("size-h-dec")
                            .automation_id("size-h-dec"),
                    )
                    .child(
                        Button::new("H+")
                            .on_click(link.callback(|_| Message::AdjustSize(0, 2)))
                            .key("size-h-inc")
                            .automation_id("size-h-inc"),
                    ),
            )
            .child(
                HStack::new()
                    .height(Length::Px(1))
                    .gap(1)
                    .child(
                        Button::new("Reset r")
                            .on_click(link.callback(|_| Message::ResetProps))
                            .key("reset-props")
                            .automation_id("reset-props"),
                    )
                    .child(
                        Button::new("Docs g")
                            .on_click(link.callback(|_| Message::OpenWidgetDocs))
                            .key("widget-docs")
                            .automation_id("widget-docs"),
                    ),
            );

        Frame::new()
            .width(Length::Px(34))
            .title("Properties")
            .footer_right("r reset")
            .border(true)
            .padding((0, 1))
            .child(
                ScrollView::new()
                    .scrollbar(true)
                    .child(content)
                    .key("props-scroll"),
            )
            .into()
    }
}

fn inline_props(
    ctx: &Context<Playground>,
    specs: &[PropSpec],
    accent: Style,
    rows: u16,
) -> Element {
    let mut scroll = ScrollView::new()
        .height(Length::Px(rows))
        .scrollbar(true)
        .virtualize(false);
    for spec in specs {
        let key = if matches!(spec.control, PropControl::Text(_)) {
            format!("prop-text-{}", spec.id)
        } else {
            format!("prop-{}", spec.id)
        };
        if ctx.has_focus_within_key(key.clone()) {
            scroll = scroll.reveal_key(key);
        }
        scroll = scroll.child(render_prop_control(spec, ctx.link(), accent, true));
    }
    scroll.key("props-scroll")
}

fn render_prop_control(
    spec: &PropSpec,
    link: &Link<Message>,
    accent: Style,
    inline: bool,
) -> Element {
    let prop_id = spec.id;
    let key_name = format!("prop-{prop_id}");
    match &spec.control {
        PropControl::Bool(checked) => {
            Checkbox::new(*checked)
                .label(spec.label)
                .on_toggle(link.callback(move |e: CheckboxEvent| {
                    Message::SetBool(prop_id, e.state.is_checked())
                }))
                .key(key_name.clone())
                .automation_id(key_name)
        }
        PropControl::Range {
            value,
            min,
            max,
            step,
        } => {
            let slider = Slider::new(f64::from(*value))
                .min(f64::from(*min))
                .max(f64::from(*max))
                .step(f64::from(*step))
                .show_value(false)
                .filled_track_style(accent)
                .on_change(
                    link.callback(move |v: f64| Message::SetRange(prop_id, v.round() as i32)),
                )
                .key(key_name.clone())
                .automation_id(key_name);
            if inline {
                HStack::new()
                    .height(Length::Px(1))
                    .gap(1)
                    .child(Text::new(spec.label).style(Style::new().dim()))
                    .child(slider)
                    .child(Text::new(value.to_string()))
                    .into()
            } else {
                VStack::new()
                    .height(Length::Auto)
                    .gap(0)
                    .child(
                        HStack::new()
                            .height(Length::Px(1))
                            .child(Text::new(spec.label).style(Style::new().dim()))
                            .child(Spacer::new())
                            .child(Text::new(value.to_string())),
                    )
                    .child(slider)
                    .into()
            }
        }
        PropControl::Choice { selected, options } => {
            let current = options.get(*selected).copied().unwrap_or("");
            HStack::new()
                .height(Length::Px(1))
                .gap(1)
                .child(Text::new(spec.label).style(Style::new().dim()))
                .child(Spacer::new())
                .child(
                    Button::new(format!("{current} ▸"))
                        .on_click(link.callback(move |_| Message::CycleChoice(prop_id, 1)))
                        .key(key_name.clone())
                        .automation_id(key_name),
                )
                .into()
        }
        PropControl::Text(value) => {
            let text_key = format!("prop-text-{prop_id}");
            let input =
                Input::new(value.clone())
                    .border(false)
                    .style(Style::new().bg(Color::Rgb(34, 38, 46)))
                    .on_change(link.callback(move |e: InputEvent| {
                        Message::SetText(prop_id, e.value.to_string())
                    }))
                    .key(text_key)
                    .automation_id(key_name);
            if inline {
                HStack::new()
                    .height(Length::Px(1))
                    .gap(1)
                    .child(Text::new(format!("{}:", spec.label)).style(Style::new().dim()))
                    .child(input)
                    .into()
            } else {
                VStack::new()
                    .height(Length::Auto)
                    .gap(0)
                    .child(Text::new(spec.label).style(Style::new().dim()))
                    .child(input)
                    .into()
            }
        }
    }
}

fn is_compact(viewport: Rect) -> bool {
    viewport.w < 72 || viewport.h < 18
}

fn restore_demo_focus(ctx: &mut Context<Playground>) {
    if is_compact(ctx.viewport()) {
        ctx.blur();
    } else {
        ctx.request_focus("widget-list");
    }
}

fn text_prop_has_focus(ctx: &Context<Playground>) -> bool {
    ctx.state.active_config().prop_specs().iter().any(|spec| {
        matches!(spec.control, PropControl::Text(_))
            && ctx.has_focus_within_key(format!("prop-text-{}", spec.id))
    })
}

fn code_scroll(source: &str, code_style: Style) -> ScrollView {
    ScrollView::new()
        .scrollbar(true)
        .focusable(true)
        .virtualize(false)
        .children(
            source
                .lines()
                .map(|line| Text::new(line.to_owned()).style(code_style).into()),
        )
}

fn default_fixed_size(viewport: Rect) -> (u16, u16) {
    let w = viewport.w.saturating_sub(62).clamp(24, 56);
    let h = viewport.h.saturating_sub(14).clamp(5, 12);
    (w, h)
}

/// Split the usable rows between preview, properties and code. Reserve
/// enough for a bordered preview before distributing space to the scrollers.
/// When a widget requests a taller preview, borrow rows from the scrollable
/// code pane (and then properties) down to small minimums.
fn stacked_rows(
    available: u16,
    properties: usize,
    source: &str,
    preferred_preview: u16,
) -> (u16, u16, u16) {
    let budget = available.saturating_sub(5).max(available.min(2));
    let mut props = (properties.min(4) as u16).min(budget.div_ceil(2));
    let mut code = (source.lines().count().clamp(3, 7) as u16).min(budget - props);
    let mut preview = available - props - code;

    if preferred_preview > preview {
        let min_props = (properties.min(2) as u16).min(props);
        let min_code = 2.min(code);

        let from_code = (preferred_preview - preview).min(code - min_code);
        code -= from_code;
        preview += from_code;

        let from_props = (preferred_preview - preview).min(props - min_props);
        props -= from_props;
        preview += from_props;
    }

    (preview, props, code)
}

fn build_preview_stage(
    preview_element: Element,
    preview_size: PreviewSize,
    available: (u16, u16),
) -> (Element, String) {
    match preview_size {
        PreviewSize::Auto => {
            let stage = Frame::new()
                .border(false)
                .width(Length::Flex(1))
                .height(Length::Flex(1))
                .child(preview_element)
                .key("preview-stage")
                .automation_id("preview-stage");
            (stage, "Auto".to_owned())
        }
        PreviewSize::Fixed { w, h } => {
            let (eff_w, eff_h) = preview_size.fit(available);
            let label = if eff_w == w && eff_h == h {
                format!("{w}×{h}")
            } else {
                format!("{w}×{h} (fit {eff_w}×{eff_h})")
            };
            let stage = Frame::new()
                .border(false)
                .width(Length::Px(eff_w))
                .height(Length::Px(eff_h))
                .child(preview_element)
                .key("preview-stage")
                .automation_id("preview-stage");
            let outline = Frame::new()
                .border(true)
                .border_style(BorderStyle::Plain)
                .title(format!("{eff_w}×{eff_h}"))
                .width(Length::Px(eff_w.saturating_add(2)))
                .height(Length::Px(eff_h.saturating_add(2)))
                .child(stage);
            (
                VStack::new()
                    .width(Length::Flex(1))
                    .height(Length::Flex(1))
                    .child(outline)
                    .into(),
                label,
            )
        }
    }
}

enum CliAction {
    Help,
    Run { registries: Vec<PathBuf> },
}

fn parse_args(args: &[OsString]) -> std::result::Result<CliAction, String> {
    let mut registries = Vec::new();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        let text = arg.to_string_lossy();
        let (flag, inline) = match text.split_once('=') {
            Some((flag, value)) if flag.starts_with('-') => (flag, Some(value)),
            _ => (text.as_ref(), None),
        };
        match flag {
            "--help" | "-h" => return Ok(CliAction::Help),
            "--registry" => {
                let path = match inline {
                    Some(value) if !value.is_empty() => PathBuf::from(value),
                    Some(_) => return Err("--registry requires a file path".to_owned()),
                    None => iter
                        .next()
                        .filter(|v| !v.is_empty() && !v.as_encoded_bytes().starts_with(b"-"))
                        .map(PathBuf::from)
                        .ok_or_else(|| "--registry requires a file path".to_owned())?,
                };
                registries.push(path);
            }
            _ => return Err(format!("unknown argument {text}\n\n{HELP}")),
        }
    }
    Ok(CliAction::Run { registries })
}

pub fn run(args: &[OsString]) -> ExitCode {
    let registries = match parse_args(args) {
        Ok(CliAction::Help) => {
            println!("{HELP}");
            return ExitCode::SUCCESS;
        }
        Ok(CliAction::Run { registries }) => registries,
        Err(error) => {
            eprintln!("lipan: {error}");
            return ExitCode::FAILURE;
        }
    };
    let loaded = match crate::widgets::load_registries(&registries) {
        Ok(loaded) => loaded,
        Err(failure) => {
            eprintln!("lipan: {}", failure.message);
            return ExitCode::FAILURE;
        }
    };
    match App::new().mount(Playground::with_registries(loaded)).run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("lipan: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests;
