use tui_lipan::prelude::*;
use tui_lipan::{SearchEntry, SearchMatchMode};

use super::{
    BORDER_STYLE_LABELS, BORDER_STYLES, PreviewHooks, PropControl, PropSpec, WidgetDemo, WidgetId,
    WidgetMeta, cycle_index,
};

const TITLE_ALIGNMENTS: &[(&str, &str, Align)] = &[
    ("Start", "Align::Start", Align::Start),
    ("Center", "Align::Center", Align::Center),
    ("End", "Align::End", Align::End),
];

const TITLE_ALIGNMENT_LABELS: &[&str] = &["Start", "Center", "End"];

const SEARCH_MATCH_MODES: &[(&str, &str, SearchMatchMode)] = &[
    (
        "Fuzzy",
        "tui_lipan::SearchMatchMode::Fuzzy",
        SearchMatchMode::Fuzzy,
    ),
    (
        "Hybrid",
        "tui_lipan::SearchMatchMode::Hybrid",
        SearchMatchMode::Hybrid,
    ),
];

const SEARCH_MATCH_MODE_LABELS: &[&str] = &["Fuzzy", "Hybrid"];

// ---------------------------------------------------------------------------
// Accordion
// ---------------------------------------------------------------------------

pub(super) const ACCORDION: WidgetMeta = WidgetMeta {
    id: WidgetId::Accordion,
    name: "Accordion",
    category: "Overlays",
    summary: "Collapsible content sections with borders",
    keywords: "accordion collapsible expand sections disclosure",
    create: || Box::new(AccordionDemo::default()),
};

#[derive(Debug)]
struct AccordionDemo {
    expanded: usize,
    border: bool,
    border_style_idx: usize,
}

impl Default for AccordionDemo {
    fn default() -> Self {
        Self {
            expanded: 0,
            border: true,
            border_style_idx: 1,
        }
    }
}

impl WidgetDemo for AccordionDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        vec![
            PropSpec {
                id: "expanded",
                label: "Open section",
                control: PropControl::Range {
                    value: self.expanded as i32,
                    min: 0,
                    max: 2,
                    step: 1,
                },
            },
            PropSpec {
                id: "border",
                label: "Border",
                control: PropControl::Bool(self.border),
            },
            PropSpec {
                id: "border_style",
                label: "Border style",
                control: PropControl::Choice {
                    selected: self.border_style_idx,
                    options: BORDER_STYLE_LABELS,
                },
            },
        ]
    }

    fn set_bool(&mut self, prop_id: &str, value: bool) {
        if prop_id == "border" {
            self.border = value;
        }
    }

    fn set_range(&mut self, prop_id: &str, value: i32) {
        if prop_id == "expanded" {
            self.expanded = value.clamp(0, 2) as usize;
        }
    }

    fn cycle_choice(&mut self, prop_id: &str, delta: isize) {
        if prop_id == "border_style" {
            cycle_index(&mut self.border_style_idx, delta, BORDER_STYLES.len());
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.border = !self.border;
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn build_widget_element(&self, hooks: &PreviewHooks) -> Element {
        let mut acc = Accordion::new()
            .item(
                AccordionItem::new("Build", Text::new("Incremental dev target"))
                    .expanded(self.expanded == 0),
            )
            .item(
                AccordionItem::new("Checks", Text::new("Format, lint and snapshots"))
                    .expanded(self.expanded == 1),
            )
            .item(
                AccordionItem::new("Release", Text::new("Signed crates and notes"))
                    .expanded(self.expanded == 2),
            );
        if self.border {
            acc = acc.border(true);
            if self.border_style_idx != 0 {
                acc = acc.border_style(BORDER_STYLES[self.border_style_idx].2);
            }
        }
        if let Some(cb) = hooks.on_range.clone() {
            acc = acc.on_toggle(Callback::new(move |idx: usize| {
                cb.emit(("expanded", idx as i32));
            }));
        }
        acc.into()
    }

    fn emit_widget_code(&self) -> String {
        let mut code = format!(
            "Accordion::new()\n    .item(AccordionItem::new(\"Build\", Text::new(\"Incremental dev target\")).expanded({}))\n    .item(AccordionItem::new(\"Checks\", Text::new(\"Format, lint and snapshots\")).expanded({}))\n    .item(AccordionItem::new(\"Release\", Text::new(\"Signed crates and notes\")).expanded({}))",
            self.expanded == 0,
            self.expanded == 1,
            self.expanded == 2
        );
        if self.border {
            code.push_str("\n    .border(true)");
            if self.border_style_idx != 0 {
                code.push_str(&format!(
                    "\n    .border_style({})",
                    BORDER_STYLES[self.border_style_idx].1
                ));
            }
        }
        code
    }
}

// ---------------------------------------------------------------------------
// Modal
// ---------------------------------------------------------------------------

pub(super) const MODAL: WidgetMeta = WidgetMeta {
    id: WidgetId::Modal,
    name: "Modal",
    category: "Overlays",
    summary: "Centered dialog previewed safely in OverlayScope::Local",
    keywords: "modal dialog popup overlay confirm prompt local",
    create: || Box::new(ModalDemo::default()),
};

#[derive(Debug)]
struct ModalDemo {
    title: String,
    message: String,
    border_style_idx: usize,
    title_align_idx: usize,
    backdrop: bool,
    padding: u8,
}

impl Default for ModalDemo {
    fn default() -> Self {
        Self {
            title: "Deploy release".to_owned(),
            message: "Publish crate v0.60.0?".to_owned(),
            border_style_idx: 1,
            title_align_idx: 0,
            backdrop: true,
            padding: 0,
        }
    }
}

impl WidgetDemo for ModalDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        vec![
            PropSpec {
                id: "title",
                label: "Title",
                control: PropControl::Text(self.title.clone()),
            },
            PropSpec {
                id: "message",
                label: "Message",
                control: PropControl::Text(self.message.clone()),
            },
            PropSpec {
                id: "border_style",
                label: "Border style",
                control: PropControl::Choice {
                    selected: self.border_style_idx,
                    options: BORDER_STYLE_LABELS,
                },
            },
            PropSpec {
                id: "title_align",
                label: "Title align",
                control: PropControl::Choice {
                    selected: self.title_align_idx,
                    options: TITLE_ALIGNMENT_LABELS,
                },
            },
            PropSpec {
                id: "backdrop",
                label: "Dim backdrop",
                control: PropControl::Bool(self.backdrop),
            },
            PropSpec {
                id: "padding",
                label: "Padding",
                control: PropControl::Range {
                    value: i32::from(self.padding),
                    min: 0,
                    max: 2,
                    step: 1,
                },
            },
        ]
    }

    fn set_bool(&mut self, prop_id: &str, value: bool) {
        if prop_id == "backdrop" {
            self.backdrop = value;
        }
    }

    fn set_range(&mut self, prop_id: &str, value: i32) {
        if prop_id == "padding" {
            self.padding = value.clamp(0, 2) as u8;
        }
    }

    fn cycle_choice(&mut self, prop_id: &str, delta: isize) {
        match prop_id {
            "border_style" => cycle_index(&mut self.border_style_idx, delta, BORDER_STYLES.len()),
            "title_align" => {
                cycle_index(&mut self.title_align_idx, delta, TITLE_ALIGNMENTS.len());
            }
            _ => {}
        }
    }

    fn set_text(&mut self, prop_id: &str, value: String) {
        match prop_id {
            "title" => self.title = value,
            "message" => self.message = value,
            _ => {}
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.backdrop = !self.backdrop;
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn build_widget_element(&self, hooks: &PreviewHooks) -> Element {
        let mut confirm = Button::new("Confirm").variant(ButtonVariant::Filled);
        if let Some(cb) = hooks.on_button_click.clone() {
            confirm = confirm.on_click(Callback::new(move |_| cb.emit(())));
        }
        let content = VStack::new().child(Text::new(self.message.clone())).child(
            HStack::new()
                .gap(1)
                .child(Button::new("Cancel"))
                .child(confirm),
        );
        let mut modal = Modal::new()
            .scope(OverlayScope::Local)
            .width(Length::Percent(84))
            .child(content);
        if !self.title.is_empty() {
            modal = modal.title(self.title.clone());
        }
        if self.border_style_idx != 0 {
            modal = modal.border_style(BORDER_STYLES[self.border_style_idx].2);
        }
        if self.title_align_idx != 0 {
            modal = modal.title_alignment(TITLE_ALIGNMENTS[self.title_align_idx].2);
        }
        if self.backdrop {
            modal = modal.backdrop_style(Style::new().dim_by(0.45));
        }
        if self.padding != 1 {
            modal = modal.padding(u16::from(self.padding));
        }
        modal.into()
    }

    fn emit_widget_code(&self) -> String {
        let mut code = String::from(
            "Modal::new()\n    .scope(OverlayScope::Local)\n    .width(Length::Percent(84))",
        );
        if !self.title.is_empty() {
            code.push_str(&format!("\n    .title({:?})", self.title));
        }
        if self.border_style_idx != 0 {
            code.push_str(&format!(
                "\n    .border_style({})",
                BORDER_STYLES[self.border_style_idx].1
            ));
        }
        if self.title_align_idx != 0 {
            code.push_str(&format!(
                "\n    .title_alignment({})",
                TITLE_ALIGNMENTS[self.title_align_idx].1
            ));
        }
        if self.backdrop {
            code.push_str("\n    .backdrop_style(Style::new().dim_by(0.45))");
        }
        if self.padding != 1 {
            code.push_str(&format!("\n    .padding({})", self.padding));
        }
        code.push_str(&format!(
            "\n    .child(\n        VStack::new()\n            .child(Text::new({:?}))\n            .child(\n                HStack::new()\n                    .gap(1)\n                    .child(Button::new(\"Cancel\"))\n                    .child(Button::new(\"Confirm\").variant(ButtonVariant::Filled)),\n            ),\n    )",
            self.message
        ));
        code
    }
}

// ---------------------------------------------------------------------------
// CommandPalette
// ---------------------------------------------------------------------------

pub(super) const COMMAND_PALETTE: WidgetMeta = WidgetMeta {
    id: WidgetId::CommandPalette,
    name: "CommandPalette",
    category: "Overlays",
    summary: "Registry-backed command overlay in bounded OverlayScope::Local",
    keywords: "command palette actions shortcuts modal overlay registry",
    create: || Box::new(CommandPaletteDemo::default()),
};

#[derive(Debug)]
struct CommandPaletteDemo {
    title: String,
    placeholder: String,
    show_disabled: bool,
    border_style_idx: usize,
    input_divider: bool,
    input_border: bool,
}

impl Default for CommandPaletteDemo {
    fn default() -> Self {
        Self {
            title: "Commands".to_owned(),
            placeholder: "Type a command...".to_owned(),
            show_disabled: true,
            border_style_idx: 1,
            input_divider: true,
            input_border: false,
        }
    }
}

#[derive(Clone, PartialEq)]
struct CommandPalettePreviewProps {
    title: String,
    placeholder: String,
    show_disabled: bool,
    border_style: BorderStyle,
    input_divider: bool,
    input_border: bool,
}

struct CommandPalettePreview;

impl Component for CommandPalettePreview {
    type Properties = CommandPalettePreviewProps;
    type State = ();
    type Message = ();

    fn create_state(&self, _: &Self::Properties) {}

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        ctx.register_command(
            CommandEntry::builder("lipan.playground.demo.file.save")
                .label("Save file")
                .category("Actions")
                .keybinding_hint("Ctrl+S")
                .build(),
        );
        ctx.register_command(
            CommandEntry::builder("lipan.playground.demo.view.wrap")
                .label("Toggle wrap")
                .category("Actions")
                .keybinding_hint("Alt+Z")
                .build(),
        );
        ctx.register_command(
            CommandEntry::builder("lipan.playground.demo.build.publish")
                .label("Publish crate")
                .category("Actions")
                .enabled(false)
                .build(),
        );
        Update::none()
    }

    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let props = &ctx.props;
        let mut palette = CommandPalette::new()
            .scope(OverlayScope::Local)
            .width(Length::Percent(92))
            .height(Length::Percent(100));
        if !props.title.is_empty() {
            palette = palette.title(props.title.clone());
        }
        if props.placeholder != "Search..." {
            palette = palette.placeholder(props.placeholder.clone());
        }
        if props.show_disabled {
            palette = palette.show_disabled(true);
        }
        if props.border_style != BorderStyle::Plain {
            palette = palette.border_style(props.border_style);
        }
        if !props.input_divider {
            palette = palette.input_divider(false);
        }
        if props.input_border {
            palette = palette.input_border(true);
        }
        palette.into()
    }
}

impl WidgetDemo for CommandPaletteDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        vec![
            PropSpec {
                id: "title",
                label: "Title",
                control: PropControl::Text(self.title.clone()),
            },
            PropSpec {
                id: "placeholder",
                label: "Placeholder",
                control: PropControl::Text(self.placeholder.clone()),
            },
            PropSpec {
                id: "show_disabled",
                label: "Show disabled",
                control: PropControl::Bool(self.show_disabled),
            },
            PropSpec {
                id: "border_style",
                label: "Border style",
                control: PropControl::Choice {
                    selected: self.border_style_idx,
                    options: BORDER_STYLE_LABELS,
                },
            },
            PropSpec {
                id: "input_divider",
                label: "Input divider",
                control: PropControl::Bool(self.input_divider),
            },
            PropSpec {
                id: "input_border",
                label: "Input border",
                control: PropControl::Bool(self.input_border),
            },
        ]
    }

    fn set_bool(&mut self, prop_id: &str, value: bool) {
        match prop_id {
            "show_disabled" => self.show_disabled = value,
            "input_divider" => self.input_divider = value,
            "input_border" => self.input_border = value,
            _ => {}
        }
    }

    fn cycle_choice(&mut self, prop_id: &str, delta: isize) {
        if prop_id == "border_style" {
            cycle_index(&mut self.border_style_idx, delta, BORDER_STYLES.len());
        }
    }

    fn set_text(&mut self, prop_id: &str, value: String) {
        match prop_id {
            "title" => self.title = value,
            "placeholder" => self.placeholder = value,
            _ => {}
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.show_disabled = !self.show_disabled;
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn build_widget_element(&self, _hooks: &PreviewHooks) -> Element {
        child(
            || CommandPalettePreview,
            CommandPalettePreviewProps {
                title: self.title.clone(),
                placeholder: self.placeholder.clone(),
                show_disabled: self.show_disabled,
                border_style: BORDER_STYLES[self.border_style_idx].2,
                input_divider: self.input_divider,
                input_border: self.input_border,
            },
        )
    }

    fn emit_widget_code(&self) -> String {
        let mut builder = String::from(
            "    let palette = CommandPalette::new()\n        .scope(OverlayScope::Local)\n        .width(Length::Percent(92))\n        .height(Length::Percent(100))",
        );
        if !self.title.is_empty() {
            builder.push_str(&format!("\n        .title({:?})", self.title));
        }
        if self.placeholder != "Search..." {
            builder.push_str(&format!("\n        .placeholder({:?})", self.placeholder));
        }
        if self.show_disabled {
            builder.push_str("\n        .show_disabled(true)");
        }
        if self.border_style_idx != 0 {
            builder.push_str(&format!(
                "\n        .border_style({})",
                BORDER_STYLES[self.border_style_idx].1
            ));
        }
        if !self.input_divider {
            builder.push_str("\n        .input_divider(false)");
        }
        if self.input_border {
            builder.push_str("\n        .input_border(true)");
        }
        builder.push(';');
        format!(
            "{{\n{builder}\n    struct Demo(CommandPalette);\n    impl Component for Demo {{\n        type Properties = ();\n        type State = ();\n        type Message = ();\n        fn create_state(&self, _: &()) {{}}\n        fn init(&mut self, ctx: &mut Context<Self>) -> Update {{\n            ctx.register_command(\n                CommandEntry::builder(\"lipan.playground.demo.file.save\")\n                    .label(\"Save file\")\n                    .category(\"Actions\")\n                    .keybinding_hint(\"Ctrl+S\")\n                    .build(),\n            );\n            ctx.register_command(\n                CommandEntry::builder(\"lipan.playground.demo.view.wrap\")\n                    .label(\"Toggle wrap\")\n                    .category(\"Actions\")\n                    .keybinding_hint(\"Alt+Z\")\n                    .build(),\n            );\n            ctx.register_command(\n                CommandEntry::builder(\"lipan.playground.demo.build.publish\")\n                    .label(\"Publish crate\")\n                    .category(\"Actions\")\n                    .enabled(false)\n                    .build(),\n            );\n            Update::none()\n        }}\n        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {{\n            Update::none()\n        }}\n        fn view(&self, _: &Context<Self>) -> Element {{\n            self.0.clone().into()\n        }}\n    }}\n    child(move || Demo(palette.clone()), ())\n}}"
        )
    }
}

// ---------------------------------------------------------------------------
// SearchPalette
// ---------------------------------------------------------------------------

pub(super) const SEARCH_PALETTE: WidgetMeta = WidgetMeta {
    id: WidgetId::SearchPalette,
    name: "SearchPalette",
    category: "Overlays",
    summary: "Inline fuzzy search panel with grouped results and scores",
    keywords: "search palette fuzzy filter finder picker query",
    create: || Box::new(SearchPaletteDemo::default()),
};

#[derive(Debug)]
struct SearchPaletteDemo {
    query: String,
    query_reset_seq: u64,
    placeholder: String,
    match_mode_idx: usize,
    preserve_groups: bool,
    show_scores: bool,
    input_divider: bool,
    input_border: bool,
}

impl Default for SearchPaletteDemo {
    fn default() -> Self {
        Self {
            query: String::new(),
            query_reset_seq: 0,
            placeholder: "Search actions...".to_owned(),
            match_mode_idx: 0,
            preserve_groups: false,
            show_scores: false,
            input_divider: true,
            input_border: false,
        }
    }
}

fn search_palette_sample_entries() -> [SearchEntry<&'static str>; 6] {
    [
        SearchEntry::header("Navigation"),
        SearchEntry::item("Open file", "open").description("Jump to workspace file"),
        SearchEntry::item("Switch branch", "branch").description("Checkout git branch"),
        SearchEntry::header("Tools"),
        SearchEntry::item("Run tests", "test").description("Execute workspace suite"),
        SearchEntry::item("Format code", "fmt").description("Run rustfmt on files"),
    ]
}

impl WidgetDemo for SearchPaletteDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        vec![
            PropSpec {
                id: "query",
                label: "Query",
                control: PropControl::Text(self.query.clone()),
            },
            PropSpec {
                id: "placeholder",
                label: "Placeholder",
                control: PropControl::Text(self.placeholder.clone()),
            },
            PropSpec {
                id: "match_mode",
                label: "Match mode",
                control: PropControl::Choice {
                    selected: self.match_mode_idx,
                    options: SEARCH_MATCH_MODE_LABELS,
                },
            },
            PropSpec {
                id: "preserve_groups",
                label: "Keep groups",
                control: PropControl::Bool(self.preserve_groups),
            },
            PropSpec {
                id: "show_scores",
                label: "Show scores",
                control: PropControl::Bool(self.show_scores),
            },
            PropSpec {
                id: "input_divider",
                label: "Input divider",
                control: PropControl::Bool(self.input_divider),
            },
            PropSpec {
                id: "input_border",
                label: "Input border",
                control: PropControl::Bool(self.input_border),
            },
        ]
    }

    fn set_bool(&mut self, prop_id: &str, value: bool) {
        match prop_id {
            "preserve_groups" => self.preserve_groups = value,
            "show_scores" => self.show_scores = value,
            "input_divider" => self.input_divider = value,
            "input_border" => self.input_border = value,
            _ => {}
        }
    }

    fn cycle_choice(&mut self, prop_id: &str, delta: isize) {
        if prop_id == "match_mode" {
            cycle_index(&mut self.match_mode_idx, delta, SEARCH_MATCH_MODES.len());
        }
    }

    fn set_text(&mut self, prop_id: &str, value: String) {
        match prop_id {
            "query" => {
                self.query = value;
                self.query_reset_seq = self.query_reset_seq.wrapping_add(1);
            }
            "preview_query" => self.query = value,
            "placeholder" => self.placeholder = value,
            _ => {}
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.show_scores = !self.show_scores;
    }

    fn reset(&mut self) {
        let next_reset_seq = self.query_reset_seq.wrapping_add(1);
        *self = Self::default();
        self.query_reset_seq = next_reset_seq;
    }

    fn build_widget_element(&self, hooks: &PreviewHooks) -> Element {
        let mut palette = SearchPalette::new()
            .input_key("preview-search-palette")
            .entries(search_palette_sample_entries())
            .reset_key(self.query_reset_seq.to_string());
        if !self.query.is_empty() {
            palette = palette.initial_query(self.query.clone());
        }
        if self.placeholder != "Search..." {
            palette = palette.placeholder(self.placeholder.clone());
        }
        if self.match_mode_idx != 0 {
            palette = palette.match_mode(SEARCH_MATCH_MODES[self.match_mode_idx].2);
        }
        if self.preserve_groups {
            palette = palette.preserve_groups(true);
        }
        if self.show_scores {
            palette = palette.show_scores(true);
        }
        if !self.input_divider {
            palette = palette.input_divider(false);
        }
        if self.input_border {
            palette = palette.input_border(true);
        }
        if let Some(cb) = hooks.on_text.clone() {
            palette = palette.on_query_change(Callback::new(move |q: std::sync::Arc<str>| {
                cb.emit(("preview_query", q.to_string()));
            }));
        }
        palette.into()
    }

    fn emit_widget_code(&self) -> String {
        let mut code = String::from(
            "SearchPalette::new()\n    .entries([\n        tui_lipan::SearchEntry::header(\"Navigation\"),\n        tui_lipan::SearchEntry::item(\"Open file\", \"open\")\n            .description(\"Jump to workspace file\"),\n        tui_lipan::SearchEntry::item(\"Switch branch\", \"branch\")\n            .description(\"Checkout git branch\"),\n        tui_lipan::SearchEntry::header(\"Tools\"),\n        tui_lipan::SearchEntry::item(\"Run tests\", \"test\")\n            .description(\"Execute workspace suite\"),\n        tui_lipan::SearchEntry::item(\"Format code\", \"fmt\")\n            .description(\"Run rustfmt on files\"),\n    ])",
        );
        if !self.query.is_empty() {
            code.push_str(&format!("\n    .initial_query({:?})", self.query));
        }
        if self.placeholder != "Search..." {
            code.push_str(&format!("\n    .placeholder({:?})", self.placeholder));
        }
        if self.match_mode_idx != 0 {
            code.push_str(&format!(
                "\n    .match_mode({})",
                SEARCH_MATCH_MODES[self.match_mode_idx].1
            ));
        }
        if self.preserve_groups {
            code.push_str("\n    .preserve_groups(true)");
        }
        if self.show_scores {
            code.push_str("\n    .show_scores(true)");
        }
        if !self.input_divider {
            code.push_str("\n    .input_divider(false)");
        }
        if self.input_border {
            code.push_str("\n    .input_border(true)");
        }
        code
    }
}

// ---------------------------------------------------------------------------
// Popover
// ---------------------------------------------------------------------------

const POPOVER_PLACEMENTS: &[(&str, &str, PopoverPlacement)] = &[
    (
        "BelowStart",
        "PopoverPlacement::BelowStart",
        PopoverPlacement::BelowStart,
    ),
    (
        "BelowCenter",
        "PopoverPlacement::BelowCenter",
        PopoverPlacement::BelowCenter,
    ),
    (
        "BelowEnd",
        "PopoverPlacement::BelowEnd",
        PopoverPlacement::BelowEnd,
    ),
    (
        "RightStart",
        "PopoverPlacement::RightStart",
        PopoverPlacement::RightStart,
    ),
];

const POPOVER_PLACEMENT_LABELS: &[&str] = &["BelowStart", "BelowCenter", "BelowEnd", "RightStart"];

pub(super) const POPOVER: WidgetMeta = WidgetMeta {
    id: WidgetId::Popover,
    name: "Popover",
    category: "Overlays",
    summary: "Anchored popup card bounded with OverlayScope::Local",
    keywords: "popover popup anchor dropdown floating card overlay local",
    create: || Box::new(PopoverDemo::default()),
};

#[derive(Debug)]
struct PopoverDemo {
    open: bool,
    placement_idx: usize,
    offset_y: u8,
    border_style_idx: usize,
}

impl Default for PopoverDemo {
    fn default() -> Self {
        Self {
            open: true,
            placement_idx: 0,
            offset_y: 0,
            border_style_idx: 1,
        }
    }
}

impl WidgetDemo for PopoverDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        vec![
            PropSpec {
                id: "open",
                label: "Open",
                control: PropControl::Bool(self.open),
            },
            PropSpec {
                id: "placement",
                label: "Placement",
                control: PropControl::Choice {
                    selected: self.placement_idx,
                    options: POPOVER_PLACEMENT_LABELS,
                },
            },
            PropSpec {
                id: "offset_y",
                label: "Vertical offset",
                control: PropControl::Range {
                    value: i32::from(self.offset_y),
                    min: 0,
                    max: 2,
                    step: 1,
                },
            },
            PropSpec {
                id: "border_style",
                label: "Border style",
                control: PropControl::Choice {
                    selected: self.border_style_idx,
                    options: BORDER_STYLE_LABELS,
                },
            },
        ]
    }

    fn set_bool(&mut self, prop_id: &str, value: bool) {
        if prop_id == "open" {
            self.open = value;
        }
    }

    fn set_range(&mut self, prop_id: &str, value: i32) {
        if prop_id == "offset_y" {
            self.offset_y = value.clamp(0, 2) as u8;
        }
    }

    fn cycle_choice(&mut self, prop_id: &str, delta: isize) {
        match prop_id {
            "placement" => cycle_index(&mut self.placement_idx, delta, POPOVER_PLACEMENTS.len()),
            "border_style" => cycle_index(&mut self.border_style_idx, delta, BORDER_STYLES.len()),
            _ => {}
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.open = !self.open;
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn build_widget_element(&self, hooks: &PreviewHooks) -> Element {
        let mut trigger = Button::new("Actions ▾");
        if let Some(cb) = hooks.on_bool.clone() {
            let next = !self.open;
            trigger = trigger.on_click(Callback::new(move |_| cb.emit(("open", next))));
        }
        let mut card = Frame::new().border(true).padding((0, 1)).child(
            VStack::new()
                .height(Length::Auto)
                .child(Text::new("Inspect metrics"))
                .child(Text::new("Export snapshot")),
        );
        if self.border_style_idx != 0 {
            card = card.border_style(BORDER_STYLES[self.border_style_idx].2);
        }
        let mut popover = Popover::new()
            .scope(OverlayScope::Local)
            .trigger(trigger)
            .content(card);
        if self.open {
            popover = popover.open(true);
        }
        if self.placement_idx != 0 {
            popover = popover.placement(POPOVER_PLACEMENTS[self.placement_idx].2);
        }
        if self.offset_y != 0 {
            popover = popover.offset((0, i16::from(self.offset_y)));
        }
        popover.into()
    }

    fn emit_widget_code(&self) -> String {
        let border_line = if self.border_style_idx != 0 {
            format!(
                "\n            .border_style({})",
                BORDER_STYLES[self.border_style_idx].1
            )
        } else {
            String::new()
        };
        let mut code = format!(
            "Popover::new()\n    .scope(OverlayScope::Local)\n    .trigger(Button::new(\"Actions ▾\"))\n    .content(\n        Frame::new()\n            .border(true){border_line}\n            .padding((0, 1))\n            .child(\n                VStack::new()\n                    .height(Length::Auto)\n                    .child(Text::new(\"Inspect metrics\"))\n                    .child(Text::new(\"Export snapshot\")),\n            ),\n    )"
        );
        if self.open {
            code.push_str("\n    .open(true)");
        }
        if self.placement_idx != 0 {
            code.push_str(&format!(
                "\n    .placement({})",
                POPOVER_PLACEMENTS[self.placement_idx].1
            ));
        }
        if self.offset_y != 0 {
            code.push_str(&format!("\n    .offset((0, {}))", self.offset_y));
        }
        code
    }
}

// ---------------------------------------------------------------------------
// Tooltip
// ---------------------------------------------------------------------------

pub(super) const TOOLTIP: WidgetMeta = WidgetMeta {
    id: WidgetId::Tooltip,
    name: "Tooltip",
    category: "Overlays",
    summary: "Hover or focus help card bounded with OverlayScope::Local",
    keywords: "tooltip help hint hover focus popup overlay local",
    create: || Box::new(TooltipDemo::default()),
};

#[derive(Debug)]
struct TooltipDemo {
    open: bool,
    text: String,
    placement_idx: usize,
    border: bool,
    border_style_idx: usize,
}

impl Default for TooltipDemo {
    fn default() -> Self {
        Self {
            open: true,
            text: "Save workspace (Ctrl+S)".to_owned(),
            placement_idx: 0,
            border: true,
            border_style_idx: 1,
        }
    }
}

impl WidgetDemo for TooltipDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        let mut specs = vec![
            PropSpec {
                id: "open",
                label: "Open",
                control: PropControl::Bool(self.open),
            },
            PropSpec {
                id: "text",
                label: "Text",
                control: PropControl::Text(self.text.clone()),
            },
            PropSpec {
                id: "placement",
                label: "Placement",
                control: PropControl::Choice {
                    selected: self.placement_idx,
                    options: POPOVER_PLACEMENT_LABELS,
                },
            },
            PropSpec {
                id: "border",
                label: "Border",
                control: PropControl::Bool(self.border),
            },
        ];
        if self.border {
            specs.push(PropSpec {
                id: "border_style",
                label: "Border style",
                control: PropControl::Choice {
                    selected: self.border_style_idx,
                    options: BORDER_STYLE_LABELS,
                },
            });
        }
        specs
    }

    fn set_bool(&mut self, prop_id: &str, value: bool) {
        match prop_id {
            "open" => self.open = value,
            "border" => self.border = value,
            _ => {}
        }
    }

    fn cycle_choice(&mut self, prop_id: &str, delta: isize) {
        match prop_id {
            "placement" => cycle_index(&mut self.placement_idx, delta, POPOVER_PLACEMENTS.len()),
            "border_style" => cycle_index(&mut self.border_style_idx, delta, BORDER_STYLES.len()),
            _ => {}
        }
    }

    fn set_text(&mut self, prop_id: &str, value: String) {
        if prop_id == "text" {
            self.text = value;
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.open = !self.open;
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn build_widget_element(&self, hooks: &PreviewHooks) -> Element {
        let mut trigger = Button::new("Save");
        if let Some(cb) = hooks.on_button_click.clone() {
            trigger = trigger.on_click(Callback::new(move |_| cb.emit(())));
        }
        let mut tooltip = Tooltip::new(self.text.clone())
            .scope(OverlayScope::Local)
            .child(trigger);
        if self.open {
            tooltip = tooltip.open(true);
        }
        if self.placement_idx != 0 {
            tooltip = tooltip.placement(POPOVER_PLACEMENTS[self.placement_idx].2);
        }
        if self.border {
            tooltip = tooltip.border(true).padding((0, 1));
            if self.border_style_idx != 0 {
                tooltip = tooltip.border_style(BORDER_STYLES[self.border_style_idx].2);
            }
        }
        tooltip.into()
    }

    fn emit_widget_code(&self) -> String {
        let mut code = format!(
            "Tooltip::new({:?})\n    .scope(OverlayScope::Local)\n    .child(Button::new(\"Save\"))",
            self.text
        );
        if self.open {
            code.push_str("\n    .open(true)");
        }
        if self.placement_idx != 0 {
            code.push_str(&format!(
                "\n    .placement({})",
                POPOVER_PLACEMENTS[self.placement_idx].1
            ));
        }
        if self.border {
            code.push_str("\n    .border(true)\n    .padding((0, 1))");
            if self.border_style_idx != 0 {
                code.push_str(&format!(
                    "\n    .border_style({})",
                    BORDER_STYLES[self.border_style_idx].1
                ));
            }
        }
        code
    }
}

// ---------------------------------------------------------------------------
// ContextMenu
// ---------------------------------------------------------------------------

const CONTEXT_MENU_PLACEMENTS: &[(&str, &str, PopoverPlacement)] = &[
    (
        "BelowStart",
        "PopoverPlacement::BelowStart",
        PopoverPlacement::BelowStart,
    ),
    (
        "BelowEnd",
        "PopoverPlacement::BelowEnd",
        PopoverPlacement::BelowEnd,
    ),
    (
        "RightStart",
        "PopoverPlacement::RightStart",
        PopoverPlacement::RightStart,
    ),
];

const CONTEXT_MENU_PLACEMENT_LABELS: &[&str] = &["BelowStart", "BelowEnd", "RightStart"];

pub(super) const CONTEXT_MENU: WidgetMeta = WidgetMeta {
    id: WidgetId::ContextMenu,
    name: "ContextMenu",
    category: "Overlays",
    summary: "Action menu and submenus bounded with OverlayScope::Local",
    keywords: "context menu popup dropdown actions submenu overlay local",
    create: || Box::new(ContextMenuDemo::default()),
};

#[derive(Debug)]
struct ContextMenuDemo {
    open: bool,
    structured: bool,
    placement_idx: usize,
    border_style_idx: usize,
}

impl Default for ContextMenuDemo {
    fn default() -> Self {
        Self {
            open: true,
            structured: true,
            placement_idx: 0,
            border_style_idx: 1,
        }
    }
}

impl WidgetDemo for ContextMenuDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        vec![
            PropSpec {
                id: "open",
                label: "Open",
                control: PropControl::Bool(self.open),
            },
            PropSpec {
                id: "structured",
                label: "Structured entries",
                control: PropControl::Bool(self.structured),
            },
            PropSpec {
                id: "placement",
                label: "Placement",
                control: PropControl::Choice {
                    selected: self.placement_idx,
                    options: CONTEXT_MENU_PLACEMENT_LABELS,
                },
            },
            PropSpec {
                id: "border_style",
                label: "Border style",
                control: PropControl::Choice {
                    selected: self.border_style_idx,
                    options: BORDER_STYLE_LABELS,
                },
            },
        ]
    }

    fn set_bool(&mut self, prop_id: &str, value: bool) {
        match prop_id {
            "open" => self.open = value,
            "structured" => self.structured = value,
            _ => {}
        }
    }

    fn cycle_choice(&mut self, prop_id: &str, delta: isize) {
        match prop_id {
            "placement" => cycle_index(
                &mut self.placement_idx,
                delta,
                CONTEXT_MENU_PLACEMENTS.len(),
            ),
            "border_style" => cycle_index(&mut self.border_style_idx, delta, BORDER_STYLES.len()),
            _ => {}
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.structured = !self.structured;
    }

    fn preferred_preview_height(&self) -> u16 {
        7
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn build_widget_element(&self, hooks: &PreviewHooks) -> Element {
        let mut trigger = Button::new("File ▾");
        if let Some(cb) = hooks.on_bool.clone() {
            let next = !self.open;
            trigger = trigger.on_click(Callback::new(move |_| cb.emit(("open", next))));
        }
        let mut menu = ContextMenu::new(trigger).scope(OverlayScope::Local);
        if self.structured {
            menu = menu.entries([
                ContextMenuEntry::action("rename", "Rename").detail("F2"),
                ContextMenuEntry::submenu(
                    "export",
                    "Export",
                    [
                        ContextMenuEntry::action("export-json", "JSON"),
                        ContextMenuEntry::action("export-csv", "CSV"),
                    ],
                ),
                ContextMenuEntry::separator(),
                ContextMenuEntry::action("delete", "Delete").destructive(true),
            ]);
        } else {
            menu = menu.items(["Rename", "Duplicate", "Archive", "Delete"]);
        }
        if self.open {
            menu = menu.open(true);
        }
        if self.placement_idx != 0 {
            menu = menu.placement(CONTEXT_MENU_PLACEMENTS[self.placement_idx].2);
        }
        if self.border_style_idx != 0 {
            menu = menu.border_style(BORDER_STYLES[self.border_style_idx].2);
        }
        if hooks.on_bool.is_some() || hooks.on_escape_preview.is_some() {
            let on_bool = hooks.on_bool.clone();
            let on_escape = hooks.on_escape_preview.clone();
            menu = menu.on_close(Callback::new(move |()| {
                if let Some(cb) = &on_bool {
                    cb.emit(("open", false));
                }
                if let Some(cb) = &on_escape {
                    cb.emit(());
                }
            }));
        }
        menu.into()
    }

    fn emit_widget_code(&self) -> String {
        let mut code = String::from(
            "ContextMenu::new(Button::new(\"File ▾\"))\n    .scope(OverlayScope::Local)",
        );
        if self.structured {
            code.push_str(
                "\n    .entries([\n        ContextMenuEntry::action(\"rename\", \"Rename\").detail(\"F2\"),\n        ContextMenuEntry::submenu(\n            \"export\",\n            \"Export\",\n            [\n                ContextMenuEntry::action(\"export-json\", \"JSON\"),\n                ContextMenuEntry::action(\"export-csv\", \"CSV\"),\n            ],\n        ),\n        ContextMenuEntry::separator(),\n        ContextMenuEntry::action(\"delete\", \"Delete\").destructive(true),\n    ])",
            );
        } else {
            code.push_str("\n    .items([\"Rename\", \"Duplicate\", \"Archive\", \"Delete\"])");
        }
        if self.open {
            code.push_str("\n    .open(true)");
        }
        if self.placement_idx != 0 {
            code.push_str(&format!(
                "\n    .placement({})",
                CONTEXT_MENU_PLACEMENTS[self.placement_idx].1
            ));
        }
        if self.border_style_idx != 0 {
            code.push_str(&format!(
                "\n    .border_style({})",
                BORDER_STYLES[self.border_style_idx].1
            ));
        }
        code
    }
}
