use tui_lipan::CheckboxVariant;
use tui_lipan::prelude::*;

use super::{
    BORDER_STYLE_LABELS, BORDER_STYLES, BUTTON_VARIANT_LABELS, BUTTON_VARIANTS, PreviewHooks,
    PropControl, PropSpec, WidgetDemo, WidgetId, WidgetMeta, cycle_index,
};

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

const LINE_NUMBER_MODES: &[(&str, &str, TextAreaLineNumberMode)] = &[
    (
        "Absolute",
        "TextAreaLineNumberMode::Absolute",
        TextAreaLineNumberMode::Absolute,
    ),
    (
        "Relative",
        "TextAreaLineNumberMode::Relative",
        TextAreaLineNumberMode::Relative,
    ),
];

const LINE_NUMBER_MODE_LABELS: &[&str] = &["Absolute", "Relative"];

// ---------------------------------------------------------------------------
// Slider
// ---------------------------------------------------------------------------

pub(super) const SLIDER: WidgetMeta = WidgetMeta {
    id: WidgetId::Slider,
    name: "Slider",
    category: "Input",
    summary: "Numeric range slider with optional label and value",
    keywords: "slider range numeric volume scrubber control",
    create: || Box::new(SliderDemo::default()),
};

#[derive(Debug)]
struct SliderDemo {
    value: u8,
    show_value: bool,
    disabled: bool,
    label: String,
}

impl Default for SliderDemo {
    fn default() -> Self {
        Self {
            value: 65,
            show_value: true,
            disabled: false,
            label: String::new(),
        }
    }
}

impl WidgetDemo for SliderDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        vec![
            PropSpec {
                id: "value",
                label: "Value",
                control: PropControl::Range {
                    value: i32::from(self.value),
                    min: 0,
                    max: 100,
                    step: 5,
                },
            },
            PropSpec {
                id: "show_value",
                label: "Show value",
                control: PropControl::Bool(self.show_value),
            },
            PropSpec {
                id: "disabled",
                label: "Disabled",
                control: PropControl::Bool(self.disabled),
            },
            PropSpec {
                id: "label",
                label: "Label",
                control: PropControl::Text(self.label.clone()),
            },
        ]
    }

    fn set_bool(&mut self, prop_id: &str, value: bool) {
        match prop_id {
            "show_value" => self.show_value = value,
            "disabled" => self.disabled = value,
            _ => {}
        }
    }

    fn set_range(&mut self, prop_id: &str, value: i32) {
        if prop_id == "value" {
            self.value = value.clamp(0, 100) as u8;
        }
    }

    fn set_text(&mut self, prop_id: &str, value: String) {
        if prop_id == "label" {
            self.label = value;
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.show_value = !self.show_value;
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn build_widget_element(&self, hooks: &PreviewHooks) -> Element {
        let mut slider = Slider::new(f64::from(self.value)).show_value(self.show_value);
        if !self.label.is_empty() {
            slider = slider.label(self.label.clone());
        }
        if self.disabled {
            slider = slider.disabled(true);
        }
        if let Some(cb) = hooks.on_range.clone() {
            slider = slider.on_change(Callback::new(move |v: f64| {
                cb.emit(("value", v.round().clamp(0.0, 100.0) as i32));
            }));
        }
        slider.into()
    }

    fn emit_widget_code(&self) -> String {
        let mut code = format!(
            "Slider::new({}.0)\n    .show_value({})",
            self.value, self.show_value
        );
        if !self.label.is_empty() {
            code.push_str(&format!("\n    .label({:?})", self.label));
        }
        if self.disabled {
            code.push_str("\n    .disabled(true)");
        }
        code
    }
}

// ---------------------------------------------------------------------------
// Checkbox
// ---------------------------------------------------------------------------

pub(super) const CHECKBOX: WidgetMeta = WidgetMeta {
    id: WidgetId::Checkbox,
    name: "Checkbox",
    category: "Input",
    summary: "Boolean toggle in bracket, circle, box or switch style",
    keywords: "checkbox toggle switch boolean check option",
    create: || Box::new(CheckboxDemo::default()),
};

#[derive(Debug)]
struct CheckboxDemo {
    checked: bool,
    variant_idx: usize,
    label: String,
    disabled: bool,
}

impl Default for CheckboxDemo {
    fn default() -> Self {
        Self {
            checked: false,
            variant_idx: 0,
            label: "Notifications".to_owned(),
            disabled: false,
        }
    }
}

impl WidgetDemo for CheckboxDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        vec![
            PropSpec {
                id: "checked",
                label: "Checked",
                control: PropControl::Bool(self.checked),
            },
            PropSpec {
                id: "variant",
                label: "Variant",
                control: PropControl::Choice {
                    selected: self.variant_idx,
                    options: CHECKBOX_VARIANT_LABELS,
                },
            },
            PropSpec {
                id: "label",
                label: "Label",
                control: PropControl::Text(self.label.clone()),
            },
            PropSpec {
                id: "disabled",
                label: "Disabled",
                control: PropControl::Bool(self.disabled),
            },
        ]
    }

    fn set_bool(&mut self, prop_id: &str, value: bool) {
        match prop_id {
            "checked" => self.checked = value,
            "disabled" => self.disabled = value,
            _ => {}
        }
    }

    fn cycle_choice(&mut self, prop_id: &str, delta: isize) {
        if prop_id == "variant" {
            cycle_index(&mut self.variant_idx, delta, CHECKBOX_VARIANT_LABELS.len());
        }
    }

    fn set_text(&mut self, prop_id: &str, value: String) {
        if prop_id == "label" {
            self.label = value;
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.checked = !self.checked;
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn build_widget_element(&self, hooks: &PreviewHooks) -> Element {
        let (_, variant) = checkbox_variant_by_index(self.variant_idx);
        let mut checkbox = Checkbox::new(self.checked).variant(variant);
        if !self.label.is_empty() {
            checkbox = checkbox.label(self.label.clone());
        }
        if self.disabled {
            checkbox = checkbox.disabled(true);
        }
        if let Some(cb) = hooks.on_bool.clone() {
            checkbox = checkbox.on_toggle(Callback::new(move |e: CheckboxEvent| {
                cb.emit(("checked", e.state.is_checked()));
            }));
        }
        checkbox.into()
    }

    fn emit_widget_code(&self) -> String {
        let (variant_path, _) = checkbox_variant_by_index(self.variant_idx);
        let mut code = format!(
            "Checkbox::new({})\n    .variant({variant_path})",
            self.checked
        );
        if !self.label.is_empty() {
            code.push_str(&format!("\n    .label({:?})", self.label));
        }
        if self.disabled {
            code.push_str("\n    .disabled(true)");
        }
        code
    }
}

// ---------------------------------------------------------------------------
// Button
// ---------------------------------------------------------------------------

pub(super) const BUTTON: WidgetMeta = WidgetMeta {
    id: WidgetId::Button,
    name: "Button",
    category: "Input",
    summary: "Interactive button with bracket, filled or outlined variants",
    keywords: "button action click submit cta trigger",
    create: || Box::new(ButtonDemo::default()),
};

#[derive(Debug)]
struct ButtonDemo {
    label: String,
    variant_idx: usize,
    border_style_idx: usize,
    disabled: bool,
}

impl Default for ButtonDemo {
    fn default() -> Self {
        Self {
            label: "Pause".to_owned(),
            variant_idx: 0,
            border_style_idx: 1,
            disabled: false,
        }
    }
}

impl WidgetDemo for ButtonDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        let mut specs = vec![
            PropSpec {
                id: "label",
                label: "Label",
                control: PropControl::Text(self.label.clone()),
            },
            PropSpec {
                id: "variant",
                label: "Variant",
                control: PropControl::Choice {
                    selected: self.variant_idx,
                    options: BUTTON_VARIANT_LABELS,
                },
            },
        ];
        if self.variant_idx == 2 {
            specs.push(PropSpec {
                id: "border_style",
                label: "Border",
                control: PropControl::Choice {
                    selected: self.border_style_idx,
                    options: BORDER_STYLE_LABELS,
                },
            });
        }
        specs.push(PropSpec {
            id: "disabled",
            label: "Disabled",
            control: PropControl::Bool(self.disabled),
        });
        specs
    }

    fn set_bool(&mut self, prop_id: &str, value: bool) {
        if prop_id == "disabled" {
            self.disabled = value;
        }
    }

    fn cycle_choice(&mut self, prop_id: &str, delta: isize) {
        match prop_id {
            "variant" => cycle_index(&mut self.variant_idx, delta, BUTTON_VARIANTS.len()),
            "border_style" => cycle_index(&mut self.border_style_idx, delta, BORDER_STYLES.len()),
            _ => {}
        }
    }

    fn set_text(&mut self, prop_id: &str, value: String) {
        if prop_id == "label" {
            self.label = value;
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.cycle_choice("variant", 1);
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn build_widget_element(&self, hooks: &PreviewHooks) -> Element {
        let mut button = Button::new(self.label.clone());
        if self.variant_idx != 0 {
            button = button.variant(BUTTON_VARIANTS[self.variant_idx].2);
        }
        if self.variant_idx == 2 && self.border_style_idx != 0 {
            button = button.border_style(BORDER_STYLES[self.border_style_idx].2);
        }
        if self.disabled {
            button = button.disabled(true);
        }
        if let Some(cb) = hooks.on_button_click.clone() {
            button = button.on_click(Callback::new(move |_| cb.emit(())));
        }
        button.into()
    }

    fn emit_widget_code(&self) -> String {
        let mut code = format!("Button::new({:?})", self.label);
        if self.variant_idx != 0 {
            code.push_str(&format!(
                "\n    .variant({})",
                BUTTON_VARIANTS[self.variant_idx].1
            ));
        }
        if self.variant_idx == 2 && self.border_style_idx != 0 {
            code.push_str(&format!(
                "\n    .border_style({})",
                BORDER_STYLES[self.border_style_idx].1
            ));
        }
        if self.disabled {
            code.push_str("\n    .disabled(true)");
        }
        code
    }
}

// ---------------------------------------------------------------------------
// Input
// ---------------------------------------------------------------------------

pub(super) const INPUT: WidgetMeta = WidgetMeta {
    id: WidgetId::Input,
    name: "Input",
    category: "Input",
    summary: "Single-line text field with placeholder, border and mask",
    keywords: "input text field form edit entry password",
    create: || Box::new(InputDemo::default()),
};

#[derive(Debug)]
struct InputDemo {
    value: String,
    placeholder: String,
    border: bool,
    border_style_idx: usize,
    masked: bool,
}

impl Default for InputDemo {
    fn default() -> Self {
        Self {
            value: "hello@tui-lipan.dev".to_owned(),
            placeholder: "Enter email...".to_owned(),
            border: true,
            border_style_idx: 1,
            masked: false,
        }
    }
}

impl WidgetDemo for InputDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        vec![
            PropSpec {
                id: "value",
                label: "Value",
                control: PropControl::Text(self.value.clone()),
            },
            PropSpec {
                id: "placeholder",
                label: "Placeholder",
                control: PropControl::Text(self.placeholder.clone()),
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
            PropSpec {
                id: "masked",
                label: "Mask (*)",
                control: PropControl::Bool(self.masked),
            },
        ]
    }

    fn set_bool(&mut self, prop_id: &str, value: bool) {
        match prop_id {
            "border" => self.border = value,
            "masked" => self.masked = value,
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
            "value" => self.value = value,
            "placeholder" => self.placeholder = value,
            _ => {}
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.masked = !self.masked;
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn build_widget_element(&self, hooks: &PreviewHooks) -> Element {
        let mut input = Input::new(self.value.clone());
        if !self.placeholder.is_empty() {
            input = input.placeholder(self.placeholder.clone());
        }
        if !self.border {
            input = input.border(false);
        } else if self.border_style_idx != 0 {
            input = input.border_style(BORDER_STYLES[self.border_style_idx].2);
        }
        if self.masked {
            input = input.mask(Some('*'));
        }
        if let Some(cb) = hooks.on_text.clone() {
            input = input.on_change(Callback::new(move |e: InputEvent| {
                cb.emit(("value", e.value.to_string()));
            }));
        }
        input.key("preview-input")
    }

    fn emit_widget_code(&self) -> String {
        let mut code = format!("Input::new({:?})", self.value);
        if !self.placeholder.is_empty() {
            code.push_str(&format!("\n    .placeholder({:?})", self.placeholder));
        }
        if !self.border {
            code.push_str("\n    .border(false)");
        } else if self.border_style_idx != 0 {
            code.push_str(&format!(
                "\n    .border_style({})",
                BORDER_STYLES[self.border_style_idx].1
            ));
        }
        if self.masked {
            code.push_str("\n    .mask(Some('*'))");
        }
        code
    }
}

// ---------------------------------------------------------------------------
// Radio
// ---------------------------------------------------------------------------

pub(super) const RADIO: WidgetMeta = WidgetMeta {
    id: WidgetId::Radio,
    name: "Radio",
    category: "Input",
    summary: "Single-choice radio group in vertical or horizontal layout",
    keywords: "radio choice options group select exclusive",
    create: || Box::new(RadioDemo::default()),
};

#[derive(Debug, Default)]
struct RadioDemo {
    selected: usize,
    horizontal: bool,
    disabled: bool,
}

impl WidgetDemo for RadioDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        vec![
            PropSpec {
                id: "selected",
                label: "Selected",
                control: PropControl::Range {
                    value: self.selected as i32,
                    min: 0,
                    max: 2,
                    step: 1,
                },
            },
            PropSpec {
                id: "horizontal",
                label: "Horizontal",
                control: PropControl::Bool(self.horizontal),
            },
            PropSpec {
                id: "disabled",
                label: "Disabled",
                control: PropControl::Bool(self.disabled),
            },
        ]
    }

    fn set_bool(&mut self, prop_id: &str, value: bool) {
        match prop_id {
            "horizontal" => self.horizontal = value,
            "disabled" => self.disabled = value,
            _ => {}
        }
    }

    fn set_range(&mut self, prop_id: &str, value: i32) {
        if prop_id == "selected" {
            self.selected = value.clamp(0, 2) as usize;
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.horizontal = !self.horizontal;
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn build_widget_element(&self, hooks: &PreviewHooks) -> Element {
        let mut radio = Radio::new(["Fast", "Balanced", "Thorough"]).selected(self.selected);
        if self.horizontal {
            radio = radio.layout(RadioLayout::Horizontal);
        }
        if self.disabled {
            radio = radio.disabled(true);
        }
        if let Some(cb) = hooks.on_range.clone() {
            radio = radio.on_select(Callback::new(move |e: RadioEvent| {
                cb.emit(("selected", e.index as i32));
            }));
        }
        radio.into()
    }

    fn emit_widget_code(&self) -> String {
        let mut code = format!(
            "Radio::new([\"Fast\", \"Balanced\", \"Thorough\"])\n    .selected({})",
            self.selected
        );
        if self.horizontal {
            code.push_str("\n    .layout(RadioLayout::Horizontal)");
        }
        if self.disabled {
            code.push_str("\n    .disabled(true)");
        }
        code
    }
}

// ---------------------------------------------------------------------------
// TextArea
// ---------------------------------------------------------------------------

pub(super) const TEXT_AREA: WidgetMeta = WidgetMeta {
    id: WidgetId::TextArea,
    name: "TextArea",
    category: "Input",
    summary: "Multi-line text editor with line numbers, wrap and border",
    keywords: "textarea editor multiline code text lines wrap vim",
    create: || Box::new(TextAreaDemo::default()),
};

#[derive(Debug)]
struct TextAreaDemo {
    value: String,
    placeholder: String,
    line_numbers: bool,
    line_number_mode_idx: usize,
    wrap: bool,
    border: bool,
    border_style_idx: usize,
    read_only: bool,
}

impl Default for TextAreaDemo {
    fn default() -> Self {
        Self {
            value: "fn main() {\n    println!(\"hello\");\n}".to_owned(),
            placeholder: "Write notes...".to_owned(),
            line_numbers: true,
            line_number_mode_idx: 0,
            wrap: true,
            border: true,
            border_style_idx: 1,
            read_only: false,
        }
    }
}

impl WidgetDemo for TextAreaDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        let mut specs = vec![
            PropSpec {
                id: "placeholder",
                label: "Placeholder",
                control: PropControl::Text(self.placeholder.clone()),
            },
            PropSpec {
                id: "line_numbers",
                label: "Line numbers",
                control: PropControl::Bool(self.line_numbers),
            },
        ];
        if self.line_numbers {
            specs.push(PropSpec {
                id: "line_number_mode",
                label: "Number mode",
                control: PropControl::Choice {
                    selected: self.line_number_mode_idx,
                    options: LINE_NUMBER_MODE_LABELS,
                },
            });
        }
        specs.extend([
            PropSpec {
                id: "wrap",
                label: "Wrap lines",
                control: PropControl::Bool(self.wrap),
            },
            PropSpec {
                id: "border",
                label: "Border",
                control: PropControl::Bool(self.border),
            },
        ]);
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
        specs.push(PropSpec {
            id: "read_only",
            label: "Read-only",
            control: PropControl::Bool(self.read_only),
        });
        specs
    }

    fn set_bool(&mut self, prop_id: &str, value: bool) {
        match prop_id {
            "line_numbers" => self.line_numbers = value,
            "wrap" => self.wrap = value,
            "border" => self.border = value,
            "read_only" => self.read_only = value,
            _ => {}
        }
    }

    fn cycle_choice(&mut self, prop_id: &str, delta: isize) {
        match prop_id {
            "line_number_mode" => {
                cycle_index(
                    &mut self.line_number_mode_idx,
                    delta,
                    LINE_NUMBER_MODES.len(),
                );
            }
            "border_style" => cycle_index(&mut self.border_style_idx, delta, BORDER_STYLES.len()),
            _ => {}
        }
    }

    fn set_text(&mut self, prop_id: &str, value: String) {
        match prop_id {
            "value" => self.value = value,
            "placeholder" => self.placeholder = value,
            _ => {}
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.line_numbers = !self.line_numbers;
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn build_widget_element(&self, hooks: &PreviewHooks) -> Element {
        let mut area = TextArea::new(self.value.clone());
        if !self.placeholder.is_empty() {
            area = area.placeholder(self.placeholder.clone());
        }
        if self.line_numbers {
            area = area.line_numbers(true);
            if self.line_number_mode_idx != 0 {
                area = area.line_number_mode(LINE_NUMBER_MODES[self.line_number_mode_idx].2);
            }
        }
        if !self.wrap {
            area = area.wrap(false);
        }
        if self.border {
            area = area.border(true);
            if self.border_style_idx != 0 {
                area = area.border_style(BORDER_STYLES[self.border_style_idx].2);
            }
        }
        if self.read_only {
            area = area.read_only(true);
        }
        if let Some(cb) = hooks.on_text.clone() {
            area = area.on_change(Callback::new(move |e: TextAreaEvent| {
                cb.emit(("value", e.value.to_string()));
            }));
        }
        area.key("preview-text-area")
    }

    fn emit_widget_code(&self) -> String {
        let mut code = format!("TextArea::new({:?})", self.value);
        if !self.placeholder.is_empty() {
            code.push_str(&format!("\n    .placeholder({:?})", self.placeholder));
        }
        if self.line_numbers {
            code.push_str("\n    .line_numbers(true)");
            if self.line_number_mode_idx != 0 {
                code.push_str(&format!(
                    "\n    .line_number_mode({})",
                    LINE_NUMBER_MODES[self.line_number_mode_idx].1
                ));
            }
        }
        if !self.wrap {
            code.push_str("\n    .wrap(false)");
        }
        if self.border {
            code.push_str("\n    .border(true)");
            if self.border_style_idx != 0 {
                code.push_str(&format!(
                    "\n    .border_style({})",
                    BORDER_STYLES[self.border_style_idx].1
                ));
            }
        }
        if self.read_only {
            code.push_str("\n    .read_only(true)");
        }
        code
    }
}

// ---------------------------------------------------------------------------
// Select
// ---------------------------------------------------------------------------

pub(super) const SELECT: WidgetMeta = WidgetMeta {
    id: WidgetId::Select,
    name: "Select",
    category: "Input",
    summary: "Dropdown selector with button variants and keyboard picking",
    keywords: "select dropdown picker options menu choice combo",
    create: || Box::new(SelectDemo::default()),
};

#[derive(Debug)]
struct SelectDemo {
    selected: usize,
    expanded: bool,
    button_variant_idx: usize,
    border_style_idx: usize,
    disabled: bool,
}

impl Default for SelectDemo {
    fn default() -> Self {
        Self {
            selected: 1,
            expanded: false,
            button_variant_idx: 2,
            border_style_idx: 1,
            disabled: false,
        }
    }
}

impl WidgetDemo for SelectDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        let mut specs = vec![
            PropSpec {
                id: "selected",
                label: "Selected",
                control: PropControl::Range {
                    value: self.selected as i32,
                    min: 0,
                    max: 3,
                    step: 1,
                },
            },
            PropSpec {
                id: "button_variant",
                label: "Variant",
                control: PropControl::Choice {
                    selected: self.button_variant_idx,
                    options: BUTTON_VARIANT_LABELS,
                },
            },
        ];
        if self.button_variant_idx == 2 {
            specs.push(PropSpec {
                id: "border_style",
                label: "Border style",
                control: PropControl::Choice {
                    selected: self.border_style_idx,
                    options: BORDER_STYLE_LABELS,
                },
            });
        }
        specs.push(PropSpec {
            id: "disabled",
            label: "Disabled",
            control: PropControl::Bool(self.disabled),
        });
        specs
    }

    fn set_bool(&mut self, prop_id: &str, value: bool) {
        match prop_id {
            "expanded" => self.expanded = value,
            "disabled" => {
                self.disabled = value;
                if value {
                    self.expanded = false;
                }
            }
            _ => {}
        }
    }

    fn set_range(&mut self, prop_id: &str, value: i32) {
        if prop_id == "selected" {
            self.selected = value.clamp(0, 3) as usize;
        }
    }

    fn cycle_choice(&mut self, prop_id: &str, delta: isize) {
        match prop_id {
            "button_variant" => {
                cycle_index(&mut self.button_variant_idx, delta, BUTTON_VARIANTS.len());
            }
            "border_style" => cycle_index(&mut self.border_style_idx, delta, BORDER_STYLES.len()),
            _ => {}
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.cycle_choice("button_variant", 1);
    }

    fn collapse_transient_overlays(&mut self) {
        self.expanded = false;
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn build_widget_element(&self, hooks: &PreviewHooks) -> Element {
        let mut select = Select::new()
            .options(["Auto", "Dark", "Light", "High Contrast"])
            .selected(self.selected);
        if self.button_variant_idx != 2 {
            select = select.button_variant(BUTTON_VARIANTS[self.button_variant_idx].2);
        } else if self.border_style_idx != 0 {
            select = select.button_border_style(BORDER_STYLES[self.border_style_idx].2);
        }
        if self.expanded && !self.disabled {
            select = select.expanded(true);
        }
        if self.disabled {
            select = select.disabled(true);
        }
        if let Some(cb) = hooks.on_range.clone() {
            select = select.on_select(Callback::new(move |e: SelectEvent| {
                cb.emit(("selected", e.index as i32));
            }));
        }
        if let Some(cb) = hooks.on_bool.clone() {
            select = select.on_toggle(Callback::new(move |open: bool| {
                cb.emit(("expanded", open));
            }));
        }
        select.into()
    }

    fn emit_widget_code(&self) -> String {
        let mut code = format!(
            "Select::new()\n    .options([\"Auto\", \"Dark\", \"Light\", \"High Contrast\"])\n    .selected({})",
            self.selected
        );
        if self.button_variant_idx != 2 {
            code.push_str(&format!(
                "\n    .button_variant({})",
                BUTTON_VARIANTS[self.button_variant_idx].1
            ));
        } else if self.border_style_idx != 0 {
            code.push_str(&format!(
                "\n    .button_border_style({})",
                BORDER_STYLES[self.border_style_idx].1
            ));
        }
        if self.expanded && !self.disabled {
            code.push_str("\n    .expanded(true)");
        }
        if self.disabled {
            code.push_str("\n    .disabled(true)");
        }
        code
    }
}

// ---------------------------------------------------------------------------
// MultiSelect
// ---------------------------------------------------------------------------

pub(super) const MULTI_SELECT: WidgetMeta = WidgetMeta {
    id: WidgetId::MultiSelect,
    name: "MultiSelect",
    category: "Input",
    summary: "Multi-row checklist with toggleable selections and descriptions",
    keywords: "multiselect checklist multiple options toggle checkbox list",
    create: || Box::new(MultiSelectDemo::default()),
};

#[derive(Debug)]
struct MultiSelectDemo {
    highlighted: usize,
    selected_indices: Vec<usize>,
    show_descriptions: bool,
    border: bool,
    border_style_idx: usize,
    full_width: bool,
    disabled: bool,
}

impl Default for MultiSelectDemo {
    fn default() -> Self {
        Self {
            highlighted: 0,
            selected_indices: vec![0, 2],
            show_descriptions: true,
            border: true,
            border_style_idx: 1,
            full_width: true,
            disabled: false,
        }
    }
}

fn multi_select_sample_items(show_descriptions: bool) -> [MultiSelectItem; 4] {
    if show_descriptions {
        [
            MultiSelectItem::new("clippy").description("Lint workspace"),
            MultiSelectItem::new("rustfmt").description("Format sources"),
            MultiSelectItem::new("snapshots").description("Verify frames"),
            MultiSelectItem::new("docs").description("Check rustdoc"),
        ]
    } else {
        [
            MultiSelectItem::new("clippy"),
            MultiSelectItem::new("rustfmt"),
            MultiSelectItem::new("snapshots"),
            MultiSelectItem::new("docs"),
        ]
    }
}

impl WidgetDemo for MultiSelectDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        let mut specs = vec![
            PropSpec {
                id: "highlighted",
                label: "Cursor row",
                control: PropControl::Range {
                    value: self.highlighted as i32,
                    min: 0,
                    max: 3,
                    step: 1,
                },
            },
            PropSpec {
                id: "show_descriptions",
                label: "Descriptions",
                control: PropControl::Bool(self.show_descriptions),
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
        specs.extend([
            PropSpec {
                id: "full_width",
                label: "Full-width row",
                control: PropControl::Bool(self.full_width),
            },
            PropSpec {
                id: "disabled",
                label: "Disabled",
                control: PropControl::Bool(self.disabled),
            },
        ]);
        specs
    }

    fn set_bool(&mut self, prop_id: &str, value: bool) {
        match prop_id {
            "show_descriptions" => self.show_descriptions = value,
            "border" => self.border = value,
            "full_width" => self.full_width = value,
            "disabled" => self.disabled = value,
            _ => {}
        }
    }

    fn set_indices(&mut self, prop_id: &str, values: Vec<usize>) {
        if prop_id == "selected_indices" {
            self.selected_indices = values;
        }
    }

    fn set_range(&mut self, prop_id: &str, value: i32) {
        if prop_id == "highlighted" {
            self.highlighted = value.clamp(0, 3) as usize;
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
        let items = multi_select_sample_items(self.show_descriptions);
        let mut multi = MultiSelect::new()
            .items(items)
            .highlighted(self.highlighted)
            .selected_indices(self.selected_indices.iter().copied());
        if self.border {
            multi = multi.border(true);
            if self.border_style_idx != 0 {
                multi = multi.border_style(BORDER_STYLES[self.border_style_idx].2);
            }
        }
        if self.full_width {
            multi = multi.selection_full_width(true);
        }
        if self.disabled {
            multi = multi.disabled(true);
        }
        if let Some(cb) = hooks.on_range.clone() {
            multi = multi.on_highlight(Callback::new(move |idx: usize| {
                cb.emit(("highlighted", idx as i32));
            }));
        }
        if let Some(cb) = hooks.on_indices.clone() {
            multi = multi.on_change(Callback::new(move |e: MultiSelectChangeEvent| {
                cb.emit(("selected_indices", e.selected_indices));
            }));
        }
        multi.into()
    }

    fn emit_widget_code(&self) -> String {
        let items = if self.show_descriptions {
            "        MultiSelectItem::new(\"clippy\").description(\"Lint workspace\"),\n        MultiSelectItem::new(\"rustfmt\").description(\"Format sources\"),\n        MultiSelectItem::new(\"snapshots\").description(\"Verify frames\"),\n        MultiSelectItem::new(\"docs\").description(\"Check rustdoc\"),"
        } else {
            "        MultiSelectItem::new(\"clippy\"),\n        MultiSelectItem::new(\"rustfmt\"),\n        MultiSelectItem::new(\"snapshots\"),\n        MultiSelectItem::new(\"docs\"),"
        };
        let indices = self
            .selected_indices
            .iter()
            .map(usize::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        let mut code = format!(
            "MultiSelect::new()\n    .items([\n{items}\n    ])\n    .highlighted({})\n    .selected_indices([{indices}])",
            self.highlighted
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
        if self.full_width {
            code.push_str("\n    .selection_full_width(true)");
        }
        if self.disabled {
            code.push_str("\n    .disabled(true)");
        }
        code
    }
}
