//! Searchable, non-executing catalog view for offline `--registry` widgets in
//! `lipan playground`.
//!
//! Displays validated metadata (import path, docs, properties, callbacks,
//! compatibility and example snippets) without compiling or running third-party code.

use crate::guide::RegistryReturn;
use crate::playground::{Message, Playground};
use crate::widgets::registry::{LoadedRegistries, RegistryMember, RegistryWidget};
use std::fmt::Write;
use tui_lipan::prelude::*;

const VERSION: &str = env!("CARGO_PKG_VERSION");

pub(super) fn search_view(ctx: &Context<Playground>, registries: &LoadedRegistries) -> Element {
    let count = registries.widgets.len();
    let noun = if count == 1 { "widget" } else { "widgets" };
    let items = registries
        .widgets
        .iter()
        .enumerate()
        .map(|(index, widget)| {
            let mut item = SearchItem::new(widget.name.clone(), index)
                .description(compact_summary(widget))
                .alias(widget.category.clone());
            if let Some(crate_name) = &widget.crate_name {
                item = item.alias(crate_name.clone());
            }
            if let Some(reg_name) = &widget.registry_name {
                item = item.alias(reg_name.clone());
            }
            for feature in &widget.features {
                item = item.alias(feature.clone());
            }
            for tag in &widget.tags {
                item = item.alias(tag.clone());
            }
            item
        });

    Frame::new()
        .border(true)
        .title(format!("Registry catalog ({count} {noun} · read-only)"))
        .padding((0, 1))
        .footer_left("Enter inspect · Esc return")
        .footer_right("no code executed")
        .child(
            SearchPalette::new()
                .input_key("registry-search")
                .sync_match_limit(usize::MAX)
                .activate_on_click(true)
                .items(items)
                .placeholder("Search registry widgets by name, category, crate, feature or tag")
                .on_activate(ctx.link().callback(|event: SearchEvent<usize>| {
                    Message::OpenRegistryWidget {
                        index: event.item.value,
                        return_to: RegistryReturn::RegistrySearch,
                    }
                }))
                .automation_id("registry-search"),
        )
        .into()
}

pub(super) fn detail_view(
    widget: &RegistryWidget,
    return_to: RegistryReturn,
    copy_notice: Option<&str>,
) -> Element {
    let back_hint = match return_to {
        RegistryReturn::Demo => "Esc playground",
        RegistryReturn::WidgetSearch => "Esc widget search",
        RegistryReturn::RegistrySearch => "Esc registry",
        RegistryReturn::DocsSearch => "Esc reference",
    };
    let footer_left = match copy_notice {
        Some(notice) => format!("{notice} · {back_hint}"),
        None => format!("Scroll to read · c copy snippet · R registry · {back_hint}"),
    };
    let body = render_markdown(widget);
    Frame::new()
        .border(true)
        .title(format!(
            "{} · {} (Registry · read-only)",
            widget.name, widget.category
        ))
        .padding((0, 1))
        .footer_left(footer_left)
        .footer_right("catalog only")
        .child(
            DocumentView::new(body)
                .markdown()
                .wrap(true)
                .focusable(true)
                .scrollbar(true)
                .key("registry-detail")
                .automation_id("registry-detail"),
        )
        .into()
}

pub(super) fn copy_snippet(widget: &RegistryWidget) -> String {
    let mut out = String::new();
    if !widget.features.is_empty() {
        let _ = writeln!(out, "// Cargo feature: {}", widget.features.join(", "));
    }
    let import_line = format!("use {};", widget.import);
    match &widget.example {
        Some(example) if example_imports_or_qualifies_widget(example, &widget.import) => {
            out.push_str(example);
        }
        Some(example) => {
            let _ = writeln!(out, "{import_line}\n");
            out.push_str(example);
        }
        None => out.push_str(&import_line),
    }
    out
}

/// Check the actual path, so other imports and comments mentioning the
/// widget do not suppress a required import. A grouped use inherits the
/// prefix before its opening brace.
fn example_imports_or_qualifies_widget(example: &str, import: &str) -> bool {
    let target: Vec<_> = crate::lsp::code_tokens(import)
        .map(|(_, token)| token)
        .collect();
    let mut prefix = 0;
    let mut groups = Vec::new();
    let mut in_use = false;
    for (_, token) in crate::lsp::code_tokens(example) {
        match token {
            "use" => {
                in_use = true;
                prefix = 0;
            }
            ";" => {
                in_use = false;
                groups.clear();
                prefix = 0;
            }
            "{" if in_use => groups.push(prefix),
            "," if in_use => prefix = groups.last().copied().unwrap_or(0),
            "}" if in_use => prefix = groups.pop().unwrap_or(0),
            _ if token == target[prefix]
                || (in_use && token == "*" && prefix + 1 == target.len()) =>
            {
                prefix += 1;
                if prefix == target.len() {
                    return true;
                }
            }
            _ => prefix = usize::from(token == target[0]),
        }
    }
    false
}

pub(super) fn compact_summary(widget: &RegistryWidget) -> String {
    let mut parts = vec![widget.category.clone()];
    match (&widget.crate_name, &widget.version) {
        (Some(c), Some(v)) => parts.push(format!("{c} {v}")),
        (Some(c), None) => parts.push(c.clone()),
        (None, Some(v)) => parts.push(v.clone()),
        (None, None) => {}
    }
    if let Some(compat) = &widget.compatibility
        && let Some(lipan) = &compat.tui_lipan
    {
        parts.push(format!("tui-lipan {lipan}"));
    }
    if !widget.features.is_empty() {
        parts.push(format!("feature {}", widget.features.join(", ")));
    }
    format!("{} — {}", parts.join(" · "), widget.description)
}

pub(super) fn render_markdown(widget: &RegistryWidget) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "> Read-only offline registry entry. No third-party code is compiled or executed.\n"
    );
    let _ = writeln!(out, "{}\n", widget.description);
    let _ = writeln!(out, "```rust\nuse {};\n```\n", widget.import);

    let _ = writeln!(out, "## Metadata\n");
    let _ = writeln!(out, "- **Category:** {}", widget.category);
    match (&widget.crate_name, &widget.version) {
        (Some(c), Some(v)) => {
            let _ = writeln!(out, "- **Crate:** `{c}` (`{v}`)");
        }
        (Some(c), None) => {
            let _ = writeln!(out, "- **Crate:** `{c}`");
        }
        (None, Some(v)) => {
            let _ = writeln!(out, "- **Version:** `{v}`");
        }
        (None, None) => {}
    }
    match &widget.registry_name {
        Some(name) => {
            let _ = writeln!(out, "- **Catalog:** `{name}` (`{}`)", widget.registry_path);
        }
        None => {
            let _ = writeln!(out, "- **Catalog:** `{}`", widget.registry_path);
        }
    }
    if !widget.features.is_empty() {
        let _ = writeln!(
            out,
            "- **Cargo features:** `{}`",
            widget.features.join("`, `")
        );
    }
    if !widget.tags.is_empty() {
        let _ = writeln!(out, "- **Tags:** {}", widget.tags.join(", "));
    }
    if let Some(url) = &widget.docs_url {
        let _ = writeln!(out, "- **Docs URL:** {url}");
    }
    if let Some(url) = &widget.repository {
        let _ = writeln!(out, "- **Repository:** {url}");
    }

    if let Some(compat) = &widget.compatibility {
        let _ = writeln!(out, "\n## Compatibility\n");
        if let Some(lipan) = &compat.tui_lipan {
            let _ = writeln!(out, "- **tui-lipan:** `{lipan}` (this CLI: `{VERSION}`)");
        }
        if let Some(rust) = &compat.rust {
            let _ = writeln!(out, "- **Rust:** `{rust}`");
        }
        if !compat.platforms.is_empty() {
            let _ = writeln!(out, "- **Platforms:** {}", compat.platforms.join(", "));
        }
        if let Some(notes) = &compat.notes {
            let _ = writeln!(out, "\n{notes}");
        }
    }

    if let Some(docs) = &widget.docs {
        let _ = writeln!(out, "\n## Documentation\n\n{docs}");
    }

    write_members(&mut out, "Properties", &widget.properties);
    write_members(&mut out, "Callbacks", &widget.callbacks);

    if let Some(example) = &widget.example {
        let _ = writeln!(out, "\n## Example\n\n```rust\n{example}\n```");
    }

    out
}

fn write_members(out: &mut String, heading: &str, members: &[RegistryMember]) {
    if members.is_empty() {
        return;
    }
    let _ = writeln!(out, "\n## {heading}\n");
    for member in members {
        let mut sig = format!("`{}`", member.name);
        if let Some(kind) = &member.kind {
            let _ = write!(sig, ": `{kind}`");
        } else if let Some(payload) = &member.payload {
            let _ = write!(sig, " (`Callback<{payload}>`)");
        }
        if let Some(default) = &member.default {
            let _ = write!(sig, " = `{default}`");
        }
        if !member.features.is_empty() {
            let _ = write!(sig, " [feature `{}`]", member.features.join("`, `"));
        }
        match &member.description {
            Some(desc) => {
                let _ = writeln!(out, "- {sig} — {desc}");
            }
            None => {
                let _ = writeln!(out, "- {sig}");
            }
        }
    }
}
