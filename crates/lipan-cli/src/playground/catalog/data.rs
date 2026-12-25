use tui_lipan::prelude::*;
use tui_lipan::{
    FileKind, FileTreeChange, FileTreeChangeSource, FileTreeChangeStatus, FileTreeChangeView,
    FileTreeDirectoryListing,
};

use super::{
    BORDER_STYLE_LABELS, BORDER_STYLES, INDENT_STYLE_LABELS, INDENT_STYLES, PreviewHooks,
    PropControl, PropSpec, WidgetDemo, WidgetId, WidgetMeta, cycle_index,
};

// ---------------------------------------------------------------------------
// List
// ---------------------------------------------------------------------------

pub(super) const LIST: WidgetMeta = WidgetMeta {
    id: WidgetId::List,
    name: "List",
    category: "Data",
    summary: "Selectable list with borders and full-width highlight",
    keywords: "list items menu rows collection selection",
    create: || Box::new(ListDemo::default()),
};

#[derive(Debug)]
struct ListDemo {
    selected: usize,
    border: bool,
    border_style_idx: usize,
    full_width: bool,
}

impl Default for ListDemo {
    fn default() -> Self {
        Self {
            selected: 1,
            border: true,
            border_style_idx: 1,
            full_width: true,
        }
    }
}

impl WidgetDemo for ListDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        vec![
            PropSpec {
                id: "selected",
                label: "Selected row",
                control: PropControl::Range {
                    value: self.selected as i32,
                    min: 0,
                    max: 3,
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
                id: "full_width",
                label: "Full-width row",
                control: PropControl::Bool(self.full_width),
            },
        ]
    }

    fn set_bool(&mut self, prop_id: &str, value: bool) {
        match prop_id {
            "border" => self.border = value,
            "full_width" => self.full_width = value,
            _ => {}
        }
    }

    fn set_range(&mut self, prop_id: &str, value: i32) {
        if prop_id == "selected" {
            self.selected = value.clamp(0, 3) as usize;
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
        let mut list = List::new()
            .items([
                ListItem::new("Build workspace"),
                ListItem::new("Run snapshot checks"),
                ListItem::new("Inspect diffs"),
                ListItem::new("Publish release"),
            ])
            .selected(self.selected);
        if self.border {
            list = list.border(true);
            if self.border_style_idx != 0 {
                list = list.border_style(BORDER_STYLES[self.border_style_idx].2);
            }
        }
        if self.full_width {
            list = list.selection_full_width(true);
        }
        if let Some(cb) = hooks.on_range.clone() {
            list = list.on_select(Callback::new(move |e: ListEvent| {
                cb.emit(("selected", e.index as i32));
            }));
        }
        list.into()
    }

    fn emit_widget_code(&self) -> String {
        let mut code = format!(
            "List::new()\n    .items([\n        ListItem::new(\"Build workspace\"),\n        ListItem::new(\"Run snapshot checks\"),\n        ListItem::new(\"Inspect diffs\"),\n        ListItem::new(\"Publish release\"),\n    ])\n    .selected({})",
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
        if self.full_width {
            code.push_str("\n    .selection_full_width(true)");
        }
        code
    }
}

// ---------------------------------------------------------------------------
// Table
// ---------------------------------------------------------------------------

pub(super) const TABLE: WidgetMeta = WidgetMeta {
    id: WidgetId::Table,
    name: "Table",
    category: "Data",
    summary: "Structured columns and rows with optional header",
    keywords: "table grid data columns rows spreadsheet",
    create: || Box::new(TableDemo::default()),
};

#[derive(Debug)]
struct TableDemo {
    selected: usize,
    border: bool,
    border_style_idx: usize,
    show_header: bool,
}

impl Default for TableDemo {
    fn default() -> Self {
        Self {
            selected: 0,
            border: true,
            border_style_idx: 1,
            show_header: true,
        }
    }
}

impl WidgetDemo for TableDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        vec![
            PropSpec {
                id: "selected",
                label: "Selected row",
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
                id: "show_header",
                label: "Header row",
                control: PropControl::Bool(self.show_header),
            },
        ]
    }

    fn set_bool(&mut self, prop_id: &str, value: bool) {
        match prop_id {
            "border" => self.border = value,
            "show_header" => self.show_header = value,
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
        let mut table = Table::new()
            .rows([
                TableRow::new(["api", "ready", "12ms"]),
                TableRow::new(["worker", "ready", "28ms"]),
                TableRow::new(["index", "sync", "64ms"]),
            ])
            .widths([
                ColumnWidth::Min(8),
                ColumnWidth::Min(7),
                ColumnWidth::Fixed(7),
            ])
            .selected(self.selected);
        if self.show_header {
            table = table.header(TableRow::new(["Service", "State", "Latency"]));
        }
        if self.border {
            table = table.border(true);
            if self.border_style_idx != 0 {
                table = table.border_style(BORDER_STYLES[self.border_style_idx].2);
            }
        }
        if let Some(cb) = hooks.on_range.clone() {
            table = table.on_select(Callback::new(move |e: TableEvent| {
                cb.emit(("selected", e.index as i32));
            }));
        }
        table.into()
    }

    fn emit_widget_code(&self) -> String {
        let mut code = format!(
            "Table::new()\n    .rows([\n        TableRow::new([\"api\", \"ready\", \"12ms\"]),\n        TableRow::new([\"worker\", \"ready\", \"28ms\"]),\n        TableRow::new([\"index\", \"sync\", \"64ms\"]),\n    ])\n    .widths([\n        ColumnWidth::Min(8),\n        ColumnWidth::Min(7),\n        ColumnWidth::Fixed(7),\n    ])\n    .selected({})",
            self.selected
        );
        if self.show_header {
            code.push_str("\n    .header(TableRow::new([\"Service\", \"State\", \"Latency\"]))");
        }
        if self.border {
            code.push_str("\n    .border(true)");
            if self.border_style_idx != 0 {
                code.push_str(&format!(
                    "\n    .border_style({})",
                    BORDER_STYLES[self.border_style_idx].1
                ));
            }
        }
        code
    }
}

// ---------------------------------------------------------------------------
// Tree
// ---------------------------------------------------------------------------

pub(super) const TREE: WidgetMeta = WidgetMeta {
    id: WidgetId::Tree,
    name: "Tree",
    category: "Data",
    summary: "Hierarchical tree with indent guides, arrows and expansion",
    keywords: "tree hierarchy nodes branches folders expand collapse",
    create: || Box::new(TreeDemo::default()),
};

#[derive(Debug)]
struct TreeDemo {
    selected: usize,
    indent_style_idx: usize,
    indent: u8,
    show_arrows: bool,
    expand_root: bool,
    expand_src: bool,
    expand_crates: bool,
    full_width: bool,
}

impl Default for TreeDemo {
    fn default() -> Self {
        Self {
            selected: 1,
            indent_style_idx: 4,
            indent: 2,
            show_arrows: true,
            expand_root: true,
            expand_src: true,
            expand_crates: true,
            full_width: true,
        }
    }
}

fn tree_visible_rows(expand_root: bool, expand_src: bool, expand_crates: bool) -> usize {
    if !expand_root {
        1
    } else {
        1 + 1 + usize::from(expand_src) * 2 + 1 + usize::from(expand_crates) + 1
    }
}

impl WidgetDemo for TreeDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        vec![
            PropSpec {
                id: "selected",
                label: "Selected row",
                control: PropControl::Range {
                    value: self.selected as i32,
                    min: 0,
                    max: (tree_visible_rows(self.expand_root, self.expand_src, self.expand_crates)
                        - 1) as i32,
                    step: 1,
                },
            },
            PropSpec {
                id: "indent_style",
                label: "Guides",
                control: PropControl::Choice {
                    selected: self.indent_style_idx,
                    options: INDENT_STYLE_LABELS,
                },
            },
            PropSpec {
                id: "indent",
                label: "Indent",
                control: PropControl::Range {
                    value: i32::from(self.indent),
                    min: 1,
                    max: 4,
                    step: 1,
                },
            },
            PropSpec {
                id: "show_arrows",
                label: "Show arrows",
                control: PropControl::Bool(self.show_arrows),
            },
            PropSpec {
                id: "expand_crates",
                label: "Expand crates",
                control: PropControl::Bool(self.expand_crates),
            },
            PropSpec {
                id: "full_width",
                label: "Full-width row",
                control: PropControl::Bool(self.full_width),
            },
        ]
    }

    fn set_bool(&mut self, prop_id: &str, value: bool) {
        match prop_id {
            "show_arrows" => self.show_arrows = value,
            "expand_root" => {
                self.expand_root = value;
                let max_row =
                    tree_visible_rows(self.expand_root, self.expand_src, self.expand_crates) - 1;
                self.selected = self.selected.min(max_row);
            }
            "expand_src" => {
                self.expand_src = value;
                let max_row =
                    tree_visible_rows(self.expand_root, self.expand_src, self.expand_crates) - 1;
                self.selected = self.selected.min(max_row);
            }
            "expand_crates" => {
                self.expand_crates = value;
                let max_row =
                    tree_visible_rows(self.expand_root, self.expand_src, self.expand_crates) - 1;
                self.selected = self.selected.min(max_row);
            }
            "full_width" => self.full_width = value,
            _ => {}
        }
    }

    fn set_range(&mut self, prop_id: &str, value: i32) {
        match prop_id {
            "selected" => {
                let max_row =
                    (tree_visible_rows(self.expand_root, self.expand_src, self.expand_crates) - 1)
                        as i32;
                self.selected = value.clamp(0, max_row) as usize;
            }
            "indent" => self.indent = value.clamp(1, 4) as u8,
            _ => {}
        }
    }

    fn cycle_choice(&mut self, prop_id: &str, delta: isize) {
        if prop_id == "indent_style" {
            cycle_index(&mut self.indent_style_idx, delta, INDENT_STYLES.len());
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.cycle_choice("indent_style", 1);
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn build_widget_element(&self, hooks: &PreviewHooks) -> Element {
        let root = TreeNode::new("workspace")
            .expanded(self.expand_root)
            .child(
                TreeNode::new("src")
                    .expanded(self.expand_src)
                    .child(TreeNode::new("main.rs"))
                    .child(TreeNode::new("lib.rs")),
            )
            .child(
                TreeNode::new("crates")
                    .expanded(self.expand_crates)
                    .child(TreeNode::new("lipan-cli")),
            )
            .child(TreeNode::new("Cargo.toml"));
        let mut tree = Tree::new(root)
            .controlled_expansion(true)
            .selected(self.selected)
            .focus_key("preview-tree");
        if self.indent_style_idx != 0 {
            tree = tree.indent_style(INDENT_STYLES[self.indent_style_idx].2);
        }
        if self.indent != 2 {
            tree = tree.indent(u16::from(self.indent));
        }
        if !self.show_arrows {
            tree = tree.show_arrows(false);
        }
        if self.full_width {
            tree = tree.selection_full_width(true);
        }
        if let Some(cb) = hooks.on_range.clone() {
            tree = tree.on_select(Callback::new(move |e: TreeEvent| {
                cb.emit(("selected", e.index as i32));
            }));
        }
        if let Some(cb) = hooks.on_bool.clone() {
            tree = tree.on_toggle(Callback::new(move |e: TreeToggleEvent| {
                let prop = match e.path.segments() {
                    [] => Some("expand_root"),
                    [0] => Some("expand_src"),
                    [1] => Some("expand_crates"),
                    _ => None,
                };
                if let Some(prop) = prop {
                    cb.emit((prop, e.expanded));
                }
            }));
        }
        tree.into()
    }

    fn emit_widget_code(&self) -> String {
        let mut code = format!(
            "Tree::new(\n    TreeNode::new(\"workspace\")\n        .expanded({})\n        .child(\n            TreeNode::new(\"src\")\n                .expanded({})\n                .child(TreeNode::new(\"main.rs\"))\n                .child(TreeNode::new(\"lib.rs\")),\n        )\n        .child(\n            TreeNode::new(\"crates\")\n                .expanded({})\n                .child(TreeNode::new(\"lipan-cli\")),\n        )\n        .child(TreeNode::new(\"Cargo.toml\")),\n)\n.controlled_expansion(true)\n.selected({})",
            self.expand_root, self.expand_src, self.expand_crates, self.selected
        );
        if self.indent_style_idx != 0 {
            code.push_str(&format!(
                "\n.indent_style({})",
                INDENT_STYLES[self.indent_style_idx].1
            ));
        }
        if self.indent != 2 {
            code.push_str(&format!("\n.indent({})", self.indent));
        }
        if !self.show_arrows {
            code.push_str("\n.show_arrows(false)");
        }
        if self.full_width {
            code.push_str("\n.selection_full_width(true)");
        }
        code
    }
}

// ---------------------------------------------------------------------------
// FileTree
// ---------------------------------------------------------------------------

pub(super) const FILE_TREE: WidgetMeta = WidgetMeta {
    id: WidgetId::FileTree,
    name: "FileTree",
    category: "Data",
    summary: "In-memory file explorer with icons, guides and git badges",
    keywords: "filetree files explorer directory tree git virtual",
    create: || Box::new(FileTreeDemo::default()),
};

#[derive(Debug)]
struct FileTreeDemo {
    expanded_paths: Vec<String>,
    changed_only: bool,
    show_diff_stats: bool,
    show_hidden: bool,
    show_icons: bool,
    show_arrows: bool,
    indent_style_idx: usize,
    show_root: bool,
}

impl Default for FileTreeDemo {
    fn default() -> Self {
        Self {
            expanded_paths: vec!["/workspace/src".to_owned()],
            changed_only: false,
            show_diff_stats: true,
            show_hidden: false,
            show_icons: true,
            show_arrows: true,
            indent_style_idx: 4,
            show_root: true,
        }
    }
}

fn virtual_file_tree_listings() -> [FileTreeDirectoryListing; 4] {
    [
        FileTreeDirectoryListing::new(
            "/workspace",
            [
                FileTreeEntry::directory(".github"),
                FileTreeEntry::directory("docs"),
                FileTreeEntry::directory("src"),
                FileTreeEntry::file("Cargo.toml"),
            ],
        ),
        FileTreeDirectoryListing::new(
            "/workspace/src",
            [
                FileTreeEntry::file("main.rs"),
                FileTreeEntry::file("lib.rs"),
            ],
        ),
        FileTreeDirectoryListing::new("/workspace/docs", [FileTreeEntry::file("guide.md")]),
        FileTreeDirectoryListing::new("/workspace/.github", [FileTreeEntry::file("ci.yml")]),
    ]
}

fn virtual_file_tree_changes() -> [FileTreeChange; 2] {
    [
        FileTreeChange::new("src/main.rs", FileTreeChangeStatus::Modified)
            .kind(FileKind::File)
            .diff_stat(12, 3)
            .staged(true),
        FileTreeChange::new("docs/guide.md", FileTreeChangeStatus::Added)
            .kind(FileKind::File)
            .diff_stat(24, 0),
    ]
}

impl WidgetDemo for FileTreeDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        vec![
            PropSpec {
                id: "changed_only",
                label: "Changed only",
                control: PropControl::Bool(self.changed_only),
            },
            PropSpec {
                id: "show_diff_stats",
                label: "Diff stats",
                control: PropControl::Bool(self.show_diff_stats),
            },
            PropSpec {
                id: "show_hidden",
                label: "Show hidden",
                control: PropControl::Bool(self.show_hidden),
            },
            PropSpec {
                id: "show_icons",
                label: "Show icons",
                control: PropControl::Bool(self.show_icons),
            },
            PropSpec {
                id: "show_arrows",
                label: "Show arrows",
                control: PropControl::Bool(self.show_arrows),
            },
            PropSpec {
                id: "indent_style",
                label: "Guides",
                control: PropControl::Choice {
                    selected: self.indent_style_idx,
                    options: INDENT_STYLE_LABELS,
                },
            },
            PropSpec {
                id: "show_root",
                label: "Show root",
                control: PropControl::Bool(self.show_root),
            },
        ]
    }

    fn set_bool(&mut self, prop_id: &str, value: bool) {
        match prop_id {
            "changed_only" => self.changed_only = value,
            "show_diff_stats" => self.show_diff_stats = value,
            "show_hidden" => self.show_hidden = value,
            "show_icons" => self.show_icons = value,
            "show_arrows" => self.show_arrows = value,
            "show_root" => self.show_root = value,
            _ => {}
        }
    }

    fn set_path_expanded(&mut self, prop_id: &str, path: String, expanded: bool) {
        if prop_id != "expanded_paths" || path == "/workspace" {
            return;
        }
        if expanded {
            if !self.expanded_paths.contains(&path) {
                self.expanded_paths.push(path);
                self.expanded_paths.sort();
            }
        } else {
            self.expanded_paths.retain(|existing| existing != &path);
        }
    }

    fn cycle_choice(&mut self, prop_id: &str, delta: isize) {
        if prop_id == "indent_style" {
            cycle_index(&mut self.indent_style_idx, delta, INDENT_STYLES.len());
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.changed_only = !self.changed_only;
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn build_widget_element(&self, hooks: &PreviewHooks) -> Element {
        let mut tree = FileTree::new("/workspace")
            .entry_source(FileTreeEntrySource::provided(virtual_file_tree_listings()))
            .change_source(FileTreeChangeSource::provided(virtual_file_tree_changes()))
            .tree_focus_key("preview-file-tree");
        if self.expanded_paths.is_empty() {
            tree = tree.expanded_paths(["/workspace"]);
        } else {
            tree = tree.expanded_paths(self.expanded_paths.iter().cloned());
        }
        if self.changed_only {
            tree = tree.change_view(FileTreeChangeView::ChangedOnly);
        }
        if self.show_diff_stats {
            tree = tree.show_diff_stats(true);
        }
        if self.show_hidden {
            tree = tree.show_hidden(true);
        }
        if !self.show_icons {
            tree = tree.show_icons(false);
        }
        if !self.show_arrows {
            tree = tree.show_arrows(false);
        }
        if self.indent_style_idx != 0 {
            tree = tree.indent_style(INDENT_STYLES[self.indent_style_idx].2);
        }
        if !self.show_root {
            tree = tree.show_root(false);
        }
        if let Some(cb) = hooks.on_path_toggle.clone() {
            tree = tree.on_toggle(Callback::new(move |e: tui_lipan::FileTreeToggleEvent| {
                cb.emit(("expanded_paths", e.path.to_string(), e.expanded));
            }));
        }
        tree.into()
    }

    fn emit_widget_code(&self) -> String {
        let expanded_list = if self.expanded_paths.is_empty() {
            "\"/workspace\"".to_owned()
        } else {
            self.expanded_paths
                .iter()
                .map(|path| format!("{path:?}"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let mut code = format!(
            "FileTree::new(\"/workspace\")\n    .entry_source(FileTreeEntrySource::provided([\n        tui_lipan::FileTreeDirectoryListing::new(\n            \"/workspace\",\n            [\n                FileTreeEntry::directory(\".github\"),\n                FileTreeEntry::directory(\"docs\"),\n                FileTreeEntry::directory(\"src\"),\n                FileTreeEntry::file(\"Cargo.toml\"),\n            ],\n        ),\n        tui_lipan::FileTreeDirectoryListing::new(\n            \"/workspace/src\",\n            [\n                FileTreeEntry::file(\"main.rs\"),\n                FileTreeEntry::file(\"lib.rs\"),\n            ],\n        ),\n        tui_lipan::FileTreeDirectoryListing::new(\n            \"/workspace/docs\",\n            [FileTreeEntry::file(\"guide.md\")],\n        ),\n        tui_lipan::FileTreeDirectoryListing::new(\n            \"/workspace/.github\",\n            [FileTreeEntry::file(\"ci.yml\")],\n        ),\n    ]))\n    .change_source(tui_lipan::FileTreeChangeSource::provided([\n        tui_lipan::FileTreeChange::new(\n            \"src/main.rs\",\n            tui_lipan::FileTreeChangeStatus::Modified,\n        )\n        .kind(tui_lipan::FileKind::File)\n        .diff_stat(12, 3)\n        .staged(true),\n        tui_lipan::FileTreeChange::new(\n            \"docs/guide.md\",\n            tui_lipan::FileTreeChangeStatus::Added,\n        )\n        .kind(tui_lipan::FileKind::File)\n        .diff_stat(24, 0),\n    ]))\n    .expanded_paths([{expanded_list}])"
        );
        if self.changed_only {
            code.push_str("\n    .change_view(tui_lipan::FileTreeChangeView::ChangedOnly)");
        }
        if self.show_diff_stats {
            code.push_str("\n    .show_diff_stats(true)");
        }
        if self.show_hidden {
            code.push_str("\n    .show_hidden(true)");
        }
        if !self.show_icons {
            code.push_str("\n    .show_icons(false)");
        }
        if !self.show_arrows {
            code.push_str("\n    .show_arrows(false)");
        }
        if self.indent_style_idx != 0 {
            code.push_str(&format!(
                "\n    .indent_style({})",
                INDENT_STYLES[self.indent_style_idx].1
            ));
        }
        if !self.show_root {
            code.push_str("\n    .show_root(false)");
        }
        code
    }
}

// ---------------------------------------------------------------------------
// LogView
// ---------------------------------------------------------------------------

pub(super) const LOG_VIEW: WidgetMeta = WidgetMeta {
    id: WidgetId::LogView,
    name: "LogView",
    category: "Data",
    summary: "Filterable log stream with severity badges and selection",
    keywords: "logview logs stream filter levels trace debug info warn error",
    create: || Box::new(LogViewDemo::default()),
};

#[derive(Debug)]
struct LogViewDemo {
    filter: String,
    show_level: bool,
    case_sensitive: bool,
    border: bool,
}

impl Default for LogViewDemo {
    fn default() -> Self {
        Self {
            filter: String::new(),
            show_level: true,
            case_sensitive: false,
            border: true,
        }
    }
}

fn log_view_sample_entries() -> [LogEntry; 5] {
    [
        LogEntry::new(LogLevel::Info, "Server listening on 127.0.0.1:8080"),
        LogEntry::new(LogLevel::Debug, "Loaded 14 route handlers"),
        LogEntry::new(LogLevel::Warn, "Cache miss ratio above 25%"),
        LogEntry::new(LogLevel::Error, "Upstream timeout after 2500ms"),
        LogEntry::new(LogLevel::Info, "Retry succeeded in 18ms"),
    ]
}

impl WidgetDemo for LogViewDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        vec![
            PropSpec {
                id: "filter",
                label: "Filter",
                control: PropControl::Text(self.filter.clone()),
            },
            PropSpec {
                id: "show_level",
                label: "Show level",
                control: PropControl::Bool(self.show_level),
            },
            PropSpec {
                id: "case_sensitive",
                label: "Case sensitive",
                control: PropControl::Bool(self.case_sensitive),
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
            "show_level" => self.show_level = value,
            "case_sensitive" => self.case_sensitive = value,
            "border" => self.border = value,
            _ => {}
        }
    }

    fn set_text(&mut self, prop_id: &str, value: String) {
        if prop_id == "filter" {
            self.filter = value;
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.show_level = !self.show_level;
    }

    fn preferred_preview_height(&self) -> u16 {
        7
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn build_widget_element(&self, _hooks: &PreviewHooks) -> Element {
        let mut logs = LogView::new().entries(log_view_sample_entries());
        if !self.filter.is_empty() {
            logs = logs.filter(self.filter.clone());
        }
        if !self.show_level {
            logs = logs.show_level(false);
        }
        if !self.case_sensitive {
            logs = logs.case_sensitive(false);
        }
        if self.border {
            logs = logs.border(true);
        }
        logs.into()
    }

    fn emit_widget_code(&self) -> String {
        let mut code = String::from(
            "LogView::new()\n    .entries([\n        LogEntry::new(LogLevel::Info, \"Server listening on 127.0.0.1:8080\"),\n        LogEntry::new(LogLevel::Debug, \"Loaded 14 route handlers\"),\n        LogEntry::new(LogLevel::Warn, \"Cache miss ratio above 25%\"),\n        LogEntry::new(LogLevel::Error, \"Upstream timeout after 2500ms\"),\n        LogEntry::new(LogLevel::Info, \"Retry succeeded in 18ms\"),\n    ])",
        );
        if !self.filter.is_empty() {
            code.push_str(&format!("\n    .filter({:?})", self.filter));
        }
        if !self.show_level {
            code.push_str("\n    .show_level(false)");
        }
        if !self.case_sensitive {
            code.push_str("\n    .case_sensitive(false)");
        }
        if self.border {
            code.push_str("\n    .border(true)");
        }
        code
    }
}
