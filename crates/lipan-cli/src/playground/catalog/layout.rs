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
