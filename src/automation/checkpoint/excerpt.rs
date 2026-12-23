//! What one node may disclose and how much of it. Both snapshot formats write from here, so
//! neither can leak or outgrow the other.

use crate::ItemId;
use crate::automation::semantic::is_sensitive;
use crate::automation::{
    SemanticNode, SemanticRange, SemanticTable, SemanticText, SemanticTextLine, ValueSensitivity,
};

/// Bytes kept of one name, description or value, and of all the text lines of one node.
const MAX_BYTES: usize = 16 * 1024;
/// Text lines kept of one node.
const MAX_LINES: usize = 200;

pub(super) struct Excerpt<'a> {
    pub name: Option<&'a str>,
    pub description: Option<&'a str>,
    /// Public value text. The node holds the sensitivity.
    pub value: Option<&'a str>,
    pub range: Option<SemanticRange>,
    pub text: Option<TextExcerpt<'a>>,
    pub table: Option<TableExcerpt<'a>>,
    /// Fields that lost content to a limit, by their snapshot key.
    pub truncated: Vec<&'static str>,
    /// Whether the children sit inside something marked sensitive.
    pub sensitive: bool,
}

/// A run of consecutive lines around what the widget shows.
pub(super) struct TextExcerpt<'a> {
    pub text: &'a SemanticText,
    pub first_line: usize,
    pub lines: &'a [SemanticTextLine],
}

pub(super) struct TableExcerpt<'a> {
    pub table: &'a SemanticTable,
    pub row_id: Option<String>,
    pub column_id: Option<String>,
}

impl<'a> Excerpt<'a> {
    /// `sensitive` tells whether an ancestor is marked sensitive.
    pub(super) fn new(node: &'a SemanticNode, sensitive: bool) -> Self {
        let sensitivity = node.value.as_ref().map(|value| value.sensitivity);
        let sensitive = sensitive || is_sensitive(node);
        // The tree keeps mask characters for screen readers. In a file they give away the length
        // of the secret.
        let private = sensitive
            || sensitivity == Some(ValueSensitivity::Masked)
            || node.text.as_ref().is_some_and(|text| text.masked);

        let mut truncated = Vec::new();
        let mut limit = |key, text: Option<&'a str>| {
            let text = text?;
            let kept = cut(text);
            if kept.len() < text.len() {
                truncated.push(key);
            }
            Some(kept)
        };
        let name = limit("name", node.name.as_deref());
        // An error around several controls can quote the sensitive one.
        let quotes = || node.invalid && node.descendants().any(is_sensitive);
        let description = node
            .description
            .as_deref()
            .filter(|_| !sensitive && !quotes());
        let description = limit("description", description);
        let value = node.value.as_ref().and_then(|value| value.text.as_deref());
        let value = limit("value", value);
        let text = node.text.as_ref().filter(|_| !private).map(|text| {
            let excerpt = TextExcerpt::new(node, text);
            if excerpt.is_cut() {
                truncated.push("text");
            }
            excerpt
        });
        Self {
            name,
            description,
            value,
            range: node.range.filter(|_| !private),
            text,
            table: node.table.as_deref().map(|table| {
                // An app's own ID, such as an account number, is content like the value.
                let id =
                    |id: &Option<ItemId>| id.as_ref().filter(|_| !private).map(ToString::to_string);
                TableExcerpt {
                    table,
                    row_id: id(&table.row_id),
                    column_id: id(&table.column_id),
                }
            }),
            truncated,
            sensitive,
        }
    }

    /// Whether the value already spells out every line of the text.
    pub(super) fn value_covers_text(&self) -> bool {
        let (Some(value), Some(text)) = (self.value, &self.text) else {
            return false;
        };
        let lines = &text.text.lines;
        lines
            .iter()
            .all(|line| line.marker.is_none() && !line.soft_wrapped)
            && value.split('\n').eq(lines.iter().map(|line| &line.text))
    }
}

impl<'a> TextExcerpt<'a> {
    fn new(node: &SemanticNode, text: &'a SemanticText) -> Self {
        let visible = |line: &SemanticTextLine| {
            line.bounds
                .is_some_and(|bounds| !bounds.intersection(&node.clipped_bounds).is_empty())
        };
        let start = text.lines.iter().position(visible).unwrap_or(0);
        let (before, after) = text.lines.split_at(start);

        // Fill forward from the first visible line, then spend what is left on the lines above.
        let mut bytes = 0;
        let mut count = 0;
        let mut fits = |line: &&SemanticTextLine| {
            bytes += cut(&line.text).len() + line.marker.as_deref().map_or(0, |m| cut(m).len());
            count += 1;
            count == 1 || (count <= MAX_LINES && bytes <= MAX_BYTES)
        };
        let below = after.iter().take_while(&mut fits).count();
        let above = if below == after.len() {
            before.iter().rev().take_while(&mut fits).count()
        } else {
            0
        };
        let first_line = start - above;
        Self {
            text,
            first_line,
            lines: &text.lines[first_line..start + below],
        }
    }

    fn is_cut(&self) -> bool {
        let too_long = |text: &str| text.len() > MAX_BYTES;
        self.lines.len() < self.text.lines.len()
            || self
                .lines
                .iter()
                .any(|line| too_long(&line.text) || line.marker.as_deref().is_some_and(too_long))
    }
}

/// The start of `text` that fits the limit.
pub(super) fn cut(text: &str) -> &str {
    &text[..text.floor_char_boundary(MAX_BYTES)]
}

/// The numbers of a range by key.
pub(super) fn range_fields(range: &SemanticRange) -> [(&'static str, Option<f64>); 4] {
    [
        ("value", range.value),
        ("min", range.min),
        ("max", range.max),
        ("step", range.step),
    ]
}

/// `TextBox` as `text_box`.
pub(super) fn enum_name(value: impl std::fmt::Debug) -> String {
    let debug = format!("{value:?}");
    let mut name = String::with_capacity(debug.len() + 4);
    for (index, ch) in debug.chars().enumerate() {
        if index > 0 && ch.is_ascii_uppercase() {
            name.push('_');
        }
        name.push(ch.to_ascii_lowercase());
    }
    name
}
