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
// SegmentedControl
// ---------------------------------------------------------------------------

pub(super) const SEGMENTED_CONTROL: WidgetMeta = WidgetMeta {
    id: WidgetId::SegmentedControl,
    name: "SegmentedControl",
    category: "Input",
    summary: "Single-row choice with optional preview before selection",
    keywords: "segment choice options group select exclusive",
    create: || Box::new(SegmentedDemo::default()),
};

#[derive(Debug, Default)]
struct SegmentedDemo {
    selected: usize,
    manual: bool,
    disabled: bool,
}

impl WidgetDemo for SegmentedDemo {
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
                id: "manual",
                label: "Manual",
                control: PropControl::Bool(self.manual),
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
            "manual" => self.manual = value,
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
        self.manual = !self.manual;
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn build_widget_element(&self, hooks: &PreviewHooks) -> Element {
        let mut control =
            SegmentedControl::new(["Fast", "Balanced", "Thorough"]).selected(self.selected);
        if self.manual {
            control = control.activation(SegmentedActivation::Manual);
        }
        if self.disabled {
            control = control.disabled(true);
        }
        if let Some(cb) = hooks.on_range.clone() {
            control = control.on_select(Callback::new(move |e: SegmentedEvent| {
                cb.emit(("selected", e.index as i32));
            }));
        }
        control.into()
    }

    fn emit_widget_code(&self) -> String {
        let mut code = format!(
            "SegmentedControl::new([\"Fast\", \"Balanced\", \"Thorough\"])\n    .selected({})",
            self.selected
        );
        if self.manual {
            code.push_str("\n    .activation(SegmentedActivation::Manual)");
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

// ---------------------------------------------------------------------------
// ComboBox
// ---------------------------------------------------------------------------

const COMBO_BOX_ITEMS: &[&str] = &["Rust", "TypeScript", "Python", "Go", "Zig"];

pub(super) const COMBO_BOX: WidgetMeta = WidgetMeta {
    id: WidgetId::ComboBox,
    name: "ComboBox",
    category: "Input",
    summary: "Filterable text input with dropdown options and custom values",
    keywords: "combobox autocomplete filter dropdown input select search",
    create: || Box::new(ComboBoxDemo::default()),
};

#[derive(Debug)]
struct ComboBoxDemo {
    selected: usize,
    query: String,
    placeholder: String,
    custom_value: bool,
    disabled: bool,
    open: bool,
}

impl Default for ComboBoxDemo {
    fn default() -> Self {
        Self {
            selected: 0,
            query: COMBO_BOX_ITEMS[0].to_owned(),
            placeholder: "Pick language...".to_owned(),
            custom_value: false,
            disabled: false,
            open: false,
        }
    }
}

impl WidgetDemo for ComboBoxDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        vec![
            PropSpec {
                id: "selected",
                label: "Selected item",
                control: PropControl::Range {
                    value: self.selected as i32,
                    min: 0,
                    max: (COMBO_BOX_ITEMS.len() - 1) as i32,
                    step: 1,
                },
            },
            PropSpec {
                id: "placeholder",
                label: "Placeholder",
                control: PropControl::Text(self.placeholder.clone()),
            },
            PropSpec {
                id: "custom_value",
                label: "Allow custom",
                control: PropControl::Bool(self.custom_value),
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
            "custom_value" => self.custom_value = value,
            "open" => self.open = value,
            "disabled" => {
                self.disabled = value;
                if value {
                    self.open = false;
                }
            }
            _ => {}
        }
    }

    fn set_range(&mut self, prop_id: &str, value: i32) {
        if prop_id == "selected" {
            let idx = value.clamp(0, (COMBO_BOX_ITEMS.len() - 1) as i32) as usize;
            self.selected = idx;
            self.query = COMBO_BOX_ITEMS[idx].to_owned();
        }
    }

    fn set_text(&mut self, prop_id: &str, value: String) {
        match prop_id {
            "query" => self.query = value,
            "placeholder" => self.placeholder = value,
            _ => {}
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.custom_value = !self.custom_value;
    }

    fn collapse_transient_overlays(&mut self) {
        self.open = false;
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn build_widget_element(&self, hooks: &PreviewHooks) -> Element {
        let mut combo = ComboBox::new()
            .items(COMBO_BOX_ITEMS.iter().copied())
            .query(self.query.clone())
            .selected(self.selected);
        if self.placeholder != "Type to filter..." {
            combo = combo.placeholder(self.placeholder.clone());
        }
        if self.open && !self.disabled {
            combo = combo.open(true);
        }
        if self.custom_value {
            combo = combo.custom_value_policy(tui_lipan::ComboBoxCustomValue::WhenNoSelection);
        }
        if self.disabled {
            combo = combo.disabled(true);
        }
        if let Some(cb) = hooks.on_text.clone() {
            combo = combo.on_query_change(Callback::new(move |q: std::sync::Arc<str>| {
                cb.emit(("query", q.to_string()));
            }));
        }
        if let Some(cb) = hooks.on_bool.clone() {
            combo = combo.on_open_change(Callback::new(move |open: bool| {
                cb.emit(("open", open));
            }));
        }
        if let Some(cb) = hooks.on_range.clone() {
            combo = combo.on_commit(Callback::new(move |ev: ComboBoxCommitEvent| {
                if let Some(idx) = ev.index {
                    cb.emit(("selected", idx as i32));
                }
            }));
        }
        combo.into()
    }

    fn emit_widget_code(&self) -> String {
        let mut code = format!(
            "ComboBox::new()\n    .items([\"Rust\", \"TypeScript\", \"Python\", \"Go\", \"Zig\"])\n    .query({:?})\n    .selected({})",
            self.query, self.selected
        );
        if self.placeholder != "Type to filter..." {
            code.push_str(&format!("\n    .placeholder({:?})", self.placeholder));
        }
        if self.open && !self.disabled {
            code.push_str("\n    .open(true)");
        }
        if self.custom_value {
            code.push_str(
                "\n    .custom_value_policy(tui_lipan::ComboBoxCustomValue::WhenNoSelection)",
            );
        }
        if self.disabled {
            code.push_str("\n    .disabled(true)");
        }
        code
    }
}

// ---------------------------------------------------------------------------
// NumberInput
// ---------------------------------------------------------------------------

const NUMBER_STEPS: &[(&str, f64)] = &[("1", 1.0), ("5", 5.0), ("10", 10.0)];
const NUMBER_STEP_LABELS: &[&str] = &["1", "5", "10"];

pub(super) const NUMBER_INPUT: WidgetMeta = WidgetMeta {
    id: WidgetId::NumberInput,
    name: "NumberInput",
    category: "Input",
    summary: "Validated numeric editor with bounds, stepping and commit rules",
    keywords: "number numeric input spinner integer float range step",
    create: || Box::new(NumberInputDemo::default()),
};

#[derive(Debug)]
struct NumberInputDemo {
    value: i32,
    step_idx: usize,
    required: bool,
    disabled: bool,
}

impl Default for NumberInputDemo {
    fn default() -> Self {
        Self {
            value: 40,
            step_idx: 1,
            required: false,
            disabled: false,
        }
    }
}

impl WidgetDemo for NumberInputDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        vec![
            PropSpec {
                id: "value",
                label: "Value",
                control: PropControl::Range {
                    value: self.value,
                    min: 0,
                    max: 100,
                    step: 5,
                },
            },
            PropSpec {
                id: "step",
                label: "Arrow step",
                control: PropControl::Choice {
                    selected: self.step_idx,
                    options: NUMBER_STEP_LABELS,
                },
            },
            PropSpec {
                id: "required",
                label: "Required",
                control: PropControl::Bool(self.required),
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
            "required" => self.required = value,
            "disabled" => self.disabled = value,
            _ => {}
        }
    }

    fn set_range(&mut self, prop_id: &str, value: i32) {
        if prop_id == "value" {
            self.value = value.clamp(0, 100);
        }
    }

    fn cycle_choice(&mut self, prop_id: &str, delta: isize) {
        if prop_id == "step" {
            cycle_index(&mut self.step_idx, delta, NUMBER_STEPS.len());
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.required = !self.required;
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn build_widget_element(&self, hooks: &PreviewHooks) -> Element {
        let mut input = NumberInput::new(f64::from(self.value)).min(0.0).max(100.0);
        if self.step_idx != 0 {
            input = input.step(NUMBER_STEPS[self.step_idx].1);
        }
        if self.required {
            input = input.required(true);
        }
        if self.disabled {
            input = input.disabled(true);
        }
        if hooks.on_range.is_some() || hooks.on_escape_preview.is_some() {
            let on_range = hooks.on_range.clone();
            let on_escape = hooks.on_escape_preview.clone();
            input = input.on_change(Callback::new(move |ev: tui_lipan::NumberInputEvent| {
                if ev.action == tui_lipan::NumberInputAction::Cancel
                    && let Some(esc) = &on_escape
                {
                    esc.emit(());
                }
                if let (Some(val), Some(cb)) = (ev.value, &on_range) {
                    cb.emit(("value", val.round().clamp(0.0, 100.0) as i32));
                }
            }));
        }
        input.into()
    }

    fn emit_widget_code(&self) -> String {
        let mut code = format!(
            "NumberInput::new({}.0)\n    .min(0.0)\n    .max(100.0)",
            self.value
        );
        if self.step_idx != 0 {
            code.push_str(&format!(
                "\n    .step({:.1})",
                NUMBER_STEPS[self.step_idx].1
            ));
        }
        if self.required {
            code.push_str("\n    .required(true)");
        }
        if self.disabled {
            code.push_str("\n    .disabled(true)");
        }
        code
    }
}

// ---------------------------------------------------------------------------
// DatePicker
// ---------------------------------------------------------------------------

const WEEK_START_LABELS: &[&str] = &["Sunday", "Monday"];

fn encode_ymd(date: DateEvent) -> i32 {
    date.year * 10_000 + (date.month as i32) * 100 + date.day as i32
}

fn decode_ymd(encoded: i32) -> Option<(i32, u32, u32)> {
    let year = encoded / 10_000;
    let rem = encoded.rem_euclid(10_000);
    let month = (rem / 100) as u32;
    let day = (rem % 100) as u32;
    DateEvent::new(year, month, day).map(|d| (d.year, d.month, d.day))
}

fn days_in_month_gregorian(year: i32, month: u32) -> u32 {
    match month {
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 {
                29
            } else {
                28
            }
        }
        _ => 31,
    }
}

pub(super) const DATE_PICKER: WidgetMeta = WidgetMeta {
    id: WidgetId::DatePicker,
    name: "DatePicker",
    category: "Input",
    summary: "Calendar date selector with week start, outside days and border",
    keywords: "datepicker calendar date day month year schedule",
    create: || Box::new(DatePickerDemo::default()),
};

#[derive(Debug)]
struct DatePickerDemo {
    year: i32,
    month: u32,
    day: u32,
    week_start_idx: usize,
    show_outside_days: bool,
    border: bool,
}

impl Default for DatePickerDemo {
    fn default() -> Self {
        Self {
            year: 2025,
            month: 6,
            day: 10,
            week_start_idx: 0,
            show_outside_days: false,
            border: false,
        }
    }
}

impl WidgetDemo for DatePickerDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        vec![
            PropSpec {
                id: "day",
                label: "Day",
                control: PropControl::Range {
                    value: self.day as i32,
                    min: 1,
                    max: days_in_month_gregorian(self.year, self.month) as i32,
                    step: 1,
                },
            },
            PropSpec {
                id: "week_start",
                label: "Week starts",
                control: PropControl::Choice {
                    selected: self.week_start_idx,
                    options: WEEK_START_LABELS,
                },
            },
            PropSpec {
                id: "show_outside_days",
                label: "Outside days",
                control: PropControl::Bool(self.show_outside_days),
            },
            PropSpec {
                id: "border",
                label: "Border",
                control: PropControl::Bool(self.border),
            },
        ]
    }

    fn set_bool(&mut self, prop_id: &str, value: bool) {
        match prop_id {
            "show_outside_days" => self.show_outside_days = value,
            "border" => self.border = value,
            _ => {}
        }
    }

    fn set_range(&mut self, prop_id: &str, value: i32) {
        match prop_id {
            "day" => {
                let max = days_in_month_gregorian(self.year, self.month) as i32;
                self.day = value.clamp(1, max) as u32;
            }
            "date_ymd" => {
                if let Some((y, m, d)) = decode_ymd(value) {
                    self.year = y;
                    self.month = m;
                    self.day = d;
                }
            }
            _ => {}
        }
    }

    fn cycle_choice(&mut self, prop_id: &str, delta: isize) {
        if prop_id == "week_start" {
            cycle_index(&mut self.week_start_idx, delta, WEEK_START_LABELS.len());
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.border = !self.border;
    }

    fn preferred_preview_height(&self) -> u16 {
        if self.border { 12 } else { 10 }
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn build_widget_element(&self, hooks: &PreviewHooks) -> Element {
        let date = DateEvent::new(self.year, self.month, self.day).unwrap();
        let mut picker = DatePicker::new()
            .date(date)
            .selected_style(Style::new().bold().reverse());
        if self.week_start_idx == 1 {
            picker = picker.week_start(tui_lipan::Weekday::Monday);
        }
        if self.show_outside_days {
            picker = picker.show_outside_days(true);
        }
        if self.border {
            picker = picker.border(true).width(Length::Px(22));
        } else {
            picker = picker.width(Length::Px(20));
        }
        let on_select = match hooks.on_range.clone() {
            Some(cb) => Callback::new(move |picked: DateEvent| {
                cb.emit(("date_ymd", encode_ymd(picked)));
            }),
            None => Callback::new(|_| {}),
        };
        picker.on_select(on_select).into()
    }

    fn emit_widget_code(&self) -> String {
        let mut code = format!(
            "DatePicker::new()\n    .date(DateEvent::new({}, {}, {}).unwrap())\n    .selected_style(Style::new().bold().reverse())",
            self.year, self.month, self.day
        );
        if self.week_start_idx == 1 {
            code.push_str("\n    .week_start(tui_lipan::Weekday::Monday)");
        }
        if self.show_outside_days {
            code.push_str("\n    .show_outside_days(true)");
        }
        if self.border {
            code.push_str("\n    .border(true)\n    .width(Length::Px(22))");
        } else {
            code.push_str("\n    .width(Length::Px(20))");
        }
        code.push_str("\n    .on_select(Callback::new(|_| {}))");
        code
    }
}

// ---------------------------------------------------------------------------
// DateRangePicker
// ---------------------------------------------------------------------------

pub(super) const DATE_RANGE_PICKER: WidgetMeta = WidgetMeta {
    id: WidgetId::DateRangePicker,
    name: "DateRangePicker",
    category: "Input",
    summary: "Dual linked calendars for selecting an inclusive date interval",
    keywords: "daterangepicker calendar range interval start end dates",
    create: || Box::new(DateRangePickerDemo::default()),
};

#[derive(Debug)]
struct DateRangePickerDemo {
    start_day: u32,
    end_day: u32,
    stacked: bool,
    gap: u8,
}

impl Default for DateRangePickerDemo {
    fn default() -> Self {
        Self {
            start_day: 4,
            end_day: 12,
            stacked: false,
            gap: 1,
        }
    }
}

impl WidgetDemo for DateRangePickerDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        vec![
            PropSpec {
                id: "start_day",
                label: "Start day",
                control: PropControl::Range {
                    value: self.start_day as i32,
                    min: 1,
                    max: 30,
                    step: 1,
                },
            },
            PropSpec {
                id: "end_day",
                label: "End day",
                control: PropControl::Range {
                    value: self.end_day as i32,
                    min: 1,
                    max: 30,
                    step: 1,
                },
            },
            PropSpec {
                id: "stacked",
                label: "Stacked",
                control: PropControl::Bool(self.stacked),
            },
            PropSpec {
                id: "gap",
                label: "Gap",
                control: PropControl::Range {
                    value: i32::from(self.gap),
                    min: 0,
                    max: 2,
                    step: 1,
                },
            },
        ]
    }

    fn set_bool(&mut self, prop_id: &str, value: bool) {
        if prop_id == "stacked" {
            self.stacked = value;
        }
    }

    fn set_range(&mut self, prop_id: &str, value: i32) {
        match prop_id {
            "start_day" => {
                self.start_day = value.clamp(1, 30) as u32;
                if self.end_day < self.start_day {
                    self.end_day = self.start_day;
                }
            }
            "end_day" => {
                self.end_day = value.clamp(1, 30) as u32;
                if self.start_day > self.end_day {
                    self.start_day = self.end_day;
                }
            }
            "gap" => self.gap = value.clamp(0, 2) as u8,
            _ => {}
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.stacked = !self.stacked;
    }

    fn preferred_preview_height(&self) -> u16 {
        12
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn build_widget_element(&self, hooks: &PreviewHooks) -> Element {
        let start = DateEvent::new(2025, 6, self.start_day).unwrap();
        let end = DateEvent::new(2025, 6, self.end_day).unwrap();
        let mut picker = DateRangePicker::new()
            .calendar(
                DatePicker::new()
                    .border(true)
                    .selected_style(Style::new().bold().reverse()),
            )
            .start(start)
            .end(end);
        if self.stacked {
            picker = picker.stacked(true);
        }
        if self.gap != 1 {
            picker = picker.gap(u16::from(self.gap));
        }
        let on_change = match hooks.on_range.clone() {
            Some(cb) => Callback::new(move |ev: tui_lipan::DateRangeEvent| {
                if ev.start.year == 2025 && ev.start.month == 6 {
                    cb.emit(("start_day", ev.start.day as i32));
                }
                if ev.end.year == 2025 && ev.end.month == 6 {
                    cb.emit(("end_day", ev.end.day as i32));
                }
            }),
            None => Callback::new(|_| {}),
        };
        picker.on_change(on_change).into()
    }

    fn emit_widget_code(&self) -> String {
        let mut code = format!(
            "DateRangePicker::new()\n    .calendar(DatePicker::new().border(true).selected_style(Style::new().bold().reverse()))\n    .start(DateEvent::new(2025, 6, {}).unwrap())\n    .end(DateEvent::new(2025, 6, {}).unwrap())",
            self.start_day, self.end_day
        );
        if self.stacked {
            code.push_str("\n    .stacked(true)");
        }
        if self.gap != 1 {
            code.push_str(&format!("\n    .gap({})", self.gap));
        }
        code.push_str("\n    .on_change(Callback::new(|_| {}))");
        code
    }
}

// ---------------------------------------------------------------------------
// TimePicker
// ---------------------------------------------------------------------------

const TIME_STEPS: &[(&str, u16)] = &[("1 min", 1), ("5 min", 5), ("15 min", 15), ("30 min", 30)];
const TIME_STEP_LABELS: &[&str] = &["1 min", "5 min", "15 min", "30 min"];

pub(super) const TIME_PICKER: WidgetMeta = WidgetMeta {
    id: WidgetId::TimePicker,
    name: "TimePicker",
    category: "Input",
    summary: "24-hour time selector with minute/hour stepping and bounds",
    keywords: "timepicker time clock hour minute schedule duration",
    create: || Box::new(TimePickerDemo::default()),
};

#[derive(Debug)]
struct TimePickerDemo {
    hour: u8,
    minute: u8,
    step_idx: usize,
    disabled: bool,
}

impl Default for TimePickerDemo {
    fn default() -> Self {
        Self {
            hour: 9,
            minute: 30,
            step_idx: 2,
            disabled: false,
        }
    }
}

impl WidgetDemo for TimePickerDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        let minute_step = i32::from(TIME_STEPS[self.step_idx].1);
        vec![
            PropSpec {
                id: "hour",
                label: "Hour",
                control: PropControl::Range {
                    value: i32::from(self.hour),
                    min: 0,
                    max: 23,
                    step: 1,
                },
            },
            PropSpec {
                id: "minute",
                label: "Minute",
                control: PropControl::Range {
                    value: i32::from(self.minute),
                    min: 0,
                    max: 59,
                    step: minute_step,
                },
            },
            PropSpec {
                id: "step",
                label: "Step",
                control: PropControl::Choice {
                    selected: self.step_idx,
                    options: TIME_STEP_LABELS,
                },
            },
            PropSpec {
                id: "disabled",
                label: "Disabled",
                control: PropControl::Bool(self.disabled),
            },
        ]
    }

    fn set_bool(&mut self, prop_id: &str, value: bool) {
        if prop_id == "disabled" {
            self.disabled = value;
        }
    }

    fn set_range(&mut self, prop_id: &str, value: i32) {
        match prop_id {
            "hour" => self.hour = value.clamp(0, 23) as u8,
            "minute" => self.minute = value.clamp(0, 59) as u8,
            "time_of_day" => {
                let total = value.clamp(0, 1439) as u16;
                self.hour = (total / 60) as u8;
                self.minute = (total % 60) as u8;
            }
            _ => {}
        }
    }

    fn cycle_choice(&mut self, prop_id: &str, delta: isize) {
        if prop_id == "step" {
            cycle_index(&mut self.step_idx, delta, TIME_STEPS.len());
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.cycle_choice("step", 1);
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn build_widget_element(&self, hooks: &PreviewHooks) -> Element {
        let mut picker = TimePicker::new();
        if self.hour != 0 || self.minute != 0 {
            picker = picker.value(TimeOfDay::new(self.hour, self.minute).unwrap());
        }
        if self.step_idx != 0 {
            picker = picker.step(TIME_STEPS[self.step_idx].1);
        }
        if self.disabled {
            picker = picker.disabled(true);
        }
        let on_change = match hooks.on_range.clone() {
            Some(cb) => Callback::new(move |t: TimeOfDay| {
                cb.emit((
                    "time_of_day",
                    i32::from(t.hour()) * 60 + i32::from(t.minute()),
                ));
            }),
            None => Callback::new(|_| {}),
        };
        picker.on_change(on_change).into()
    }

    fn emit_widget_code(&self) -> String {
        let mut code = String::from("TimePicker::new()");
        if self.hour != 0 || self.minute != 0 {
            code.push_str(&format!(
                "\n    .value(TimeOfDay::new({}, {}).unwrap())",
                self.hour, self.minute
            ));
        }
        if self.step_idx != 0 {
            code.push_str(&format!("\n    .step({})", TIME_STEPS[self.step_idx].1));
        }
        if self.disabled {
            code.push_str("\n    .disabled(true)");
        }
        code.push_str("\n    .on_change(Callback::new(|_| {}))");
        code
    }
}

// ---------------------------------------------------------------------------
// Form (with Field)
// ---------------------------------------------------------------------------

pub(super) const FORM: WidgetMeta = WidgetMeta {
    id: WidgetId::Form,
    name: "Form",
    category: "Input",
    summary: "Structured form group with labeled Field rows and validation states",
    keywords: "form field validation required error help pending inputs",
    create: || Box::new(FormDemo::default()),
};

#[derive(Debug)]
struct FormDemo {
    service: String,
    port: String,
    required: bool,
    show_error: bool,
    pending: bool,
    gap: u8,
}

impl Default for FormDemo {
    fn default() -> Self {
        Self {
            service: "api-gateway".to_owned(),
            port: "8080".to_owned(),
            required: true,
            show_error: false,
            pending: false,
            gap: 0,
        }
    }
}

impl WidgetDemo for FormDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        vec![
            PropSpec {
                id: "required",
                label: "Required marker",
                control: PropControl::Bool(self.required),
            },
            PropSpec {
                id: "show_error",
                label: "Show error",
                control: PropControl::Bool(self.show_error),
            },
            PropSpec {
                id: "pending",
                label: "Pending check",
                control: PropControl::Bool(self.pending),
            },
            PropSpec {
                id: "gap",
                label: "Row gap",
                control: PropControl::Range {
                    value: i32::from(self.gap),
                    min: 0,
                    max: 2,
                    step: 1,
                },
            },
        ]
    }

    fn set_bool(&mut self, prop_id: &str, value: bool) {
        match prop_id {
            "required" => self.required = value,
            "show_error" => self.show_error = value,
            "pending" => self.pending = value,
            _ => {}
        }
    }

    fn set_range(&mut self, prop_id: &str, value: i32) {
        if prop_id == "gap" {
            self.gap = value.clamp(0, 2) as u8;
        }
    }

    fn set_text(&mut self, prop_id: &str, value: String) {
        match prop_id {
            "service" => self.service = value,
            "port" => self.port = value,
            _ => {}
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.show_error = !self.show_error;
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn build_widget_element(&self, hooks: &PreviewHooks) -> Element {
        let mut service_input = Input::new(self.service.clone()).border(false);
        let mut port_input = Input::new(self.port.clone()).border(false);
        if let Some(cb) = hooks.on_text.clone() {
            let cb_service = cb.clone();
            service_input = service_input.on_change(Callback::new(move |e: InputEvent| {
                cb_service.emit(("service", e.value.to_string()));
            }));
            port_input = port_input.on_change(Callback::new(move |e: InputEvent| {
                cb.emit(("port", e.value.to_string()));
            }));
        }
        let mut service_field = Field::new("Service").child(service_input);
        if self.required {
            service_field = service_field.required(true);
        }
        if self.pending {
            service_field = service_field.pending(true);
        }
        let mut port_field = Field::new("Port")
            .help(Text::new("TCP port (1024-65535)"))
            .child(port_input);
        if self.show_error {
            port_field = port_field.error(Some("Port must be in range 1024..65535"));
        }
        let mut form = Form::new()
            .name("Service config")
            .child(service_field)
            .child(port_field);
        if self.gap != 1 {
            form = form.gap(u16::from(self.gap));
        }
        form.into()
    }

    fn emit_widget_code(&self) -> String {
        let mut service = format!(
            "        Field::new(\"Service\")\n            .child(Input::new({:?}).border(false))",
            self.service
        );
        if self.required {
            service.push_str("\n            .required(true)");
        }
        if self.pending {
            service.push_str("\n            .pending(true)");
        }
        let mut port = format!(
            "        Field::new(\"Port\")\n            .help(Text::new(\"TCP port (1024-65535)\"))\n            .child(Input::new({:?}).border(false))",
            self.port
        );
        if self.show_error {
            port.push_str("\n            .error(Some(\"Port must be in range 1024..65535\"))");
        }
        let mut code = format!(
            "Form::new()\n    .name(\"Service config\")\n    .child(\n{service},\n    )\n    .child(\n{port},\n    )"
        );
        if self.gap != 1 {
            code.push_str(&format!("\n    .gap({})", self.gap));
        }
        code
    }
}

// ---------------------------------------------------------------------------
// HexArea
// ---------------------------------------------------------------------------

const HEX_SAMPLE_BYTES: &[u8] = b"LIPAN\x00\x01\x02Hello, TUI!\n\xde\xad\xbe\xef";
const HEX_BYTES_PER_ROW: &[(&str, u16)] = &[("4", 4), ("8", 8), ("16", 16)];
const HEX_BYTES_PER_ROW_LABELS: &[&str] = &["4", "8", "16"];

pub(super) const HEX_AREA: WidgetMeta = WidgetMeta {
    id: WidgetId::HexArea,
    name: "HexArea",
    category: "Input",
    summary: "Binary hex and ASCII inspector with configurable columns and offsets",
    keywords: "hexarea hex binary bytes ascii dump offsets editor",
    create: || Box::new(HexAreaDemo::default()),
};

#[derive(Debug)]
struct HexAreaDemo {
    bytes_per_row_idx: usize,
    show_ascii: bool,
    uppercase_hex: bool,
    border: bool,
}

impl Default for HexAreaDemo {
    fn default() -> Self {
        Self {
            bytes_per_row_idx: 1,
            show_ascii: true,
            uppercase_hex: true,
            border: true,
        }
    }
}

impl WidgetDemo for HexAreaDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        vec![
            PropSpec {
                id: "bytes_per_row",
                label: "Bytes / row",
                control: PropControl::Choice {
                    selected: self.bytes_per_row_idx,
                    options: HEX_BYTES_PER_ROW_LABELS,
                },
            },
            PropSpec {
                id: "show_ascii",
                label: "ASCII column",
                control: PropControl::Bool(self.show_ascii),
            },
            PropSpec {
                id: "uppercase_hex",
                label: "Uppercase hex",
                control: PropControl::Bool(self.uppercase_hex),
            },
            PropSpec {
                id: "border",
                label: "Border",
                control: PropControl::Bool(self.border),
            },
        ]
    }

    fn set_bool(&mut self, prop_id: &str, value: bool) {
        match prop_id {
            "show_ascii" => self.show_ascii = value,
            "uppercase_hex" => self.uppercase_hex = value,
            "border" => self.border = value,
            _ => {}
        }
    }

    fn cycle_choice(&mut self, prop_id: &str, delta: isize) {
        if prop_id == "bytes_per_row" {
            cycle_index(&mut self.bytes_per_row_idx, delta, HEX_BYTES_PER_ROW.len());
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.show_ascii = !self.show_ascii;
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn build_widget_element(&self, _hooks: &PreviewHooks) -> Element {
        let mut area = HexArea::new(HEX_SAMPLE_BYTES);
        let bpr = HEX_BYTES_PER_ROW[self.bytes_per_row_idx].1;
        if bpr != 16 {
            area = area.bytes_per_row(bpr);
        }
        if !self.show_ascii {
            area = area.show_ascii(false);
        }
        if !self.uppercase_hex {
            area = area.uppercase_hex(false);
        }
        if self.border {
            area = area.border(true);
        }
        area.into()
    }

    fn emit_widget_code(&self) -> String {
        let mut code = String::from(
            "HexArea::new(b\"LIPAN\\x00\\x01\\x02Hello, TUI!\\n\\xde\\xad\\xbe\\xef\".as_slice())",
        );
        let bpr = HEX_BYTES_PER_ROW[self.bytes_per_row_idx].1;
        if bpr != 16 {
            code.push_str(&format!("\n    .bytes_per_row({bpr})"));
        }
        if !self.show_ascii {
            code.push_str("\n    .show_ascii(false)");
        }
        if !self.uppercase_hex {
            code.push_str("\n    .uppercase_hex(false)");
        }
        if self.border {
            code.push_str("\n    .border(true)");
        }
        code
    }
}

// ---------------------------------------------------------------------------
// Hyperlink
// ---------------------------------------------------------------------------

pub(super) const HYPERLINK: WidgetMeta = WidgetMeta {
    id: WidgetId::Hyperlink,
    name: "Hyperlink",
    category: "Input",
    summary: "Clickable underlined text link with destination URL and visited state",
    keywords: "hyperlink link url anchor href clickable visited",
    create: || Box::new(HyperlinkDemo::default()),
};

#[derive(Debug)]
struct HyperlinkDemo {
    label: String,
    href: String,
    visited: bool,
    disabled: bool,
}

impl Default for HyperlinkDemo {
    fn default() -> Self {
        Self {
            label: "tui-lipan documentation".to_owned(),
            href: "https://docs.tui-lipan.dev".to_owned(),
            visited: false,
            disabled: false,
        }
    }
}

impl WidgetDemo for HyperlinkDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        vec![
            PropSpec {
                id: "label",
                label: "Label",
                control: PropControl::Text(self.label.clone()),
            },
            PropSpec {
                id: "href",
                label: "URL",
                control: PropControl::Text(self.href.clone()),
            },
            PropSpec {
                id: "visited",
                label: "Visited",
                control: PropControl::Bool(self.visited),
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
            "visited" => self.visited = value,
            "disabled" => self.disabled = value,
            _ => {}
        }
    }

    fn set_text(&mut self, prop_id: &str, value: String) {
        match prop_id {
            "label" => self.label = value,
            "href" => self.href = value,
            _ => {}
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.visited = !self.visited;
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn build_widget_element(&self, hooks: &PreviewHooks) -> Element {
        let mut link = Hyperlink::new(self.label.clone());
        if !self.href.is_empty() {
            link = link.href(self.href.clone());
        }
        if self.visited {
            link = link.visited(true);
        }
        if self.disabled {
            link = link.disabled(true);
        }
        if let Some(cb) = hooks.on_bool.clone() {
            link = link.on_activate(Callback::new(move |_| cb.emit(("visited", true))));
        }
        link.into()
    }

    fn emit_widget_code(&self) -> String {
        let mut code = format!("Hyperlink::new({:?})", self.label);
        if !self.href.is_empty() {
            code.push_str(&format!("\n    .href({:?})", self.href));
        }
        if self.visited {
            code.push_str("\n    .visited(true)");
        }
        if self.disabled {
            code.push_str("\n    .disabled(true)");
        }
        code
    }
}
