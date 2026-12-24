use std::collections::HashSet;
use std::fmt;

use serde::{Deserialize, Serialize};
use tui_lipan::prelude::*;

pub const SUPPORTED_SCHEMA_VERSION: u32 = 1;

/// Declarative, versioned view description loaded and reloaded in-process.
///
/// Native Rust state (typed items, selection IDs, draft buffer, cursor/anchor,
/// and focus) stays owned by [`super::app::HotReloadLab`]. Editing this JSON
/// file changes layout, theme, chrome, labels, and control order without
/// restarting or dynamically linking code.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ViewSpec {
    pub schema_version: u32,
    pub title: String,
    #[serde(default)]
    pub subtitle: String,
    pub theme: ThemeSpec,
    pub layout: LayoutSpec,
    pub chrome: ChromeSpec,
    pub controls: ControlsSpec,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeSpec {
    pub preset: String,
    #[serde(default)]
    pub overrides: ThemeOverrides,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeOverrides {
    pub accent: Option<String>,
    pub primary_fg: Option<String>,
    pub primary_bg: Option<String>,
    pub border: Option<String>,
    pub muted: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Orientation {
    Horizontal,
    Vertical,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayoutSpec {
    pub orientation: Orientation,
    #[serde(default)]
    pub swap_panels: bool,
    pub gap: u16,
    pub padding: u16,
    pub list_weight: u16,
    pub detail_weight: u16,
    #[serde(default = "default_true")]
    pub show_metrics_bar: bool,
    #[serde(default = "default_true")]
    pub show_footer: bool,
    #[serde(default = "default_true")]
    pub show_progress: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BorderKind {
    Plain,
    Rounded,
    Double,
    Thick,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ButtonKind {
    Bracket,
    Filled,
    Outlined,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChromeSpec {
    pub border_style: BorderKind,
    pub button_variant: ButtonKind,
    pub list_title: String,
    pub editor_title: String,
    pub metrics_title: String,
    #[serde(default)]
    pub dense_rows: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlSlot {
    Draft,
    Actions,
    Filter,
    Progress,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlsSpec {
    pub draft_placeholder: String,
    #[serde(default)]
    pub draft_prefix: Option<String>,
    pub add_label: String,
    pub toggle_label: String,
    pub clear_label: String,
    pub filter_label: String,
    #[serde(default)]
    pub badge_text: Option<String>,
    pub order: Vec<ControlSlot>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpecError {
    pub kind: SpecErrorKind,
    pub message: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpecErrorKind {
    Io,
    Syntax,
    Validation,
}

impl SpecError {
    pub fn io(message: impl Into<String>) -> Self {
        Self {
            kind: SpecErrorKind::Io,
            message: message.into(),
        }
    }

    pub fn syntax(message: impl Into<String>) -> Self {
        Self {
            kind: SpecErrorKind::Syntax,
            message: message.into(),
        }
    }

    pub fn validation(message: impl Into<String>) -> Self {
        Self {
            kind: SpecErrorKind::Validation,
            message: message.into(),
        }
    }
}

impl fmt::Display for SpecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let tag = match self.kind {
            SpecErrorKind::Io => "io",
            SpecErrorKind::Syntax => "syntax",
            SpecErrorKind::Validation => "validation",
        };
        write!(f, "[{tag}] {}", self.message)
    }
}

impl std::error::Error for SpecError {}

fn default_true() -> bool {
    true
}

impl Default for ViewSpec {
    fn default() -> Self {
        Self {
            schema_version: SUPPORTED_SCHEMA_VERSION,
            title: "In-Process Hot Reload Lab".to_string(),
            subtitle: "Edit JSON live: same PID, focus, selection, and typed state survive."
                .to_string(),
            theme: ThemeSpec {
                preset: "tokyo_night".to_string(),
                overrides: ThemeOverrides {
                    accent: Some("#7AA2F7".to_string()),
                    ..ThemeOverrides::default()
                },
            },
            layout: LayoutSpec {
                orientation: Orientation::Horizontal,
                swap_panels: false,
                gap: 1,
                padding: 0,
                list_weight: 5,
                detail_weight: 7,
                show_metrics_bar: true,
                show_footer: true,
                show_progress: true,
            },
            chrome: ChromeSpec {
                border_style: BorderKind::Rounded,
                button_variant: ButtonKind::Filled,
                list_title: "Work Queue".to_string(),
                editor_title: "Controls & Live State".to_string(),
                metrics_title: "Reload Telemetry".to_string(),
                dense_rows: false,
            },
            controls: ControlsSpec {
                draft_placeholder: "Add a task (Enter to append)...".to_string(),
                draft_prefix: Some("> ".to_string()),
                add_label: "Add Task".to_string(),
                toggle_label: "Toggle Done".to_string(),
                clear_label: "Clear Draft".to_string(),
                filter_label: "Show only open tasks".to_string(),
                badge_text: Some("LIVE".to_string()),
                order: vec![
                    ControlSlot::Draft,
                    ControlSlot::Actions,
                    ControlSlot::Filter,
                    ControlSlot::Progress,
                ],
            },
        }
    }
}

impl ViewSpec {
    pub fn parse_json(raw: &str) -> std::result::Result<Self, SpecError> {
        let spec: Self = serde_json::from_str(raw)
            .map_err(|err| SpecError::syntax(format!("invalid JSON: {err}")))?;
        spec.validate()?;
        Ok(spec)
    }

    pub fn validate(&self) -> std::result::Result<(), SpecError> {
        if self.schema_version != SUPPORTED_SCHEMA_VERSION {
            return Err(SpecError::validation(format!(
                "unsupported schema_version {} (expected {SUPPORTED_SCHEMA_VERSION})",
                self.schema_version
            )));
        }
        if self.title.trim().is_empty() {
            return Err(SpecError::validation("title must not be empty"));
        }
        if self.layout.gap > 4 {
            return Err(SpecError::validation(format!(
                "layout.gap {} exceeds maximum 4",
                self.layout.gap
            )));
        }
        if self.layout.padding > 4 {
            return Err(SpecError::validation(format!(
                "layout.padding {} exceeds maximum 4",
                self.layout.padding
            )));
        }
        if !(1..=10).contains(&self.layout.list_weight) {
            return Err(SpecError::validation(format!(
                "layout.list_weight {} must be in 1..=10",
                self.layout.list_weight
            )));
        }
        if !(1..=10).contains(&self.layout.detail_weight) {
            return Err(SpecError::validation(format!(
                "layout.detail_weight {} must be in 1..=10",
                self.layout.detail_weight
            )));
        }
        for (field, value) in [
            ("chrome.list_title", self.chrome.list_title.as_str()),
            ("chrome.editor_title", self.chrome.editor_title.as_str()),
            ("chrome.metrics_title", self.chrome.metrics_title.as_str()),
            ("controls.add_label", self.controls.add_label.as_str()),
            ("controls.toggle_label", self.controls.toggle_label.as_str()),
            ("controls.clear_label", self.controls.clear_label.as_str()),
            ("controls.filter_label", self.controls.filter_label.as_str()),
        ] {
            if value.trim().is_empty() {
                return Err(SpecError::validation(format!("{field} must not be empty")));
            }
        }
        if self.controls.order.is_empty() {
            return Err(SpecError::validation(
                "controls.order must include at least one slot",
            ));
        }
        let mut seen = HashSet::new();
        for slot in &self.controls.order {
            if !seen.insert(*slot) {
                return Err(SpecError::validation(format!(
                    "controls.order contains duplicate slot `{slot:?}`"
                )));
            }
        }
        let _ = self.theme.resolve()?;
        Ok(())
    }

    pub fn resolve_theme(&self) -> Theme {
        self.theme
            .resolve()
            .unwrap_or_else(|_| Theme::tokyo_night())
    }
}

impl BorderKind {
    pub fn border_enabled(self) -> bool {
        !matches!(self, Self::None)
    }

    pub fn to_border_style(self) -> BorderStyle {
        match self {
            Self::Plain | Self::None => BorderStyle::Plain,
            Self::Rounded => BorderStyle::Rounded,
            Self::Double => BorderStyle::Double,
            Self::Thick => BorderStyle::Thick,
        }
    }
}

impl ButtonKind {
    pub fn to_button_variant(self) -> ButtonVariant {
        match self {
            Self::Bracket => ButtonVariant::Bracket,
            Self::Filled => ButtonVariant::Filled,
            Self::Outlined => ButtonVariant::Outlined,
        }
    }
}

impl ThemeSpec {
    pub fn resolve(&self) -> std::result::Result<Theme, SpecError> {
        let mut theme = preset_theme(&self.preset)?;

        if let Some(hex) = &self.overrides.accent {
            let color = parse_color("theme.overrides.accent", hex)?;
            theme = theme
                .accent(Style::new().fg(color).bold())
                .focus(Style::new().fg(color).bold());
        }
        if let Some(hex) = &self.overrides.primary_fg {
            let color = parse_color("theme.overrides.primary_fg", hex)?;
            let primary = theme.primary.fg(color);
            theme = theme.primary(primary);
        }
        if let Some(hex) = &self.overrides.primary_bg {
            let color = parse_color("theme.overrides.primary_bg", hex)?;
            let primary = theme.primary.bg(color);
            theme = theme.primary(primary);
        }
        if let Some(hex) = &self.overrides.border {
            let color = parse_color("theme.overrides.border", hex)?;
            theme = theme.border(Style::new().fg(color));
        }
        if let Some(hex) = &self.overrides.muted {
            let color = parse_color("theme.overrides.muted", hex)?;
            theme = theme.muted(Style::new().fg(color));
        }

        Ok(theme)
    }
}

fn preset_theme(name: &str) -> std::result::Result<Theme, SpecError> {
    let normalized = name.trim().to_ascii_lowercase().replace(['-', ' '], "_");
    let theme = match normalized.as_str() {
        "lipan" => Theme::lipan(),
        "one_dark" => Theme::one_dark(),
        "dracula" => Theme::dracula(),
        "nord" => Theme::nord(),
        "gruvbox_dark" => Theme::gruvbox_dark(),
        "gruvbox_light" => Theme::gruvbox_light(),
        "catppuccin_mocha" => Theme::catppuccin_mocha(),
        "catppuccin_latte" => Theme::catppuccin_latte(),
        "tokyo_night" => Theme::tokyo_night(),
        "solarized_dark" => Theme::solarized_dark(),
        "solarized_light" => Theme::solarized_light(),
        "rose_pine" => Theme::rose_pine(),
        "kanagawa" => Theme::kanagawa(),
        "everforest" => Theme::everforest(),
        "ansi" => Theme::ansi(),
        _ => {
            return Err(SpecError::validation(format!(
                "unknown theme.preset `{name}` (try tokyo_night, dracula, nord, catppuccin_mocha, gruvbox_dark, lipan, solarized_light)"
            )));
        }
    };
    Ok(theme)
}

fn parse_color(field: &str, raw: &str) -> std::result::Result<Color, SpecError> {
    let trimmed = raw.trim();
    if let Some(hex) = trimmed.strip_prefix('#') {
        if !hex.is_ascii() {
            return Err(SpecError::validation(format!(
                "{field} `{raw}` must be ASCII #RGB or #RRGGBB"
            )));
        }
        return match hex.len() {
            3 => {
                let r = parse_hex_nibble(field, raw, &hex[0..1])?;
                let g = parse_hex_nibble(field, raw, &hex[1..2])?;
                let b = parse_hex_nibble(field, raw, &hex[2..3])?;
                Ok(Color::Rgb(r * 17, g * 17, b * 17))
            }
            6 => {
                let r = parse_hex_byte(field, raw, &hex[0..2])?;
                let g = parse_hex_byte(field, raw, &hex[2..4])?;
                let b = parse_hex_byte(field, raw, &hex[4..6])?;
                Ok(Color::Rgb(r, g, b))
            }
            _ => Err(SpecError::validation(format!(
                "{field} `{raw}` must be #RGB, #RRGGBB, or a named color"
            ))),
        };
    }

    match trimmed
        .to_ascii_lowercase()
        .replace(['-', ' '], "_")
        .as_str()
    {
        "black" => Ok(Color::Black),
        "red" => Ok(Color::Red),
        "green" => Ok(Color::Green),
        "yellow" => Ok(Color::Yellow),
        "blue" => Ok(Color::Blue),
        "magenta" => Ok(Color::Magenta),
        "cyan" => Ok(Color::Cyan),
        "white" => Ok(Color::White),
        "dark_gray" | "gray" | "grey" => Ok(Color::DarkGray),
        "light_red" => Ok(Color::LightRed),
        "light_green" => Ok(Color::LightGreen),
        "light_yellow" => Ok(Color::LightYellow),
        "light_blue" => Ok(Color::LightBlue),
        "light_magenta" => Ok(Color::LightMagenta),
        "light_cyan" => Ok(Color::LightCyan),
        _ => Err(SpecError::validation(format!(
            "{field} `{raw}` is not a valid #RGB/#RRGGBB or named color"
        ))),
    }
}

fn parse_hex_nibble(field: &str, raw: &str, digits: &str) -> std::result::Result<u8, SpecError> {
    u8::from_str_radix(digits, 16)
        .map_err(|_| SpecError::validation(format!("{field} `{raw}` has invalid hex digit")))
}

fn parse_hex_byte(field: &str, raw: &str, digits: &str) -> std::result::Result<u8, SpecError> {
    u8::from_str_radix(digits, 16)
        .map_err(|_| SpecError::validation(format!("{field} `{raw}` has invalid hex byte")))
}
