use tui_lipan::prelude::*;

use super::{
    BUTTON_VARIANT_LABELS, BUTTON_VARIANTS, PreviewHooks, PropControl, PropSpec, WidgetDemo,
    WidgetId, WidgetMeta, cycle_index,
};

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

// ---------------------------------------------------------------------------
// ProgressBar
// ---------------------------------------------------------------------------

pub(super) const PROGRESS_BAR: WidgetMeta = WidgetMeta {
    id: WidgetId::ProgressBar,
    name: "ProgressBar",
    category: "Feedback",
    summary: "Progress indicator with styles, inversion and percentages",
    keywords: "progress bar loading percent meter gauge",
    create: || Box::new(ProgressBarDemo::default()),
};

#[derive(Debug)]
struct ProgressBarDemo {
    percent: u8,
    style_idx: usize,
    inverted: bool,
    show_percentage: bool,
}

impl Default for ProgressBarDemo {
    fn default() -> Self {
        Self {
            percent: 65,
            style_idx: 0,
            inverted: false,
            show_percentage: false,
        }
    }
}

impl WidgetDemo for ProgressBarDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        vec![
            PropSpec {
                id: "percent",
                label: "Progress %",
                control: PropControl::Range {
                    value: i32::from(self.percent),
                    min: 0,
                    max: 100,
                    step: 5,
                },
            },
            PropSpec {
                id: "style",
                label: "Style",
                control: PropControl::Choice {
                    selected: self.style_idx,
                    options: PROGRESS_STYLE_LABELS,
                },
            },
            PropSpec {
                id: "inverted",
                label: "Inverted",
                control: PropControl::Bool(self.inverted),
            },
            PropSpec {
                id: "show_percentage",
                label: "Show percentage",
                control: PropControl::Bool(self.show_percentage),
            },
        ]
    }

    fn set_bool(&mut self, prop_id: &str, value: bool) {
        match prop_id {
            "inverted" => self.inverted = value,
            "show_percentage" => self.show_percentage = value,
            _ => {}
        }
    }

    fn set_range(&mut self, prop_id: &str, value: i32) {
        if prop_id == "percent" {
            self.percent = value.clamp(0, 100) as u8;
        }
    }

    fn cycle_choice(&mut self, prop_id: &str, delta: isize) {
        if prop_id == "style" {
            cycle_index(&mut self.style_idx, delta, PROGRESS_STYLES.len());
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.inverted = !self.inverted;
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn build_widget_element(&self, _hooks: &PreviewHooks) -> Element {
        let mut bar = ProgressBar::new(f64::from(self.percent) / 100.0)
            .progress_style(PROGRESS_STYLES[self.style_idx].2)
            .inverted(self.inverted);
        if self.show_percentage {
            bar = bar.show_percentage(true);
        }
        bar.into()
    }

    fn emit_widget_code(&self) -> String {
        let mut code = format!(
            "ProgressBar::new({:.2})\n    .progress_style({})\n    .inverted({})",
            f64::from(self.percent) / 100.0,
            PROGRESS_STYLES[self.style_idx].1,
            self.inverted,
        );
        if self.show_percentage {
            code.push_str("\n    .show_percentage(true)");
        }
        code
    }
}

// ---------------------------------------------------------------------------
// Badge
// ---------------------------------------------------------------------------

pub(super) const BADGE: WidgetMeta = WidgetMeta {
    id: WidgetId::Badge,
    name: "Badge",
    category: "Feedback",
    summary: "Corner status indicator overlaid on another widget",
    keywords: "badge pill status tag counter notification overlay",
    create: || Box::new(BadgeDemo::default()),
};

#[derive(Debug)]
struct BadgeDemo {
    label: String,
    child_label: String,
    position_idx: usize,
    border: bool,
}

impl Default for BadgeDemo {
    fn default() -> Self {
        Self {
            label: "NEW".to_owned(),
            child_label: "Inbox".to_owned(),
            position_idx: 0,
            border: false,
        }
    }
}

impl WidgetDemo for BadgeDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        vec![
            PropSpec {
                id: "label",
                label: "Badge",
                control: PropControl::Text(self.label.clone()),
            },
            PropSpec {
                id: "child_label",
                label: "Child",
                control: PropControl::Text(self.child_label.clone()),
            },
            PropSpec {
                id: "position",
                label: "Position",
                control: PropControl::Choice {
                    selected: self.position_idx,
                    options: BADGE_POSITION_LABELS,
                },
            },
            PropSpec {
                id: "border",
                label: "Border",
                control: PropControl::Bool(self.border),
            },
        ]
    }

    fn set_bool(&mut self, prop_id: &str, value: bool) {
        if prop_id == "border" {
            self.border = value;
        }
    }

    fn cycle_choice(&mut self, prop_id: &str, delta: isize) {
        if prop_id == "position" {
            cycle_index(&mut self.position_idx, delta, BADGE_POSITIONS.len());
        }
    }

    fn set_text(&mut self, prop_id: &str, value: String) {
        match prop_id {
            "label" => self.label = value,
            "child_label" => self.child_label = value,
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
        let mut badge = Badge::new(self.label.clone())
            .position(BADGE_POSITIONS[self.position_idx].2)
            .child(Button::new(self.child_label.clone()));
        if self.border {
            badge = badge.border(true);
        }
        badge.into()
    }

    fn emit_widget_code(&self) -> String {
        let mut code = format!(
            "Badge::new({:?})\n    .position({})\n    .child(Button::new({:?}))",
            self.label, BADGE_POSITIONS[self.position_idx].1, self.child_label
        );
        if self.border {
            code.push_str("\n    .border(true)");
        }
        code
    }
}

// ---------------------------------------------------------------------------
// StatusBar
// ---------------------------------------------------------------------------

pub(super) const STATUS_BAR: WidgetMeta = WidgetMeta {
    id: WidgetId::StatusBar,
    name: "StatusBar",
    category: "Feedback",
    summary: "Three-slot status strip for left, center and right chrome",
    keywords: "status bar footer chrome toolbar strip",
    create: || Box::new(StatusBarDemo::default()),
};

#[derive(Debug)]
struct StatusBarDemo {
    left: String,
    center: String,
    right: String,
    padded: bool,
}

impl Default for StatusBarDemo {
    fn default() -> Self {
        Self {
            left: "NORMAL".to_owned(),
            center: "src/main.rs".to_owned(),
            right: "Ln 42, Col 8".to_owned(),
            padded: true,
        }
    }
}

impl WidgetDemo for StatusBarDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        vec![
            PropSpec {
                id: "left",
                label: "Left",
                control: PropControl::Text(self.left.clone()),
            },
            PropSpec {
                id: "center",
                label: "Center",
                control: PropControl::Text(self.center.clone()),
            },
            PropSpec {
                id: "right",
                label: "Right",
                control: PropControl::Text(self.right.clone()),
            },
            PropSpec {
                id: "padded",
                label: "Horizontal pad",
                control: PropControl::Bool(self.padded),
            },
        ]
    }

    fn set_bool(&mut self, prop_id: &str, value: bool) {
        if prop_id == "padded" {
            self.padded = value;
        }
    }

    fn set_text(&mut self, prop_id: &str, value: String) {
        match prop_id {
            "left" => self.left = value,
            "center" => self.center = value,
            "right" => self.right = value,
            _ => {}
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.padded = !self.padded;
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn build_widget_element(&self, _hooks: &PreviewHooks) -> Element {
        let horizontal_pad = u16::from(self.padded);
        StatusBar::new()
            .left(Text::new(self.left.clone()))
            .center(Text::new(self.center.clone()))
            .right(Text::new(self.right.clone()))
            .padding((0, horizontal_pad))
            .into()
    }

    fn emit_widget_code(&self) -> String {
        let horizontal_pad = u16::from(self.padded);
        format!(
            "StatusBar::new()\n    .left(Text::new({:?}))\n    .center(Text::new({:?}))\n    .right(Text::new({:?}))\n    .padding((0, {horizontal_pad}))",
            self.left, self.center, self.right
        )
    }
}

// ---------------------------------------------------------------------------
// Breadcrumb
// ---------------------------------------------------------------------------

pub(super) const BREADCRUMB: WidgetMeta = WidgetMeta {
    id: WidgetId::Breadcrumb,
    name: "Breadcrumb",
    category: "Feedback",
    summary: "Navigation trail with custom separator and active segment",
    keywords: "breadcrumb path trail navigation hierarchy",
    create: || Box::new(BreadcrumbDemo::default()),
};

#[derive(Debug)]
struct BreadcrumbDemo {
    active: usize,
    separator_idx: usize,
    gap: u8,
}

impl Default for BreadcrumbDemo {
    fn default() -> Self {
        Self {
            active: 3,
            separator_idx: 1,
            gap: 1,
        }
    }
}

impl WidgetDemo for BreadcrumbDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        vec![
            PropSpec {
                id: "active",
                label: "Active step",
                control: PropControl::Range {
                    value: self.active as i32,
                    min: 0,
                    max: 3,
                    step: 1,
                },
            },
            PropSpec {
                id: "separator",
                label: "Separator",
                control: PropControl::Choice {
                    selected: self.separator_idx,
                    options: BREADCRUMB_SEPARATORS,
                },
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

    fn set_range(&mut self, prop_id: &str, value: i32) {
        match prop_id {
            "active" => self.active = value.clamp(0, 3) as usize,
            "gap" => self.gap = value.clamp(0, 2) as u8,
            _ => {}
        }
    }

    fn cycle_choice(&mut self, prop_id: &str, delta: isize) {
        if prop_id == "separator" {
            cycle_index(&mut self.separator_idx, delta, BREADCRUMB_SEPARATORS.len());
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.separator_idx = (self.separator_idx + 1) % BREADCRUMB_SEPARATORS.len();
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn build_widget_element(&self, hooks: &PreviewHooks) -> Element {
        let mut crumb = Breadcrumb::new()
            .segments(["Home", "Workspace", "Crates", "Explorer"])
            .active(Some(self.active))
            .separator(BREADCRUMB_SEPARATORS[self.separator_idx])
            .gap(u16::from(self.gap));
        if let Some(cb) = hooks.on_range.clone() {
            crumb = crumb.on_select(Callback::new(move |idx: usize| {
                cb.emit(("active", idx as i32));
            }));
        }
        crumb.into()
    }

    fn emit_widget_code(&self) -> String {
        let sep = BREADCRUMB_SEPARATORS[self.separator_idx];
        format!(
            "Breadcrumb::new()\n    .segments([\"Home\", \"Workspace\", \"Crates\", \"Explorer\"])\n    .active(Some({}))\n    .separator({sep:?})\n    .gap({})",
            self.active, self.gap
        )
    }
}

// ---------------------------------------------------------------------------
// PaginationBar
// ---------------------------------------------------------------------------

pub(super) const PAGINATION_BAR: WidgetMeta = WidgetMeta {
    id: WidgetId::PaginationBar,
    name: "PaginationBar",
    category: "Feedback",
    summary: "Page controls with compact mode and button variants",
    keywords: "pagination pages pager navigation controls",
    create: || Box::new(PaginationBarDemo::default()),
};

#[derive(Debug)]
struct PaginationBarDemo {
    page: usize,
    compact: bool,
    show_first_last: bool,
    button_variant_idx: usize,
}

impl Default for PaginationBarDemo {
    fn default() -> Self {
        Self {
            page: 1,
            compact: false,
            show_first_last: true,
            button_variant_idx: 2,
        }
    }
}

impl WidgetDemo for PaginationBarDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        let mut specs = vec![
            PropSpec {
                id: "page",
                label: "Page index",
                control: PropControl::Range {
                    value: self.page as i32,
                    min: 0,
                    max: 4,
                    step: 1,
                },
            },
            PropSpec {
                id: "compact",
                label: "Compact",
                control: PropControl::Bool(self.compact),
            },
        ];
        if !self.compact {
            specs.extend([
                PropSpec {
                    id: "show_first_last",
                    label: "First / Last",
                    control: PropControl::Bool(self.show_first_last),
                },
                PropSpec {
                    id: "button_variant",
                    label: "Buttons",
                    control: PropControl::Choice {
                        selected: self.button_variant_idx,
                        options: BUTTON_VARIANT_LABELS,
                    },
                },
            ]);
        }
        specs
    }

    fn set_bool(&mut self, prop_id: &str, value: bool) {
        match prop_id {
            "compact" => self.compact = value,
            "show_first_last" => self.show_first_last = value,
            _ => {}
        }
    }

    fn set_range(&mut self, prop_id: &str, value: i32) {
        if prop_id == "page" {
            self.page = value.clamp(0, 4) as usize;
        }
    }

    fn cycle_choice(&mut self, prop_id: &str, delta: isize) {
        if prop_id == "button_variant" {
            cycle_index(&mut self.button_variant_idx, delta, BUTTON_VARIANTS.len());
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.compact = !self.compact;
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn build_widget_element(&self, hooks: &PreviewHooks) -> Element {
        let mut pages = PaginationState::new(50, 10);
        pages.set_page(self.page);
        let mut bar = PaginationBar::new(pages);
        if self.compact {
            bar = bar.compact(true);
        }
        if !self.compact && !self.show_first_last {
            bar = bar.show_first_last(false);
        }
        if !self.compact && self.button_variant_idx != 2 {
            bar = bar.button_variant(BUTTON_VARIANTS[self.button_variant_idx].2);
        }
        if let Some(cb) = hooks.on_range.clone() {
            let current = self.page;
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

    fn emit_widget_code(&self) -> String {
        let mut body = format!(
            "    let mut pages = PaginationState::new(50, 10);\n    pages.set_page({});\n    PaginationBar::new(pages)",
            self.page
        );
        if self.compact {
            body.push_str("\n        .compact(true)");
        }
        if !self.compact && !self.show_first_last {
            body.push_str("\n        .show_first_last(false)");
        }
        if !self.compact && self.button_variant_idx != 2 {
            body.push_str(&format!(
                "\n        .button_variant({})",
                BUTTON_VARIANTS[self.button_variant_idx].1
            ));
        }
        format!("{{\n{body}\n}}")
    }
}

// ---------------------------------------------------------------------------
// Spinner
// ---------------------------------------------------------------------------

const SPINNER_STYLES: &[(&str, &str, SpinnerStyle)] = &[
    ("Dots", "SpinnerStyle::Dots", SpinnerStyle::Dots),
    ("Line", "SpinnerStyle::Line", SpinnerStyle::Line),
    ("Circle", "SpinnerStyle::Circle", SpinnerStyle::Circle),
    ("Arc", "SpinnerStyle::Arc", SpinnerStyle::Arc),
    ("Braille", "SpinnerStyle::Braille", SpinnerStyle::Braille),
    ("Bar", "SpinnerStyle::Bar", SpinnerStyle::Bar),
    (
        "ThreeDotFade",
        "SpinnerStyle::ThreeDotFade",
        SpinnerStyle::ThreeDotFade,
    ),
    ("Claude", "SpinnerStyle::Claude", SpinnerStyle::Claude),
];

const SPINNER_STYLE_LABELS: &[&str] = &[
    "Dots",
    "Line",
    "Circle",
    "Arc",
    "Braille",
    "Bar",
    "ThreeDotFade",
    "Claude",
];

pub(super) const SPINNER: WidgetMeta = WidgetMeta {
    id: WidgetId::Spinner,
    name: "Spinner",
    category: "Feedback",
    summary: "Activity indicator with preset glyph styles and optional label",
    keywords: "spinner loading busy activity progress dots braille indicator",
    create: || Box::new(SpinnerDemo::default()),
};

#[derive(Debug)]
struct SpinnerDemo {
    frame: usize,
    style_idx: usize,
    label: String,
    gap: u8,
}

impl Default for SpinnerDemo {
    fn default() -> Self {
        Self {
            frame: 0,
            style_idx: 0,
            label: "Building workspace...".to_owned(),
            gap: 1,
        }
    }
}

impl WidgetDemo for SpinnerDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        vec![
            PropSpec {
                id: "frame",
                label: "Frame",
                control: PropControl::Range {
                    value: self.frame as i32,
                    min: 0,
                    max: 9,
                    step: 1,
                },
            },
            PropSpec {
                id: "style",
                label: "Style",
                control: PropControl::Choice {
                    selected: self.style_idx,
                    options: SPINNER_STYLE_LABELS,
                },
            },
            PropSpec {
                id: "label",
                label: "Label",
                control: PropControl::Text(self.label.clone()),
            },
            PropSpec {
                id: "gap",
                label: "Gap",
                control: PropControl::Range {
                    value: i32::from(self.gap),
                    min: 0,
                    max: 3,
                    step: 1,
                },
            },
        ]
    }

    fn set_range(&mut self, prop_id: &str, value: i32) {
        match prop_id {
            "frame" => self.frame = value.clamp(0, 9) as usize,
            "gap" => self.gap = value.clamp(0, 3) as u8,
            _ => {}
        }
    }

    fn cycle_choice(&mut self, prop_id: &str, delta: isize) {
        if prop_id == "style" {
            cycle_index(&mut self.style_idx, delta, SPINNER_STYLES.len());
        }
    }

    fn set_text(&mut self, prop_id: &str, value: String) {
        if prop_id == "label" {
            self.label = value;
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.cycle_choice("style", 1);
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn build_widget_element(&self, _hooks: &PreviewHooks) -> Element {
        let mut spinner = Spinner::new().frame(self.frame);
        if self.style_idx != 0 {
            spinner = spinner.spinner_style(SPINNER_STYLES[self.style_idx].2);
        }
        if !self.label.is_empty() {
            spinner = spinner.label(self.label.clone());
        }
        if self.gap != 1 {
            spinner = spinner.gap(u16::from(self.gap));
        }
        spinner.into()
    }

    fn emit_widget_code(&self) -> String {
        let mut code = format!("Spinner::new()\n    .frame({})", self.frame);
        if self.style_idx != 0 {
            code.push_str(&format!(
                "\n    .spinner_style({})",
                SPINNER_STYLES[self.style_idx].1
            ));
        }
        if !self.label.is_empty() {
            code.push_str(&format!("\n    .label({:?})", self.label));
        }
        if self.gap != 1 {
            code.push_str(&format!("\n    .gap({})", self.gap));
        }
        code
    }
}
