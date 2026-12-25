use tui_lipan::prelude::*;

use super::{
    BORDER_STYLE_LABELS, BORDER_STYLES, PreviewHooks, PropControl, PropSpec, WidgetDemo, WidgetId,
    WidgetMeta, cycle_index,
};

// ---------------------------------------------------------------------------
// Tabs
// ---------------------------------------------------------------------------

pub(super) const TABS: WidgetMeta = WidgetMeta {
    id: WidgetId::Tabs,
    name: "Tabs",
    category: "Tabs",
    summary: "Horizontal tab bar with selection and borders",
    keywords: "tabs navigation bar switcher views",
    create: || Box::new(TabsDemo::default()),
};

#[derive(Debug)]
struct TabsDemo {
    selected: usize,
    border: bool,
    border_style_idx: usize,
    disabled: bool,
}

impl Default for TabsDemo {
    fn default() -> Self {
        Self {
            selected: 0,
            border: true,
            border_style_idx: 0,
            disabled: false,
        }
    }
}

impl WidgetDemo for TabsDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        vec![
            PropSpec {
                id: "selected",
                label: "Selected tab",
                control: PropControl::Range {
                    value: self.selected as i32,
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
            PropSpec {
                id: "disabled",
                label: "Disabled",
                control: PropControl::Bool(self.disabled),
            },
        ]
    }

    fn set_bool(&mut self, prop_id: &str, value: bool) {
        match prop_id {
            "border" => self.border = value,
            "disabled" => self.disabled = value,
            _ => {}
        }
    }

    fn set_range(&mut self, prop_id: &str, value: i32) {
        if prop_id == "selected" {
            self.selected = value.clamp(0, 2) as usize;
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
        let mut tabs = Tabs::new()
            .tabs([Tab::new("Overview"), Tab::new("Metrics"), Tab::new("Logs")])
            .selected(self.selected);
        if self.border {
            tabs = tabs.border(true);
            if self.border_style_idx != 0 {
                tabs = tabs.border_style(BORDER_STYLES[self.border_style_idx].2);
            }
        }
        if self.disabled {
            tabs = tabs.disabled(true);
        }
        if let Some(cb) = hooks.on_range.clone() {
            tabs = tabs.on_select(Callback::new(move |e: TabsEvent| {
                cb.emit(("selected", e.index as i32));
            }));
        }
        tabs.into()
    }

    fn emit_widget_code(&self) -> String {
        let mut code = format!(
            "Tabs::new()\n    .tabs([Tab::new(\"Overview\"), Tab::new(\"Metrics\"), Tab::new(\"Logs\")])\n    .selected({})",
            self.selected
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
        if self.disabled {
            code.push_str("\n    .disabled(true)");
        }
        code
    }
}
