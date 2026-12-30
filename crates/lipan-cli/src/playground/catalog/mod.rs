mod choice;
mod composition;
mod containers;
mod data;
mod diagrams;
mod display;
mod feedback;
mod gated;
mod input;
mod layout;
mod overlays;
mod tabs;

use std::fmt::Debug;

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
    SegmentedControl,
    List,
    Table,
    Frame,
    StatusBar,
    Breadcrumb,
    PaginationBar,
    Accordion,
    DocumentView,
    TextArea,
    Select,
    MultiSelect,
    Tree,
    FileTree,
    Modal,
    CommandPalette,
    SearchPalette,
    ComboBox,
    NumberInput,
    DatePicker,
    DateRangePicker,
    TimePicker,
    Form,
    HexArea,
    Hyperlink,
    Spinner,
    Divider,
    Splitter,
    Chart,
    Heatmap,
    LogView,
    Popover,
    DraggableTabBar,
    Flowchart,
    Tooltip,
    ContextMenu,
    Graph,
    SequenceDiagram,
    ClassDiagram,
    StateDiagram,
    ErDiagram,
    GanttDiagram,
    BigText,
    Image,
    QrCode,
    DiffView,
    Terminal,
    ManagedTerminal,
    EffectScope,
    Animated,
    MouseRegion,
    ThemeProvider,
    ContextProvider,
    AsciiCanvas,
    CustomWidget,
    DragSource,
    DropTarget,
    KeyCapture,
    Field,
    Toast,
    VStack,
    HStack,
    ZStack,
    Canvas,
    Grid,
    Flow,
    ScrollView,
    Scrollbar,
    PanView,
    Center,
    CenterPin,
    Spacer,
}

impl WidgetId {
    pub fn feature(self) -> Option<&'static str> {
        match self {
            Self::BigText => Some("big-text"),
            Self::Image => Some("image"),
            Self::QrCode => Some("qr-code"),
            Self::DiffView => Some("diff-view"),
            Self::Terminal | Self::ManagedTerminal => Some("terminal"),
            _ => None,
        }
    }
}

/// Static metadata used for the picker list, fuzzy search, and guide lookup.
#[derive(Clone, Copy, Debug)]
pub struct WidgetMeta {
    pub id: WidgetId,
    pub name: &'static str,
    pub category: &'static str,
    pub summary: &'static str,
    pub keywords: &'static str,
    pub(super) create: fn() -> Box<dyn WidgetDemo>,
}

pub const CATALOG: &[WidgetMeta] = &[
    feedback::PROGRESS_BAR,
    display::SPARKLINE,
    input::SLIDER,
    input::CHECKBOX,
    input::BUTTON,
    display::TEXT,
    feedback::BADGE,
    input::INPUT,
    tabs::TABS,
    input::RADIO,
    input::SEGMENTED_CONTROL,
    data::LIST,
    data::TABLE,
    layout::FRAME,
    feedback::STATUS_BAR,
    feedback::BREADCRUMB,
    feedback::PAGINATION_BAR,
    overlays::ACCORDION,
    display::DOCUMENT_VIEW,
    input::TEXT_AREA,
    input::SELECT,
    input::MULTI_SELECT,
    data::TREE,
    data::FILE_TREE,
    overlays::MODAL,
    overlays::COMMAND_PALETTE,
    overlays::SEARCH_PALETTE,
    input::COMBO_BOX,
    input::NUMBER_INPUT,
    input::DATE_PICKER,
    input::DATE_RANGE_PICKER,
    input::TIME_PICKER,
    input::FORM,
    input::HEX_AREA,
    input::HYPERLINK,
    feedback::SPINNER,
    layout::DIVIDER,
    layout::SPLITTER,
    display::CHART,
    display::HEATMAP,
    data::LOG_VIEW,
    overlays::POPOVER,
    tabs::DRAGGABLE_TAB_BAR,
    diagrams::FLOWCHART,
    overlays::TOOLTIP,
    overlays::CONTEXT_MENU,
    diagrams::GRAPH,
    diagrams::SEQUENCE,
    diagrams::CLASS,
    diagrams::STATE,
    diagrams::ER,
    diagrams::GANTT,
    gated::BIG_TEXT,
    gated::IMAGE,
    gated::QR_CODE,
    gated::DIFF_VIEW,
    gated::TERMINAL,
    gated::MANAGED_TERMINAL,
    composition::EFFECT_SCOPE,
    composition::ANIMATED,
    composition::MOUSE_REGION,
    composition::THEME_PROVIDER,
    composition::CONTEXT_PROVIDER,
    composition::ASCII_CANVAS,
    composition::CUSTOM_WIDGET,
    composition::DRAG_SOURCE,
    composition::DROP_TARGET,
    composition::KEY_CAPTURE,
    composition::FIELD,
    composition::TOAST,
    containers::VSTACK,
    containers::HSTACK,
    containers::ZSTACK,
    containers::CANVAS,
    containers::GRID,
    containers::FLOW,
    containers::SCROLL_VIEW,
    containers::SCROLLBAR,
    containers::PAN_VIEW,
    containers::CENTER,
    containers::CENTER_PIN,
    containers::SPACER,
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
    pub stage_size: (u16, u16),
    pub on_range: Option<Callback<(&'static str, i32)>>,
    pub on_bool: Option<Callback<(&'static str, bool)>>,
    pub on_text: Option<Callback<(&'static str, String)>>,
    pub on_indices: Option<Callback<(&'static str, Vec<usize>)>>,
    pub on_path_toggle: Option<Callback<(&'static str, String, bool)>>,
    pub on_button_click: Option<Callback<()>>,
    pub on_escape_preview: Option<Callback<()>>,
}

/// Per-widget state, property inspector spec, live preview and emitted code.
pub(super) trait WidgetDemo: Debug {
    fn prop_specs(&self) -> Vec<PropSpec>;
    fn set_bool(&mut self, _prop_id: &str, _value: bool) {}
    fn set_indices(&mut self, _prop_id: &str, _values: Vec<usize>) {}
    fn set_path_expanded(&mut self, _prop_id: &str, _path: String, _expanded: bool) {}
    fn set_range(&mut self, _prop_id: &str, _value: i32) {}
    fn cycle_choice(&mut self, _prop_id: &str, _delta: isize) {}
    fn set_text(&mut self, _prop_id: &str, _value: String) {}
    fn toggle_primary_variant(&mut self) {}
    fn collapse_transient_overlays(&mut self) {}
    fn preferred_preview_height(&self) -> u16 {
        5
    }
    fn reset(&mut self);
    fn build_widget_element(&self, hooks: &PreviewHooks) -> Element;
    fn emit_widget_code(&self) -> String;
    /// Substitute the actual size after layout without changing the snippet's line count.
    fn emit_for_stage(&self, _size: (u16, u16)) -> Option<String> {
        None
    }
}

/// Mutable live property state for the active widget.
#[derive(Debug)]
pub struct WidgetConfig {
    id: WidgetId,
    demo: Box<dyn WidgetDemo>,
}

impl WidgetConfig {
    pub fn default_for(id: WidgetId) -> Self {
        let meta = CATALOG
            .iter()
            .find(|entry| entry.id == id)
            .expect("WidgetId registered in CATALOG");
        Self {
            id,
            demo: (meta.create)(),
        }
    }

    pub fn collapse_transient_overlays(&mut self) {
        self.demo.collapse_transient_overlays();
    }

    /// Preferred inner row count for the preview stage in stacked/compact layouts.
    pub fn preferred_preview_height(&self) -> u16 {
        self.demo.preferred_preview_height()
    }

    /// Reset properties to their defaults while advancing any monotonic reset
    /// generation so mounted uncontrolled preview widgets (like `SearchPalette`)
    /// clear user-typed state immediately.
    pub fn reset(&mut self, id: WidgetId) {
        if self.id == id {
            self.demo.reset();
        } else {
            *self = Self::default_for(id);
        }
    }

    pub fn prop_specs(&self) -> Vec<PropSpec> {
        self.demo.prop_specs()
    }

    pub fn set_bool(&mut self, prop_id: &str, value: bool) {
        self.demo.set_bool(prop_id, value);
    }

    pub fn set_indices(&mut self, prop_id: &str, values: Vec<usize>) {
        self.demo.set_indices(prop_id, values);
    }

    pub fn set_path_expanded(&mut self, prop_id: &str, path: String, expanded: bool) {
        self.demo.set_path_expanded(prop_id, path, expanded);
    }

    pub fn set_range(&mut self, prop_id: &str, value: i32) {
        self.demo.set_range(prop_id, value);
    }

    pub fn cycle_choice(&mut self, prop_id: &str, delta: isize) {
        self.demo.cycle_choice(prop_id, delta);
    }

    pub fn set_text(&mut self, prop_id: &str, value: String) {
        self.demo.set_text(prop_id, value);
    }

    /// Shortcut `v`: toggle the primary boolean/variant property of the active widget.
    pub fn toggle_primary_variant(&mut self) {
        self.demo.toggle_primary_variant();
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
        self.demo.build_widget_element(hooks)
    }

    /// Emit standalone Rust builder code (using `use tui_lipan::prelude::*;`)
    /// that evaluates to the exact widget produced by [`Self::build_widget_element`].
    pub fn emit_widget_code(&self) -> String {
        self.demo.emit_widget_code()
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
    wrap_code(config.id, theme, config.emit_widget_code())
}

pub fn code_for_stage(
    config: &WidgetConfig,
    theme: ThemeEntry,
    size: (u16, u16),
) -> Option<String> {
    config
        .demo
        .emit_for_stage(size)
        .map(|code| wrap_code(config.id, theme, code))
}

fn wrap_code(id: WidgetId, theme: ThemeEntry, code: String) -> String {
    let body = themed_code(code, theme);
    match id.feature() {
        Some(feature) => format!("// tui-lipan feature: {feature}\n{body}"),
        None => body,
    }
}

fn themed_code(inner: String, theme: ThemeEntry) -> String {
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

pub(super) const BUTTON_VARIANTS: &[(&str, &str, ButtonVariant)] = &[
    ("Bracket", "ButtonVariant::Bracket", ButtonVariant::Bracket),
    ("Filled", "ButtonVariant::Filled", ButtonVariant::Filled),
    (
        "Outlined",
        "ButtonVariant::Outlined",
        ButtonVariant::Outlined,
    ),
];

pub(super) const BUTTON_VARIANT_LABELS: &[&str] = &["Bracket", "Filled", "Outlined"];

pub(super) const BORDER_STYLES: &[(&str, &str, BorderStyle)] = &[
    ("Plain", "BorderStyle::Plain", BorderStyle::Plain),
    ("Rounded", "BorderStyle::Rounded", BorderStyle::Rounded),
    ("Double", "BorderStyle::Double", BorderStyle::Double),
    ("Thick", "BorderStyle::Thick", BorderStyle::Thick),
];

pub(super) const BORDER_STYLE_LABELS: &[&str] = &["Plain", "Rounded", "Double", "Thick"];

pub(super) const INDENT_STYLES: &[(&str, &str, IndentStyle)] = &[
    ("None", "IndentStyle::None", IndentStyle::None),
    ("Line", "IndentStyle::Line", IndentStyle::Line),
    (
        "LineCapped",
        "IndentStyle::LineCapped",
        IndentStyle::LineCapped,
    ),
    ("Branch", "IndentStyle::Branch", IndentStyle::Branch),
    (
        "BranchRounded",
        "IndentStyle::BranchRounded",
        IndentStyle::BranchRounded,
    ),
];

pub(super) const INDENT_STYLE_LABELS: &[&str] =
    &["None", "Line", "LineCapped", "Branch", "BranchRounded"];

pub(super) fn cycle_index(idx: &mut usize, delta: isize, len: usize) {
    let next = (*idx as isize + delta).rem_euclid(len as isize);
    *idx = next as usize;
}

fn indent(text: &str, spaces: usize) -> String {
    let pad = " ".repeat(spaces);
    text.lines()
        .map(|line| format!("{pad}{line}"))
        .collect::<Vec<_>>()
        .join("\n")
}
