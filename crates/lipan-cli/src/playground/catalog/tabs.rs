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

// ---------------------------------------------------------------------------
// DraggableTabBar
// ---------------------------------------------------------------------------

const DRAGGABLE_TAB_VARIANTS: &[(&str, &str, tui_lipan::DraggableTabBarVariant)] = &[
    (
        "Bordered",
        "tui_lipan::DraggableTabBarVariant::Bordered",
        tui_lipan::DraggableTabBarVariant::Bordered,
    ),
    (
        "FrameLine",
        "tui_lipan::DraggableTabBarVariant::FrameLine",
        tui_lipan::DraggableTabBarVariant::FrameLine,
    ),
];

const DRAGGABLE_TAB_VARIANT_LABELS: &[&str] = &["Bordered", "FrameLine"];

pub(super) const DRAGGABLE_TAB_BAR: WidgetMeta = WidgetMeta {
    id: WidgetId::DraggableTabBar,
    name: "DraggableTabBar",
    category: "Tabs",
    summary: "Reorderable editor tab strip with close buttons and variants",
    keywords: "draggable tab bar tabs editor close reorder strip frameline",
    create: || Box::new(DraggableTabBarDemo::default()),
};

#[derive(Debug)]
struct DraggableTabBarDemo {
    selected: usize,
    variant_idx: usize,
    show_close_buttons: bool,
    border: bool,
}

impl Default for DraggableTabBarDemo {
    fn default() -> Self {
        Self {
            selected: 0,
            variant_idx: 0,
            show_close_buttons: true,
            border: true,
        }
    }
}

impl WidgetDemo for DraggableTabBarDemo {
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
                id: "variant",
                label: "Variant",
                control: PropControl::Choice {
                    selected: self.variant_idx,
                    options: DRAGGABLE_TAB_VARIANT_LABELS,
                },
            },
            PropSpec {
                id: "show_close_buttons",
                label: "Close buttons",
                control: PropControl::Bool(self.show_close_buttons),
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
            "show_close_buttons" => self.show_close_buttons = value,
            "border" => self.border = value,
            _ => {}
        }
    }

    fn set_range(&mut self, prop_id: &str, value: i32) {
        if prop_id == "selected" {
            self.selected = value.clamp(0, 2) as usize;
        }
    }

    fn cycle_choice(&mut self, prop_id: &str, delta: isize) {
        if prop_id == "variant" {
            cycle_index(&mut self.variant_idx, delta, DRAGGABLE_TAB_VARIANTS.len());
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.cycle_choice("variant", 1);
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn build_widget_element(&self, hooks: &PreviewHooks) -> Element {
        let mut bar = DraggableTabBar::new().tabs([
            DraggableTab::new("main.rs").closeable(true),
            DraggableTab::new("lib.rs").closeable(true),
            DraggableTab::new("Cargo.toml").closeable(true),
        ]);
        if self.selected != 0 {
            bar = bar.selected(self.selected);
        }
        if self.variant_idx != 0 {
            bar = bar.variant(DRAGGABLE_TAB_VARIANTS[self.variant_idx].2);
        }
        if !self.show_close_buttons {
            bar = bar.show_close_buttons(false);
        }
        if self.border {
            bar = bar.border(true);
        }
        if let Some(cb) = hooks.on_range.clone() {
            bar = bar.on_select(Callback::new(move |e: TabsEvent| {
                cb.emit(("selected", e.index as i32));
            }));
        }
        bar.into()
    }

    fn emit_widget_code(&self) -> String {
        let mut code = String::from(
            "DraggableTabBar::new()\n    .tabs([\n        DraggableTab::new(\"main.rs\").closeable(true),\n        DraggableTab::new(\"lib.rs\").closeable(true),\n        DraggableTab::new(\"Cargo.toml\").closeable(true),\n    ])",
        );
        if self.selected != 0 {
            code.push_str(&format!("\n    .selected({})", self.selected));
        }
        if self.variant_idx != 0 {
            code.push_str(&format!(
                "\n    .variant({})",
                DRAGGABLE_TAB_VARIANTS[self.variant_idx].1
            ));
        }
        if !self.show_close_buttons {
            code.push_str("\n    .show_close_buttons(false)");
        }
        if self.border {
            code.push_str("\n    .border(true)");
        }
        code
    }
}
