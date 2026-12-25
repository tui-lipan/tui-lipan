use std::fmt::Write as _;

use super::excerpt::{Excerpt, TableExcerpt, TextExcerpt, cut, enum_name, range_fields};
use crate::automation::{SemanticLive, SemanticNode, SemanticTextPosition, SemanticTree};
use crate::style::Rect;

pub(crate) fn semantic_markdown(tree: &SemanticTree) -> Vec<u8> {
    let mut out = format!(
        "# Automation checkpoint\n\n- Generation: `{}`\n- Viewport: `{}x{}`\n\n## Semantic tree\n",
        tree.generation, tree.viewport.w, tree.viewport.h
    );
    for child in &tree.root.children {
        node(&mut out, child, 0, false);
    }
    out.into_bytes()
}

fn node(out: &mut String, node: &SemanticNode, depth: usize, sensitive: bool) {
    let excerpt = Excerpt::new(node, sensitive);
    let _ = write!(out, "\n{}- `{:?}`", "  ".repeat(depth), node.role);
    if let Some(id) = &node.automation_id {
        out.push_str(" id=`");
        escape(out, id.as_ref());
        out.push('`');
    }
    quoted(out, " name=", excerpt.name);
    quoted(out, " description=", excerpt.description);
    quoted(out, " value=", excerpt.value);
    if let Some(value) = node.value.as_ref().filter(|value| value.text.is_none()) {
        let _ = write!(out, " value=<redacted:{:?}>", value.sensitivity);
    }
    if let Some(range) = &excerpt.range {
        let known = range_fields(range)
            .into_iter()
            .filter_map(|(key, number)| Some(format!("{key}={}", number?)));
        let _ = write!(out, " range=`{}`", known.collect::<Vec<_>>().join(" "));
    }
    if let Some(table) = &excerpt.table {
        self::table(out, table);
    }
    if let Some(text) = &excerpt.text {
        text_summary(out, text);
    }
    states(out, node);
    let _ = write!(out, " bounds=`{}`", rect(node.bounds));
    if node.clipped_bounds != node.bounds {
        let _ = write!(out, " clipped_bounds=`{}`", rect(node.clipped_bounds));
    }
    let _ = write!(out, " in_view={}", node.in_view);
    if node.covered {
        out.push_str(" covered=true");
    }
    let _ = write!(out, " actionable={}", node.actionable);
    if !node.actions.is_empty() {
        let actions: Vec<_> = node.actions.iter().map(enum_name).collect();
        let _ = write!(out, " actions={}", actions.join(","));
    }
    if let Some(order) = node.overlay_order {
        let _ = write!(out, " overlay_order={order}");
    }
    if !excerpt.truncated.is_empty() {
        let _ = write!(out, " truncated={}", excerpt.truncated.join(","));
    }
    if let Some(text) = &excerpt.text
        && !excerpt.value_covers_text()
    {
        text_lines(out, text, depth + 1);
    }
    for child in &node.children {
        self::node(out, child, depth + 1, excerpt.sensitive);
    }
}

/// States that differ from an enabled control at rest, and the optional ones that apply.
fn states(out: &mut String, node: &SemanticNode) {
    if !node.enabled {
        out.push_str(" enabled=false");
    }
    for (key, set) in [
        ("focused", node.focused),
        ("read_only", node.read_only),
        ("invalid", node.invalid),
        ("busy", node.busy),
        ("modal", node.modal),
    ] {
        if set {
            let _ = write!(out, " {key}=true");
        }
    }
    for (key, state) in [("selected", node.selected), ("expanded", node.expanded)] {
        if let Some(state) = state {
            let _ = write!(out, " {key}={state}");
        }
    }
    if let Some(checked) = node.checked {
        let _ = write!(out, " checked={}", enum_name(checked));
    }
    if let Some(level) = node.level {
        let _ = write!(out, " level={level}");
    }
    if node.live != SemanticLive::Off {
        let _ = write!(out, " live={}", enum_name(node.live));
    }
}

fn table(out: &mut String, excerpt: &TableExcerpt<'_>) {
    let table = excerpt.table;
    match (table.row, table.column) {
        (None, None) => {
            let _ = write!(
                out,
                " rows={} columns={}",
                table.row_count, table.column_count
            );
        }
        (row, column) => {
            for (key, index) in [("row", row), ("column", column)] {
                if let Some(index) = index {
                    let _ = write!(out, " {key}={index}");
                }
            }
        }
    }
    quoted(out, " row_id=", excerpt.row_id.as_deref());
    quoted(out, " column_id=", excerpt.column_id.as_deref());
    if let Some(sort) = table.sort {
        let _ = write!(out, " sort={}", enum_name(sort));
    }
}

fn text_summary(out: &mut String, excerpt: &TextExcerpt<'_>) {
    let text = excerpt.text;
    let _ = write!(out, " lines={}", text.lines.len());
    let at = |position: SemanticTextPosition| format!("{}:{}", position.line, position.character);
    if let Some(caret) = text.caret {
        let _ = write!(out, " caret=`{}`", at(caret));
    }
    if let Some(anchor) = text.selection_anchor
        && Some(anchor) != text.caret
    {
        let _ = write!(out, " selection_anchor=`{}`", at(anchor));
    }
}

/// One list item per line that has something to say. The index shows where blank ones were.
fn text_lines(out: &mut String, excerpt: &TextExcerpt<'_>, depth: usize) {
    for (index, line) in excerpt.lines.iter().enumerate() {
        if line.text.is_empty() && line.marker.is_none() {
            continue;
        }
        let _ = write!(
            out,
            "\n{}- text[{}]",
            "  ".repeat(depth),
            excerpt.first_line + index
        );
        quoted(out, "=", Some(cut(&line.text)));
        quoted(out, " marker=", line.marker.as_deref().map(cut));
        if line.soft_wrapped {
            out.push_str(" soft_wrapped=true");
        }
    }
}

fn rect(rect: Rect) -> String {
    format!("{},{} {}x{}", rect.x, rect.y, rect.w, rect.h)
}

fn quoted(out: &mut String, key: &str, value: Option<&str>) {
    if let Some(value) = value {
        out.push_str(key);
        out.push('"');
        escape(out, value);
        out.push('"');
    }
}

/// Keep app text on its line and inside its quotes.
fn escape(out: &mut String, value: &str) {
    for ch in value.chars() {
        match ch {
            '\\' | '`' | '"' => out.extend(['\\', ch]),
            ch if ch.is_control() => out.extend(ch.escape_default()),
            ch => out.push(ch),
        }
    }
}
