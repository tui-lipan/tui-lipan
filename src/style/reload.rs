use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use notify::event::{CreateKind, DataChange, EventKind, ModifyKind, RemoveKind};
use notify::{RecursiveMode, Watcher};
use serde::Deserialize;

use crate::style::presets::{PRESET_NAMES, preset_by_name};
use crate::style::{
    CaretPalette, CaretShape, Color, DiffPalette, DocumentPalette, DocumentViewPalette,
    FileIconPalette, GitStatusPalette, HexAreaPalette, InputPalette, Paint, ScrollbarPalette,
    SplitterPalette, StatusPalette, Style, SurfacePalette, SyntaxPalette, TerminalAnsiPalette,
    TerminalPalette, TextAreaPalette, Theme, ThemePalette,
};
use crate::utils::color_contrast::readable_text_color;

fn supported_preset_names_list() -> String {
    PRESET_NAMES
        .iter()
        .map(|name| name.replace('-', "_"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn theme_reload_error(message: impl Into<String>) -> crate::Error {
    crate::Error::ThemeReload {
        message: message.into(),
    }
}

fn normalize_color_name(name: &str) -> String {
    name.trim()
        .chars()
        .filter(|c| !matches!(c, '-' | '_' | ' '))
        .flat_map(|c| c.to_lowercase())
        .collect()
}

fn parse_function_args<'a>(value: &'a str, function_name: &str) -> Option<&'a str> {
    let value = value.trim();
    let lower = value.to_ascii_lowercase();
    if !lower.starts_with(function_name) {
        return None;
    }
    let rest = value[function_name.len()..].trim_start();
    if !(rest.starts_with('(') && rest.ends_with(')')) {
        return None;
    }
    Some(rest[1..rest.len() - 1].trim())
}

/// TOML/serialized color representation used for theme reloading.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
struct ColorSpec(Color);

impl From<ColorSpec> for Color {
    fn from(value: ColorSpec) -> Self {
        value.0
    }
}

impl From<ColorSpec> for Paint {
    fn from(value: ColorSpec) -> Self {
        Self::Solid(value.0)
    }
}

impl TryFrom<String> for ColorSpec {
    type Error = crate::Error;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        value.parse()
    }
}

impl FromStr for ColorSpec {
    type Err = crate::Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let value = value.trim();
        if value.is_empty() {
            return Err(theme_reload_error(
                "invalid color ``; expected hex, ANSI name, indexed(<0-255>), or rgb(r,g,b)",
            ));
        }

        if let Some(color) = Color::try_hex(value) {
            return Ok(Self(color));
        }

        if Paint::try_hex(value).is_some() {
            return Err(theme_reload_error(format!(
                "invalid color `{value}`; alpha hex is only supported in paint-capable style fields"
            )));
        }

        if parse_function_args(value, "rgba").is_some() {
            return Err(theme_reload_error(format!(
                "invalid color `{value}`; rgba() is only supported in paint-capable style fields"
            )));
        }

        let normalized = normalize_color_name(value);
        let named = match normalized.as_str() {
            "reset" => Some(Color::Reset),
            "backdrop" => Some(Color::Backdrop),
            "transparent" => Some(Color::Transparent),
            "black" => Some(Color::Black),
            "red" => Some(Color::Red),
            "green" => Some(Color::Green),
            "yellow" => Some(Color::Yellow),
            "blue" => Some(Color::Blue),
            "magenta" => Some(Color::Magenta),
            "cyan" => Some(Color::Cyan),
            "gray" | "grey" => Some(Color::Gray),
            "darkgray" | "darkgrey" => Some(Color::DarkGray),
            "lightred" => Some(Color::LightRed),
            "lightgreen" => Some(Color::LightGreen),
            "lightyellow" => Some(Color::LightYellow),
            "lightblue" => Some(Color::LightBlue),
            "lightmagenta" => Some(Color::LightMagenta),
            "lightcyan" => Some(Color::LightCyan),
            "white" => Some(Color::White),
            _ => None,
        };
        if let Some(color) = named {
            return Ok(Self(color));
        }

        if let Some(inner) = parse_function_args(value, "indexed") {
            let parsed = inner.parse::<u8>().map_err(|_| {
                theme_reload_error(format!(
                    "invalid indexed color `{value}`; expected indexed(<0-255>)"
                ))
            })?;
            return Ok(Self(Color::Indexed(parsed)));
        }

        if let Some(inner) = parse_function_args(value, "rgb") {
            let channels: Vec<_> = inner.split(',').map(str::trim).collect();
            if channels.len() != 3 {
                return Err(theme_reload_error(format!(
                    "invalid rgb color `{value}`; expected rgb(r,g,b)"
                )));
            }
            let r = channels[0].parse::<u8>().map_err(|_| {
                theme_reload_error(format!(
                    "invalid rgb color `{value}`; red channel must be 0-255"
                ))
            })?;
            let g = channels[1].parse::<u8>().map_err(|_| {
                theme_reload_error(format!(
                    "invalid rgb color `{value}`; green channel must be 0-255"
                ))
            })?;
            let b = channels[2].parse::<u8>().map_err(|_| {
                theme_reload_error(format!(
                    "invalid rgb color `{value}`; blue channel must be 0-255"
                ))
            })?;
            return Ok(Self(Color::Rgb(r, g, b)));
        }

        Err(theme_reload_error(format!(
            "invalid color `{value}`; expected hex, ANSI name, indexed(<0-255>), or rgb(r,g,b)"
        )))
    }
}

/// TOML/serialized paint representation used for style-channel theme reloading.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
struct PaintSpec(Paint);

impl From<PaintSpec> for Paint {
    fn from(value: PaintSpec) -> Self {
        value.0
    }
}

impl TryFrom<String> for PaintSpec {
    type Error = crate::Error;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        value.parse()
    }
}

impl FromStr for PaintSpec {
    type Err = crate::Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let value = value.trim();
        if value.is_empty() {
            return Err(theme_reload_error(
                "invalid paint ``; expected hex, ANSI name, indexed(<0-255>), rgb(r,g,b), or rgba(r,g,b,a)",
            ));
        }

        if let Some(paint) = Paint::try_hex(value) {
            return Ok(Self(paint));
        }

        if let Some(inner) = parse_function_args(value, "rgba") {
            let channels: Vec<_> = inner.split(',').map(str::trim).collect();
            if channels.len() != 4 {
                return Err(theme_reload_error(format!(
                    "invalid rgba paint `{value}`; expected rgba(r,g,b,a)"
                )));
            }
            let r = parse_rgba_rgb_channel(value, channels[0], "red")?;
            let g = parse_rgba_rgb_channel(value, channels[1], "green")?;
            let b = parse_rgba_rgb_channel(value, channels[2], "blue")?;
            let alpha = parse_rgba_alpha(value, channels[3])?;
            return Ok(Self(Paint::rgba(r, g, b, alpha)));
        }

        if let Ok(color) = ColorSpec::from_str(value) {
            return Ok(Self(Paint::Solid(color.into())));
        }

        Err(theme_reload_error(format!(
            "invalid paint `{value}`; expected hex, ANSI name, indexed(<0-255>), rgb(r,g,b), or rgba(r,g,b,a)"
        )))
    }
}

fn parse_rgba_rgb_channel(value: &str, channel: &str, name: &str) -> Result<u8, crate::Error> {
    channel.parse::<u8>().map_err(|_| {
        theme_reload_error(format!(
            "invalid rgba paint `{value}`; {name} channel must be 0-255"
        ))
    })
}

fn parse_rgba_alpha(value: &str, alpha: &str) -> Result<u8, crate::Error> {
    if alpha.contains('.') {
        let parsed = alpha.parse::<f32>().map_err(|_| {
            theme_reload_error(format!(
                "invalid rgba paint `{value}`; alpha must be 0-255 or 0.0-1.0"
            ))
        })?;
        if !(0.0..=1.0).contains(&parsed) {
            return Err(theme_reload_error(format!(
                "invalid rgba paint `{value}`; alpha float must be between 0.0 and 1.0"
            )));
        }
        Ok((parsed * 255.0).round() as u8)
    } else {
        let parsed = alpha.parse::<u16>().map_err(|_| {
            theme_reload_error(format!(
                "invalid rgba paint `{value}`; alpha must be 0-255 or 0.0-1.0"
            ))
        })?;
        if parsed > 255 {
            return Err(theme_reload_error(format!(
                "invalid rgba paint `{value}`; alpha integer must be between 0 and 255"
            )));
        }
        Ok(parsed as u8)
    }
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TomlTint {
    color: ColorSpec,
    alpha: f32,
}

/// TOML patch of [`Style`].
///
/// Keep fields in sync with `Style` so new style channels are reloadable.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct TomlStyle {
    fg: Option<PaintSpec>,
    bg: Option<PaintSpec>,
    bold: Option<bool>,
    dim: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
    reverse: Option<bool>,
    strikethrough: Option<bool>,
    underline_color: Option<PaintSpec>,
    dim_amount: Option<f32>,
    tint: Option<TomlTint>,
}

impl TomlStyle {
    fn apply(self, mut base: Style) -> Style {
        if let Some(fg) = self.fg {
            base.fg = Some(fg.into());
        }
        if let Some(bg) = self.bg {
            base.bg = Some(bg.into());
        }
        if let Some(bold) = self.bold {
            base.bold = Some(bold);
        }
        if let Some(dim) = self.dim {
            base.dim = Some(dim);
        }
        if let Some(italic) = self.italic {
            base.italic = Some(italic);
        }
        if let Some(underline) = self.underline {
            base.underline = Some(underline);
        }
        if let Some(reverse) = self.reverse {
            base.reverse = Some(reverse);
        }
        if let Some(strikethrough) = self.strikethrough {
            base.strikethrough = Some(strikethrough);
        }
        if let Some(underline_color) = self.underline_color {
            base.underline_color = Some(underline_color.into());
        }
        if let Some(dim_amount) = self.dim_amount {
            base.dim_amount = Some(dim_amount.clamp(0.0, 1.0));
        }
        if let Some(tint) = self.tint {
            base.tint = Some((tint.color.into(), tint.alpha.clamp(0.0, 1.0)));
        }
        base
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct TomlSurfacePalette {
    panel: Option<ColorSpec>,
    element: Option<ColorSpec>,
    menu: Option<ColorSpec>,
    backdrop: Option<ColorSpec>,
}

impl TomlSurfacePalette {
    fn apply(self, mut base: SurfacePalette) -> SurfacePalette {
        if let Some(color) = self.panel {
            base.panel = color.into();
        }
        if let Some(color) = self.element {
            base.element = color.into();
        }
        if let Some(color) = self.menu {
            base.menu = color.into();
        }
        if let Some(color) = self.backdrop {
            base.backdrop = color.into();
        }
        base
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct TomlStatusPalette {
    success: Option<ColorSpec>,
    warning: Option<ColorSpec>,
    error: Option<ColorSpec>,
    info: Option<ColorSpec>,
}

impl TomlStatusPalette {
    fn apply(self, mut base: StatusPalette) -> StatusPalette {
        if let Some(color) = self.success {
            base.success = color.into();
        }
        if let Some(color) = self.warning {
            base.warning = color.into();
        }
        if let Some(color) = self.error {
            base.error = color.into();
        }
        if let Some(color) = self.info {
            base.info = color.into();
        }
        base
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct TomlFileIconPalette {
    azure: Option<ColorSpec>,
    blue: Option<ColorSpec>,
    cyan: Option<ColorSpec>,
    green: Option<ColorSpec>,
    grey: Option<ColorSpec>,
    orange: Option<ColorSpec>,
    purple: Option<ColorSpec>,
    red: Option<ColorSpec>,
    yellow: Option<ColorSpec>,
}

impl TomlFileIconPalette {
    fn apply(self, mut base: FileIconPalette) -> FileIconPalette {
        if let Some(color) = self.azure {
            base.azure = color.into();
        }
        if let Some(color) = self.blue {
            base.blue = color.into();
        }
        if let Some(color) = self.cyan {
            base.cyan = color.into();
        }
        if let Some(color) = self.green {
            base.green = color.into();
        }
        if let Some(color) = self.grey {
            base.grey = color.into();
        }
        if let Some(color) = self.orange {
            base.orange = color.into();
        }
        if let Some(color) = self.purple {
            base.purple = color.into();
        }
        if let Some(color) = self.red {
            base.red = color.into();
        }
        if let Some(color) = self.yellow {
            base.yellow = color.into();
        }
        base
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct TomlGitStatusPalette {
    modified: Option<ColorSpec>,
    added: Option<ColorSpec>,
    deleted: Option<ColorSpec>,
    renamed: Option<ColorSpec>,
    untracked: Option<ColorSpec>,
    conflicted: Option<ColorSpec>,
}

impl TomlGitStatusPalette {
    fn apply(self, mut base: GitStatusPalette) -> GitStatusPalette {
        if let Some(color) = self.modified {
            base.modified = color.into();
        }
        if let Some(color) = self.added {
            base.added = color.into();
        }
        if let Some(color) = self.deleted {
            base.deleted = color.into();
        }
        if let Some(color) = self.renamed {
            base.renamed = color.into();
        }
        if let Some(color) = self.untracked {
            base.untracked = color.into();
        }
        if let Some(color) = self.conflicted {
            base.conflicted = color.into();
        }
        base
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct TomlDiffPalette {
    context: Option<TomlStyle>,
    added: Option<TomlStyle>,
    removed: Option<TomlStyle>,
    empty: Option<TomlStyle>,
    added_word: Option<TomlStyle>,
    removed_word: Option<TomlStyle>,
    added_marker: Option<TomlStyle>,
    removed_marker: Option<TomlStyle>,
    context_line_number: Option<TomlStyle>,
    added_line_number: Option<TomlStyle>,
    removed_line_number: Option<TomlStyle>,
    context_separator_style: Option<TomlStyle>,
    patch_header: Option<TomlStyle>,
}

impl TomlDiffPalette {
    fn apply(self, mut base: DiffPalette) -> DiffPalette {
        if let Some(style) = self.context {
            base.context = style.apply(base.context);
        }
        if let Some(style) = self.added {
            base.added = style.apply(base.added);
        }
        if let Some(style) = self.removed {
            base.removed = style.apply(base.removed);
        }
        if let Some(style) = self.empty {
            base.empty = style.apply(base.empty);
        }
        if let Some(style) = self.added_word {
            base.added_word = style.apply(base.added_word);
        }
        if let Some(style) = self.removed_word {
            base.removed_word = style.apply(base.removed_word);
        }
        if let Some(style) = self.added_marker {
            base.added_marker = style.apply(base.added_marker);
        }
        if let Some(style) = self.removed_marker {
            base.removed_marker = style.apply(base.removed_marker);
        }
        if let Some(style) = self.context_line_number {
            base.context_line_number = style.apply(base.context_line_number);
        }
        if let Some(style) = self.added_line_number {
            base.added_line_number = style.apply(base.added_line_number);
        }
        if let Some(style) = self.removed_line_number {
            base.removed_line_number = style.apply(base.removed_line_number);
        }
        if let Some(style) = self.context_separator_style {
            base.context_separator_style = style.apply(base.context_separator_style);
        }
        if let Some(style) = self.patch_header {
            base.patch_header = style.apply(base.patch_header);
        }
        base
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct TomlDocumentPalette {
    heading_styles: Option<[TomlStyle; 6]>,
    code_inline: Option<TomlStyle>,
    code_block: Option<TomlStyle>,
    code_block_header: Option<TomlStyle>,
    emphasis: Option<TomlStyle>,
    strong: Option<TomlStyle>,
    strikethrough: Option<TomlStyle>,
    link: Option<TomlStyle>,
    blockquote_bar: Option<TomlStyle>,
    table_border: Option<TomlStyle>,
    table_header: Option<TomlStyle>,
    hr: Option<TomlStyle>,
    list_item: Option<TomlStyle>,
    list_enumeration: Option<TomlStyle>,
    diagram_node_fill_style: Option<TomlStyle>,
    diagram_node_border_style: Option<TomlStyle>,
    diagram_node_label_style: Option<TomlStyle>,
    diagram_edge_style: Option<TomlStyle>,
    diagram_muted_style: Option<TomlStyle>,
}

impl TomlDocumentPalette {
    fn apply(self, mut base: DocumentPalette) -> DocumentPalette {
        if let Some(styles) = self.heading_styles {
            for (i, style) in styles.into_iter().enumerate() {
                base.heading_styles[i] = style.apply(base.heading_styles[i]);
            }
        }
        if let Some(style) = self.code_inline {
            base.code_inline = style.apply(base.code_inline);
        }
        if let Some(style) = self.code_block {
            base.code_block = style.apply(base.code_block);
        }
        if let Some(style) = self.code_block_header {
            base.code_block_header = style.apply(base.code_block_header);
        }
        if let Some(style) = self.emphasis {
            base.emphasis = style.apply(base.emphasis);
        }
        if let Some(style) = self.strong {
            base.strong = style.apply(base.strong);
        }
        if let Some(style) = self.strikethrough {
            base.strikethrough = style.apply(base.strikethrough);
        }
        if let Some(style) = self.link {
            base.link = style.apply(base.link);
        }
        if let Some(style) = self.blockquote_bar {
            base.blockquote_bar = style.apply(base.blockquote_bar);
        }
        if let Some(style) = self.table_border {
            base.table_border = style.apply(base.table_border);
        }
        if let Some(style) = self.table_header {
            base.table_header = style.apply(base.table_header);
        }
        if let Some(style) = self.hr {
            base.hr = style.apply(base.hr);
        }
        if let Some(style) = self.list_item {
            base.list_item = style.apply(base.list_item);
        }
        if let Some(style) = self.list_enumeration {
            base.list_enumeration = style.apply(base.list_enumeration);
        }
        if let Some(style) = self.diagram_node_fill_style {
            base.diagram_node_fill_style = style.apply(base.diagram_node_fill_style);
        }
        if let Some(style) = self.diagram_node_border_style {
            base.diagram_node_border_style = style.apply(base.diagram_node_border_style);
        }
        if let Some(style) = self.diagram_node_label_style {
            base.diagram_node_label_style = style.apply(base.diagram_node_label_style);
        }
        if let Some(style) = self.diagram_edge_style {
            base.diagram_edge_style = style.apply(base.diagram_edge_style);
        }
        if let Some(style) = self.diagram_muted_style {
            base.diagram_muted_style = style.apply(base.diagram_muted_style);
        }
        base
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct TomlSyntaxPalette {
    comment: Option<TomlStyle>,
    keyword: Option<TomlStyle>,
    string: Option<TomlStyle>,
    number: Option<TomlStyle>,
    constant: Option<TomlStyle>,
    function: Option<TomlStyle>,
    builtin: Option<TomlStyle>,
    type_name: Option<TomlStyle>,
    variable: Option<TomlStyle>,
    parameter: Option<TomlStyle>,
    operator: Option<TomlStyle>,
    tag: Option<TomlStyle>,
    attribute: Option<TomlStyle>,
}

impl TomlSyntaxPalette {
    fn apply(self, mut base: SyntaxPalette) -> SyntaxPalette {
        if let Some(style) = self.comment {
            base.comment = style.apply(base.comment);
        }
        if let Some(style) = self.keyword {
            base.keyword = style.apply(base.keyword);
        }
        if let Some(style) = self.string {
            base.string = style.apply(base.string);
        }
        if let Some(style) = self.number {
            base.number = style.apply(base.number);
        }
        if let Some(style) = self.constant {
            base.constant = style.apply(base.constant);
        }
        if let Some(style) = self.function {
            base.function = style.apply(base.function);
        }
        if let Some(style) = self.builtin {
            base.builtin = style.apply(base.builtin);
        }
        if let Some(style) = self.type_name {
            base.type_name = style.apply(base.type_name);
        }
        if let Some(style) = self.variable {
            base.variable = style.apply(base.variable);
        }
        if let Some(style) = self.parameter {
            base.parameter = style.apply(base.parameter);
        }
        if let Some(style) = self.operator {
            base.operator = style.apply(base.operator);
        }
        if let Some(style) = self.tag {
            base.tag = style.apply(base.tag);
        }
        if let Some(style) = self.attribute {
            base.attribute = style.apply(base.attribute);
        }
        base
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum TomlCaretShape {
    #[default]
    Block,
    Bar,
    Underline,
    TerminalDefault,
}

impl From<TomlCaretShape> for CaretShape {
    fn from(value: TomlCaretShape) -> Self {
        match value {
            TomlCaretShape::Block => Self::Block,
            TomlCaretShape::Bar => Self::Bar,
            TomlCaretShape::Underline => Self::Underline,
            TomlCaretShape::TerminalDefault => Self::TerminalDefault,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct TomlCaretPalette {
    shape: Option<TomlCaretShape>,
    color: Option<ColorSpec>,
    blinking: Option<bool>,
}

impl TomlCaretPalette {
    fn apply(self, mut base: CaretPalette) -> CaretPalette {
        if let Some(shape) = self.shape {
            base.shape = shape.into();
        }
        if let Some(color) = self.color {
            base.color = Some(color.into());
        }
        if let Some(blinking) = self.blinking {
            base.blinking = blinking;
        }
        base
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct TomlInputPalette {
    focus: Option<TomlStyle>,
}

impl TomlInputPalette {
    fn apply(self, mut base: InputPalette) -> InputPalette {
        if let Some(style) = self.focus {
            base.focus = style.apply(base.focus);
        }
        base
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct TomlTextAreaPalette {
    focus: Option<TomlStyle>,
}

impl TomlTextAreaPalette {
    fn apply(self, mut base: TextAreaPalette) -> TextAreaPalette {
        if let Some(style) = self.focus {
            base.focus = style.apply(base.focus);
        }
        base
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct TomlDocumentViewPalette {
    focus: Option<TomlStyle>,
}

impl TomlDocumentViewPalette {
    fn apply(self, mut base: DocumentViewPalette) -> DocumentViewPalette {
        if let Some(style) = self.focus {
            base.focus = style.apply(base.focus);
        }
        base
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct TomlHexAreaPalette {
    focus: Option<TomlStyle>,
    cursor: Option<TomlStyle>,
}

impl TomlHexAreaPalette {
    fn apply(self, mut base: HexAreaPalette) -> HexAreaPalette {
        if let Some(style) = self.focus {
            base.focus = style.apply(base.focus);
        }
        if let Some(style) = self.cursor {
            base.cursor = style.apply(base.cursor);
        }
        base
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct TomlAnsiSlots(TerminalAnsiPalette);

impl<'de> Deserialize<'de> for TomlAnsiSlots {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let slots = std::collections::BTreeMap::<String, ColorSpec>::deserialize(deserializer)?;
        let mut palette = TerminalAnsiPalette::default();
        for (index, color) in slots {
            let slot = index
                .parse::<usize>()
                .ok()
                .filter(|&slot| slot.to_string() == index)
                .and_then(|slot| palette.0.get_mut(slot))
                .ok_or_else(|| {
                    serde::de::Error::custom(format!(
                        "invalid ANSI slot {index}; expected 0 through 15"
                    ))
                })?;
            *slot = Some(color.into());
        }
        Ok(Self(palette))
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct TomlTerminalPalette {
    focus: Option<TomlStyle>,
    ansi: Option<TomlAnsiSlots>,
}

impl TomlTerminalPalette {
    fn apply(self, mut base: TerminalPalette) -> TerminalPalette {
        if let Some(style) = self.focus {
            base.focus = style.apply(base.focus);
        }
        base
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct TomlScrollbarPalette {
    track: Option<ColorSpec>,
    thumb: Option<ColorSpec>,
    thumb_focus: Option<ColorSpec>,
}

impl TomlScrollbarPalette {
    fn apply(self, mut base: ScrollbarPalette) -> ScrollbarPalette {
        if let Some(color) = self.track {
            base.track = Some(color.into());
        }
        if let Some(color) = self.thumb {
            base.thumb = color.into();
        }
        if let Some(color) = self.thumb_focus {
            base.thumb_focus = Some(color.into());
        }
        base
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct TomlSplitterPalette {
    hover: Option<ColorSpec>,
    active: Option<ColorSpec>,
}

impl TomlSplitterPalette {
    fn apply(self, mut base: SplitterPalette) -> SplitterPalette {
        if let Some(color) = self.hover {
            base.hover = color.into();
        }
        if let Some(color) = self.active {
            base.active = color.into();
        }
        base
    }
}

/// Raw terminal palette used to derive a complete semantic [`Theme`] in TOML.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TomlPalette {
    background: ColorSpec,
    foreground: ColorSpec,
    accent: Option<ColorSpec>,
    cursor: Option<ColorSpec>,
    selection: Option<ColorSpec>,
    selection_foreground: Option<ColorSpec>,
    border: Option<ColorSpec>,
    muted: Option<ColorSpec>,
    ansi: Option<Vec<ColorSpec>>,
}

impl TomlPalette {
    fn into_theme(self) -> crate::Result<Theme> {
        let background: Color = self.background.into();
        let foreground: Color = self.foreground.into();
        let ansi: Option<[Color; 16]> = match self.ansi {
            Some(slots) => {
                if slots.len() != 16 {
                    return Err(theme_reload_error(format!(
                        "[palette].ansi must contain exactly 16 colors, got {}",
                        slots.len()
                    )));
                }
                let mut resolved = [Color::Reset; 16];
                for (slot, spec) in resolved.iter_mut().zip(slots) {
                    *slot = spec.into();
                }
                Some(resolved)
            }
            None => None,
        };

        let accent = self
            .accent
            .map(Color::from)
            .or_else(|| ansi.map(|slots| slots[4]))
            .unwrap_or_else(|| {
                if background.is_dark() {
                    Color::hex_u24(0x7DCFFF)
                } else {
                    Color::hex_u24(0x2563EB)
                }
            });

        let mut palette = ThemePalette::new(foreground, background, accent);
        if let Some(slots) = ansi {
            palette = palette
                .error(slots[1])
                .success(slots[2])
                .warning(slots[3])
                .info(slots[4]);
        }
        if let Some(border) = self.border {
            palette = palette.border(border.into());
        }
        if let Some(muted) = self.muted {
            palette = palette.muted(muted.into());
        }
        if let Some(cursor) = self.cursor {
            palette = palette.caret_color(Color::from(cursor));
        }

        let mut theme = palette.into_theme();
        if let Some(slots) = ansi {
            theme.file_icons.blue = slots[4];
            theme.file_icons.purple = slots[5];
            theme.file_icons.cyan = slots[6];
            theme = theme.with_extension(TerminalAnsiPalette(slots.map(Some)));
        }
        if let Some(selection) = self.selection {
            let selection_bg: Color = selection.into();
            let selection_fg = self
                .selection_foreground
                .map(Color::from)
                .unwrap_or_else(|| readable_text_color(Some(foreground), selection_bg));
            let style = Style::new().fg(selection_fg).bg(selection_bg);
            theme.selection = style;
            theme.text_selection = style;
        }

        Ok(theme)
    }
}

/// TOML overlay definition for theme reload.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct TomlTheme {
    extends: Option<String>,
    palette: Option<TomlPalette>,

    primary: Option<TomlStyle>,
    accent: Option<TomlStyle>,
    selection: Option<TomlStyle>,
    text_selection: Option<TomlStyle>,
    focus: Option<TomlStyle>,
    focus_decoration: Option<bool>,
    hover: Option<TomlStyle>,
    border: Option<TomlStyle>,
    muted: Option<TomlStyle>,
    caret: Option<TomlCaretPalette>,

    surface: Option<TomlSurfacePalette>,
    status: Option<TomlStatusPalette>,
    border_active: Option<ColorSpec>,

    file_icons: Option<TomlFileIconPalette>,
    git_status: Option<TomlGitStatusPalette>,
    diff: Option<TomlDiffPalette>,
    document: Option<TomlDocumentPalette>,
    syntax: Option<TomlSyntaxPalette>,
    input: Option<TomlInputPalette>,
    text_area: Option<TomlTextAreaPalette>,
    document_view: Option<TomlDocumentViewPalette>,
    hex_area: Option<TomlHexAreaPalette>,
    terminal: Option<TomlTerminalPalette>,
    scrollbar: Option<TomlScrollbarPalette>,
    splitter: Option<TomlSplitterPalette>,
}

impl TomlTheme {
    /// Convert a TOML theme overlay into a concrete [`Theme`].
    ///
    /// Precedence: explicit fields in TOML > `[palette]` or `extends` preset > `fallback`.
    #[cfg(test)]
    fn into_theme(self, fallback: Theme) -> crate::Result<Theme> {
        self.resolve(fallback, |_| None)
    }

    fn resolve(
        self,
        fallback: Theme,
        app_preset: impl FnOnce(&str) -> Option<Theme>,
    ) -> crate::Result<Theme> {
        if self.extends.is_some() && self.palette.is_some() {
            return Err(theme_reload_error(
                "theme cannot specify both `extends` and `[palette]`",
            ));
        }

        let mut theme = if let Some(palette) = self.palette {
            palette.into_theme()?
        } else if let Some(extends) = self.extends.as_deref() {
            app_preset(extends)
                .or_else(|| preset_by_name(extends))
                .ok_or_else(|| {
                    theme_reload_error(format!(
                        "unknown theme preset `{extends}`; supported presets: {}",
                        supported_preset_names_list()
                    ))
                })?
        } else {
            fallback
        };

        if let Some(style) = self.primary {
            theme.primary = style.apply(theme.primary);
        }
        if let Some(style) = self.accent {
            theme.accent = style.apply(theme.accent);
        }
        if let Some(style) = self.selection {
            theme.selection = style.apply(theme.selection);
        }
        if let Some(style) = self.text_selection {
            theme.text_selection = style.apply(theme.text_selection);
        }
        if let Some(style) = self.focus {
            theme.focus = style.apply(theme.focus);
        }
        if let Some(focus_decoration) = self.focus_decoration {
            theme.focus_decoration = focus_decoration;
        }
        if let Some(style) = self.hover {
            theme.hover = style.apply(theme.hover);
        }
        if let Some(style) = self.border {
            theme.border = style.apply(theme.border);
        }
        if let Some(style) = self.muted {
            theme.muted = style.apply(theme.muted);
        }
        if let Some(caret) = self.caret {
            theme.caret = caret.apply(theme.caret);
        }

        if let Some(surface) = self.surface {
            theme.surface = surface.apply(theme.surface);
        }
        if let Some(status) = self.status {
            theme.status = status.apply(theme.status);
        }
        if let Some(color) = self.border_active {
            theme.border_active = color.into();
        }

        if let Some(file_icons) = self.file_icons {
            theme.file_icons = file_icons.apply(theme.file_icons);
        }
        if let Some(git_status) = self.git_status {
            theme.git_status = git_status.apply(theme.git_status);
        }
        if let Some(diff) = self.diff {
            theme.diff = diff.apply(theme.diff);
        }
        if let Some(document) = self.document {
            theme.document = document.apply(theme.document);
        }
        if let Some(syntax) = self.syntax {
            theme.syntax = syntax.apply(theme.syntax);
        }
        if let Some(input) = self.input {
            theme.input = input.apply(theme.input);
        }
        if let Some(text_area) = self.text_area {
            theme.text_area = text_area.apply(theme.text_area);
        }
        if let Some(document_view) = self.document_view {
            theme.document_view = document_view.apply(theme.document_view);
        }
        if let Some(hex_area) = self.hex_area {
            theme.hex_area = hex_area.apply(theme.hex_area);
        }
        if let Some(terminal) = self.terminal {
            theme.terminal = terminal.apply(theme.terminal);
            if let Some(slots) = terminal.ansi {
                let mut palette = theme
                    .extension::<TerminalAnsiPalette>()
                    .copied()
                    .unwrap_or_default();
                for (inherited, color) in palette.0.iter_mut().zip(slots.0.0) {
                    *inherited = color.or(*inherited);
                }
                theme = theme.with_extension(palette);
            }
        }
        if let Some(scrollbar) = self.scrollbar {
            theme.scrollbar = scrollbar.apply(theme.scrollbar);
        }
        if let Some(splitter) = self.splitter {
            theme.splitter = splitter.apply(theme.splitter);
        }

        Ok(theme)
    }
}

/// Load a theme from TOML and overlay it on the provided fallback.
pub fn load_theme_from_toml(path: &Path, fallback: Theme) -> crate::Result<Theme> {
    let text = std::fs::read_to_string(path)?;
    let table =
        toml::from_str::<toml::Table>(&text).map_err(|err| theme_reload_error(err.to_string()));
    table
        .and_then(|table| resolve_theme_table(table, fallback, |_| None))
        .map_err(|err| theme_reload_error(format!("theme TOML `{}`: {err}", path.display())))
}

/// Resolve a theme table after the application removes its own configuration keys.
/// The preset resolver can add application-specific presets.
pub fn resolve_theme_table(
    mut table: toml::Table,
    fallback: Theme,
    app_preset: impl FnOnce(&str) -> Option<Theme>,
) -> crate::Result<Theme> {
    expand_theme_colors(&mut table)?;
    toml::Value::Table(table)
        .try_into::<TomlTheme>()
        .map_err(|err| theme_reload_error(err.to_string()))?
        .resolve(fallback, app_preset)
}

/// Expand `$name` references against the optional theme `[colors]` table.
/// Call before removing app-specific keys if they also use named colors.
pub fn expand_theme_colors(table: &mut toml::Table) -> crate::Result<()> {
    let colors = table
        .remove("colors")
        .map(|colors| {
            colors
                .try_into::<std::collections::BTreeMap<String, String>>()
                .map_err(|err| theme_reload_error(format!("[colors]: {err}")))
        })
        .transpose()?
        .unwrap_or_default();
    for (name, literal) in &colors {
        literal.parse::<PaintSpec>().map_err(|error| {
            theme_reload_error(format!("invalid color `colors.{name}`: {error}"))
        })?;
    }
    for (key, value) in table.iter_mut() {
        if key != "extends" {
            resolve_color_references(value, &colors)?;
        }
    }
    Ok(())
}

fn resolve_color_references(
    value: &mut toml::Value,
    colors: &std::collections::BTreeMap<String, String>,
) -> crate::Result<()> {
    match value {
        toml::Value::String(value) => {
            if let Some(name) = value.strip_prefix('$') {
                *value = colors
                    .get(name)
                    .cloned()
                    .ok_or_else(|| theme_reload_error(format!("unknown theme color `{name}`")))?;
            }
        }
        toml::Value::Array(values) => {
            for value in values {
                resolve_color_references(value, colors)?;
            }
        }
        toml::Value::Table(table) => {
            for (key, value) in table.iter_mut() {
                if key != "extends" {
                    resolve_color_references(value, colors)?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

/// Parse a solid theme color using the same syntax as TOML palette fields.
pub fn parse_theme_color(value: &str) -> crate::Result<Color> {
    value.parse::<ColorSpec>().map(Color::from)
}

const WATCH_DEBOUNCE: Duration = Duration::from_millis(50);
const TRANSIENT_MISSING_GRACE: Duration = Duration::from_millis(250);
const MAX_SYMLINK_HOPS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DirIdentity {
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
}

fn dir_identity(path: &Path) -> Option<DirIdentity> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_dir() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some(DirIdentity {
            dev: meta.dev(),
            ino: meta.ino(),
        })
    }
    #[cfg(not(unix))]
    {
        Some(DirIdentity {})
    }
}

/// Directories to watch and the exact paths/entry names inside them that matter for `path`.
#[derive(Debug, Default)]
struct WatchPlan {
    dirs: Vec<PathBuf>,
    targets: HashSet<PathBuf>,
}

impl WatchPlan {
    fn for_path(path: &Path) -> Self {
        let mut plan = Self::default();
        let mut seen = HashSet::new();
        plan.follow(&mut seen, path, 0);
        plan
    }

    /// Watch `path`, resolving symlinks from left to right, including the final component.
    ///
    /// `read_link` on the whole path follows ancestor symlinks in the kernel, so a
    /// theme file that is itself a symlink (`generation/theme/app.toml -> /store/.../app.toml`
    /// under `state/current -> generation`) would skip `current`. Walking components
    /// in order records each link before following it. Replacing `current` notifies
    /// the directory that contains that link.
    fn follow(&mut self, seen: &mut HashSet<PathBuf>, path: &Path, hops: usize) {
        if hops > MAX_SYMLINK_HOPS {
            return;
        }
        let path = normalize_lexical(path);
        if path.as_os_str().is_empty() || !seen.insert(path.clone()) {
            return;
        }

        // The entry itself, plus its parent, so a directory swap of that parent is visible.
        self.record_entry(&path);
        if let Some(parent) = non_empty_parent(&path) {
            self.record_entry(parent);
        }

        let mut prefix = PathBuf::new();
        let components: Vec<std::path::Component<'_>> = path.components().collect();
        for (index, component) in components.iter().enumerate() {
            prefix.push(component.as_os_str());
            if !matches!(component, std::path::Component::Normal(_)) {
                continue;
            }
            let Ok(link_target) = std::fs::read_link(&prefix) else {
                continue;
            };
            self.record_entry(&prefix);
            let mut resolved = resolve_link_target(&prefix, &link_target);
            for rest in components.iter().skip(index + 1) {
                resolved.push(rest.as_os_str());
            }
            self.follow(seen, &resolved, hops + 1);
            return;
        }
    }

    fn record_entry(&mut self, entry: &Path) {
        self.targets.insert(entry.to_path_buf());
        if let Some(parent) = non_empty_parent(entry)
            && !self.dirs.iter().any(|existing| existing == parent)
        {
            self.dirs.push(parent.to_path_buf());
        }
    }

    fn matches_event(&self, event: &notify::Event) -> bool {
        event.paths.iter().any(|event_path| {
            if self.targets.contains(event_path) {
                return true;
            }
            let Some(event_name) = event_path.file_name() else {
                return false;
            };
            let event_parent = non_empty_parent(event_path);
            self.targets.iter().any(|target| {
                target.file_name() == Some(event_name)
                    && match (event_parent, non_empty_parent(target)) {
                        (Some(left), Some(right)) => {
                            left == right || left.file_name() == right.file_name()
                        }
                        _ => true,
                    }
            })
        })
    }
}

fn non_empty_parent(path: &Path) -> Option<&Path> {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
}

fn resolve_link_target(link_path: &Path, target: &Path) -> PathBuf {
    if target.is_absolute() {
        target.to_path_buf()
    } else if let Some(parent) = non_empty_parent(link_path) {
        parent.join(target)
    } else {
        target.to_path_buf()
    }
}

/// Collapse `.` and `..` without resolving symlinks, so a joined link target such as
/// `themes/../state/current` is watched as `state/current`.
fn normalize_lexical(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => match out.components().next_back() {
                Some(Component::Normal(_)) => {
                    out.pop();
                }
                _ => out.push(component),
            },
            other => out.push(other),
        }
    }
    out
}

fn is_relevant_kind(kind: &EventKind) -> bool {
    matches!(
        kind,
        EventKind::Any
            | EventKind::Modify(ModifyKind::Any)
            | EventKind::Modify(ModifyKind::Data(DataChange::Any))
            | EventKind::Modify(ModifyKind::Data(_))
            | EventKind::Modify(ModifyKind::Name(_))
            | EventKind::Create(CreateKind::Any)
            | EventKind::Create(_)
            | EventKind::Remove(RemoveKind::Any)
            | EventKind::Remove(_)
    )
}

fn is_transient_incomplete_file(path: &Path) -> bool {
    match std::fs::metadata(path) {
        Ok(meta) => meta.is_file() && meta.len() == 0,
        Err(err) => err.kind() == std::io::ErrorKind::NotFound,
    }
}

type ThemeFileLoader = dyn Fn(&Path) -> crate::Result<Theme>;

/// File watcher that emits updated [`Theme`] values on relevant file changes.
///
/// Handles in-place writes, atomic replacements, symlink target changes, parent directory
/// swaps, and replacement of a symlinked ancestor directory. Ancestor links are recorded
/// even when the theme file is also a symlink. Coalesces bursts of filesystem events with
/// a trailing-edge debounce, re-establishes watches when symlink chains or parent
/// directories change, and tolerates brief missing/empty states during incomplete updates.
pub struct ThemeWatcher {
    watcher: RefCell<notify::RecommendedWatcher>,
    watched_dirs: RefCell<HashMap<PathBuf, Option<DirIdentity>>>,
    watch_plan: RefCell<WatchPlan>,
    event_rx: Receiver<notify::Result<notify::Event>>,
    path: PathBuf,
    load: Box<ThemeFileLoader>,
    pending_reload_at: Cell<Option<Instant>>,
    transient_since: Cell<Option<Instant>>,
    pending_themes: RefCell<VecDeque<Theme>>,
    pending_errors: RefCell<VecDeque<String>>,
}

impl ThemeWatcher {
    /// The theme file this watcher reloads.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Start watching a TOML theme file.
    pub fn new(path: impl Into<PathBuf>, base: Theme) -> crate::Result<Self> {
        Self::with_loader(path, move |path| load_theme_from_toml(path, base.clone()))
    }

    /// Watch a theme file using the same loader the application uses at startup.
    pub fn with_loader(
        path: impl Into<PathBuf>,
        load: impl Fn(&Path) -> crate::Result<Theme> + 'static,
    ) -> crate::Result<Self> {
        let path = path.into();
        let primary_dir = non_empty_parent(&path)
            .map(Path::to_path_buf)
            .unwrap_or_else(|| path.clone());

        let (event_tx, event_rx) = mpsc::channel();
        let mut watcher = notify::recommended_watcher(event_tx).map_err(|err| {
            theme_reload_error(format!("failed to initialize theme watcher: {err}"))
        })?;

        watcher
            .watch(&primary_dir, RecursiveMode::NonRecursive)
            .map_err(|err| {
                theme_reload_error(format!(
                    "failed to watch `{}` for theme reload: {err}",
                    primary_dir.display()
                ))
            })?;

        let mut watched_dirs = HashMap::new();
        watched_dirs.insert(primary_dir, dir_identity(path.parent().unwrap_or(&path)));

        let theme_watcher = Self {
            watcher: RefCell::new(watcher),
            watched_dirs: RefCell::new(watched_dirs),
            watch_plan: RefCell::new(WatchPlan::for_path(&path)),
            event_rx,
            path,
            load: Box::new(load),
            pending_reload_at: Cell::new(None),
            transient_since: Cell::new(None),
            pending_themes: RefCell::new(VecDeque::new()),
            pending_errors: RefCell::new(VecDeque::new()),
        };
        theme_watcher.refresh_watches(false);
        Ok(theme_watcher)
    }

    fn refresh_watches(&self, force_rebind: bool) {
        let plan = WatchPlan::for_path(&self.path);
        let desired_set: HashSet<PathBuf> = plan.dirs.iter().cloned().collect();
        let mut watcher = self.watcher.borrow_mut();
        let mut watched = self.watched_dirs.borrow_mut();

        let stale: Vec<PathBuf> = watched
            .keys()
            .filter(|dir| !desired_set.contains(*dir))
            .cloned()
            .collect();
        for dir in stale {
            let _ = watcher.unwatch(&dir);
            watched.remove(&dir);
        }

        for dir in &plan.dirs {
            let Some(current_id) = dir_identity(dir) else {
                continue;
            };
            let needs_watch = match watched.get(dir) {
                None => true,
                Some(previous_id) => force_rebind || *previous_id != Some(current_id),
            };
            if needs_watch {
                if watched.contains_key(dir) {
                    let _ = watcher.unwatch(dir);
                }
                if watcher.watch(dir, RecursiveMode::NonRecursive).is_ok() {
                    watched.insert(dir.clone(), Some(current_id));
                }
            }
        }

        *self.watch_plan.borrow_mut() = plan;
    }

    fn drain_events(&self) {
        let mut matched_any = false;
        let mut structural_change = false;
        while let Ok(event_result) = self.event_rx.try_recv() {
            let event = match event_result {
                Ok(event) => event,
                Err(err) => {
                    crate::debug::internal_log!("[tui-lipan] theme-reload watcher error: {err}");
                    self.pending_errors
                        .borrow_mut()
                        .push_back(format!("theme watcher error: {err}"));
                    continue;
                }
            };

            if !is_relevant_kind(&event.kind) || !self.watch_plan.borrow().matches_event(&event) {
                continue;
            }

            matched_any = true;
            if matches!(
                event.kind,
                EventKind::Modify(ModifyKind::Name(_))
                    | EventKind::Create(_)
                    | EventKind::Remove(_)
            ) {
                structural_change = true;
            }
        }

        let now = Instant::now();
        if matched_any {
            if structural_change {
                self.refresh_watches(true);
            }
            self.pending_reload_at.set(Some(now + WATCH_DEBOUNCE));
            self.transient_since.set(None);
        }

        let Some(due_at) = self.pending_reload_at.get() else {
            return;
        };
        if now < due_at {
            return;
        }

        self.refresh_watches(false);

        if is_transient_incomplete_file(&self.path) {
            let started = self.transient_since.get().unwrap_or(now);
            self.transient_since.set(Some(started));
            if now.duration_since(started) < TRANSIENT_MISSING_GRACE {
                self.pending_reload_at.set(Some(now + WATCH_DEBOUNCE));
                return;
            }
        }

        self.pending_reload_at.set(None);
        self.transient_since.set(None);

        match (self.load)(&self.path) {
            Ok(theme) => {
                self.pending_themes.borrow_mut().push_back(theme);
            }
            Err(err) => {
                crate::debug::internal_log!(
                    "[tui-lipan] theme-reload parse error for `{}`: {err}",
                    self.path.display()
                );
                self.pending_errors.borrow_mut().push_back(format!(
                    "theme parse error for `{}`: {err}",
                    self.path.display()
                ));
            }
        }
    }

    /// Try receiving a non-fatal watcher/parse error message without blocking.
    pub fn try_recv_error(&self) -> Option<String> {
        self.drain_events();
        self.pending_errors.borrow_mut().pop_front()
    }

    /// Try receiving the latest reloaded theme without blocking.
    pub fn try_recv(&self) -> Option<Theme> {
        self.drain_events();
        self.pending_themes.borrow_mut().pop_front()
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::thread;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use super::*;

    fn unique_temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system time should be after unix epoch")
            .as_nanos();
        std::env::temp_dir().join(format!("tui-lipan-{name}-{}-{nanos}", std::process::id()))
    }

    #[test]
    fn named_colors_and_ansi_slots_overlay_a_custom_base() {
        let table = toml::from_str(
            r##"
            extends = "app"
            [colors]
            ink = "#345678"
            [accent]
            fg = "$ink"
            [terminal.ansi]
            "4" = "$ink"
        "##,
        )
        .unwrap();
        let inherited = Color::Rgb(1, 2, 3);
        let mut ansi = TerminalAnsiPalette::default();
        ansi.0[1] = Some(inherited);
        let theme = resolve_theme_table(table, Theme::lipan(), |name| {
            (name == "app").then(|| Theme::nord().with_extension(ansi))
        })
        .unwrap();
        let ansi = theme.extension::<TerminalAnsiPalette>().unwrap();
        assert_eq!(ansi.0[1], Some(inherited));
        assert_eq!(ansi.0[4], Some(Color::Rgb(52, 86, 120)));
        assert_eq!(theme.accent.resolved_fg(), Some(Color::Rgb(52, 86, 120)));
    }

    #[test]
    fn theme_files_identify_unknown_nested_keys() {
        let table = toml::from_str("[status]\nsucess = 'green'").unwrap();
        let error = resolve_theme_table(table, Theme::lipan(), |_| None).unwrap_err();
        let error = error.to_string();
        assert!(
            error.contains("status") && error.contains("sucess"),
            "{error}"
        );
    }

    #[test]
    fn color_spec_parses_hex_and_named() {
        assert_eq!(
            ColorSpec::from_str("#F80").expect("hex should parse"),
            ColorSpec(Color::Rgb(0xFF, 0x88, 0x00))
        );
        assert_eq!(
            ColorSpec::from_str("light cyan").expect("named should parse"),
            ColorSpec(Color::LightCyan)
        );
        assert_eq!(
            ColorSpec::from_str("dark_gray").expect("underscored name should parse"),
            ColorSpec(Color::DarkGray)
        );
    }

    #[test]
    fn color_spec_parses_indexed_and_rgb_forms() {
        assert_eq!(
            ColorSpec::from_str("indexed(42)").expect("indexed should parse"),
            ColorSpec(Color::Indexed(42))
        );
        assert_eq!(
            ColorSpec::from_str("rgb(1, 2, 3)").expect("rgb should parse"),
            ColorSpec(Color::Rgb(1, 2, 3))
        );
    }

    #[test]
    fn color_spec_rejects_invalid_values() {
        let err = ColorSpec::from_str("nope").expect_err("invalid color should fail");
        let message = err.to_string();
        assert!(
            message.contains("invalid color"),
            "expected invalid color message, got: {message}"
        );
    }

    #[test]
    fn paint_spec_parses_rgba_hex_and_function_forms() {
        assert_eq!(
            PaintSpec::from_str("#01020380").expect("rgba hex should parse"),
            PaintSpec(Paint::Alpha {
                color: Color::Rgb(1, 2, 3),
                alpha: 0x80,
            })
        );
        assert_eq!(
            PaintSpec::from_str("rgba(1, 2, 3, 128)").expect("integer alpha should parse"),
            PaintSpec(Paint::Alpha {
                color: Color::Rgb(1, 2, 3),
                alpha: 128,
            })
        );
        assert_eq!(
            PaintSpec::from_str("rgba(1, 2, 3, 0.5)").expect("float alpha should parse"),
            PaintSpec(Paint::Alpha {
                color: Color::Rgb(1, 2, 3),
                alpha: 128,
            })
        );
        assert_eq!(
            PaintSpec::from_str("blue").expect("named color should parse as solid paint"),
            PaintSpec(Paint::Solid(Color::Blue))
        );
    }

    #[test]
    fn paint_spec_rejects_invalid_alpha() {
        for value in [
            "rgba(1, 2, 3, 300)",
            "rgba(1, 2, 3, 1.5)",
            "rgba(1, 2, 3, nope)",
        ] {
            let err = PaintSpec::from_str(value).expect_err("invalid alpha should fail");
            let message = err.to_string();
            assert!(
                message.contains("alpha"),
                "expected alpha-specific error for {value}, got: {message}"
            );
        }
    }

    #[test]
    fn color_spec_rejects_alpha_with_clear_message() {
        let err = ColorSpec::from_str("#11223344").expect_err("alpha color should fail");
        let message = err.to_string();
        assert!(
            message.contains("paint-capable style fields"),
            "expected paint-capable field guidance, got: {message}"
        );

        let err = ColorSpec::from_str("rgba(1, 2, 3, 0.5)").expect_err("rgba color should fail");
        let message = err.to_string();
        assert!(
            message.contains("paint-capable style fields"),
            "expected rgba guidance, got: {message}"
        );
    }

    #[test]
    fn toml_theme_explicit_fields_override_extends_and_fallback() {
        let fallback = Theme::ansi();
        let overlay = toml::from_str::<TomlTheme>(
            r##"
extends = "dracula"
border_active = "#112233"
focus_decoration = false

[primary]
fg = "#010203"
"##,
        )
        .expect("theme TOML should parse");

        let theme = overlay
            .into_theme(fallback)
            .expect("overlay should succeed");

        assert_eq!(
            theme.primary.fg,
            Some(Paint::Solid(Color::Rgb(0x01, 0x02, 0x03)))
        );
        assert_eq!(theme.primary.bg, Theme::dracula().primary.bg);
        assert_eq!(theme.border_active, Color::Rgb(0x11, 0x22, 0x33));
        assert!(!theme.focus_decoration);
    }

    #[test]
    fn toml_theme_caret_overrides_shape_and_color() {
        let overlay = toml::from_str::<TomlTheme>(
            r##"
[caret]
shape = "underline"
color = "#112233"
"##,
        )
        .expect("theme TOML should parse");

        let theme = overlay
            .into_theme(Theme::default())
            .expect("overlay should succeed");

        assert_eq!(theme.caret.shape, crate::style::CaretShape::Underline);
        assert_eq!(theme.caret.color, Some(Color::Rgb(0x11, 0x22, 0x33)));
        assert!(!theme.caret.blinking, "blink defaults to steady");
    }

    #[test]
    fn toml_theme_caret_overrides_blinking() {
        let overlay = toml::from_str::<TomlTheme>(
            r##"
[caret]
shape = "bar"
blinking = true
"##,
        )
        .expect("theme TOML should parse");

        let theme = overlay
            .into_theme(Theme::default())
            .expect("overlay should succeed");

        assert_eq!(theme.caret.shape, crate::style::CaretShape::Bar);
        assert!(theme.caret.blinking);
    }

    #[test]
    fn toml_theme_caret_accepts_terminal_default_shape() {
        let overlay = toml::from_str::<TomlTheme>(
            r##"
[caret]
shape = "terminal_default"
"##,
        )
        .expect("theme TOML should parse");

        let theme = overlay
            .into_theme(Theme::default())
            .expect("overlay should succeed");

        assert_eq!(theme.caret.shape, crate::style::CaretShape::TerminalDefault);
    }

    #[test]
    fn toml_theme_caret_omitting_blinking_keeps_the_base_value() {
        let overlay = toml::from_str::<TomlTheme>(
            r##"
[caret]
shape = "bar"
"##,
        )
        .expect("theme TOML should parse");

        let theme = overlay
            .into_theme(Theme::default().caret_blinking(true))
            .expect("overlay should succeed");

        assert!(theme.caret.blinking);
    }

    #[test]
    fn toml_theme_without_extends_uses_fallback() {
        let fallback = Theme::nord();
        let overlay = toml::from_str::<TomlTheme>(
            r##"
[status]
success = "#ABCDEF"
"##,
        )
        .expect("theme TOML should parse");

        let theme = overlay
            .into_theme(fallback.clone())
            .expect("overlay should succeed");
        assert_eq!(theme.primary, fallback.primary);
        assert_eq!(theme.status.success, Color::Rgb(0xAB, 0xCD, 0xEF));
    }

    #[test]
    fn toml_theme_parses_multiline_inline_tables() {
        let overlay = toml::from_str::<TomlTheme>(
            r##"
primary = {
    fg = "#010203",
    bg = "#040506",
    bold = true,
}
"##,
        )
        .expect("TOML 1.1 multiline inline table should parse");

        let theme = overlay
            .into_theme(Theme::default())
            .expect("overlay should succeed");
        assert_eq!(
            theme.primary.fg,
            Some(Paint::Solid(Color::Rgb(0x01, 0x02, 0x03)))
        );
        assert_eq!(
            theme.primary.bg,
            Some(Paint::Solid(Color::Rgb(0x04, 0x05, 0x06)))
        );
        assert_eq!(theme.primary.bold, Some(true));
    }

    #[test]
    fn toml_theme_document_overrides_apply_diagram_styles() {
        let overlay = toml::from_str::<TomlTheme>(
            r##"
[document.diagram_node_fill_style]
bg = "#101112"

[document.diagram_node_border_style]
fg = "#202122"

[document.diagram_node_label_style]
fg = "#303132"
bold = true

[document.diagram_edge_style]
fg = "#404142"
dim = true
"##,
        )
        .expect("theme TOML should parse");

        let theme = overlay
            .into_theme(Theme::default())
            .expect("overlay should succeed");

        assert_eq!(
            theme.document.diagram_node_fill_style.bg,
            Some(Paint::Solid(Color::Rgb(0x10, 0x11, 0x12)))
        );
        assert_eq!(
            theme.document.diagram_node_border_style.fg,
            Some(Paint::Solid(Color::Rgb(0x20, 0x21, 0x22)))
        );
        assert_eq!(
            theme.document.diagram_node_label_style.fg,
            Some(Paint::Solid(Color::Rgb(0x30, 0x31, 0x32)))
        );
        assert_eq!(theme.document.diagram_node_label_style.bold, Some(true));
        assert_eq!(
            theme.document.diagram_edge_style.fg,
            Some(Paint::Solid(Color::Rgb(0x40, 0x41, 0x42)))
        );
        assert_eq!(theme.document.diagram_edge_style.dim, Some(true));
    }

    #[test]
    fn toml_style_overlay_preserves_alpha_paint() {
        let overlay = toml::from_str::<TomlTheme>(
            r##"
[primary]
bg = "#101015CC"

[selection]
fg = "rgba(250, 240, 230, 0.5)"

[text_selection]
bg = "#20304080"
"##,
        )
        .expect("theme TOML should parse");

        let theme = overlay
            .into_theme(Theme::default())
            .expect("overlay should succeed");

        assert_eq!(
            theme.primary.bg,
            Some(Paint::Alpha {
                color: Color::Rgb(0x10, 0x10, 0x15),
                alpha: 0xCC,
            })
        );
        assert_eq!(
            theme.selection.fg,
            Some(Paint::Alpha {
                color: Color::Rgb(250, 240, 230),
                alpha: 128,
            })
        );
        assert_eq!(
            theme.text_selection.bg,
            Some(Paint::Alpha {
                color: Color::Rgb(0x20, 0x30, 0x40),
                alpha: 0x80,
            })
        );
    }

    #[test]
    fn color_only_palette_fields_reject_alpha() {
        let err = toml::from_str::<TomlTheme>(
            r##"
[status]
success = "#11223344"
"##,
        )
        .expect_err("color-only palette alpha should fail");
        let message = err.to_string();
        assert!(
            message.contains("paint-capable style fields"),
            "expected color-only alpha guidance, got: {message}"
        );
    }

    #[test]
    fn toml_theme_unknown_extends_lists_supported_presets() {
        let overlay =
            toml::from_str::<TomlTheme>(r#"extends = "unknown""#).expect("theme TOML should parse");
        let err = overlay
            .into_theme(Theme::default())
            .expect_err("unknown extends should fail");
        let message = err.to_string();

        assert!(
            message.contains("supported presets"),
            "expected supported presets in error, got: {message}"
        );
        assert!(
            message.contains("one_dark")
                && message.contains("catppuccin")
                && message.contains("ansi"),
            "expected preset list in error, got: {message}"
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn theme_watcher_emits_theme_after_file_write() {
        let dir = unique_temp_dir("theme-reload-watch");
        fs::create_dir_all(&dir).expect("temp dir should be created");
        let path = dir.join("theme.toml");

        fs::write(
            &path,
            r##"
[accent]
fg = "#112233"
"##,
        )
        .expect("initial theme file should be written");

        let watcher = ThemeWatcher::new(path.clone(), Theme::one_dark())
            .expect("theme watcher should initialize");

        thread::sleep(Duration::from_millis(75));

        fs::write(
            &path,
            r##"
[accent]
fg = "#445566"
"##,
        )
        .expect("updated theme file should be written");

        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut observed = None;
        while std::time::Instant::now() < deadline {
            if let Some(err) = watcher.try_recv_error() {
                panic!("watcher reported unexpected error: {err}");
            }

            if let Some(theme) = watcher.try_recv() {
                observed = Some(theme);
                break;
            }

            thread::sleep(Duration::from_millis(20));
        }

        let _ = fs::remove_dir_all(&dir);

        let theme = observed.expect("watcher should emit updated theme within timeout");
        assert_eq!(
            theme.accent.fg,
            Some(Paint::Solid(Color::Rgb(0x44, 0x55, 0x66)))
        );
    }

    #[test]
    fn toml_palette_derives_dark_and_light_themes_preserving_ansi_and_overrides() {
        let dark = resolve_theme_table(
            toml::from_str(
                r##"
[palette]
background = "#1e1e2e"
foreground = "#cdd6f4"
accent = "#89b4fa"
cursor = "#f5e0dc"
selection = "#45475a"
ansi = [
    "#45475a", "#f38ba8", "#a6e3a1", "#f9e2af",
    "#89b4fa", "#f5c2e7", "#94e2d5", "#bac2de",
    "#585b70", "#f38ba8", "#a6e3a1", "#f9e2af",
    "#89b4fa", "#f5c2e7", "#94e2d5", "#a6adc8",
]

[surface]
panel = "#181825"

[terminal.ansi]
"4" = "#123456"
"##,
            )
            .expect("palette TOML should parse"),
            Theme::default(),
            |_| None,
        )
        .expect("palette theme should resolve");

        assert_eq!(dark.surface.backdrop, Color::Rgb(0x1e, 0x1e, 0x2e));
        assert_eq!(dark.surface.panel, Color::Rgb(0x18, 0x18, 0x25));
        assert_eq!(
            dark.primary.fg,
            Some(Paint::Solid(Color::Rgb(0xcd, 0xd6, 0xf4)))
        );
        assert_eq!(
            dark.accent.fg,
            Some(Paint::Solid(Color::Rgb(0x89, 0xb4, 0xfa)))
        );
        assert_eq!(dark.caret.color, Some(Color::Rgb(0xf5, 0xe0, 0xdc)));
        assert_eq!(
            dark.selection.bg,
            Some(Paint::Solid(Color::Rgb(0x45, 0x47, 0x5a)))
        );
        let sel_fg = dark.selection.resolved_fg().expect("selection fg");
        assert!(
            crate::utils::color_contrast::contrast_ratio(sel_fg, Color::Rgb(0x45, 0x47, 0x5a))
                >= crate::utils::color_contrast::MIN_READABLE_CONTRAST
        );

        let host_colors = crate::style::HostTerminalColors::from_theme(&dark)
            .expect("concrete theme should produce host colors");
        assert_eq!(host_colors.bg, Color::Rgb(0x1e, 0x1e, 0x2e));
        assert_eq!(host_colors.fg, Color::Rgb(0xcd, 0xd6, 0xf4));
        assert_eq!(host_colors.ansi[0], Color::Rgb(0x45, 0x47, 0x5a));
        assert_eq!(host_colors.ansi[1], Color::Rgb(0xf3, 0x8b, 0xa8));
        assert_eq!(host_colors.ansi[4], Color::Rgb(0x12, 0x34, 0x56));
        assert_eq!(host_colors.ansi[15], Color::Rgb(0xa6, 0xad, 0xc8));
        assert_eq!(host_colors.cursor, Some(Color::Rgb(0xf5, 0xe0, 0xdc)));

        let light = resolve_theme_table(
            toml::from_str(
                r##"
[palette]
background = "#eff1f5"
foreground = "#4c4f69"
accent = "#1e66f5"
"##,
            )
            .expect("light palette TOML should parse"),
            Theme::default(),
            |_| None,
        )
        .expect("light palette theme should resolve");
        assert!(!light.surface.backdrop.is_dark());
        assert!(
            crate::utils::color_contrast::relative_luminance(light.surface.panel)
                < crate::utils::color_contrast::relative_luminance(light.surface.backdrop),
            "light palette surfaces should darken slightly for elevation"
        );
    }

    #[test]
    fn toml_palette_rejects_extends_and_invalid_ansi_length() {
        let both_err = resolve_theme_table(
            toml::from_str(
                r##"
extends = "nord"
[palette]
background = "#101010"
foreground = "#eeeeee"
"##,
            )
            .expect("TOML should parse"),
            Theme::default(),
            |_| None,
        )
        .expect_err("extends and [palette] must be mutually exclusive");
        assert!(
            both_err
                .to_string()
                .contains("both `extends` and `[palette]`")
        );

        let short_ansi_err = resolve_theme_table(
            toml::from_str(
                r##"
[palette]
background = "#101010"
foreground = "#eeeeee"
ansi = ["#000000", "#ff0000"]
"##,
            )
            .expect("TOML should parse"),
            Theme::default(),
            |_| None,
        )
        .expect_err("short ansi array must fail");
        assert!(short_ansi_err.to_string().contains("16 colors"));
    }

    #[test]
    fn host_colors_from_theme_returns_none_for_symbolic_ansi_theme() {
        assert_eq!(
            crate::style::HostTerminalColors::from_theme(&Theme::ansi()),
            None
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn wait_for_watcher_theme(watcher: &ThemeWatcher, timeout: Duration) -> Theme {
        let deadline = std::time::Instant::now() + timeout;
        while std::time::Instant::now() < deadline {
            if let Some(err) = watcher.try_recv_error() {
                panic!("watcher reported unexpected error: {err}");
            }
            if let Some(theme) = watcher.try_recv() {
                return theme;
            }
            thread::sleep(Duration::from_millis(20));
        }
        panic!("watcher did not emit updated theme within {timeout:?}");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn theme_watcher_handles_atomic_replace_and_incomplete_write() {
        let dir = unique_temp_dir("theme-reload-atomic");
        fs::create_dir_all(&dir).expect("temp dir should be created");
        let path = dir.join("theme.toml");
        fs::write(&path, "[accent]\nfg = \"#111111\"\n").expect("write initial");

        let watcher = ThemeWatcher::new(path.clone(), Theme::one_dark()).expect("watcher");
        thread::sleep(Duration::from_millis(60));

        // Atomic rename replacement.
        let tmp = dir.join("theme.toml.tmp");
        fs::write(&tmp, "[accent]\nfg = \"#223344\"\n").expect("write tmp");
        fs::rename(&tmp, &path).expect("atomic rename");

        let renamed = wait_for_watcher_theme(&watcher, Duration::from_secs(5));
        assert_eq!(
            renamed.accent.fg,
            Some(Paint::Solid(Color::Rgb(0x22, 0x33, 0x44)))
        );

        // Incomplete empty write followed shortly by the completed write must not emit an error
        // and must deliver the final theme.
        fs::write(&path, "").expect("truncate");
        thread::sleep(Duration::from_millis(20));
        fs::write(&path, "[accent]\nfg = \"#556677\"\n").expect("finish write");

        let completed = wait_for_watcher_theme(&watcher, Duration::from_secs(5));
        assert_eq!(
            completed.accent.fg,
            Some(Paint::Solid(Color::Rgb(0x55, 0x66, 0x77)))
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn theme_watcher_follows_symlink_and_parent_directory_swaps() {
        use std::os::unix::fs::symlink;

        let dir = unique_temp_dir("theme-reload-symlink-dir-swap");
        let themes_dir = dir.join("themes");
        let state_dir = dir.join("state");
        let current_dir = state_dir.join("theme");
        fs::create_dir_all(&themes_dir).expect("themes dir");
        fs::create_dir_all(&current_dir).expect("current dir");

        fs::write(
            current_dir.join("rozi.toml"),
            "[accent]\nfg = \"#112233\"\n",
        )
        .expect("initial target");
        let link_path = themes_dir.join("omarchy.toml");
        symlink(current_dir.join("rozi.toml"), &link_path).expect("symlink");

        let watcher = ThemeWatcher::new(link_path.clone(), Theme::one_dark()).expect("watcher");
        thread::sleep(Duration::from_millis(60));

        // First parent-directory atomic swap (Omarchy's `rm -rf theme && mv next-theme theme`).
        let next_dir = state_dir.join("next-theme");
        fs::create_dir_all(&next_dir).expect("next dir");
        fs::write(next_dir.join("rozi.toml"), "[accent]\nfg = \"#abcdef\"\n").expect("next target");
        fs::remove_dir_all(&current_dir).expect("remove old theme dir");
        fs::rename(&next_dir, &current_dir).expect("swap theme dir");

        let first = wait_for_watcher_theme(&watcher, Duration::from_secs(5));
        assert_eq!(
            first.accent.fg,
            Some(Paint::Solid(Color::Rgb(0xab, 0xcd, 0xef)))
        );

        // Second swap verifies the watcher re-established its watch on the replaced directory.
        let next_dir_2 = state_dir.join("next-theme");
        fs::create_dir_all(&next_dir_2).expect("next dir 2");
        fs::write(next_dir_2.join("rozi.toml"), "[accent]\nfg = \"#102030\"\n")
            .expect("next target 2");
        fs::remove_dir_all(&current_dir).expect("remove theme dir 2");
        fs::rename(&next_dir_2, &current_dir).expect("swap theme dir 2");

        let second = wait_for_watcher_theme(&watcher, Duration::from_secs(5));
        assert_eq!(
            second.accent.fg,
            Some(Paint::Solid(Color::Rgb(0x10, 0x20, 0x30)))
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn theme_watcher_follows_ancestor_symlink_replacement() {
        use std::os::unix::fs::symlink;

        let dir = unique_temp_dir("theme-reload-ancestor-symlink");
        let themes_dir = dir.join("themes");
        let state_dir = dir.join("state");
        let generation_1 = state_dir.join("generation-1").join("theme");
        let generation_2 = state_dir.join("generation-2").join("theme");
        // Palettes sit outside `state/` so watching that directory means the
        // ancestor symlink was found, not the palette's own parent.
        let palettes = dir.join("palettes");
        fs::create_dir_all(&themes_dir).expect("themes dir");
        fs::create_dir_all(&generation_1).expect("generation 1");
        fs::create_dir_all(&generation_2).expect("generation 2");
        fs::create_dir_all(&palettes).expect("palettes dir");
        let palette_1 = palettes.join("one.toml");
        let palette_2 = palettes.join("two.toml");
        fs::write(&palette_1, "[accent]\nfg = \"#112233\"\n").expect("generation 1 palette");
        fs::write(&palette_2, "[accent]\nfg = \"#abcdef\"\n").expect("generation 2 palette");
        symlink(&palette_1, generation_1.join("rozi.toml")).expect("generation 1 theme link");
        symlink(&palette_2, generation_2.join("rozi.toml")).expect("generation 2 theme link");

        let current = state_dir.join("current");
        symlink("generation-1", &current).expect("current generation symlink");
        let link_path = themes_dir.join("omarchy.toml");
        symlink("../state/current/theme/rozi.toml", &link_path).expect("theme symlink");

        let plan = WatchPlan::for_path(&link_path);
        assert!(
            plan.dirs.iter().any(|watched| watched == &state_dir),
            "the directory containing the ancestor symlink should be watched, got {:?}",
            plan.dirs
        );

        let watcher = ThemeWatcher::new(link_path, Theme::one_dark()).expect("watcher");
        thread::sleep(Duration::from_millis(60));

        // Atomically retarget `current` at generation-2. The theme filename does not change.
        let replacement = state_dir.join("current.next");
        symlink("generation-2", &replacement).expect("replacement symlink");
        fs::rename(&replacement, &current).expect("swap ancestor symlink");

        let theme = wait_for_watcher_theme(&watcher, Duration::from_secs(5));
        assert_eq!(
            theme.accent.fg,
            Some(Paint::Solid(Color::Rgb(0xab, 0xcd, 0xef)))
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
