//! Reads names, descriptions and snippets from the bundled widget guides.

use crate::guide;
use std::collections::HashMap;

/// A row of the tables in `docs/widgets/index.md`.
pub struct Indexed {
    pub name: &'static str,
    pub category: &'static str,
    pub description: String,
}

pub fn index() -> Vec<Indexed> {
    let mut category = "";
    let mut rows = Vec::new();
    for line in guide::page("index.md").unwrap_or_default().lines() {
        if let Some(heading) = line.strip_prefix("## ") {
            category = heading.split(['→', '*']).next().unwrap_or("").trim();
        } else if let [first, .., description] = cells(line).as_slice()
            && let Some(name) = first.strip_prefix('`').and_then(|c| c.strip_suffix('`'))
            && name.starts_with(char::is_uppercase)
        {
            rows.push(Indexed {
                name,
                category,
                description: unlink(description),
            });
        }
    }
    rows
}

/// The part of a guide about one widget.
#[derive(Default)]
pub struct Section {
    /// Descriptions from the property table, by builder name.
    pub properties: HashMap<&'static str, String>,
    /// Rust samples that name the widget.
    pub snippets: Vec<String>,
}

/// Find `anchor` in a page, given as `widgets/input.md#textarea`.
pub fn section(widget: &str, link: &str) -> Section {
    let mut found = Section::default();
    let Some((path, anchor)) = link.split_once('#') else {
        return found;
    };
    let page = path.strip_prefix("widgets/").and_then(guide::page);
    let mut level = 0;
    let mut in_table = false;
    let mut in_subsection = false;
    let mut fence: Option<(bool, Vec<&str>)> = None;
    for line in page.unwrap_or_default().lines() {
        if let Some((_, code)) = &mut fence {
            if line.trim() != "```" {
                code.push(line);
            } else if let Some((true, code)) = fence.take() {
                let code = code.join("\n");
                if level > 0 && code.contains(widget) {
                    found.snippets.push(code);
                }
            }
            continue;
        }
        if let Some(language) = line.trim_start().strip_prefix("```") {
            fence = Some((language.starts_with("rust"), Vec::new()));
            continue;
        }
        let hashes = line.bytes().take_while(|b| *b == b'#').count();
        if hashes > 0 && line[hashes..].starts_with(' ') {
            if level > 0 && hashes <= level {
                break;
            }
            in_subsection = level > 0;
            if level == 0 && slug(&line[hashes + 1..]) == anchor {
                level = hashes;
            }
        }
        // Subsections may tabulate a companion type with the same builder names.
        if level == 0 || in_subsection {
            continue;
        }
        let row = cells(line);
        let [names, .., description] = row.as_slice() else {
            in_table = false;
            continue;
        };
        if names.starts_with("Prop") {
            in_table = true;
        } else if in_table {
            for name in names.split('`').skip(1).step_by(2) {
                let name = match name.split_once("::") {
                    Some((owner, name)) if owner == widget => name,
                    Some(_) => continue,
                    None => name.trim_start_matches('.'),
                };
                let name = name.split('(').next().unwrap_or(name);
                found
                    .properties
                    .entry(name)
                    .or_insert_with(|| unlink(description));
            }
        }
    }
    found
}

/// Split a Markdown table row at its unescaped pipes.
fn cells(line: &'static str) -> Vec<&'static str> {
    let line = line.trim();
    let Some(row) = line.strip_prefix('|').and_then(|l| l.strip_suffix('|')) else {
        return Vec::new();
    };
    let mut start = 0;
    let mut cells = Vec::new();
    for (i, _) in row.match_indices('|') {
        if !row[..i].ends_with('\\') {
            cells.push(row[start..i].trim());
            start = i + 1;
        }
    }
    cells.push(row[start..].trim());
    cells
}

fn slug(heading: &str) -> String {
    heading
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || "_- ".contains(*c))
        .map(|c| if c == ' ' { '-' } else { c })
        .collect()
}

/// Keep the text of Markdown links. Relative targets mean nothing in a terminal.
fn unlink(text: &str) -> String {
    let mut text = text.replace("\\|", "|");
    while let Some(middle) = text.find("](") {
        let (Some(open), Some(close)) = (text[..middle].rfind('['), text[middle..].find(')'))
        else {
            break;
        };
        text = format!(
            "{}{}{}",
            &text[..open],
            &text[open + 1..middle],
            &text[middle + close + 1..]
        );
    }
    text
}
