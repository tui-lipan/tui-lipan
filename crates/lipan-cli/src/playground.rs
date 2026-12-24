mod catalog;
mod themes;

use tui_lipan::SlotRegistry;
use tui_lipan::prelude::*;

use catalog::{
    CATALOG, PreviewHooks, PropControl, PropSpec, WidgetConfig, build_preview_element,
    emit_builder_code,
};
use themes::{THEMES, ThemeEntry};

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
}

impl Playground {
    pub fn new() -> Self {
        let mut slots = SlotRegistry::new();
        slots.register("toolbar", "index", 0, |index: &usize| {
            Some(Text::new(format!("{:02} / {:02}", index + 1, CATALOG.len())).into())
        });
        Self { slots }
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

pub enum Message {
    Read {
        body: &'static str,
        return_to_search: bool,
    },
    OpenWidgetSearch,
    OpenThemeSearch,
    OpenDocsSearch,
    OpenWidgetDocs,
    SelectWidget(usize),
    SelectTheme(usize),
    CycleTheme(isize),
    CycleSize,
    AdjustSize(i16, i16),
    SetBool(&'static str, bool),
    SetRange(&'static str, i32),
    CycleChoice(&'static str, isize),
    SetText(&'static str, String),
    TogglePrimaryVariant,
    ResetProps,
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
            Message::SelectWidget(index) => {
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
            Message::CycleChoice(prop_id, delta) => {
                ctx.state.active_config_mut().cycle_choice(prop_id, delta);
                ctx.state.copy_notice = None;
            }
            Message::SetText(prop_id, value) => {
                ctx.state.active_config_mut().set_text(prop_id, value);
                ctx.state.copy_notice = None;
            }
            Message::TogglePrimaryVariant => {
                ctx.state.active_config_mut().toggle_primary_variant();
                ctx.state.copy_notice = None;
            }
            Message::ResetProps => {
                let id = CATALOG[ctx.state.index].id;
                ctx.state.configs[ctx.state.index] = WidgetConfig::default_for(id);
                ctx.state.copy_notice = None;
            }
            Message::CopyCode => {
                let code = ctx.state.current_code();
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
        match (&ctx.state.page, key.code) {
            (Page::Demo, KeyCode::Char('/')) => {
                ctx.state.page = Page::Search;
                ctx.request_focus("topic");
                return KeyUpdate::handled(Update::render());
            }
            (
                Page::Article {
                    return_to_search: true,
                    ..
                },
                KeyCode::Esc,
            ) => {
                ctx.state.page = Page::Search;
                ctx.request_focus("topic");
                return KeyUpdate::handled(Update::render());
            }
            (
                Page::Article {
                    return_to_search: false,
                    ..
                },
                KeyCode::Esc,
            )
            | (Page::Search | Page::WidgetSearch | Page::ThemeSearch, KeyCode::Esc) => {
                ctx.state.page = Page::Demo;
                restore_demo_focus(ctx);
                return KeyUpdate::handled(Update::render());
            }
            (Page::Demo, _) => {}
            _ => return KeyUpdate::unhandled(Update::none()),
        }

        if key.mods.ctrl && matches!(key.code, KeyCode::Char('k') | KeyCode::Char('p')) {
            ctx.state.page = Page::WidgetSearch;
            ctx.request_focus("widget-search");
            return KeyUpdate::handled(Update::render());
        }

        if key.code == KeyCode::Esc && text_prop_has_focus(ctx) {
            ctx.request_focus("widget-list");
            return KeyUpdate::handled(Update::render());
        }

        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => ctx.quit(),
            KeyCode::Char(c @ '1'..='6') => {
                ctx.state.index = c as usize - '1' as usize;
                ctx.state.copy_notice = None;
            }
            KeyCode::Char('f') => {
                ctx.state.page = Page::WidgetSearch;
                ctx.request_focus("widget-search");
            }
            KeyCode::Char('t') => {
                ctx.state.page = Page::ThemeSearch;
                ctx.request_focus("theme-search");
            }
            KeyCode::Char('T') => {
                ctx.state.theme_idx = (ctx.state.theme_idx + 1) % THEMES.len();
                ctx.state.copy_notice = None;
            }
            KeyCode::Char('s') => {
                ctx.state.preview_size = ctx.state.preview_size.next_preset();
            }
            KeyCode::Char('[') => {
                let fallback = default_fixed_size(ctx.viewport());
                ctx.state.preview_size = ctx.state.preview_size.adjust(-4, 0, fallback);
            }
            KeyCode::Char(']') => {
                let fallback = default_fixed_size(ctx.viewport());
                ctx.state.preview_size = ctx.state.preview_size.adjust(4, 0, fallback);
            }
            KeyCode::Char('{') => {
                let fallback = default_fixed_size(ctx.viewport());
                ctx.state.preview_size = ctx.state.preview_size.adjust(0, -2, fallback);
            }
            KeyCode::Char('}') => {
                let fallback = default_fixed_size(ctx.viewport());
                ctx.state.preview_size = ctx.state.preview_size.adjust(0, 2, fallback);
            }
            KeyCode::Char('c') => {
                return KeyUpdate::handled(self.update(Message::CopyCode, ctx));
            }
            KeyCode::Char('r') => {
                let id = CATALOG[ctx.state.index].id;
                ctx.state.configs[ctx.state.index] = WidgetConfig::default_for(id);
                ctx.state.copy_notice = None;
            }
            KeyCode::Char('g') => {
                return KeyUpdate::handled(self.update(Message::OpenWidgetDocs, ctx));
            }
            KeyCode::Char('v') => {
                ctx.state.active_config_mut().toggle_primary_variant();
                ctx.state.copy_notice = None;
            }
            KeyCode::Char('+' | '=') => {
                ctx.state.active_config_mut().step_primary_value(1);
                ctx.state.copy_notice = None;
            }
            KeyCode::Char('-') => {
                ctx.state.active_config_mut().step_primary_value(-1);
                ctx.state.copy_notice = None;
            }
            _ => return KeyUpdate::unhandled(Update::none()),
        }
        KeyUpdate::handled(Update::render())
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        match ctx.state.page {
            crate::guide::Page::WidgetSearch => return widget_search_view(ctx),
            crate::guide::Page::ThemeSearch => return theme_search_view(ctx),
            crate::guide::Page::Search => return crate::guide::search(ctx),
            crate::guide::Page::Article {
                body,
                return_to_search,
            } => return crate::guide::article(body, return_to_search),
            crate::guide::Page::Demo => {}
        }

        let viewport = ctx.viewport();
        let compact = is_compact(viewport);
        let roomy = viewport.w >= 108 && viewport.h >= 20;
        let accent = Style::new().fg(Color::Rgb(92, 220, 192));
        let code_style = Style::new().fg(Color::Rgb(255, 195, 120));
        let muted = Style::new().dim();
        let link = ctx.link();

        let meta = CATALOG[ctx.state.index];
        let theme = ctx.state.active_theme();
        let source = ctx.state.current_code();
        let specs = ctx.state.active_config().prop_specs();

        let hooks = PreviewHooks {
            on_range: Some(link.callback(|(id, value)| Message::SetRange(id, value))),
            on_bool: Some(link.callback(|(id, value)| Message::SetBool(id, value))),
            on_text: Some(link.callback(|(id, value)| Message::SetText(id, value))),
            on_button_click: Some(link.callback(|_| Message::TogglePrimaryVariant)),
        };
        let preview_element = build_preview_element(ctx.state.active_config(), theme, &hooks);

        if compact {
            return self.compact_view(
                ctx,
                meta,
                theme,
                preview_element,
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

        // Left sidebar: scrollable widget list.
        let sidebar_width = if roomy { 24 } else { 22 };
        let menu = List::new()
            .items(CATALOG.iter().map(|entry| ListItem::new(entry.name)))
            .selected(ctx.state.index)
            .on_select(link.callback(|e: ListEvent| Message::SelectWidget(e.index)))
            .render_rows(move |row| {
                let prefix = if row.selected { "›" } else { " " };
                let badge = if row.index < 6 {
                    format!("{}", row.index + 1)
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

        // Preview pane with optional fixed terminal-size stage.
        let preview_bounds = estimate_preview_inner_bounds(viewport, sidebar_width, roomy);
        let (stage_el, size_note) =
            build_preview_stage(preview_element, ctx.state.preview_size, preview_bounds);
        let preview_frame = Frame::new()
            .title(format!("{} · {}", meta.name, meta.category))
            .footer_left(format!(
                "Theme: {} ({}) · {}",
                theme.name, theme.kind, size_note
            ))
            .border(true)
            .padding((0, 1))
            .child(stage_el);

        // Properties pane.
        let props_panel =
            build_props_panel(ctx, &specs, theme, ctx.state.preview_size, accent, roomy);

        // Builder code pane.
        let code_footer_left = ctx
            .state
            .copy_notice
            .clone()
            .unwrap_or_else(|| meta.summary.to_owned());
        let code_lines = build_code_lines(&source, code_style);
        let code_height = if roomy {
            Length::Flex(2)
        } else {
            Length::Px((source.lines().count() as u16 + 2).clamp(5, 9))
        };
        let code_frame = Frame::new()
            .height(code_height)
            .title("Builder Code")
            .footer_left(code_footer_left)
            .footer_right("c copy")
            .border(true)
            .padding((0, 1))
            .child(
                ScrollView::new()
                    .scrollbar(true)
                    .child(code_lines)
                    .key("code-scroll")
                    .automation_id("code-scroll"),
            );

        let workspace = if roomy {
            let top = HStack::new()
                .height(Length::Flex(3))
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
        let hint = if roomy {
            "f find · t theme · s size ([/]{/}) · v toggle · +/- step · r reset · c copy · g docs · / ref · q quit"
        } else {
            "f find · t theme · s size · v · +/- · c copy · g docs · / ref · q quit"
        };

        VStack::new()
            .padding((0, 1))
            .gap(0)
            .child(toolbar)
            .child(body)
            .child(Text::new(hint).style(muted))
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
        specs: &[PropSpec],
        source: &str,
        accent: Style,
        code_style: Style,
        muted: Style,
    ) -> Element {
        let link = ctx.link();
        let mut toolbar = HStack::new()
            .height(Length::Px(1))
            .child(Text::new("LIPAN / Playground").style(accent.bold()))
            .child(Spacer::new())
            .child(Text::new(format!("{} · ", theme.name)).style(muted));
        for child in self.slots.render("toolbar", &ctx.state.index) {
            toolbar = toolbar.child(child);
        }

        let inner_w = ctx.viewport().w.saturating_sub(4).max(10);
        let inner_h = ctx.viewport().h.saturating_sub(13).clamp(3, 8);
        let (stage_el, size_note) =
            build_preview_stage(preview_element, ctx.state.preview_size, (inner_w, inner_h));

        let mut panel = VStack::new()
            .gap(0)
            .padding((0, 1))
            .child(
                HStack::new()
                    .height(Length::Px(1))
                    .child(Text::new(meta.name).style(accent.bold()))
                    .child(Spacer::new())
                    .child(Text::new(size_note).style(muted)),
            )
            .child(stage_el);

        // Keep compact mode focused on non-text quick controls so narrow terminals
        // never trap global shortcuts inside an auto-focused text input.
        for spec in specs
            .iter()
            .filter(|spec| !matches!(spec.control, PropControl::Text(_)))
            .take(2)
        {
            panel = panel.child(render_prop_control(spec, link, accent, true));
        }

        let code_header = ctx
            .state
            .copy_notice
            .as_deref()
            .unwrap_or("Builder (c copy)");
        panel = panel
            .child(Text::new(code_header).style(muted))
            .child(build_code_lines(source, code_style));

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
            .child(Text::new("f find · t theme · s size · c copy · / docs · q").style(muted))
            .into()
    }
}

fn widget_search_view(ctx: &Context<Playground>) -> Element {
    let active_idx = ctx.state.index;
    let items = CATALOG.iter().enumerate().map(|(index, entry)| {
        let mut item = SearchItem::new(entry.name, index)
            .description(format!("{} — {}", entry.category, entry.summary))
            .active(index == active_idx);
        for word in entry.keywords.split_whitespace() {
            item = item.alias(word);
        }
        item.alias(entry.category)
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
                .items(items)
                .placeholder("Search widgets by name, category or keyword")
                .on_activate(
                    ctx.link().callback(|event: SearchEvent<usize>| {
                        Message::SelectWidget(event.item.value)
                    }),
                )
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
    roomy: bool,
) -> Element {
    let link = ctx.link();
    let muted = Style::new().dim();

    if roomy {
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
    } else {
        // Medium width (72..108): compact stacked properties strip below the preview.
        let mut rows = VStack::new().gap(0).height(Length::Auto);
        for spec in specs.iter().take(4) {
            rows = rows.child(render_prop_control(spec, link, accent, true));
        }
        Frame::new()
            .height(Length::Auto)
            .title("Properties")
            .footer_right("r reset")
            .border(true)
            .padding((0, 1))
            .child(rows)
            .into()
    }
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
                .show_value(inline)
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

fn build_code_lines(source: &str, code_style: Style) -> Element {
    let mut snippet = VStack::new().gap(0).height(Length::Auto);
    for line in source.lines() {
        snippet = snippet.child(Text::new(line.to_owned()).style(code_style));
    }
    snippet.into()
}

fn default_fixed_size(viewport: Rect) -> (u16, u16) {
    let w = viewport.w.saturating_sub(62).clamp(24, 56);
    let h = viewport.h.saturating_sub(14).clamp(5, 12);
    (w, h)
}

fn estimate_preview_inner_bounds(viewport: Rect, sidebar_width: u16, roomy: bool) -> (u16, u16) {
    let right_w = viewport.w.saturating_sub(sidebar_width + 5);
    let inner_w = if roomy {
        right_w.saturating_sub(35 + 4)
    } else {
        right_w.saturating_sub(4)
    };
    let inner_h = if roomy {
        viewport.h.saturating_sub(4) * 3 / 5
    } else {
        viewport.h.saturating_sub(14)
    };
    (inner_w.max(12), inner_h.saturating_sub(2).max(3))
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
            let max_w = available.0.saturating_sub(2).max(10);
            let max_h = available.1.saturating_sub(2).max(3);
            let eff_w = w.min(max_w);
            let eff_h = h.min(max_h);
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

pub fn run() -> tui_lipan::Result<()> {
    App::new().mount(Playground::new()).run()
}

#[cfg(test)]
mod tests;
