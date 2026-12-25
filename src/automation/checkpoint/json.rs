use std::fmt::{Debug, Display, Write as _};

use super::excerpt::{Excerpt, TableExcerpt, TextExcerpt, cut, enum_name, range_fields};
use crate::automation::{SemanticNode, SemanticTextPosition, SemanticTree};
use crate::style::Rect;

pub(crate) fn semantic_json(tree: &SemanticTree) -> Vec<u8> {
    let mut out = String::new();
    object(&mut out, |o| {
        o.string("schema", Some("tui-lipan.semantic/2"));
        o.plain("generation", Some(tree.generation));
        rect(o.key("viewport"), tree.viewport);
        node(o.key("root"), &tree.root, false);
    });
    out.into_bytes()
}

/// Writes the members of one JSON object. Absent values are `null`, so every key is present.
struct Object<'a> {
    out: &'a mut String,
    empty: bool,
}

fn object(out: &mut String, members: impl FnOnce(&mut Object<'_>)) {
    out.push('{');
    members(&mut Object { out, empty: true });
    out.push('}');
}

impl Object<'_> {
    fn key(&mut self, key: &str) -> &mut String {
        if !std::mem::take(&mut self.empty) {
            self.out.push(',');
        }
        string(self.out, key);
        self.out.push(':');
        self.out
    }

    /// A value whose `Display` form is JSON already: a boolean, an integer or a finite float.
    fn plain(&mut self, key: &str, value: Option<impl Display>) {
        let out = self.key(key);
        let _ = match value {
            Some(value) => write!(out, "{value}"),
            None => write!(out, "null"),
        };
    }

    fn string(&mut self, key: &str, value: Option<&str>) {
        self.nullable(key, value, string);
    }

    fn name(&mut self, key: &str, value: Option<impl Debug>) {
        self.string(key, value.map(enum_name).as_deref());
    }

    fn nullable<T>(&mut self, key: &str, value: Option<T>, write: impl FnOnce(&mut String, T)) {
        let out = self.key(key);
        match value {
            Some(value) => write(out, value),
            None => out.push_str("null"),
        }
    }

    fn array<T>(
        &mut self,
        key: &str,
        items: impl IntoIterator<Item = T>,
        mut write: impl FnMut(&mut String, T),
    ) {
        let out = self.key(key);
        out.push('[');
        for (index, item) in items.into_iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            write(out, item);
        }
        out.push(']');
    }
}

fn node(out: &mut String, node: &SemanticNode, sensitive: bool) {
    let excerpt = Excerpt::new(node, sensitive);
    object(out, |o| {
        o.string(
            "automation_id",
            node.automation_id.as_ref().map(AsRef::as_ref),
        );
        o.name("role", Some(node.role));
        o.string("name", excerpt.name);
        o.string("description", excerpt.description);
        o.nullable("value", node.value.as_ref(), |out, value| {
            object(out, |o| {
                o.string("text", excerpt.value);
                o.name("sensitivity", Some(value.sensitivity));
            });
        });
        o.nullable("range", excerpt.range, |out, range| {
            object(out, |o| {
                for (key, number) in range_fields(&range) {
                    o.plain(key, number);
                }
            });
        });
        o.nullable("text", excerpt.text.as_ref(), text);
        o.nullable("table", excerpt.table.as_ref(), table);
        o.name("live", Some(node.live));
        o.plain("focused", Some(node.focused));
        o.plain("enabled", Some(node.enabled));
        o.plain("read_only", Some(node.read_only));
        o.plain("invalid", Some(node.invalid));
        o.plain("busy", Some(node.busy));
        o.plain("modal", Some(node.modal));
        o.plain("selected", node.selected);
        o.plain("expanded", node.expanded);
        o.name("checked", node.checked);
        o.plain("level", node.level);
        rect(o.key("bounds"), node.bounds);
        rect(o.key("clipped_bounds"), node.clipped_bounds);
        o.plain("in_view", Some(node.in_view));
        o.plain("covered", Some(node.covered));
        o.plain("actionable", Some(node.actionable));
        o.array("actions", &node.actions, |out, action| {
            string(out, &enum_name(action));
        });
        o.plain("overlay_order", node.overlay_order);
        o.array("truncated", &excerpt.truncated, |out, key| string(out, key));
        o.array("children", &node.children, |out, child| {
            self::node(out, child, excerpt.sensitive);
        });
    });
}

fn text(out: &mut String, excerpt: &TextExcerpt<'_>) {
    let text = excerpt.text;
    object(out, |o| {
        o.plain("line_count", Some(text.lines.len()));
        o.plain("first_line", Some(excerpt.first_line));
        o.array("lines", excerpt.lines, |out, line| {
            object(out, |o| {
                o.string("text", Some(cut(&line.text)));
                o.string("marker", line.marker.as_deref().map(cut));
                o.plain("soft_wrapped", Some(line.soft_wrapped));
                o.nullable("bounds", line.bounds, rect);
            });
        });
        o.nullable("caret", text.caret, position);
        o.nullable("selection_anchor", text.selection_anchor, position);
        o.plain("read_only", Some(text.read_only));
        o.plain("multiline", Some(text.multiline));
    });
}

fn position(out: &mut String, position: SemanticTextPosition) {
    object(out, |o| {
        o.plain("line", Some(position.line));
        o.plain("character", Some(position.character));
    });
}

fn table(out: &mut String, excerpt: &TableExcerpt<'_>) {
    let table = excerpt.table;
    object(out, |o| {
        o.plain("row_count", Some(table.row_count));
        o.plain("column_count", Some(table.column_count));
        o.plain("row", table.row);
        o.plain("column", table.column);
        o.string("row_id", excerpt.row_id.as_deref());
        o.string("column_id", excerpt.column_id.as_deref());
        o.name("sort", table.sort);
    });
}

fn rect(out: &mut String, rect: Rect) {
    object(out, |o| {
        o.plain("x", Some(rect.x));
        o.plain("y", Some(rect.y));
        o.plain("w", Some(rect.w));
        o.plain("h", Some(rect.h));
    });
}

fn string(out: &mut String, value: &str) {
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if ch <= '\u{1f}' => {
                let _ = write!(out, "\\u{:04x}", ch as u32);
            }
            ch => out.push(ch),
        }
    }
    out.push('"');
}
