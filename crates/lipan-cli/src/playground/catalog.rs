use tui_lipan::CheckboxVariant;
use tui_lipan::prelude::*;

use super::themes::ThemeEntry;

/// Stable identifier for every explorable widget in the playground catalog.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WidgetId {
    ProgressBar,
    Sparkline,
    Slider,
    Checkbox,
    Button,
    Text,
    Badge,
    Input,
    Tabs,
    Radio,
    List,
    Table,
    Frame,
    StatusBar,
    Breadcrumb,
    PaginationBar,
    Accordion,
    DocumentView,
}

/// Static metadata used for the picker list, fuzzy search, and guide lookup.
#[derive(Clone, Copy, Debug)]
pub struct WidgetMeta {
    pub id: WidgetId,
    pub name: &'static str,
    pub category: &'static str,
    pub summary: &'static str,
    pub keywords: &'static str,
}

pub const CATALOG: &[WidgetMeta] = &[
    WidgetMeta {
        id: WidgetId::ProgressBar,
        name: "ProgressBar",
        category: "Feedback",
        summary: "Progress indicator with styles, inversion and percentages",
        keywords: "progress bar loading percent meter gauge",
    },
    WidgetMeta {
        id: WidgetId::Sparkline,
        name: "Sparkline",
        category: "Display",
        summary: "Inline trend chart in bars, braille or line mode",
        keywords: "sparkline chart graph trend bars braille line",
    },
    WidgetMeta {
        id: WidgetId::Slider,
        name: "Slider",
        category: "Input",
        summary: "Numeric range slider with optional label and value",
        keywords: "slider range numeric volume scrubber control",
    },
    WidgetMeta {
        id: WidgetId::Checkbox,
        name: "Checkbox",
        category: "Input",
        summary: "Boolean toggle in bracket, circle, box or switch style",
        keywords: "checkbox toggle switch boolean check option",
    },
    WidgetMeta {
        id: WidgetId::Button,
        name: "Button",
        category: "Input",
        summary: "Interactive button with bracket, filled or outlined variants",
        keywords: "button action click submit cta trigger",
    },
    WidgetMeta {
        id: WidgetId::Text,
        name: "Text",
        category: "Display",
        summary: "Styled text label with weight and overflow controls",
        keywords: "text label typography heading bold dim italic wrap",
    },
    WidgetMeta {
        id: WidgetId::Badge,
        name: "Badge",
        category: "Feedback",
        summary: "Corner status indicator overlaid on another widget",
        keywords: "badge pill status tag counter notification overlay",
    },
    WidgetMeta {
        id: WidgetId::Input,
        name: "Input",
        category: "Input",
        summary: "Single-line text field with placeholder, border and mask",
        keywords: "input text field form edit entry password",
    },
    WidgetMeta {
        id: WidgetId::Tabs,
        name: "Tabs",
        category: "Tabs",
        summary: "Horizontal tab bar with selection and borders",
        keywords: "tabs navigation bar switcher views",
    },
    WidgetMeta {
        id: WidgetId::Radio,
        name: "Radio",
        category: "Input",
        summary: "Single-choice radio group in vertical or horizontal layout",
        keywords: "radio choice options group select exclusive",
    },
    WidgetMeta {
        id: WidgetId::List,
        name: "List",
        category: "Data",
        summary: "Selectable list with borders and full-width highlight",
        keywords: "list items menu rows collection selection",
    },
    WidgetMeta {
        id: WidgetId::Table,
        name: "Table",
        category: "Data",
        summary: "Structured columns and rows with optional header",
        keywords: "table grid data columns rows spreadsheet",
    },
    WidgetMeta {
        id: WidgetId::Frame,
        name: "Frame",
        category: "Layout",
        summary: "Bordered container with title, footer and padding",
        keywords: "frame panel box container border card chrome",
    },
    WidgetMeta {
        id: WidgetId::StatusBar,
        name: "StatusBar",
        category: "Feedback",
        summary: "Three-slot status strip for left, center and right chrome",
        keywords: "status bar footer chrome toolbar strip",
    },
    WidgetMeta {
        id: WidgetId::Breadcrumb,
        name: "Breadcrumb",
        category: "Feedback",
        summary: "Navigation trail with custom separator and active segment",
        keywords: "breadcrumb path trail navigation hierarchy",
    },
    WidgetMeta {
        id: WidgetId::PaginationBar,
        name: "PaginationBar",
        category: "Feedback",
        summary: "Page controls with compact mode and button variants",
        keywords: "pagination pages pager navigation controls",
    },
    WidgetMeta {
        id: WidgetId::Accordion,
        name: "Accordion",
        category: "Overlays",
        summary: "Collapsible content sections with borders",
        keywords: "accordion collapsible expand sections disclosure",
    },
    WidgetMeta {
        id: WidgetId::DocumentView,
        name: "DocumentView",
        category: "Display",
        summary: "Read-only Markdown viewer with wrap and line numbers",
        keywords: "document markdown prose viewer text lines",
    },
];

/// Control widget to display for one editable property.
#[derive(Clone, Debug, PartialEq)]
pub enum PropControl {
    Bool(bool),
    Range {
        value: i32,
        min: i32,
        max: i32,
        step: i32,
    },
    Choice {
        selected: usize,
        options: &'static [&'static str],
    },
    Text(String),
}

/// Metadata + current value for one live-editable property in the inspector.
#[derive(Clone, Debug)]
pub struct PropSpec {
    pub id: &'static str,
    pub label: &'static str,
    pub control: PropControl,
}

/// Optional callbacks attached to interactive preview widgets so clicking or
/// dragging directly in the preview keeps property state in sync.
#[derive(Default)]
pub struct PreviewHooks {
    pub on_range: Option<Callback<(&'static str, i32)>>,
    pub on_bool: Option<Callback<(&'static str, bool)>>,
    pub on_text: Option<Callback<(&'static str, String)>>,
    pub on_button_click: Option<Callback<()>>,
}

const PROGRESS_STYLES: &[(&str, &str, ProgressStyle)] = &[
    ("Rect", "ProgressStyle::Rect", ProgressStyle::Rect),
    ("Block", "ProgressStyle::Block", ProgressStyle::Block),
    ("Line", "ProgressStyle::Line", ProgressStyle::Line),
    (
        "LineDotted",
        "ProgressStyle::LineDotted",
        ProgressStyle::LineDotted,
    ),
    ("Dots", "ProgressStyle::Dots", ProgressStyle::Dots),
    ("Arrow", "ProgressStyle::Arrow", ProgressStyle::Arrow),
];

const PROGRESS_STYLE_LABELS: &[&str] = &["Rect", "Block", "Line", "LineDotted", "Dots", "Arrow"];

const SPARKLINE_VARIANTS: &[(&str, &str, SparklineVariant)] = &[
    ("Bars", "SparklineVariant::Bars", SparklineVariant::Bars),
    (
        "Braille",
        "SparklineVariant::Braille",
        SparklineVariant::Braille,
    ),
    ("Line", "SparklineVariant::Line", SparklineVariant::Line),
];

const SPARKLINE_VARIANT_LABELS: &[&str] = &["Bars", "Braille", "Line"];

const CHECKBOX_VARIANT_LABELS: &[&str] = &["Switch", "Bracket", "Circle", "Box"];

fn checkbox_variant_by_index(index: usize) -> (&'static str, CheckboxVariant) {
    match index {
        0 => (
            "tui_lipan::CheckboxVariant::Switch",
            CheckboxVariant::Switch,
        ),
        1 => (
            "tui_lipan::CheckboxVariant::Bracket",
            CheckboxVariant::Bracket,
        ),
        2 => (
            "tui_lipan::CheckboxVariant::Circle",
            CheckboxVariant::Circle,
        ),
        _ => ("tui_lipan::CheckboxVariant::Box", CheckboxVariant::Box),
    }
}

const BUTTON_VARIANTS: &[(&str, &str, ButtonVariant)] = &[
    ("Bracket", "ButtonVariant::Bracket", ButtonVariant::Bracket),
    ("Filled", "ButtonVariant::Filled", ButtonVariant::Filled),
    (
        "Outlined",
        "ButtonVariant::Outlined",
        ButtonVariant::Outlined,
    ),
];

const BUTTON_VARIANT_LABELS: &[&str] = &["Bracket", "Filled", "Outlined"];

const BORDER_STYLES: &[(&str, &str, BorderStyle)] = &[
    ("Plain", "BorderStyle::Plain", BorderStyle::Plain),
    ("Rounded", "BorderStyle::Rounded", BorderStyle::Rounded),
    ("Double", "BorderStyle::Double", BorderStyle::Double),
    ("Thick", "BorderStyle::Thick", BorderStyle::Thick),
];

const BORDER_STYLE_LABELS: &[&str] = &["Plain", "Rounded", "Double", "Thick"];

const OVERFLOW_MODES: &[(&str, &str, Overflow)] = &[
    ("Auto", "Overflow::Auto", Overflow::Auto),
    ("Ellipsis", "Overflow::Ellipsis", Overflow::Ellipsis),
    ("Wrap", "Overflow::Wrap", Overflow::Wrap),
    ("Clip", "Overflow::Clip", Overflow::Clip),
];

const OVERFLOW_LABELS: &[&str] = &["Auto", "Ellipsis", "Wrap", "Clip"];

const BADGE_POSITIONS: &[(&str, &str, BadgePosition)] = &[
    ("TopEnd", "BadgePosition::TopEnd", BadgePosition::TopEnd),
    (
        "TopStart",
        "BadgePosition::TopStart",
        BadgePosition::TopStart,
    ),
    (
        "BottomEnd",
        "BadgePosition::BottomEnd",
        BadgePosition::BottomEnd,
    ),
    (
        "BottomStart",
        "BadgePosition::BottomStart",
        BadgePosition::BottomStart,
    ),
];

const BADGE_POSITION_LABELS: &[&str] = &["TopEnd", "TopStart", "BottomEnd", "BottomStart"];

const BREADCRUMB_SEPARATORS: &[&str] = &["/", "›", ">", "·"];

/// Mutable live property state for the active widget.
#[derive(Clone, Debug, PartialEq)]
pub enum WidgetConfig {
    ProgressBar {
        percent: u8,
        style_idx: usize,
        inverted: bool,
        show_percentage: bool,
    },
    Sparkline {
        last_sample: u8,
        variant_idx: usize,
        mirror_x: bool,
    },
    Slider {
        value: u8,
        show_value: bool,
        disabled: bool,
        label: String,
    },
    Checkbox {
        checked: bool,
        variant_idx: usize,
        label: String,
        disabled: bool,
    },
    Button {
        label: String,
        variant_idx: usize,
        border_style_idx: usize,
        disabled: bool,
    },
    Text {
        content: String,
        bold: bool,
        dim: bool,
        italic: bool,
        overflow_idx: usize,
    },
    Badge {
        label: String,
        child_label: String,
        position_idx: usize,
        border: bool,
    },
    Input {
        value: String,
        placeholder: String,
        border: bool,
        border_style_idx: usize,
        masked: bool,
    },
    Tabs {
        selected: usize,
        border: bool,
        border_style_idx: usize,
        disabled: bool,
    },
    Radio {
        selected: usize,
        horizontal: bool,
        disabled: bool,
    },
    List {
        selected: usize,
        border: bool,
        border_style_idx: usize,
        full_width: bool,
    },
    Table {
        selected: usize,
        border: bool,
        border_style_idx: usize,
        show_header: bool,
    },
    Frame {
        title: String,
        footer: String,
        border: bool,
        border_style_idx: usize,
        padding: u8,
    },
    StatusBar {
        left: String,
        center: String,
        right: String,
        padded: bool,
    },
    Breadcrumb {
        active: usize,
        separator_idx: usize,
        gap: u8,
    },
    PaginationBar {
        page: usize,
        compact: bool,
        show_first_last: bool,
        button_variant_idx: usize,
    },
    Accordion {
        expanded: usize,
        border: bool,
        border_style_idx: usize,
    },
    DocumentView {
        heading: String,
        wrap: bool,
        line_numbers: bool,
        border: bool,
    },
}

impl WidgetConfig {
    pub fn default_for(id: WidgetId) -> Self {
        match id {
            WidgetId::ProgressBar => Self::ProgressBar {
                percent: 65,
                style_idx: 0,
                inverted: false,
                show_percentage: false,
            },
            WidgetId::Sparkline => Self::Sparkline {
                last_sample: 65,
                variant_idx: 0,
                mirror_x: false,
            },
            WidgetId::Slider => Self::Slider {
                value: 65,
                show_value: true,
                disabled: false,
                label: String::new(),
            },
            WidgetId::Checkbox => Self::Checkbox {
                checked: false,
                variant_idx: 0,
                label: "Notifications".to_owned(),
                disabled: false,
            },
            WidgetId::Button => Self::Button {
                label: "Pause".to_owned(),
                variant_idx: 0,
                border_style_idx: 1,
                disabled: false,
            },
            WidgetId::Text => Self::Text {
                content: "Build 65".to_owned(),
                bold: false,
                dim: true,
                italic: false,
                overflow_idx: 0,
            },
            WidgetId::Badge => Self::Badge {
                label: "NEW".to_owned(),
                child_label: "Inbox".to_owned(),
                position_idx: 0,
                border: false,
            },
            WidgetId::Input => Self::Input {
                value: "hello@tui-lipan.dev".to_owned(),
                placeholder: "Enter email...".to_owned(),
                border: true,
                border_style_idx: 1,
                masked: false,
            },
            WidgetId::Tabs => Self::Tabs {
                selected: 0,
                border: true,
                border_style_idx: 0,
                disabled: false,
            },
            WidgetId::Radio => Self::Radio {
                selected: 0,
                horizontal: false,
                disabled: false,
            },
            WidgetId::List => Self::List {
                selected: 1,
                border: true,
                border_style_idx: 1,
                full_width: true,
            },
            WidgetId::Table => Self::Table {
                selected: 0,
                border: true,
                border_style_idx: 1,
                show_header: true,
            },
            WidgetId::Frame => Self::Frame {
                title: "Inspector".to_owned(),
                footer: "Ready".to_owned(),
                border: true,
                border_style_idx: 1,
                padding: 1,
            },
            WidgetId::StatusBar => Self::StatusBar {
                left: "NORMAL".to_owned(),
                center: "src/main.rs".to_owned(),
                right: "Ln 42, Col 8".to_owned(),
                padded: true,
            },
            WidgetId::Breadcrumb => Self::Breadcrumb {
                active: 3,
                separator_idx: 1,
                gap: 1,
            },
            WidgetId::PaginationBar => Self::PaginationBar {
                page: 1,
                compact: false,
                show_first_last: true,
                button_variant_idx: 2,
            },
            WidgetId::Accordion => Self::Accordion {
                expanded: 0,
                border: true,
                border_style_idx: 1,
            },
            WidgetId::DocumentView => Self::DocumentView {
                heading: "Release Notes".to_owned(),
                wrap: true,
                line_numbers: false,
                border: true,
            },
        }
    }

    pub fn prop_specs(&self) -> Vec<PropSpec> {
        match self {
            Self::ProgressBar {
                percent,
                style_idx,
                inverted,
                show_percentage,
            } => vec![
                PropSpec {
                    id: "percent",
                    label: "Progress %",
                    control: PropControl::Range {
                        value: i32::from(*percent),
                        min: 0,
                        max: 100,
                        step: 5,
                    },
                },
                PropSpec {
                    id: "style",
                    label: "Style",
                    control: PropControl::Choice {
                        selected: *style_idx,
                        options: PROGRESS_STYLE_LABELS,
                    },
                },
                PropSpec {
                    id: "inverted",
                    label: "Inverted",
                    control: PropControl::Bool(*inverted),
                },
                PropSpec {
                    id: "show_percentage",
                    label: "Show percentage",
                    control: PropControl::Bool(*show_percentage),
                },
            ],
            Self::Sparkline {
                last_sample,
                variant_idx,
                mirror_x,
            } => vec![
                PropSpec {
                    id: "last_sample",
                    label: "Last sample",
                    control: PropControl::Range {
                        value: i32::from(*last_sample),
                        min: 0,
                        max: 100,
                        step: 5,
                    },
                },
                PropSpec {
                    id: "variant",
                    label: "Variant",
                    control: PropControl::Choice {
                        selected: *variant_idx,
                        options: SPARKLINE_VARIANT_LABELS,
                    },
                },
                PropSpec {
                    id: "mirror_x",
                    label: "Mirror X",
                    control: PropControl::Bool(*mirror_x),
                },
            ],
            Self::Slider {
                value,
                show_value,
                disabled,
                label,
            } => vec![
                PropSpec {
                    id: "value",
                    label: "Value",
                    control: PropControl::Range {
                        value: i32::from(*value),
                        min: 0,
                        max: 100,
                        step: 5,
                    },
                },
                PropSpec {
                    id: "show_value",
                    label: "Show value",
                    control: PropControl::Bool(*show_value),
                },
                PropSpec {
                    id: "disabled",
                    label: "Disabled",
                    control: PropControl::Bool(*disabled),
                },
                PropSpec {
                    id: "label",
                    label: "Label",
                    control: PropControl::Text(label.clone()),
                },
            ],
            Self::Checkbox {
                checked,
                variant_idx,
                label,
                disabled,
            } => vec![
                PropSpec {
                    id: "checked",
                    label: "Checked",
                    control: PropControl::Bool(*checked),
                },
                PropSpec {
                    id: "variant",
                    label: "Variant",
                    control: PropControl::Choice {
                        selected: *variant_idx,
                        options: CHECKBOX_VARIANT_LABELS,
                    },
                },
                PropSpec {
                    id: "label",
                    label: "Label",
                    control: PropControl::Text(label.clone()),
                },
                PropSpec {
                    id: "disabled",
                    label: "Disabled",
                    control: PropControl::Bool(*disabled),
                },
            ],
            Self::Button {
                label,
                variant_idx,
                border_style_idx,
                disabled,
            } => {
                let mut specs = vec![
                    PropSpec {
                        id: "label",
                        label: "Label",
                        control: PropControl::Text(label.clone()),
                    },
                    PropSpec {
                        id: "variant",
                        label: "Variant",
                        control: PropControl::Choice {
                            selected: *variant_idx,
                            options: BUTTON_VARIANT_LABELS,
                        },
                    },
                ];
                if *variant_idx == 2 {
                    specs.push(PropSpec {
                        id: "border_style",
                        label: "Border",
                        control: PropControl::Choice {
                            selected: *border_style_idx,
                            options: BORDER_STYLE_LABELS,
                        },
                    });
                }
                specs.push(PropSpec {
                    id: "disabled",
                    label: "Disabled",
                    control: PropControl::Bool(*disabled),
                });
                specs
            }
            Self::Text {
                content,
                bold,
                dim,
                italic,
                overflow_idx,
            } => vec![
                PropSpec {
                    id: "content",
                    label: "Content",
                    control: PropControl::Text(content.clone()),
                },
                PropSpec {
                    id: "bold",
                    label: "Bold",
                    control: PropControl::Bool(*bold),
                },
                PropSpec {
                    id: "dim",
                    label: "Dim",
                    control: PropControl::Bool(*dim),
                },
                PropSpec {
                    id: "italic",
                    label: "Italic",
                    control: PropControl::Bool(*italic),
                },
                PropSpec {
                    id: "overflow",
                    label: "Overflow",
                    control: PropControl::Choice {
                        selected: *overflow_idx,
                        options: OVERFLOW_LABELS,
                    },
                },
            ],
            Self::Badge {
                label,
                child_label,
                position_idx,
                border,
            } => vec![
                PropSpec {
                    id: "label",
                    label: "Badge",
                    control: PropControl::Text(label.clone()),
                },
                PropSpec {
                    id: "child_label",
                    label: "Child",
                    control: PropControl::Text(child_label.clone()),
                },
                PropSpec {
                    id: "position",
                    label: "Position",
                    control: PropControl::Choice {
                        selected: *position_idx,
                        options: BADGE_POSITION_LABELS,
                    },
                },
                PropSpec {
                    id: "border",
                    label: "Border",
                    control: PropControl::Bool(*border),
                },
            ],
            Self::Input {
                value,
                placeholder,
                border,
                border_style_idx,
                masked,
            } => vec![
                PropSpec {
                    id: "value",
                    label: "Value",
                    control: PropControl::Text(value.clone()),
                },
                PropSpec {
                    id: "placeholder",
                    label: "Placeholder",
                    control: PropControl::Text(placeholder.clone()),
                },
                PropSpec {
                    id: "border",
                    label: "Border",
                    control: PropControl::Bool(*border),
                },
                PropSpec {
                    id: "border_style",
                    label: "Border style",
                    control: PropControl::Choice {
                        selected: *border_style_idx,
                        options: BORDER_STYLE_LABELS,
                    },
                },
                PropSpec {
                    id: "masked",
                    label: "Mask (*)",
                    control: PropControl::Bool(*masked),
                },
            ],
            Self::Tabs {
                selected,
                border,
                border_style_idx,
                disabled,
            } => vec![
                PropSpec {
                    id: "selected",
                    label: "Selected tab",
                    control: PropControl::Range {
                        value: *selected as i32,
                        min: 0,
                        max: 2,
                        step: 1,
                    },
                },
                PropSpec {
                    id: "border",
                    label: "Border",
                    control: PropControl::Bool(*border),
                },
                PropSpec {
                    id: "border_style",
                    label: "Border style",
                    control: PropControl::Choice {
                        selected: *border_style_idx,
                        options: BORDER_STYLE_LABELS,
                    },
                },
                PropSpec {
                    id: "disabled",
                    label: "Disabled",
                    control: PropControl::Bool(*disabled),
                },
            ],
            Self::Radio {
                selected,
                horizontal,
                disabled,
            } => vec![
                PropSpec {
                    id: "selected",
                    label: "Selected",
                    control: PropControl::Range {
                        value: *selected as i32,
                        min: 0,
                        max: 2,
                        step: 1,
                    },
                },
                PropSpec {
                    id: "horizontal",
                    label: "Horizontal",
                    control: PropControl::Bool(*horizontal),
                },
                PropSpec {
                    id: "disabled",
                    label: "Disabled",
                    control: PropControl::Bool(*disabled),
                },
            ],
            Self::List {
                selected,
                border,
                border_style_idx,
                full_width,
            } => vec![
                PropSpec {
                    id: "selected",
                    label: "Selected row",
                    control: PropControl::Range {
                        value: *selected as i32,
                        min: 0,
                        max: 3,
                        step: 1,
                    },
                },
                PropSpec {
                    id: "border",
                    label: "Border",
                    control: PropControl::Bool(*border),
                },
                PropSpec {
                    id: "border_style",
                    label: "Border style",
                    control: PropControl::Choice {
                        selected: *border_style_idx,
                        options: BORDER_STYLE_LABELS,
                    },
                },
                PropSpec {
                    id: "full_width",
                    label: "Full-width row",
                    control: PropControl::Bool(*full_width),
                },
            ],
            Self::Table {
                selected,
                border,
                border_style_idx,
                show_header,
            } => vec![
                PropSpec {
                    id: "selected",
                    label: "Selected row",
                    control: PropControl::Range {
                        value: *selected as i32,
                        min: 0,
                        max: 2,
                        step: 1,
                    },
                },
                PropSpec {
                    id: "border",
                    label: "Border",
                    control: PropControl::Bool(*border),
                },
                PropSpec {
                    id: "border_style",
                    label: "Border style",
                    control: PropControl::Choice {
                        selected: *border_style_idx,
                        options: BORDER_STYLE_LABELS,
                    },
                },
                PropSpec {
                    id: "show_header",
                    label: "Header row",
                    control: PropControl::Bool(*show_header),
                },
            ],
            Self::Frame {
                title,
                footer,
                border,
                border_style_idx,
                padding,
            } => vec![
                PropSpec {
                    id: "title",
                    label: "Title",
                    control: PropControl::Text(title.clone()),
                },
                PropSpec {
                    id: "footer",
                    label: "Footer",
                    control: PropControl::Text(footer.clone()),
                },
                PropSpec {
                    id: "border",
                    label: "Border",
                    control: PropControl::Bool(*border),
                },
                PropSpec {
                    id: "border_style",
                    label: "Border style",
                    control: PropControl::Choice {
                        selected: *border_style_idx,
                        options: BORDER_STYLE_LABELS,
                    },
                },
                PropSpec {
                    id: "padding",
                    label: "Padding",
                    control: PropControl::Range {
                        value: i32::from(*padding),
                        min: 0,
                        max: 3,
                        step: 1,
                    },
                },
            ],
            Self::StatusBar {
                left,
                center,
                right,
                padded,
            } => vec![
                PropSpec {
                    id: "left",
                    label: "Left",
                    control: PropControl::Text(left.clone()),
                },
                PropSpec {
                    id: "center",
                    label: "Center",
                    control: PropControl::Text(center.clone()),
                },
                PropSpec {
                    id: "right",
                    label: "Right",
                    control: PropControl::Text(right.clone()),
                },
                PropSpec {
                    id: "padded",
                    label: "Horizontal pad",
                    control: PropControl::Bool(*padded),
                },
            ],
            Self::Breadcrumb {
                active,
                separator_idx,
                gap,
            } => vec![
                PropSpec {
                    id: "active",
                    label: "Active step",
                    control: PropControl::Range {
                        value: *active as i32,
                        min: 0,
                        max: 3,
                        step: 1,
                    },
                },
                PropSpec {
                    id: "separator",
                    label: "Separator",
                    control: PropControl::Choice {
                        selected: *separator_idx,
                        options: BREADCRUMB_SEPARATORS,
                    },
                },
                PropSpec {
                    id: "gap",
                    label: "Gap",
                    control: PropControl::Range {
                        value: i32::from(*gap),
                        min: 0,
                        max: 2,
                        step: 1,
                    },
                },
            ],
            Self::PaginationBar {
                page,
                compact,
                show_first_last,
                button_variant_idx,
            } => {
                let mut specs = vec![
                    PropSpec {
                        id: "page",
                        label: "Page index",
                        control: PropControl::Range {
                            value: *page as i32,
                            min: 0,
                            max: 4,
                            step: 1,
                        },
                    },
                    PropSpec {
                        id: "compact",
                        label: "Compact",
                        control: PropControl::Bool(*compact),
                    },
                ];
                if !*compact {
                    specs.extend([
                        PropSpec {
                            id: "show_first_last",
                            label: "First / Last",
                            control: PropControl::Bool(*show_first_last),
                        },
                        PropSpec {
                            id: "button_variant",
                            label: "Buttons",
                            control: PropControl::Choice {
                                selected: *button_variant_idx,
                                options: BUTTON_VARIANT_LABELS,
                            },
                        },
                    ]);
                }
                specs
            }
            Self::Accordion {
                expanded,
                border,
                border_style_idx,
            } => vec![
                PropSpec {
                    id: "expanded",
                    label: "Open section",
                    control: PropControl::Range {
                        value: *expanded as i32,
                        min: 0,
                        max: 2,
                        step: 1,
                    },
                },
                PropSpec {
                    id: "border",
                    label: "Border",
                    control: PropControl::Bool(*border),
                },
                PropSpec {
                    id: "border_style",
                    label: "Border style",
                    control: PropControl::Choice {
                        selected: *border_style_idx,
                        options: BORDER_STYLE_LABELS,
                    },
                },
            ],
            Self::DocumentView {
                heading,
                wrap,
                line_numbers,
                border,
            } => vec![
                PropSpec {
                    id: "heading",
                    label: "Heading",
                    control: PropControl::Text(heading.clone()),
                },
                PropSpec {
                    id: "wrap",
                    label: "Wrap lines",
                    control: PropControl::Bool(*wrap),
                },
                PropSpec {
                    id: "line_numbers",
                    label: "Line numbers",
                    control: PropControl::Bool(*line_numbers),
                },
                PropSpec {
                    id: "border",
                    label: "Border",
                    control: PropControl::Bool(*border),
                },
            ],
        }
    }

    pub fn set_bool(&mut self, prop_id: &str, value: bool) {
        match (self, prop_id) {
            (Self::ProgressBar { inverted, .. }, "inverted") => *inverted = value,
            (
                Self::ProgressBar {
                    show_percentage, ..
                },
                "show_percentage",
            ) => *show_percentage = value,
            (Self::Sparkline { mirror_x, .. }, "mirror_x") => *mirror_x = value,
            (Self::Slider { show_value, .. }, "show_value") => *show_value = value,
            (Self::Slider { disabled, .. }, "disabled") => *disabled = value,
            (Self::Checkbox { checked, .. }, "checked") => *checked = value,
            (Self::Checkbox { disabled, .. }, "disabled") => *disabled = value,
            (Self::Button { disabled, .. }, "disabled") => *disabled = value,
            (Self::Text { bold, dim, .. }, "bold") => {
                *bold = value;
                if value {
                    *dim = false;
                }
            }
            (Self::Text { dim, bold, .. }, "dim") => {
                *dim = value;
                if value {
                    *bold = false;
                }
            }
            (Self::Text { italic, .. }, "italic") => *italic = value,
            (Self::Badge { border, .. }, "border") => *border = value,
            (Self::Input { border, .. }, "border") => *border = value,
            (Self::Input { masked, .. }, "masked") => *masked = value,
            (Self::Tabs { border, .. }, "border") => *border = value,
            (Self::Tabs { disabled, .. }, "disabled") => *disabled = value,
            (Self::Radio { horizontal, .. }, "horizontal") => *horizontal = value,
            (Self::Radio { disabled, .. }, "disabled") => *disabled = value,
            (Self::List { border, .. }, "border") => *border = value,
            (Self::List { full_width, .. }, "full_width") => *full_width = value,
            (Self::Table { border, .. }, "border") => *border = value,
            (Self::Table { show_header, .. }, "show_header") => *show_header = value,
            (Self::Frame { border, .. }, "border") => *border = value,
            (Self::StatusBar { padded, .. }, "padded") => *padded = value,
            (Self::PaginationBar { compact, .. }, "compact") => *compact = value,
            (
                Self::PaginationBar {
                    show_first_last, ..
                },
                "show_first_last",
            ) => *show_first_last = value,
            (Self::Accordion { border, .. }, "border") => *border = value,
            (Self::DocumentView { wrap, .. }, "wrap") => *wrap = value,
            (Self::DocumentView { line_numbers, .. }, "line_numbers") => *line_numbers = value,
            (Self::DocumentView { border, .. }, "border") => *border = value,
            _ => {}
        }
    }

    pub fn set_range(&mut self, prop_id: &str, value: i32) {
        match (self, prop_id) {
            (Self::ProgressBar { percent, .. }, "percent") => *percent = value.clamp(0, 100) as u8,
            (Self::Sparkline { last_sample, .. }, "last_sample") => {
                *last_sample = value.clamp(0, 100) as u8;
            }
            (Self::Slider { value: current, .. }, "value") => *current = value.clamp(0, 100) as u8,
            (Self::Tabs { selected, .. }, "selected") => *selected = value.clamp(0, 2) as usize,
            (Self::Radio { selected, .. }, "selected") => *selected = value.clamp(0, 2) as usize,
            (Self::List { selected, .. }, "selected") => *selected = value.clamp(0, 3) as usize,
            (Self::Table { selected, .. }, "selected") => *selected = value.clamp(0, 2) as usize,
            (Self::Frame { padding, .. }, "padding") => *padding = value.clamp(0, 3) as u8,
            (Self::Breadcrumb { active, .. }, "active") => *active = value.clamp(0, 3) as usize,
            (Self::Breadcrumb { gap, .. }, "gap") => *gap = value.clamp(0, 2) as u8,
            (Self::PaginationBar { page, .. }, "page") => *page = value.clamp(0, 4) as usize,
            (Self::Accordion { expanded, .. }, "expanded") => {
                *expanded = value.clamp(0, 2) as usize;
            }
            _ => {}
        }
    }

    pub fn cycle_choice(&mut self, prop_id: &str, delta: isize) {
        let cycle = |idx: &mut usize, len: usize| {
            let next = (*idx as isize + delta).rem_euclid(len as isize);
            *idx = next as usize;
        };
        match (self, prop_id) {
            (Self::ProgressBar { style_idx, .. }, "style") => {
                cycle(style_idx, PROGRESS_STYLES.len());
            }
            (Self::Sparkline { variant_idx, .. }, "variant") => {
                cycle(variant_idx, SPARKLINE_VARIANTS.len());
            }
            (Self::Checkbox { variant_idx, .. }, "variant") => {
                cycle(variant_idx, CHECKBOX_VARIANT_LABELS.len());
            }
            (Self::Button { variant_idx, .. }, "variant") => {
                cycle(variant_idx, BUTTON_VARIANTS.len());
            }
            (
                Self::Button {
                    border_style_idx, ..
                }
                | Self::Input {
                    border_style_idx, ..
                }
                | Self::Tabs {
                    border_style_idx, ..
                }
                | Self::List {
                    border_style_idx, ..
                }
                | Self::Table {
                    border_style_idx, ..
                }
                | Self::Frame {
                    border_style_idx, ..
                }
                | Self::Accordion {
                    border_style_idx, ..
                },
                "border_style",
            ) => cycle(border_style_idx, BORDER_STYLES.len()),
            (Self::Text { overflow_idx, .. }, "overflow") => {
                cycle(overflow_idx, OVERFLOW_MODES.len());
            }
            (Self::Badge { position_idx, .. }, "position") => {
                cycle(position_idx, BADGE_POSITIONS.len());
            }
            (Self::Breadcrumb { separator_idx, .. }, "separator") => {
                cycle(separator_idx, BREADCRUMB_SEPARATORS.len());
            }
            (
                Self::PaginationBar {
                    button_variant_idx, ..
                },
                "button_variant",
            ) => cycle(button_variant_idx, BUTTON_VARIANTS.len()),
            _ => {}
        }
    }

    pub fn set_text(&mut self, prop_id: &str, value: String) {
        match (self, prop_id) {
            (Self::Slider { label, .. }, "label") => *label = value,
            (Self::Checkbox { label, .. }, "label") => *label = value,
            (Self::Button { label, .. }, "label") => *label = value,
            (Self::Text { content, .. }, "content") => *content = value,
            (Self::Badge { label, .. }, "label") => *label = value,
            (Self::Badge { child_label, .. }, "child_label") => *child_label = value,
            (Self::Input { value: current, .. }, "value") => *current = value,
            (Self::Input { placeholder, .. }, "placeholder") => *placeholder = value,
            (Self::Frame { title, .. }, "title") => *title = value,
            (Self::Frame { footer, .. }, "footer") => *footer = value,
            (Self::StatusBar { left, .. }, "left") => *left = value,
            (Self::StatusBar { center, .. }, "center") => *center = value,
            (Self::StatusBar { right, .. }, "right") => *right = value,
            (Self::DocumentView { heading, .. }, "heading") => *heading = value,
            _ => {}
        }
    }

    /// Shortcut `v`: toggle the primary boolean/variant property of the active widget.
    pub fn toggle_primary_variant(&mut self) {
        match self {
            Self::ProgressBar { inverted, .. } => *inverted = !*inverted,
            Self::Sparkline { mirror_x, .. } => *mirror_x = !*mirror_x,
            Self::Slider { show_value, .. } => *show_value = !*show_value,
            Self::Checkbox { checked, .. } => *checked = !*checked,
            Self::Button { .. } => self.cycle_choice("variant", 1),
            Self::Text { bold, dim, .. } => {
                *bold = !*bold;
                *dim = !*bold;
            }
            Self::Badge { border, .. } => *border = !*border,
            Self::Input { masked, .. } => *masked = !*masked,
            Self::Tabs { border, .. } => *border = !*border,
            Self::Radio { horizontal, .. } => *horizontal = !*horizontal,
            Self::List { border, .. } => *border = !*border,
            Self::Table { border, .. } => *border = !*border,
            Self::Frame { border, .. } => *border = !*border,
            Self::StatusBar { padded, .. } => *padded = !*padded,
            Self::Breadcrumb { separator_idx, .. } => {
                *separator_idx = (*separator_idx + 1) % BREADCRUMB_SEPARATORS.len();
            }
            Self::PaginationBar { compact, .. } => *compact = !*compact,
            Self::Accordion { border, .. } => *border = !*border,
            Self::DocumentView { wrap, .. } => *wrap = !*wrap,
        }
    }

    /// Shortcut `+` / `-`: step the primary numeric/index property of the active widget.
    pub fn step_primary_value(&mut self, direction: i32) {
        let specs = self.prop_specs();
        for spec in specs {
            if let PropControl::Range {
                value,
                min,
                max,
                step,
            } = spec.control
            {
                let next = (value + direction * step).clamp(min, max);
                self.set_range(spec.id, next);
                return;
            }
        }
    }

    /// Build the live preview element for the widget itself.
    ///
    /// Visual styling and structure match [`Self::emit_widget_code`] exactly.
    /// Optional `hooks` wire pointer/keyboard interaction back into explorer state
    /// without altering unfocused layout or cell rendering.
    pub fn build_widget_element(&self, hooks: &PreviewHooks) -> Element {
        match self {
            Self::ProgressBar {
                percent,
                style_idx,
                inverted,
                show_percentage,
            } => {
                let mut bar = ProgressBar::new(f64::from(*percent) / 100.0)
                    .progress_style(PROGRESS_STYLES[*style_idx].2)
                    .inverted(*inverted);
                if *show_percentage {
                    bar = bar.show_percentage(true);
                }
                bar.into()
            }
            Self::Sparkline {
                last_sample,
                variant_idx,
                mirror_x,
            } => {
                let samples = [
                    14,
                    56,
                    22,
                    38,
                    67,
                    45,
                    80,
                    57,
                    48,
                    71,
                    16,
                    u64::from(*last_sample),
                ];
                let mut spark = Sparkline::new(samples).max(100).mirror_x(*mirror_x);
                if *variant_idx != 0 {
                    spark = spark.variant(SPARKLINE_VARIANTS[*variant_idx].2);
                }
                spark.into()
            }
            Self::Slider {
                value,
                show_value,
                disabled,
                label,
            } => {
                let mut slider = Slider::new(f64::from(*value)).show_value(*show_value);
                if !label.is_empty() {
                    slider = slider.label(label.clone());
                }
                if *disabled {
                    slider = slider.disabled(true);
                }
                if let Some(cb) = hooks.on_range.clone() {
                    slider = slider.on_change(Callback::new(move |v: f64| {
                        cb.emit(("value", v.round().clamp(0.0, 100.0) as i32));
                    }));
                }
                slider.into()
            }
            Self::Checkbox {
                checked,
                variant_idx,
                label,
                disabled,
            } => {
                let (_, variant) = checkbox_variant_by_index(*variant_idx);
                let mut checkbox = Checkbox::new(*checked).variant(variant);
                if !label.is_empty() {
                    checkbox = checkbox.label(label.clone());
                }
                if *disabled {
                    checkbox = checkbox.disabled(true);
                }
                if let Some(cb) = hooks.on_bool.clone() {
                    checkbox = checkbox.on_toggle(Callback::new(move |e: CheckboxEvent| {
                        cb.emit(("checked", e.state.is_checked()));
                    }));
                }
                checkbox.into()
            }
            Self::Button {
                label,
                variant_idx,
                border_style_idx,
                disabled,
            } => {
                let mut button = Button::new(label.clone());
                if *variant_idx != 0 {
                    button = button.variant(BUTTON_VARIANTS[*variant_idx].2);
                }
                if *variant_idx == 2 && *border_style_idx != 0 {
                    button = button.border_style(BORDER_STYLES[*border_style_idx].2);
                }
                if *disabled {
                    button = button.disabled(true);
                }
                if let Some(cb) = hooks.on_button_click.clone() {
                    button = button.on_click(Callback::new(move |_| cb.emit(())));
                }
                button.into()
            }
            Self::Text {
                content,
                bold,
                dim,
                italic,
                overflow_idx,
            } => {
                let mut style = Style::new();
                if *bold {
                    style = style.bold();
                }
                if *dim {
                    style = style.dim();
                }
                if *italic {
                    style = style.italic();
                }
                let mut text = Text::new(content.clone());
                if *bold || *dim || *italic {
                    text = text.style(style);
                }
                if *overflow_idx != 0 {
                    text = text.overflow(OVERFLOW_MODES[*overflow_idx].2);
                }
                text.into()
            }
            Self::Badge {
                label,
                child_label,
                position_idx,
                border,
            } => {
                let mut badge = Badge::new(label.clone())
                    .position(BADGE_POSITIONS[*position_idx].2)
                    .child(Button::new(child_label.clone()));
                if *border {
                    badge = badge.border(true);
                }
                badge.into()
            }
            Self::Input {
                value,
                placeholder,
                border,
                border_style_idx,
                masked,
            } => {
                let mut input = Input::new(value.clone());
                if !placeholder.is_empty() {
                    input = input.placeholder(placeholder.clone());
                }
                if !*border {
                    input = input.border(false);
                } else if *border_style_idx != 0 {
                    input = input.border_style(BORDER_STYLES[*border_style_idx].2);
                }
                if *masked {
                    input = input.mask(Some('*'));
                }
                if let Some(cb) = hooks.on_text.clone() {
                    input = input.on_change(Callback::new(move |e: InputEvent| {
                        cb.emit(("value", e.value.to_string()));
                    }));
                }
                input.key("preview-input").into()
            }
            Self::Tabs {
                selected,
                border,
                border_style_idx,
                disabled,
            } => {
                let mut tabs = Tabs::new()
                    .tabs([Tab::new("Overview"), Tab::new("Metrics"), Tab::new("Logs")])
                    .selected(*selected);
                if *border {
                    tabs = tabs.border(true);
                    if *border_style_idx != 0 {
                        tabs = tabs.border_style(BORDER_STYLES[*border_style_idx].2);
                    }
                }
                if *disabled {
                    tabs = tabs.disabled(true);
                }
                if let Some(cb) = hooks.on_range.clone() {
                    tabs = tabs.on_select(Callback::new(move |e: TabsEvent| {
                        cb.emit(("selected", e.index as i32));
                    }));
                }
                tabs.into()
            }
            Self::Radio {
                selected,
                horizontal,
                disabled,
            } => {
                let mut radio = Radio::new(["Fast", "Balanced", "Thorough"]).selected(*selected);
                if *horizontal {
                    radio = radio.layout(RadioLayout::Horizontal);
                }
                if *disabled {
                    radio = radio.disabled(true);
                }
                if let Some(cb) = hooks.on_range.clone() {
                    radio = radio.on_select(Callback::new(move |e: RadioEvent| {
                        cb.emit(("selected", e.index as i32));
                    }));
                }
                radio.into()
            }
            Self::List {
                selected,
                border,
                border_style_idx,
                full_width,
            } => {
                let mut list = List::new()
                    .items([
                        ListItem::new("Build workspace"),
                        ListItem::new("Run snapshot checks"),
                        ListItem::new("Inspect diffs"),
                        ListItem::new("Publish release"),
                    ])
                    .selected(*selected);
                if *border {
                    list = list.border(true);
                    if *border_style_idx != 0 {
                        list = list.border_style(BORDER_STYLES[*border_style_idx].2);
                    }
                }
                if *full_width {
                    list = list.selection_full_width(true);
                }
                if let Some(cb) = hooks.on_range.clone() {
                    list = list.on_select(Callback::new(move |e: ListEvent| {
                        cb.emit(("selected", e.index as i32));
                    }));
                }
                list.into()
            }
            Self::Table {
                selected,
                border,
                border_style_idx,
                show_header,
            } => {
                let mut table = Table::new()
                    .rows([
                        TableRow::new(["api", "ready", "12ms"]),
                        TableRow::new(["worker", "ready", "28ms"]),
                        TableRow::new(["index", "sync", "64ms"]),
                    ])
                    .widths([
                        ColumnWidth::Min(8),
                        ColumnWidth::Min(7),
                        ColumnWidth::Fixed(7),
                    ])
                    .selected(*selected);
                if *show_header {
                    table = table.header(TableRow::new(["Service", "State", "Latency"]));
                }
                if *border {
                    table = table.border(true);
                    if *border_style_idx != 0 {
                        table = table.border_style(BORDER_STYLES[*border_style_idx].2);
                    }
                }
                if let Some(cb) = hooks.on_range.clone() {
                    table = table.on_select(Callback::new(move |e: TableEvent| {
                        cb.emit(("selected", e.index as i32));
                    }));
                }
                table.into()
            }
            Self::Frame {
                title,
                footer,
                border,
                border_style_idx,
                padding,
            } => {
                let mut frame = Frame::new()
                    .border(*border)
                    .padding(u16::from(*padding))
                    .child(Text::new("Container content"));
                if !title.is_empty() {
                    frame = frame.title(title.clone());
                }
                if !footer.is_empty() {
                    frame = frame.footer_left(footer.clone());
                }
                if *border && *border_style_idx != 0 {
                    frame = frame.border_style(BORDER_STYLES[*border_style_idx].2);
                }
                frame.into()
            }
            Self::StatusBar {
                left,
                center,
                right,
                padded,
            } => {
                let mut bar = StatusBar::new()
                    .left(Text::new(left.clone()))
                    .center(Text::new(center.clone()))
                    .right(Text::new(right.clone()));
                if *padded {
                    bar = bar.padding((0, 1));
                }
                bar.into()
            }
            Self::Breadcrumb {
                active,
                separator_idx,
                gap,
            } => {
                let mut crumb = Breadcrumb::new()
                    .segments(["Home", "Workspace", "Crates", "Explorer"])
                    .active(Some(*active))
                    .separator(BREADCRUMB_SEPARATORS[*separator_idx])
                    .gap(u16::from(*gap));
                if let Some(cb) = hooks.on_range.clone() {
                    crumb = crumb.on_select(Callback::new(move |idx: usize| {
                        cb.emit(("active", idx as i32));
                    }));
                }
                crumb.into()
            }
            Self::PaginationBar {
                page,
                compact,
                show_first_last,
                button_variant_idx,
            } => {
                let mut pages = PaginationState::new(50, 10);
                pages.set_page(*page);
                let mut bar = PaginationBar::new(pages);
                if *compact {
                    bar = bar.compact(true);
                }
                if !*compact && !*show_first_last {
                    bar = bar.show_first_last(false);
                }
                if !*compact && *button_variant_idx != 2 {
                    bar = bar.button_variant(BUTTON_VARIANTS[*button_variant_idx].2);
                }
                if let Some(cb) = hooks.on_range.clone() {
                    let current = *page;
                    bar = bar.on_action(Callback::new(move |action: PaginationAction| {
                        let next = match action {
                            PaginationAction::First => 0,
                            PaginationAction::Prev => current.saturating_sub(1),
                            PaginationAction::Next => (current + 1).min(4),
                            PaginationAction::Last => 4,
                        };
                        cb.emit(("page", next as i32));
                    }));
                }
                bar.into()
            }
            Self::Accordion {
                expanded,
                border,
                border_style_idx,
            } => {
                let mut acc = Accordion::new()
                    .item(
                        AccordionItem::new("Build", Text::new("Incremental dev target"))
                            .expanded(*expanded == 0),
                    )
                    .item(
                        AccordionItem::new("Checks", Text::new("Format, lint and snapshots"))
                            .expanded(*expanded == 1),
                    )
                    .item(
                        AccordionItem::new("Release", Text::new("Signed crates and notes"))
                            .expanded(*expanded == 2),
                    );
                if *border {
                    acc = acc.border(true);
                    if *border_style_idx != 0 {
                        acc = acc.border_style(BORDER_STYLES[*border_style_idx].2);
                    }
                }
                if let Some(cb) = hooks.on_range.clone() {
                    acc = acc.on_toggle(Callback::new(move |idx: usize| {
                        cb.emit(("expanded", idx as i32));
                    }));
                }
                acc.into()
            }
            Self::DocumentView {
                heading,
                wrap,
                line_numbers,
                border,
            } => {
                let body = format!(
                    "# {heading}\n\nSupports **bold**, `inline code`, and wrapped paragraphs."
                );
                let mut doc = DocumentView::new(body).markdown().wrap(*wrap);
                if *line_numbers {
                    doc = doc.line_numbers(true);
                }
                if *border {
                    doc = doc.border(true);
                }
                doc.into()
            }
        }
    }

    /// Emit standalone Rust builder code (using `use tui_lipan::prelude::*;`)
    /// that evaluates to the exact widget produced by [`Self::build_widget_element`].
    pub fn emit_widget_code(&self) -> String {
        match self {
            Self::ProgressBar {
                percent,
                style_idx,
                inverted,
                show_percentage,
            } => {
                let mut code = format!(
                    "ProgressBar::new({:.2})\n    .progress_style({})\n    .inverted({inverted})",
                    f64::from(*percent) / 100.0,
                    PROGRESS_STYLES[*style_idx].1,
                );
                if *show_percentage {
                    code.push_str("\n    .show_percentage(true)");
                }
                code
            }
            Self::Sparkline {
                last_sample,
                variant_idx,
                mirror_x,
            } => {
                let mut body = format!(
                    "    let samples = [14, 56, 22, 38, 67, 45, 80, 57, 48, 71, 16, {last_sample}];\n    Sparkline::new(samples)\n        .max(100)\n        .mirror_x({mirror_x})"
                );
                if *variant_idx != 0 {
                    body.push_str(&format!(
                        "\n        .variant({})",
                        SPARKLINE_VARIANTS[*variant_idx].1
                    ));
                }
                format!("{{\n{body}\n}}")
            }
            Self::Slider {
                value,
                show_value,
                disabled,
                label,
            } => {
                let mut code = format!("Slider::new({value}.0)\n    .show_value({show_value})");
                if !label.is_empty() {
                    code.push_str(&format!("\n    .label({label:?})"));
                }
                if *disabled {
                    code.push_str("\n    .disabled(true)");
                }
                code
            }
            Self::Checkbox {
                checked,
                variant_idx,
                label,
                disabled,
            } => {
                let (variant_path, _) = checkbox_variant_by_index(*variant_idx);
                let mut code = format!("Checkbox::new({checked})\n    .variant({variant_path})");
                if !label.is_empty() {
                    code.push_str(&format!("\n    .label({label:?})"));
                }
                if *disabled {
                    code.push_str("\n    .disabled(true)");
                }
                code
            }
            Self::Button {
                label,
                variant_idx,
                border_style_idx,
                disabled,
            } => {
                let mut code = format!("Button::new({label:?})");
                if *variant_idx != 0 {
                    code.push_str(&format!(
                        "\n    .variant({})",
                        BUTTON_VARIANTS[*variant_idx].1
                    ));
                }
                if *variant_idx == 2 && *border_style_idx != 0 {
                    code.push_str(&format!(
                        "\n    .border_style({})",
                        BORDER_STYLES[*border_style_idx].1
                    ));
                }
                if *disabled {
                    code.push_str("\n    .disabled(true)");
                }
                code
            }
            Self::Text {
                content,
                bold,
                dim,
                italic,
                overflow_idx,
            } => {
                let mut code = format!("Text::new({content:?})");
                if *bold || *dim || *italic {
                    let mut chain = String::from("Style::new()");
                    if *bold {
                        chain.push_str(".bold()");
                    }
                    if *dim {
                        chain.push_str(".dim()");
                    }
                    if *italic {
                        chain.push_str(".italic()");
                    }
                    code.push_str(&format!("\n    .style({chain})"));
                }
                if *overflow_idx != 0 {
                    code.push_str(&format!(
                        "\n    .overflow({})",
                        OVERFLOW_MODES[*overflow_idx].1
                    ));
                }
                code
            }
            Self::Badge {
                label,
                child_label,
                position_idx,
                border,
            } => {
                let mut code = format!(
                    "Badge::new({label:?})\n    .position({})\n    .child(Button::new({child_label:?}))",
                    BADGE_POSITIONS[*position_idx].1
                );
                if *border {
                    code.push_str("\n    .border(true)");
                }
                code
            }
            Self::Input {
                value,
                placeholder,
                border,
                border_style_idx,
                masked,
            } => {
                let mut code = format!("Input::new({value:?})");
                if !placeholder.is_empty() {
                    code.push_str(&format!("\n    .placeholder({placeholder:?})"));
                }
                if !*border {
                    code.push_str("\n    .border(false)");
                } else if *border_style_idx != 0 {
                    code.push_str(&format!(
                        "\n    .border_style({})",
                        BORDER_STYLES[*border_style_idx].1
                    ));
                }
                if *masked {
                    code.push_str("\n    .mask(Some('*'))");
                }
                code
            }
            Self::Tabs {
                selected,
                border,
                border_style_idx,
                disabled,
            } => {
                let mut code = format!(
                    "Tabs::new()\n    .tabs([Tab::new(\"Overview\"), Tab::new(\"Metrics\"), Tab::new(\"Logs\")])\n    .selected({selected})"
                );
                if *border {
                    code.push_str("\n    .border(true)");
                    if *border_style_idx != 0 {
                        code.push_str(&format!(
                            "\n    .border_style({})",
                            BORDER_STYLES[*border_style_idx].1
                        ));
                    }
                }
                if *disabled {
                    code.push_str("\n    .disabled(true)");
                }
                code
            }
            Self::Radio {
                selected,
                horizontal,
                disabled,
            } => {
                let mut code = format!(
                    "Radio::new([\"Fast\", \"Balanced\", \"Thorough\"])\n    .selected({selected})"
                );
                if *horizontal {
                    code.push_str("\n    .layout(RadioLayout::Horizontal)");
                }
                if *disabled {
                    code.push_str("\n    .disabled(true)");
                }
                code
            }
            Self::List {
                selected,
                border,
                border_style_idx,
                full_width,
            } => {
                let mut code = format!(
                    "List::new()\n    .items([\n        ListItem::new(\"Build workspace\"),\n        ListItem::new(\"Run snapshot checks\"),\n        ListItem::new(\"Inspect diffs\"),\n        ListItem::new(\"Publish release\"),\n    ])\n    .selected({selected})"
                );
                if *border {
                    code.push_str("\n    .border(true)");
                    if *border_style_idx != 0 {
                        code.push_str(&format!(
                            "\n    .border_style({})",
                            BORDER_STYLES[*border_style_idx].1
                        ));
                    }
                }
                if *full_width {
                    code.push_str("\n    .selection_full_width(true)");
                }
                code
            }
            Self::Table {
                selected,
                border,
                border_style_idx,
                show_header,
            } => {
                let mut code = format!(
                    "Table::new()\n    .rows([\n        TableRow::new([\"api\", \"ready\", \"12ms\"]),\n        TableRow::new([\"worker\", \"ready\", \"28ms\"]),\n        TableRow::new([\"index\", \"sync\", \"64ms\"]),\n    ])\n    .widths([\n        ColumnWidth::Min(8),\n        ColumnWidth::Min(7),\n        ColumnWidth::Fixed(7),\n    ])\n    .selected({selected})"
                );
                if *show_header {
                    code.push_str(
                        "\n    .header(TableRow::new([\"Service\", \"State\", \"Latency\"]))",
                    );
                }
                if *border {
                    code.push_str("\n    .border(true)");
                    if *border_style_idx != 0 {
                        code.push_str(&format!(
                            "\n    .border_style({})",
                            BORDER_STYLES[*border_style_idx].1
                        ));
                    }
                }
                code
            }
            Self::Frame {
                title,
                footer,
                border,
                border_style_idx,
                padding,
            } => {
                let mut code = format!(
                    "Frame::new()\n    .border({border})\n    .padding({padding})\n    .child(Text::new(\"Container content\"))"
                );
                if !title.is_empty() {
                    code.push_str(&format!("\n    .title({title:?})"));
                }
                if !footer.is_empty() {
                    code.push_str(&format!("\n    .footer_left({footer:?})"));
                }
                if *border && *border_style_idx != 0 {
                    code.push_str(&format!(
                        "\n    .border_style({})",
                        BORDER_STYLES[*border_style_idx].1
                    ));
                }
                code
            }
            Self::StatusBar {
                left,
                center,
                right,
                padded,
            } => {
                let mut code = format!(
                    "StatusBar::new()\n    .left(Text::new({left:?}))\n    .center(Text::new({center:?}))\n    .right(Text::new({right:?}))"
                );
                if *padded {
                    code.push_str("\n    .padding((0, 1))");
                }
                code
            }
            Self::Breadcrumb {
                active,
                separator_idx,
                gap,
            } => {
                let sep = BREADCRUMB_SEPARATORS[*separator_idx];
                format!(
                    "Breadcrumb::new()\n    .segments([\"Home\", \"Workspace\", \"Crates\", \"Explorer\"])\n    .active(Some({active}))\n    .separator({sep:?})\n    .gap({gap})"
                )
            }
            Self::PaginationBar {
                page,
                compact,
                show_first_last,
                button_variant_idx,
            } => {
                let mut body = format!(
                    "    let mut pages = PaginationState::new(50, 10);\n    pages.set_page({page});\n    PaginationBar::new(pages)"
                );
                if *compact {
                    body.push_str("\n        .compact(true)");
                }
                if !*compact && !*show_first_last {
                    body.push_str("\n        .show_first_last(false)");
                }
                if !*compact && *button_variant_idx != 2 {
                    body.push_str(&format!(
                        "\n        .button_variant({})",
                        BUTTON_VARIANTS[*button_variant_idx].1
                    ));
                }
                format!("{{\n{body}\n}}")
            }
            Self::Accordion {
                expanded,
                border,
                border_style_idx,
            } => {
                let mut code = format!(
                    "Accordion::new()\n    .item(AccordionItem::new(\"Build\", Text::new(\"Incremental dev target\")).expanded({}))\n    .item(AccordionItem::new(\"Checks\", Text::new(\"Format, lint and snapshots\")).expanded({}))\n    .item(AccordionItem::new(\"Release\", Text::new(\"Signed crates and notes\")).expanded({}))",
                    *expanded == 0,
                    *expanded == 1,
                    *expanded == 2
                );
                if *border {
                    code.push_str("\n    .border(true)");
                    if *border_style_idx != 0 {
                        code.push_str(&format!(
                            "\n    .border_style({})",
                            BORDER_STYLES[*border_style_idx].1
                        ));
                    }
                }
                code
            }
            Self::DocumentView {
                heading,
                wrap,
                line_numbers,
                border,
            } => {
                let body = format!(
                    "# {heading}\n\nSupports **bold**, `inline code`, and wrapped paragraphs."
                );
                let mut code =
                    format!("DocumentView::new({body:?})\n    .markdown()\n    .wrap({wrap})");
                if *line_numbers {
                    code.push_str("\n    .line_numbers(true)");
                }
                if *border {
                    code.push_str("\n    .border(true)");
                }
                code
            }
        }
    }
}

/// Build the full preview subtree including any active [`ThemeProvider`] and backdrop.
pub fn build_preview_element(
    config: &WidgetConfig,
    theme: ThemeEntry,
    hooks: &PreviewHooks,
) -> Element {
    let widget = config.build_widget_element(hooks);
    if theme.is_default() {
        return widget;
    }
    let built = theme.build();
    let backdrop = built.surface.backdrop;
    if backdrop == Color::Reset {
        ThemeProvider::new(built).child(widget).into()
    } else {
        ThemeProvider::new(built)
            .child(
                Frame::new()
                    .border(false)
                    .style(Style::new().bg(backdrop))
                    .child(widget),
            )
            .into()
    }
}

/// Emit standalone Rust builder code matching [`build_preview_element`] cell-for-cell.
pub fn emit_builder_code(config: &WidgetConfig, theme: ThemeEntry) -> String {
    let inner = config.emit_widget_code();
    if theme.is_default() {
        return inner;
    }
    let built = theme.build();
    if built.surface.backdrop == Color::Reset {
        format!(
            "ThemeProvider::new({}).child(\n{}\n)",
            theme.ctor,
            indent(&inner, 4)
        )
    } else {
        format!(
            "{{\n    let theme = {};\n    ThemeProvider::new(theme.clone()).child(\n        Frame::new()\n            .border(false)\n            .style(Style::new().bg(theme.surface.backdrop))\n            .child(\n{}\n            ),\n    )\n}}",
            theme.ctor,
            indent(&inner, 16)
        )
    }
}

fn indent(text: &str, spaces: usize) -> String {
    let pad = " ".repeat(spaces);
    text.lines()
        .map(|line| format!("{pad}{line}"))
        .collect::<Vec<_>>()
        .join("\n")
}
