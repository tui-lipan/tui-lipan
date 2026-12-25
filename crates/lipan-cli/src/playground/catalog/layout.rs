use tui_lipan::prelude::*;

use super::{
    BORDER_STYLE_LABELS, BORDER_STYLES, PreviewHooks, PropControl, PropSpec, WidgetDemo, WidgetId,
    WidgetMeta, cycle_index,
};

// ---------------------------------------------------------------------------
// Frame
// ---------------------------------------------------------------------------

pub(super) const FRAME: WidgetMeta = WidgetMeta {
    id: WidgetId::Frame,
    name: "Frame",
    category: "Layout",
    summary: "Bordered container with title, footer and padding",
    keywords: "frame panel box container border card chrome",
    create: || Box::new(FrameDemo::default()),
};

#[derive(Debug)]
struct FrameDemo {
    title: String,
    footer: String,
    border: bool,
    border_style_idx: usize,
    padding: u8,
}

impl Default for FrameDemo {
    fn default() -> Self {
        Self {
            title: "Inspector".to_owned(),
            footer: "Ready".to_owned(),
            border: true,
            border_style_idx: 1,
            padding: 1,
        }
    }
}

impl WidgetDemo for FrameDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        vec![
            PropSpec {
                id: "title",
                label: "Title",
                control: PropControl::Text(self.title.clone()),
            },
            PropSpec {
                id: "footer",
                label: "Footer",
                control: PropControl::Text(self.footer.clone()),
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
                id: "padding",
                label: "Padding",
                control: PropControl::Range {
                    value: i32::from(self.padding),
                    min: 0,
                    max: 3,
                    step: 1,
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
        if prop_id == "padding" {
            self.padding = value.clamp(0, 3) as u8;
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
            "footer" => self.footer = value,
            _ => {}
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.border = !self.border;
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn build_widget_element(&self, _hooks: &PreviewHooks) -> Element {
        let mut frame = Frame::new()
            .border(self.border)
            .padding(u16::from(self.padding))
            .child(Text::new("Container content"));
        if !self.title.is_empty() {
            frame = frame.title(self.title.clone());
        }
        if !self.footer.is_empty() {
            frame = frame.footer_left(self.footer.clone());
        }
        if self.border && self.border_style_idx != 0 {
            frame = frame.border_style(BORDER_STYLES[self.border_style_idx].2);
        }
        frame.into()
    }

    fn emit_widget_code(&self) -> String {
        let mut code = format!(
            "Frame::new()\n    .border({})\n    .padding({})\n    .child(Text::new(\"Container content\"))",
            self.border, self.padding
        );
        if !self.title.is_empty() {
            code.push_str(&format!("\n    .title({:?})", self.title));
        }
        if !self.footer.is_empty() {
            code.push_str(&format!("\n    .footer_left({:?})", self.footer));
        }
        if self.border && self.border_style_idx != 0 {
            code.push_str(&format!(
                "\n    .border_style({})",
                BORDER_STYLES[self.border_style_idx].1
            ));
        }
        code
    }
}

// ---------------------------------------------------------------------------
// Divider
// ---------------------------------------------------------------------------

const DIVIDER_ALIGNMENTS: &[(&str, &str, Align)] = &[
    ("Start", "Align::Start", Align::Start),
    ("Center", "Align::Center", Align::Center),
    ("End", "Align::End", Align::End),
];

const DIVIDER_ALIGNMENT_LABELS: &[&str] = &["Start", "Center", "End"];

const DIVIDER_STROKE_LABELS: &[&str] = &["Default", "Double", "Dashed", "Heavy"];

fn divider_stroke_char(index: usize, vertical: bool) -> Option<char> {
    match (index, vertical) {
        (0, _) => None,
        (1, false) => Some('═'),
        (1, true) => Some('║'),
        (2, false) => Some('┄'),
        (2, true) => Some('┆'),
        (_, false) => Some('━'),
        (_, true) => Some('┃'),
    }
}

pub(super) const DIVIDER: WidgetMeta = WidgetMeta {
    id: WidgetId::Divider,
    name: "Divider",
    category: "Layout",
    summary: "Horizontal or vertical rule with optional inline label",
    keywords: "divider separator rule line horizontal vertical section",
    create: || Box::new(DividerDemo::default()),
};

#[derive(Debug)]
struct DividerDemo {
    vertical: bool,
    label: String,
    align_idx: usize,
    stroke_idx: usize,
}

impl Default for DividerDemo {
    fn default() -> Self {
        Self {
            vertical: false,
            label: "Details".to_owned(),
            align_idx: 1,
            stroke_idx: 0,
        }
    }
}

impl WidgetDemo for DividerDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        let mut specs = vec![PropSpec {
            id: "vertical",
            label: "Vertical",
            control: PropControl::Bool(self.vertical),
        }];
        if !self.vertical {
            specs.push(PropSpec {
                id: "label",
                label: "Label",
                control: PropControl::Text(self.label.clone()),
            });
            if !self.label.is_empty() {
                specs.push(PropSpec {
                    id: "align",
                    label: "Label align",
                    control: PropControl::Choice {
                        selected: self.align_idx,
                        options: DIVIDER_ALIGNMENT_LABELS,
                    },
                });
            }
        }
        specs.push(PropSpec {
            id: "stroke",
            label: "Stroke",
            control: PropControl::Choice {
                selected: self.stroke_idx,
                options: DIVIDER_STROKE_LABELS,
            },
        });
        specs
    }

    fn set_bool(&mut self, prop_id: &str, value: bool) {
        if prop_id == "vertical" {
            self.vertical = value;
        }
    }

    fn cycle_choice(&mut self, prop_id: &str, delta: isize) {
        match prop_id {
            "align" => cycle_index(&mut self.align_idx, delta, DIVIDER_ALIGNMENTS.len()),
            "stroke" => cycle_index(&mut self.stroke_idx, delta, DIVIDER_STROKE_LABELS.len()),
            _ => {}
        }
    }

    fn set_text(&mut self, prop_id: &str, value: String) {
        if prop_id == "label" {
            self.label = value;
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.vertical = !self.vertical;
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn build_widget_element(&self, _hooks: &PreviewHooks) -> Element {
        let mut divider = if self.vertical {
            Divider::vertical()
        } else {
            Divider::horizontal()
        };
        if !self.vertical && !self.label.is_empty() {
            divider = divider.label(Text::new(self.label.clone()));
            if self.align_idx != 0 {
                divider = divider.label_alignment(DIVIDER_ALIGNMENTS[self.align_idx].2);
            }
        }
        if let Some(ch) = divider_stroke_char(self.stroke_idx, self.vertical) {
            divider = divider.ch(ch);
        }
        divider.into()
    }

    fn emit_widget_code(&self) -> String {
        let mut code = if self.vertical {
            String::from("Divider::vertical()")
        } else {
            String::from("Divider::horizontal()")
        };
        if !self.vertical && !self.label.is_empty() {
            code.push_str(&format!("\n    .label(Text::new({:?}))", self.label));
            if self.align_idx != 0 {
                code.push_str(&format!(
                    "\n    .label_alignment({})",
                    DIVIDER_ALIGNMENTS[self.align_idx].1
                ));
            }
        }
        if let Some(ch) = divider_stroke_char(self.stroke_idx, self.vertical) {
            code.push_str(&format!("\n    .ch({ch:?})"));
        }
        code
    }
}

// ---------------------------------------------------------------------------
// Splitter
// ---------------------------------------------------------------------------

const SPLITTER_HANDLE_MODES: &[(&str, &str, tui_lipan::SplitterHandleMode)] = &[
    (
        "Gutter",
        "tui_lipan::SplitterHandleMode::Gutter",
        tui_lipan::SplitterHandleMode::Gutter,
    ),
    (
        "Border",
        "tui_lipan::SplitterHandleMode::Border",
        tui_lipan::SplitterHandleMode::Border,
    ),
];

const SPLITTER_HANDLE_MODE_LABELS: &[&str] = &["Gutter", "Border"];

pub(super) const SPLITTER: WidgetMeta = WidgetMeta {
    id: WidgetId::Splitter,
    name: "Splitter",
    category: "Layout",
    summary: "Resizable split panes with draggable handles and weights",
    keywords: "splitter split panes resize handle layout gutter divider",
    create: || Box::new(SplitterDemo::default()),
};

#[derive(Debug)]
struct SplitterDemo {
    split_pct: u8,
    weights_nonce: u32,
    vertical: bool,
    handle_mode_idx: usize,
}

impl Default for SplitterDemo {
    fn default() -> Self {
        Self {
            split_pct: 40,
            weights_nonce: 0,
            vertical: true,
            handle_mode_idx: 0,
        }
    }
}

impl WidgetDemo for SplitterDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        vec![
            PropSpec {
                id: "split_pct",
                label: "First pane %",
                control: PropControl::Range {
                    value: i32::from(self.split_pct),
                    min: 20,
                    max: 80,
                    step: 10,
                },
            },
            PropSpec {
                id: "vertical",
                label: "Vertical handle",
                control: PropControl::Bool(self.vertical),
            },
            PropSpec {
                id: "handle_mode",
                label: "Handle mode",
                control: PropControl::Choice {
                    selected: self.handle_mode_idx,
                    options: SPLITTER_HANDLE_MODE_LABELS,
                },
            },
        ]
    }

    fn set_bool(&mut self, prop_id: &str, value: bool) {
        if prop_id == "vertical" {
            self.vertical = value;
        }
    }

    fn set_range(&mut self, prop_id: &str, value: i32) {
        if prop_id == "split_pct" {
            self.split_pct = value.clamp(20, 80) as u8;
            self.weights_nonce = self.weights_nonce.wrapping_add(1);
        }
    }

    fn cycle_choice(&mut self, prop_id: &str, delta: isize) {
        if prop_id == "handle_mode" {
            cycle_index(
                &mut self.handle_mode_idx,
                delta,
                SPLITTER_HANDLE_MODES.len(),
            );
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.vertical = !self.vertical;
    }

    fn reset(&mut self) {
        let next_nonce = self.weights_nonce.wrapping_add(1);
        *self = Self::default();
        self.weights_nonce = next_nonce;
    }

    fn build_widget_element(&self, hooks: &PreviewHooks) -> Element {
        let first_w = f32::from(self.split_pct) / 100.0;
        let second_w = f32::from(100 - self.split_pct) / 100.0;
        let (first_title, second_title) = if self.vertical {
            ("Nav", "Detail")
        } else {
            ("Editor", "Output")
        };
        let mut splitter = if self.vertical {
            Splitter::vertical()
        } else {
            Splitter::horizontal()
        };
        if self.split_pct != 50 {
            splitter = splitter.weights([first_w, second_w]);
        }
        if self.weights_nonce > 0 {
            splitter = splitter.weights_nonce(self.weights_nonce);
        }
        if self.handle_mode_idx != 0 {
            splitter = splitter.handle_mode(SPLITTER_HANDLE_MODES[self.handle_mode_idx].2);
        }
        splitter = splitter
            .child(
                Frame::new()
                    .border(true)
                    .title(first_title)
                    .child(Text::new(format!("{}%", self.split_pct))),
            )
            .child(
                Frame::new()
                    .border(true)
                    .title(second_title)
                    .child(Text::new(format!("{}%", 100 - self.split_pct))),
            );
        if let Some(cb) = hooks.on_range.clone() {
            splitter = splitter.on_resize(Callback::new(move |ev: SplitterResizeEvent| {
                if let Some(&first) = ev.weights.first() {
                    let pct = (first * 100.0).round().clamp(20.0, 80.0) as i32;
                    cb.emit(("split_pct", pct));
                }
            }));
        }
        splitter.into()
    }

    fn emit_widget_code(&self) -> String {
        let (first_title, second_title) = if self.vertical {
            ("Nav", "Detail")
        } else {
            ("Editor", "Output")
        };
        let mut code = if self.vertical {
            String::from("Splitter::vertical()")
        } else {
            String::from("Splitter::horizontal()")
        };
        if self.split_pct != 50 {
            code.push_str(&format!(
                "\n    .weights([{:.2}, {:.2}])",
                f32::from(self.split_pct) / 100.0,
                f32::from(100 - self.split_pct) / 100.0,
            ));
        }
        if self.handle_mode_idx != 0 {
            code.push_str(&format!(
                "\n    .handle_mode({})",
                SPLITTER_HANDLE_MODES[self.handle_mode_idx].1
            ));
        }
        let first_pct = format!("{}%", self.split_pct);
        let second_pct = format!("{}%", 100 - self.split_pct);
        code.push_str(&format!(
            "\n    .child(\n        Frame::new()\n            .border(true)\n            .title({first_title:?})\n            .child(Text::new({first_pct:?})),\n    )\n    .child(\n        Frame::new()\n            .border(true)\n            .title({second_title:?})\n            .child(Text::new({second_pct:?})),\n    )"
        ));
        code
    }
}
