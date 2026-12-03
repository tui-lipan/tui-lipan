//! Lazy file tree widget.

mod component;
mod events;
mod explorer;
mod fs;
mod git;
mod mod_private;
mod provided_path;
mod watch;

pub use crate::style::FileIconPalette;
pub use events::{
    FileTreeEntryRequest, FileTreeEvent, FileTreeExplorerFocusOrigin, FileTreeToggleEvent,
};
pub use fs::{FileIconStyle, FileKind};
pub use git::{FileTreeGitStatusCache, GitChangeState, GitFileStatus, GitIconStyle};
pub(crate) use mod_private::FileTreeProps;

pub(crate) const EXPLORER_INPUT_KEY: &str = "__ft_input";
pub(crate) const TREE_INPUT_KEY: &str = "__ft_tree";

use crate::callback::Callback;
use crate::core::element::Element;
use crate::style::{BorderStyle, Color, Length, Padding, ScrollbarConfig, Style, StyleSlot};
use crate::widgets::{ScrollKeymap, TreeKeymap};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub use crate::utils::file_icons::FileIconOverride;

/// Optional style decorations for an exact [`FileTree`] path.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FileTreeItemStyle {
    /// Style applied to the full row.
    pub row: Option<Style>,
    /// Style patched onto the icon span.
    pub icon: Option<Style>,
    /// Style patched onto label spans before search highlighting.
    pub label: Option<Style>,
    /// Style patched onto right-aligned change metadata spans.
    pub suffix: Option<Style>,
}

impl FileTreeItemStyle {
    /// Create an empty item style decoration.
    pub fn new() -> Self {
        Self::default()
    }

    /// Set the full-row style.
    pub fn row(mut self, style: Style) -> Self {
        self.row = Some(style);
        self
    }

    /// Set the icon style patch.
    pub fn icon(mut self, style: Style) -> Self {
        self.icon = Some(style);
        self
    }

    /// Set the label style patch.
    pub fn label(mut self, style: Style) -> Self {
        self.label = Some(style);
        self
    }

    /// Set the right-side change metadata style patch.
    pub fn suffix(mut self, style: Style) -> Self {
        self.suffix = Some(style);
        self
    }
}

/// Truncation priority for right-aligned FileTree change metadata.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FileTreeSuffixPriority {
    /// Prefer keeping the file/directory label visible and truncate suffix metadata first.
    #[default]
    Label,
    /// Prefer keeping right-aligned suffix metadata visible and truncate the label first.
    Suffix,
}

/// Source-agnostic file tree change display mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FileTreeChangeView {
    /// Show all files under the configured root.
    #[default]
    AllFiles,
    /// Show only changed files and ancestor directories needed to group them.
    ChangedOnly,
}

/// Compatibility alias for the previous Git-specific display mode name.
pub type FileTreeGitView = FileTreeChangeView;

/// Source used to enumerate [`FileTree`] directory entries.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum FileTreeEntrySource {
    /// Enumerate the local filesystem on demand.
    #[default]
    Local,
    /// Use directory listings supplied by the application.
    ///
    /// A directory absent from this collection is pending. The widget renders its loading row and
    /// emits [`FileTreeEntryRequest`] through [`FileTree::on_entry_request`]. Add the completed
    /// listing to this collection and rebuild the widget to deliver the result without blocking the
    /// UI thread.
    Provided(Vec<FileTreeDirectoryListing>),
}

impl FileTreeEntrySource {
    /// Create an application-provided entry source from completed directory listings.
    pub fn provided(listings: impl IntoIterator<Item = FileTreeDirectoryListing>) -> Self {
        Self::Provided(listings.into_iter().collect())
    }
}

/// How a [`FileTree`] with [`FileTreeEntrySource::Local`] entries notices filesystem changes.
///
/// Every policy still honours [`FileTree::entry_refresh_token`] and
/// [`FileTree::git_refresh_token`]. Provided entry sources own their data and ignore the policy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FileTreeRefreshPolicy {
    /// Refresh only when the application changes a refresh token.
    #[default]
    Manual,
    /// Reread the root and expanded directories, and Git status, at this interval.
    Polling(std::time::Duration),
    /// Watch the root and every expanded directory, one level each, and reread a directory shortly
    /// after something in it changes. A directory that is reopened is reread too. With Git status
    /// shown, every directory whose contents can change `git status`, open or not, and the
    /// repository metadata are watched as well, and any change there refreshes Git status.
    ///
    /// The whole visible tree and Git status are still reread every 30 seconds to repair missed
    /// events. While anything cannot be watched, such as a directory on a filesystem that reports
    /// no events or a repository with more than 4,096 tracked directories, that interval drops to
    /// 5 seconds. Watching needs the `file-tree-watch` feature; without it
    /// this policy polls every 5 seconds.
    Watch,
}

/// One application-provided child entry in a [`FileTreeDirectoryListing`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileTreeEntry {
    /// Entry name relative to the listed directory.
    pub name: Arc<str>,
    /// Whether the entry is a directory. On a symlink, whether it resolves to one: the row stays
    /// a leaf, and only its icon changes.
    pub is_dir: bool,
    /// Whether the entry is a symbolic link.
    pub is_symlink: bool,
    /// Where the link points, as the link itself spells it. The widget cannot read a link on
    /// another host, so a provided tree that wants targets shown has to carry them.
    pub symlink_target: Option<Arc<str>>,
    /// Git status supplied by the application, when any.
    pub git_status: Option<GitFileStatus>,
    /// Whether ignore rules mark this entry as ignored.
    ///
    /// Ignored entries remain visible in normal browsing, matching the local source, but are
    /// excluded from explorer search results.
    pub ignored: bool,
}

impl FileTreeEntry {
    /// Create a provided file or directory entry.
    pub fn new(name: impl Into<Arc<str>>, is_dir: bool) -> Self {
        Self {
            name: name.into(),
            is_dir,
            is_symlink: false,
            symlink_target: None,
            git_status: None,
            ignored: false,
        }
    }

    /// Create a provided regular file entry.
    pub fn file(name: impl Into<Arc<str>>) -> Self {
        Self::new(name, false)
    }

    /// Create a provided directory entry.
    pub fn directory(name: impl Into<Arc<str>>) -> Self {
        Self::new(name, true)
    }

    /// Mark whether this entry is a symbolic link.
    pub fn symlink(mut self, is_symlink: bool) -> Self {
        self.is_symlink = is_symlink;
        self
    }

    /// Set where this symlink points, spelled the way the link itself spells it.
    ///
    /// Shown as `link → target` when [`FileTree::symlink_targets`] is on. Setting it also marks the
    /// entry as a symlink, since a target is only meaningful for one.
    pub fn symlink_target(mut self, target: impl Into<Arc<str>>) -> Self {
        self.symlink_target = Some(target.into());
        self.is_symlink = true;
        self
    }

    /// Set application-provided Git status for this entry.
    pub fn git_status(mut self, status: GitFileStatus) -> Self {
        self.git_status = Some(status);
        self
    }

    /// Mark whether ignore rules classify this entry as ignored.
    pub fn ignored(mut self, ignored: bool) -> Self {
        self.ignored = ignored;
        self
    }
}

/// Completed application-provided listing for one directory path.
#[derive(Clone, Debug)]
pub struct FileTreeDirectoryListing {
    /// Listed directory path, absolute or relative to the tree root.
    pub path: Arc<str>,
    /// Child entries, or an error message when listing failed.
    pub entries: Result<Arc<[FileTreeEntry]>, Arc<str>>,
}

impl PartialEq for FileTreeDirectoryListing {
    fn eq(&self, other: &Self) -> bool {
        if self.path != other.path {
            return false;
        }
        match (&self.entries, &other.entries) {
            (Ok(left), Ok(right)) => Arc::ptr_eq(left, right) || left == right,
            (Err(left), Err(right)) => Arc::ptr_eq(left, right) || left == right,
            (Ok(_), Err(_)) | (Err(_), Ok(_)) => false,
        }
    }
}

impl Eq for FileTreeDirectoryListing {}

impl FileTreeDirectoryListing {
    /// Create a successful directory listing.
    pub fn new(
        path: impl Into<Arc<str>>,
        entries: impl IntoIterator<Item = FileTreeEntry>,
    ) -> Self {
        Self {
            path: path.into(),
            entries: Ok(entries.into_iter().collect::<Vec<_>>().into()),
        }
    }

    /// Create a failed directory listing.
    pub fn error(path: impl Into<Arc<str>>, error: impl Into<Arc<str>>) -> Self {
        Self {
            path: path.into(),
            entries: Err(error.into()),
        }
    }
}

/// Source used for file change decorations and changed-only projection.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum FileTreeChangeSource {
    /// Discover changes from the local Git repository containing the tree root.
    #[default]
    Git,
    /// Use an app/server-provided virtual change set without local Git discovery.
    Provided(Vec<FileTreeChange>),
}

impl FileTreeChangeSource {
    /// Create a provided virtual change source.
    pub fn provided(changes: impl IntoIterator<Item = FileTreeChange>) -> Self {
        Self::Provided(changes.into_iter().collect())
    }
}

/// Status for a source-agnostic changed file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FileTreeChangeStatus {
    /// File was modified.
    Modified,
    /// File was added.
    Added,
    /// File was deleted.
    Deleted,
    /// File was renamed.
    Renamed,
    /// File is untracked/new to the source.
    Untracked,
    /// File has a conflict.
    Conflicted,
}

impl From<FileTreeChangeStatus> for GitChangeState {
    fn from(status: FileTreeChangeStatus) -> Self {
        match status {
            FileTreeChangeStatus::Modified => Self::Modified,
            FileTreeChangeStatus::Added => Self::Added,
            FileTreeChangeStatus::Deleted => Self::Deleted,
            FileTreeChangeStatus::Renamed => Self::Renamed,
            FileTreeChangeStatus::Untracked => Self::Untracked,
            FileTreeChangeStatus::Conflicted => Self::Conflicted,
        }
    }
}

/// App/server-provided file change entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileTreeChange {
    /// Changed path, either relative to the tree root or absolute under it.
    pub path: Arc<str>,
    /// Change status used for markers and styling.
    pub status: FileTreeChangeStatus,
    /// Optional virtual file kind. Defaults to `FileKind::File` for leaf rows.
    pub kind: Option<FileKind>,
    /// Added-line count for diff stats.
    pub additions: usize,
    /// Deleted-line count for diff stats.
    pub deletions: usize,
    /// Whether the status should render as staged. Defaults to unstaged.
    pub staged: bool,
}

impl FileTreeChange {
    /// Create a changed file entry.
    pub fn new(path: impl Into<Arc<str>>, status: FileTreeChangeStatus) -> Self {
        Self {
            path: path.into(),
            status,
            kind: None,
            additions: 0,
            deletions: 0,
            staged: false,
        }
    }

    /// Set the virtual file kind for this changed path.
    pub fn kind(mut self, kind: FileKind) -> Self {
        self.kind = Some(kind);
        self
    }

    /// Set diff statistics for this changed path.
    pub fn diff_stat(mut self, additions: usize, deletions: usize) -> Self {
        self.additions = additions;
        self.deletions = deletions;
        self
    }

    /// Set the added-line count for this changed path.
    pub fn additions(mut self, additions: usize) -> Self {
        self.additions = additions;
        self
    }

    /// Set the deleted-line count for this changed path.
    pub fn deletions(mut self, deletions: usize) -> Self {
        self.deletions = deletions;
        self
    }

    /// Mark this change as staged or unstaged.
    pub fn staged(mut self, staged: bool) -> Self {
        self.staged = staged;
        self
    }
}

/// Lazy-loading file explorer tree.
#[derive(Clone)]
pub struct FileTree {
    props: FileTreeProps,
}

impl FileTree {
    /// Create a new file tree rooted at `root`.
    pub fn new(root: impl Into<Arc<str>>) -> Self {
        Self {
            props: FileTreeProps {
                root: root.into(),
                entry_source: FileTreeEntrySource::default(),
                entry_refresh_token: 0,
                refresh_policy: FileTreeRefreshPolicy::default(),
                show_hidden: false,
                max_entries_per_dir: 2_000,
                show_icons: true,
                icon_style: FileIconStyle::default(),
                icon_palette: FileIconPalette::default(),
                icon_overrides: HashMap::new(),
                show_arrows: true,
                show_root: true,
                root_collapsible: true,
                expanded_arrow: "▼".into(),
                collapsed_arrow: "▶".into(),
                arrow_style: Style::default(),
                content_gap: 1,
                icon_gap: 1,
                indent_style: crate::widgets::IndentStyle::None,
                indent_guide_style: Style::default(),
                indent_guide_start_depth: 1,
                indent_width: 2,
                directory_icon: "[D]".into(),
                opened_directory_icon: "[D]".into(),
                file_icon: "[F]".into(),
                symlink_icon: "[L]".into(),
                other_icon: "[?]".into(),
                directory_label_style: Style::default(),
                file_label_style: Style::default(),
                hidden_style: Style::default(),
                ignored_style: Style::default(),
                loading_label: "loading...".into(),
                error_prefix: "error:".into(),
                width: Length::Flex(1),
                height: Length::Flex(1),
                style: Style::default(),
                hover_style: StyleSlot::Inherit,
                item_hover_style: StyleSlot::Inherit,
                selection_style: StyleSlot::Inherit,
                unfocused_selection_style: StyleSlot::Inherit,
                selected: None,
                clear_selection: false,
                selected_path: None,
                reveal_path: None,
                select_path: None,
                force_scroll_to_selected: false,
                expanded_paths: None,
                initial_expanded_paths: HashSet::new(),
                selection_symbol: None,
                selection_symbol_style: None,
                unfocused_selection_symbol_style: None,
                scrollbar: true,
                scrollbar_config: ScrollbarConfig::default(),
                scroll_keys: ScrollKeymap::default(),
                scroll_wheel: true,
                show_scroll_indicators: false,
                scroll_indicator_style: Style::default(),
                empty_text: Some("Directory is empty".into()),
                empty_text_style: Style::default(),
                empty_text_padding: Padding::default(),
                explorer: false,
                explorer_max_matches: explorer::DEFAULT_MAX_MATCHES,
                tree_focus_key: TREE_INPUT_KEY.into(),
                explorer_focus_key: EXPLORER_INPUT_KEY.into(),
                explorer_placeholder: "Find files...".into(),
                explorer_prefix: " ".into(),
                explorer_input_border: false,
                explorer_input_border_style: BorderStyle::Plain,
                explorer_input_padding: Padding {
                    left: 1,
                    right: 0,
                    top: 0,
                    bottom: 0,
                },
                explorer_input_style: Style::default(),
                explorer_input_focus_style: StyleSlot::Inherit,
                explorer_input_focus_content_style: Style::default(),
                explorer_placeholder_style: Style::default(),
                explorer_focus_placeholder_style: Style::default(),
                explorer_match_style: Style::default(),
                explorer_divider: true,
                explorer_divider_join_frame: true,
                explorer_divider_char: '─',
                explorer_divider_style: Style::default(),
                on_explorer_focus: None,
                on_explorer_blur: None,
                on_explorer_escape: None,
                activate_on_click: true,
                focusable: true,
                tab_stop: true,
                on_focus: None,
                on_blur: None,
                keymap: TreeKeymap::default(),
                git_status: true,
                highlight_changed_labels: false,
                change_source: FileTreeChangeSource::default(),
                change_view: FileTreeChangeView::default(),
                compact_directories: false,
                git_diff_stats: false,
                git_icon_style: GitIconStyle::NerdFont,
                git_status_padding_right: 0,
                git_status_cache: None,
                git_refresh_nonce: 0,
                git_marker_modified: "M".into(),
                git_marker_added: "A".into(),
                git_marker_deleted: "D".into(),
                git_marker_renamed: "R".into(),
                git_marker_untracked: "?".into(),
                git_marker_conflicted: "!".into(),
                // Resolve unset Git styles from the active theme during view construction.
                git_style_modified: None,
                git_style_added: None,
                git_style_deleted: None,
                git_style_renamed: None,
                git_style_untracked: None,
                git_style_conflicted: None,
                change_suffix_style: Style::default(),
                change_suffix_priority: FileTreeSuffixPriority::default(),
                symlink_targets: true,
                symlink_target_arrow: "→".into(),
                symlink_target_style: Style::default().dim(),
                path_styles: HashMap::new(),
                on_select: None,
                on_activate: None,
                on_ctrl_activate: None,
                host_drag: None,
                on_context_menu: None,
                on_toggle: None,
                on_entry_request: None,
            },
        }
    }

    /// Set the source used to enumerate directory entries.
    ///
    /// [`FileTreeEntrySource::Local`] is the default. With a provided source, missing expanded
    /// directories render the loading row and are requested through
    /// [`FileTree::on_entry_request`].
    pub fn entry_source(mut self, source: FileTreeEntrySource) -> Self {
        self.props.entry_source = source;
        self
    }

    /// Refresh local directory entries when this token changes.
    ///
    /// Any token change is applied once, including changes to a lower value. The refresh rereads
    /// the root and currently expanded directories in place, preserving expansion and explorer
    /// state. Provided entry sources own their data and ignore this token; Git status refreshes
    /// remain controlled separately by [`Self::git_refresh_token`].
    pub fn entry_refresh_token(mut self, token: u64) -> Self {
        self.props.entry_refresh_token = token;
        self
    }

    /// Choose how local entries notice filesystem changes. The default is
    /// [`FileTreeRefreshPolicy::Manual`].
    pub fn refresh_policy(mut self, policy: FileTreeRefreshPolicy) -> Self {
        self.props.refresh_policy = policy;
        self
    }

    /// Toggle hidden entries (dotfiles).
    pub fn show_hidden(mut self, show_hidden: bool) -> Self {
        self.props.show_hidden = show_hidden;
        self
    }

    /// Set max number of children loaded per directory.
    ///
    /// A directory over the cap keeps its first entries in display order: directories first, then
    /// by name.
    pub fn max_entries_per_dir(mut self, max_entries: usize) -> Self {
        self.props.max_entries_per_dir = max_entries.max(1);
        self
    }

    /// Toggle file and directory icons independently of expansion arrows.
    pub fn show_icons(mut self, show_icons: bool) -> Self {
        self.props.show_icons = show_icons;
        self
    }

    /// Set icon style for file tree items.
    pub fn icon_style(mut self, style: FileIconStyle) -> Self {
        self.props.icon_style = style;
        self
    }

    /// Set the color palette for file icons.
    pub fn icon_palette(mut self, palette: FileIconPalette) -> Self {
        self.props.icon_palette = palette;
        self
    }

    /// Add a custom icon override for a file extension or name.
    ///
    /// The `pattern` can be a file extension (e.g., "rs", "md") or a full filename (e.g., "README.md").
    /// The icon will be used for files matching this pattern.
    pub fn icon_override(
        mut self,
        pattern: impl Into<Arc<str>>,
        icon: impl Into<Arc<str>>,
        color: Option<Color>,
    ) -> Self {
        self.props.icon_overrides.insert(
            pattern.into(),
            FileIconOverride {
                icon: icon.into(),
                color,
            },
        );
        self
    }

    /// Toggle expansion arrows independently of file icons and icon style.
    ///
    /// Files reserve the same arrow column as directories so sibling labels align.
    /// Branch guides extend through unused arrow cells, retaining the configured `content_gap`.
    /// Set both `show_icons(false)` and `show_arrows(false)` for labels only.
    pub fn show_arrows(mut self, show: bool) -> Self {
        self.props.show_arrows = show;
        self
    }

    /// Toggle the root directory row (default true).
    ///
    /// Set to false to omit the root row and render its top-level entries at depth 0 without a
    /// heading. The hidden root stays expanded even if [`Self::root_collapsible`] is true.
    pub fn show_root(mut self, show: bool) -> Self {
        self.props.show_root = show;
        self
    }

    /// Let the root row collapse (default true).
    ///
    /// Set to false to make the root a fixed heading: it stays open, draws no arrow, and its
    /// children hang beneath its first glyph. Other directories keep their arrows.
    pub fn root_collapsible(mut self, collapsible: bool) -> Self {
        self.props.root_collapsible = collapsible;
        self
    }

    /// Set the expanded-directory arrow (default `▼`).
    pub fn expanded_arrow(mut self, arrow: impl Into<Arc<str>>) -> Self {
        self.props.expanded_arrow = arrow.into();
        self
    }

    /// Set the collapsed-directory arrow (default `▶`).
    pub fn collapsed_arrow(mut self, arrow: impl Into<Arc<str>>) -> Self {
        self.props.collapsed_arrow = arrow.into();
        self
    }

    /// Set expansion arrow style, independently of icon and label styles.
    pub fn arrow_style(mut self, style: Style) -> Self {
        self.props.arrow_style = style;
        self
    }

    /// Set blank cells between guides/disclosure arrows and item content (default 1).
    ///
    /// Applies with arrows enabled or disabled. Branch guides fill unused arrow glyph cells,
    /// then leave this gap blank before the optional file icon and label. A root without an
    /// arrow has no structural prefix and gets no leading gap. Zero is allowed.
    pub fn content_gap(mut self, cells: u16) -> Self {
        self.props.content_gap = cells;
        self
    }

    /// Set blank cells after file and directory icons (default 1).
    ///
    /// Zero places the label directly after its icon. Ignored when icons are hidden.
    pub fn icon_gap(mut self, cells: u16) -> Self {
        self.props.icon_gap = cells;
        self
    }

    /// Set style of indentation guides.
    pub fn indent_style(mut self, style: crate::widgets::IndentStyle) -> Self {
        self.props.indent_style = style;
        self
    }

    /// Set style for indent guides.
    pub fn indent_guide_style(mut self, style: Style) -> Self {
        self.props.indent_guide_style = style;
        self
    }

    /// Set the first non-root depth that renders indentation guides (default 1).
    pub fn indent_guide_start_depth(mut self, depth: usize) -> Self {
        self.props.indent_guide_start_depth = depth.max(1);
        self
    }

    /// Set indentation cells per hierarchy level (default 2).
    pub fn indent_width(mut self, width: u16) -> Self {
        self.props.indent_width = width;
        self
    }

    /// Set directory icon.
    pub fn directory_icon(mut self, icon: impl Into<Arc<str>>) -> Self {
        self.props.directory_icon = icon.into();
        self
    }

    /// Set "opened directory" icon.
    pub fn opened_directory_icon(mut self, icon: impl Into<Arc<str>>) -> Self {
        self.props.opened_directory_icon = icon.into();
        self
    }

    /// Set regular file icon.
    pub fn file_icon(mut self, icon: impl Into<Arc<str>>) -> Self {
        self.props.file_icon = icon.into();
        self
    }

    /// Set symlink icon.
    pub fn symlink_icon(mut self, icon: impl Into<Arc<str>>) -> Self {
        self.props.symlink_icon = icon.into();
        self
    }

    /// Set "other type" icon.
    pub fn other_icon(mut self, icon: impl Into<Arc<str>>) -> Self {
        self.props.other_icon = icon.into();
        self
    }

    /// Set the label style for directory rows.
    pub fn directory_label_style(mut self, style: Style) -> Self {
        self.props.directory_label_style = style;
        self
    }

    /// Set the label style for regular file rows.
    pub fn file_label_style(mut self, style: Style) -> Self {
        self.props.file_label_style = style;
        self
    }

    /// Set the style patched onto the icon and label of a hidden entry: one whose name starts with
    /// a dot. `Style::new().dim()` sets dotfiles back without hiding them; the default leaves them
    /// looking like any other row.
    ///
    /// A path style or a change-status label style still patches over it.
    pub fn hidden_style(mut self, style: Style) -> Self {
        self.props.hidden_style = style;
        self
    }

    /// Set the style patched onto the icon and label of an entry that ignore rules exclude, such
    /// as a `target/` build directory and everything in it. The default leaves them looking like
    /// any other row.
    ///
    /// Local trees learn ignored paths from Git status, so they need a Git change source. A provided
    /// tree reads [`FileTreeEntry::ignored`]. A path style or a change-status label style still
    /// patches over it.
    pub fn ignored_style(mut self, style: Style) -> Self {
        self.props.ignored_style = style;
        self
    }

    /// Set item decorations for an exact path under the effective root.
    pub fn path_style(mut self, path: impl Into<Arc<str>>, style: FileTreeItemStyle) -> Self {
        self.props.path_styles.insert(path.into(), style);
        self
    }

    /// Set item decorations for exact paths under the effective root.
    pub fn path_styles(
        mut self,
        styles: impl IntoIterator<Item = (impl Into<Arc<str>>, FileTreeItemStyle)>,
    ) -> Self {
        self.props
            .path_styles
            .extend(styles.into_iter().map(|(path, style)| (path.into(), style)));
        self
    }

    /// Set loading row label.
    pub fn loading_label(mut self, label: impl Into<Arc<str>>) -> Self {
        self.props.loading_label = label.into();
        self
    }

    /// Set load-error prefix.
    pub fn error_prefix(mut self, prefix: impl Into<Arc<str>>) -> Self {
        self.props.error_prefix = prefix.into();
        self
    }

    /// Set width.
    pub fn width(mut self, width: Length) -> Self {
        self.props.width = width;
        self
    }

    /// Set height.
    pub fn height(mut self, height: Length) -> Self {
        self.props.height = height;
        self
    }

    /// Set base style.
    pub fn style(mut self, style: Style) -> Self {
        self.props.style = style;
        self
    }

    /// Set hovered style.
    pub fn hover_style(mut self, style: Style) -> Self {
        self.props.hover_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the themed hovered style.
    pub fn extend_hover_style(mut self, style: Style) -> Self {
        self.props.hover_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit the themed hovered style.
    pub fn inherit_hover_style(mut self) -> Self {
        self.props.hover_style = StyleSlot::Inherit;
        self
    }

    /// Set hover style slot directly for composite forwarding.
    pub fn hover_style_slot(mut self, slot: StyleSlot) -> Self {
        self.props.hover_style = slot;
        self
    }

    /// Set hovered row style.
    pub fn item_hover_style(mut self, style: Style) -> Self {
        self.props.item_hover_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the themed hovered row style.
    pub fn extend_item_hover_style(mut self, style: Style) -> Self {
        self.props.item_hover_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit the themed hovered row style.
    pub fn inherit_item_hover_style(mut self) -> Self {
        self.props.item_hover_style = StyleSlot::Inherit;
        self
    }

    /// Set item-hover style slot directly for composite forwarding.
    pub fn item_hover_style_slot(mut self, slot: StyleSlot) -> Self {
        self.props.item_hover_style = slot;
        self
    }

    /// Set selected row style.
    pub fn selection_style(mut self, style: Style) -> Self {
        self.props.selection_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the themed selected row style.
    pub fn extend_selection_style(mut self, style: Style) -> Self {
        self.props.selection_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit the themed selected row style.
    pub fn inherit_selection_style(mut self) -> Self {
        self.props.selection_style = StyleSlot::Inherit;
        self
    }

    /// Set selected row style slot directly for composite forwarding.
    pub fn selection_style_slot(mut self, slot: StyleSlot) -> Self {
        self.props.selection_style = slot;
        self
    }

    /// Set selected row style while the file tree is not focused.
    pub fn unfocused_selection_style(mut self, style: Style) -> Self {
        self.props.unfocused_selection_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the themed selected row style while the file tree is not focused.
    pub fn extend_unfocused_selection_style(mut self, style: Style) -> Self {
        self.props.unfocused_selection_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit the themed selected row style while the file tree is not focused.
    pub fn inherit_unfocused_selection_style(mut self) -> Self {
        self.props.unfocused_selection_style = StyleSlot::Inherit;
        self
    }

    /// Set unfocused selected row style slot directly for composite forwarding.
    pub fn unfocused_selection_style_slot(mut self, slot: StyleSlot) -> Self {
        self.props.unfocused_selection_style = slot;
        self
    }

    /// Set the selected visible row index.
    pub fn selected(mut self, selected: usize) -> Self {
        self.props.selected = Some(selected);
        self
    }

    /// Clear the selection highlight (no current row).
    ///
    /// When `true`, this is authoritative over both the controlled `selected`
    /// prop and internal selection state. See [`crate::widgets::Tree::selected`] (passing `None`).
    pub fn clear_selection(mut self, clear: bool) -> Self {
        self.props.clear_selection = clear;
        self
    }

    /// Select a visible row by path.
    ///
    /// The path may be absolute under the tree root or relative to it. Selection is a no-op when
    /// the normalized path is outside the root or is not present in the current visible projection.
    pub fn selected_path(mut self, path: impl Into<Arc<str>>) -> Self {
        self.props.selected_path = Some(path.into());
        self
    }

    /// Reveal a path by expanding/loading ancestor directories when possible.
    ///
    /// The path may be absolute under the tree root or relative to it. Revealing is a no-op for
    /// paths outside the root, paths hidden by `show_hidden(false)`, unreadable directories, capped
    /// directory entries, and paths absent from the active all-files/changed-only projection.
    pub fn reveal_path(mut self, path: impl Into<Arc<str>>) -> Self {
        self.props.reveal_path = Some(path.into());
        self
    }

    /// Reveal and select a path, forcing scroll to the row when it is visible.
    ///
    /// This combines `reveal_path` and `selected_path` behavior. With controlled
    /// `expanded_paths`, the path can only be revealed when the controlled expansion set (plus this
    /// reveal request for rendering) makes the ancestors available to load.
    pub fn select_path(mut self, path: impl Into<Arc<str>>) -> Self {
        self.props.select_path = Some(path.into());
        self
    }

    /// Force scroll to make the selected item visible on next render.
    pub fn force_scroll_to_selected(mut self, force: bool) -> Self {
        self.props.force_scroll_to_selected = force;
        self
    }

    /// Control expanded directory paths.
    pub fn expanded_paths(mut self, paths: impl IntoIterator<Item = impl Into<Arc<str>>>) -> Self {
        self.props.expanded_paths = Some(paths.into_iter().map(Into::into).collect::<HashSet<_>>());
        self
    }

    /// Seed expansion state the tree then owns, so an application can restore what was expanded
    /// before the tree was unmounted or re-rooted.
    ///
    /// Paths may be absolute under the tree root or relative to it; paths outside the root are
    /// ignored. They are applied when the tree mounts and whenever the root changes, and never
    /// again — later edits to this set do not disturb expansion the user has since changed. Pair it
    /// with [`Self::on_toggle`] to record what to seed next time.
    ///
    /// Ancestors are deliberately *not* expanded along with a seeded path: collapsing a directory
    /// leaves what is inside it expanded, so seeding a descendant must not reopen the parent the
    /// user closed. A seeded path becomes visible when its parent is expanded again.
    ///
    /// Ignored when [`Self::expanded_paths`] controls expansion, which is authoritative on its own.
    pub fn initial_expanded_paths(
        mut self,
        paths: impl IntoIterator<Item = impl Into<Arc<str>>>,
    ) -> Self {
        self.props.initial_expanded_paths = paths.into_iter().map(Into::into).collect();
        self
    }

    /// Set selected row prefix symbol.
    pub fn selection_symbol(mut self, symbol: Option<impl Into<Arc<str>>>) -> Self {
        self.props.selection_symbol = symbol.map(Into::into);
        self
    }

    /// Set selected row prefix style.
    pub fn selection_symbol_style(mut self, style: Option<Style>) -> Self {
        self.props.selection_symbol_style = style;
        self
    }

    /// Set selected row prefix style while the file tree is not focused.
    pub fn unfocused_selection_symbol_style(mut self, style: Option<Style>) -> Self {
        self.props.unfocused_selection_symbol_style = style;
        self
    }

    /// Toggle scrollbar.
    pub fn scrollbar(mut self, scrollbar: bool) -> Self {
        self.props.scrollbar = scrollbar;
        self
    }

    /// Set scrollbar configuration.
    pub fn scrollbar_config(mut self, config: ScrollbarConfig) -> Self {
        self.props.scrollbar_config = config;
        self
    }

    /// Configure keyboard scrolling bindings.
    pub fn scroll_keys(mut self, keys: ScrollKeymap) -> Self {
        self.props.scroll_keys = keys;
        self
    }

    /// Enable mouse wheel scrolling.
    pub fn scroll_wheel(mut self, enabled: bool) -> Self {
        self.props.scroll_wheel = enabled;
        self
    }

    /// Toggle hidden-row indicators (`N more`).
    pub fn show_scroll_indicators(mut self, show: bool) -> Self {
        self.props.show_scroll_indicators = show;
        self
    }

    /// Set hidden-row indicator style.
    pub fn scroll_indicator_style(mut self, style: Style) -> Self {
        self.props.scroll_indicator_style = style;
        self
    }

    /// Set empty-state text.
    pub fn empty_text(mut self, text: impl Into<Arc<str>>) -> Self {
        self.props.empty_text = Some(text.into());
        self
    }

    /// Set empty-state style.
    pub fn empty_text_style(mut self, style: Style) -> Self {
        self.props.empty_text_style = style;
        self
    }

    /// Set the inset around the empty-state text.
    ///
    /// The tree's own rows are flush with the surface because the root row starts the hierarchy
    /// there, but a placeholder is prose rather than a row, and applications usually align it with
    /// their other empty states instead. Defaults to none, which keeps it flush with the rows.
    pub fn empty_text_padding(mut self, padding: impl Into<Padding>) -> Self {
        self.props.empty_text_padding = padding.into();
        self
    }

    /// Toggle explorer filter input above the tree.
    pub fn explorer(mut self, explorer: bool) -> Self {
        self.props.explorer = explorer;
        self
    }

    /// Set how many matches an explorer query shows. Defaults to 1000.
    ///
    /// A query keeps its best-scoring matches, so a short one in a large tree still answers
    /// quickly and lists the closest names. The input's counter reads `shown/total` when some
    /// matches are left out. Values below 1 are treated as 1.
    pub fn explorer_max_matches(mut self, max_matches: usize) -> Self {
        self.props.explorer_max_matches = max_matches;
        self
    }

    /// Set the key used to focus the tree inside this composite widget.
    pub fn tree_focus_key(mut self, key: impl Into<Arc<str>>) -> Self {
        self.props.tree_focus_key = key.into();
        self
    }

    /// Set the key used to focus the explorer input inside this composite widget.
    pub fn explorer_focus_key(mut self, key: impl Into<Arc<str>>) -> Self {
        self.props.explorer_focus_key = key.into();
        self
    }

    /// Set explorer placeholder text.
    pub fn explorer_placeholder(mut self, text: impl Into<Arc<str>>) -> Self {
        self.props.explorer_placeholder = text.into();
        self
    }

    /// Set explorer input prefix text.
    pub fn explorer_prefix(mut self, prefix: impl Into<Arc<str>>) -> Self {
        self.props.explorer_prefix = prefix.into();
        self
    }

    /// Toggle explorer input border.
    pub fn explorer_input_border(mut self, border: bool) -> Self {
        self.props.explorer_input_border = border;
        self
    }

    /// Set explorer input border style.
    pub fn explorer_input_border_style(mut self, style: BorderStyle) -> Self {
        self.props.explorer_input_border_style = style;
        self
    }

    /// Set explorer input padding.
    pub fn explorer_input_padding(mut self, padding: impl Into<Padding>) -> Self {
        self.props.explorer_input_padding = padding.into();
        self
    }

    /// Set explorer input style.
    pub fn explorer_input_style(mut self, style: Style) -> Self {
        self.props.explorer_input_style = style;
        self
    }

    /// Set explorer input style when focused.
    pub fn explorer_input_focus_style(mut self, style: Style) -> Self {
        self.props.explorer_input_focus_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the themed explorer input focus style.
    pub fn extend_explorer_input_focus_style(mut self, style: Style) -> Self {
        self.props.explorer_input_focus_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit the themed explorer input focus style.
    pub fn inherit_explorer_input_focus_style(mut self) -> Self {
        self.props.explorer_input_focus_style = StyleSlot::Inherit;
        self
    }

    /// Set explorer input focus style slot directly for composite forwarding.
    pub fn explorer_input_focus_style_slot(mut self, slot: StyleSlot) -> Self {
        self.props.explorer_input_focus_style = slot;
        self
    }

    /// Set focused explorer input content text style.
    pub fn explorer_input_focus_content_style(mut self, style: Style) -> Self {
        self.props.explorer_input_focus_content_style = style;
        self
    }

    /// Set explorer placeholder style.
    pub fn explorer_placeholder_style(mut self, style: Style) -> Self {
        self.props.explorer_placeholder_style = style;
        self
    }

    /// Set explorer placeholder style when focused.
    pub fn explorer_focus_placeholder_style(mut self, style: Style) -> Self {
        self.props.explorer_focus_placeholder_style = style;
        self
    }

    /// Set explorer search match highlight style.
    pub fn explorer_match_style(mut self, style: Style) -> Self {
        self.props.explorer_match_style = style;
        self
    }

    /// Toggle divider below the explorer input.
    pub fn explorer_divider(mut self, show: bool) -> Self {
        self.props.explorer_divider = show;
        self
    }

    /// Toggle frame-join behavior for explorer divider.
    pub fn explorer_divider_join_frame(mut self, join: bool) -> Self {
        self.props.explorer_divider_join_frame = join;
        self
    }

    /// Set divider character for explorer divider.
    pub fn explorer_divider_char(mut self, ch: char) -> Self {
        self.props.explorer_divider_char = ch;
        self
    }

    /// Set explorer divider style.
    pub fn explorer_divider_style(mut self, style: Style) -> Self {
        self.props.explorer_divider_style = style;
        self
    }

    /// Set the callback fired when the explorer input receives focus.
    pub fn on_explorer_focus(mut self, cb: Callback<FileTreeExplorerFocusOrigin>) -> Self {
        self.props.on_explorer_focus = Some(cb);
        self
    }

    /// Set the callback fired when the explorer input loses focus.
    pub fn on_explorer_blur(mut self, cb: Callback<()>) -> Self {
        self.props.on_explorer_blur = Some(cb);
        self
    }

    /// Set the callback fired when Escape or an outside tree/divider click leaves an explorer
    /// focused directly by pointer.
    ///
    /// Explorer focus entered from the tree with `/` returns to the tree instead and does not emit
    /// this callback. Without a callback, pointer-entered explorer focus also returns to the tree.
    pub fn on_explorer_escape(mut self, cb: Callback<()>) -> Self {
        self.props.on_explorer_escape = Some(cb);
        self
    }

    /// Set tree activation behavior for mouse clicks.
    pub fn activate_on_click(mut self, activate_on_click: bool) -> Self {
        self.props.activate_on_click = activate_on_click;
        self
    }

    /// Control focusability.
    pub fn focusable(mut self, focusable: bool) -> Self {
        self.props.focusable = focusable;
        self
    }

    /// Control whether the file tree participates in Tab / Shift+Tab traversal.
    pub fn tab_stop(mut self, tab_stop: bool) -> Self {
        self.props.tab_stop = tab_stop;
        self
    }

    /// Set the callback fired when the file tree gains focus.
    pub fn on_focus(mut self, cb: Callback<()>) -> Self {
        self.props.on_focus = Some(cb);
        self
    }

    /// Set the callback fired when the file tree loses focus.
    pub fn on_blur(mut self, cb: Callback<()>) -> Self {
        self.props.on_blur = Some(cb);
        self
    }

    /// Set the callback fired when a provided entry source needs a directory listing.
    ///
    /// The callback should only enqueue application work. Perform remote or other blocking I/O in
    /// a [`crate::Command`], then rebuild the widget with a matching
    /// [`FileTreeDirectoryListing`] in [`FileTreeEntrySource::Provided`].
    pub fn on_entry_request(mut self, cb: Callback<FileTreeEntryRequest>) -> Self {
        self.props.on_entry_request = Some(cb);
        self
    }

    /// Configure expand/collapse keymap.
    pub fn keymap(mut self, keymap: TreeKeymap) -> Self {
        self.props.keymap = keymap;
        self
    }

    /// Toggle Git status decorations.
    pub fn git_status(mut self, enabled: bool) -> Self {
        self.props.git_status = enabled;
        self
    }

    /// Toggle applying change status styles to file and directory labels.
    ///
    /// Status indicators remain styled independently. The default is `false`, so
    /// file names keep their regular file-kind styling while dirty state is shown
    /// in the right-aligned metadata.
    pub fn highlight_changed_labels(mut self, enabled: bool) -> Self {
        self.props.highlight_changed_labels = enabled;
        self
    }

    /// Set the changed-file display mode using the Git-compatible alias.
    pub fn git_view(mut self, view: FileTreeGitView) -> Self {
        self.props.change_view = view;
        self
    }

    /// Set the source used for changed-file decorations and changed-only projection.
    pub fn change_source(mut self, source: FileTreeChangeSource) -> Self {
        self.props.change_source = source;
        self
    }

    /// Set the source-agnostic changed-file display mode.
    pub fn change_view(mut self, view: FileTreeChangeView) -> Self {
        self.props.change_view = view;
        self
    }

    /// Fold a run of directories that each hold only one subdirectory into a single row, so a
    /// change in `src/widgets/file_tree` reads as one `src/widgets/file_tree` row instead of three
    /// nested ones. The row stands for the deepest directory: expanding, selecting, or activating
    /// it addresses that path. Off by default.
    ///
    /// Only the changed-only view folds, since it knows the whole tree up front; browsing loads a
    /// directory only when it opens. An explorer query unfolds the tree while it is active, so each
    /// match is highlighted in its own row.
    pub fn compact_directories(mut self, enabled: bool) -> Self {
        self.props.compact_directories = enabled;
        self
    }

    /// Toggle changed-only mode using the Git-compatible builder name.
    pub fn git_changed_only(mut self, enabled: bool) -> Self {
        self.props.change_view = if enabled {
            FileTreeChangeView::ChangedOnly
        } else {
            FileTreeChangeView::AllFiles
        };
        self
    }

    /// Toggle diff statistics decorations for any change source.
    pub fn show_diff_stats(self, enabled: bool) -> Self {
        self.git_diff_stats(enabled)
    }

    /// Toggle diff statistics decorations using the Git-compatible builder name.
    pub fn git_diff_stats(mut self, enabled: bool) -> Self {
        self.props.git_diff_stats = enabled;
        self
    }

    /// Set icon style for Git status indicators.
    pub fn git_icon_style(mut self, style: GitIconStyle) -> Self {
        self.props.git_icon_style = style;
        self
    }

    /// Blank cells after the final Git status marker. Default 0.
    ///
    /// Set to 1 for Nerd Font icons that need a following blank cell to render at full size.
    /// Applies only when status markers are visible; diff statistics alone receive no padding.
    pub fn git_status_padding_right(mut self, cells: u16) -> Self {
        self.props.git_status_padding_right = cells;
        self
    }

    /// Retain successful local Git snapshots across mounts of trees sharing this cache.
    ///
    /// Cached status is rendered immediately and revalidated in the background. The cache is used
    /// only with local entries and [`FileTreeChangeSource::Git`].
    pub fn git_status_cache(mut self, cache: FileTreeGitStatusCache) -> Self {
        self.props.git_status_cache = Some(cache);
        self
    }

    /// Request an immediate Git status refresh.
    ///
    /// Call this when building the widget in response to a user action.
    pub fn refresh_git_status(mut self) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static FILE_TREE_REFRESH_NONCE: AtomicU64 = AtomicU64::new(1);
        self.props.git_refresh_nonce = FILE_TREE_REFRESH_NONCE.fetch_add(1, Ordering::Relaxed);
        self
    }

    /// Set explicit refresh token for Git status loading.
    ///
    /// When the token changes, the component triggers a new background refresh.
    pub fn git_refresh_token(mut self, token: u64) -> Self {
        self.props.git_refresh_nonce = token;
        self
    }

    /// Set marker for `Modified` git status.
    pub fn git_marker_modified(mut self, marker: impl Into<Arc<str>>) -> Self {
        self.props.git_marker_modified = marker.into();
        self
    }

    /// Set marker for `Added` git status.
    pub fn git_marker_added(mut self, marker: impl Into<Arc<str>>) -> Self {
        self.props.git_marker_added = marker.into();
        self
    }

    /// Set marker for `Deleted` git status.
    pub fn git_marker_deleted(mut self, marker: impl Into<Arc<str>>) -> Self {
        self.props.git_marker_deleted = marker.into();
        self
    }

    /// Set marker for `Renamed` git status.
    pub fn git_marker_renamed(mut self, marker: impl Into<Arc<str>>) -> Self {
        self.props.git_marker_renamed = marker.into();
        self
    }

    /// Set marker for `Untracked` git status.
    pub fn git_marker_untracked(mut self, marker: impl Into<Arc<str>>) -> Self {
        self.props.git_marker_untracked = marker.into();
        self
    }

    /// Set marker for `Conflicted` git status.
    pub fn git_marker_conflicted(mut self, marker: impl Into<Arc<str>>) -> Self {
        self.props.git_marker_conflicted = marker.into();
        self
    }

    /// Replace the `Modified` Git style. Unset styles follow the active theme.
    /// An explicitly empty style also replaces the theme role.
    pub fn git_style_modified(mut self, style: Style) -> Self {
        self.props.git_style_modified = Some(style);
        self
    }

    /// Replace the `Added` Git style. Unset styles follow the active theme.
    /// An explicitly empty style also replaces the theme role.
    pub fn git_style_added(mut self, style: Style) -> Self {
        self.props.git_style_added = Some(style);
        self
    }

    /// Replace the `Deleted` Git style. Unset styles follow the active theme.
    /// An explicitly empty style also replaces the theme role.
    pub fn git_style_deleted(mut self, style: Style) -> Self {
        self.props.git_style_deleted = Some(style);
        self
    }

    /// Replace the `Renamed` Git style. Unset styles follow the active theme.
    /// An explicitly empty style also replaces the theme role.
    pub fn git_style_renamed(mut self, style: Style) -> Self {
        self.props.git_style_renamed = Some(style);
        self
    }

    /// Replace the `Untracked` Git style. Unset styles follow the active theme.
    /// An explicitly empty style also replaces the theme role.
    pub fn git_style_untracked(mut self, style: Style) -> Self {
        self.props.git_style_untracked = Some(style);
        self
    }

    /// Replace the `Conflicted` Git style. Unset styles follow the active theme.
    /// An explicitly empty style also replaces the theme role.
    pub fn git_style_conflicted(mut self, style: Style) -> Self {
        self.props.git_style_conflicted = Some(style);
        self
    }

    /// Set a source-agnostic style patch for right-aligned change metadata.
    pub fn change_suffix_style(mut self, style: Style) -> Self {
        self.props.change_suffix_style = style;
        self
    }

    /// Set a Git-compatible style patch for right-aligned change metadata.
    pub fn git_suffix_style(self, style: Style) -> Self {
        self.change_suffix_style(style)
    }

    /// Show where each symlink points, as `link → target` (default `true`).
    ///
    /// The target is the link's own text, the way `ls -l` reports it, so a relative link stays
    /// relative. It sits against the name as part of the row's label, so any change metadata still
    /// right-aligns past it, and a narrow row trims the target with the label rather than the
    /// markers.
    ///
    /// Local trees read the target when a directory is listed. A tree served through
    /// [`FileTree::entry_source`] shows only what its entries carry in
    /// [`FileTreeEntry::symlink_target`], since the widget cannot follow a link on another host.
    pub fn symlink_targets(mut self, show: bool) -> Self {
        self.props.symlink_targets = show;
        self
    }

    /// Set what separates a symlink from its target (default `"→"`).
    ///
    /// A terminal whose font has no arrow can ask for `"->"` instead.
    pub fn symlink_target_arrow(mut self, arrow: impl Into<Arc<str>>) -> Self {
        self.props.symlink_target_arrow = arrow.into();
        self
    }

    /// Set the style of the arrow and target after a symlink's name (default dim).
    pub fn symlink_target_style(mut self, style: Style) -> Self {
        self.props.symlink_target_style = style;
        self
    }

    /// Set whether labels or right-aligned change metadata win when rows are narrow.
    pub fn change_suffix_priority(mut self, priority: FileTreeSuffixPriority) -> Self {
        self.props.change_suffix_priority = priority;
        self
    }

    /// Set Git-compatible truncation priority for right-aligned change metadata.
    pub fn git_suffix_priority(self, priority: FileTreeSuffixPriority) -> Self {
        self.change_suffix_priority(priority)
    }

    /// Set selection callback.
    pub fn on_select(mut self, cb: Callback<FileTreeEvent>) -> Self {
        self.props.on_select = Some(cb);
        self
    }

    /// Activate an entry with Ctrl+click or Ctrl+Enter, separately from normal activation.
    ///
    /// When set, these gestures invoke this callback instead of `on_activate`. Ordinary
    /// selection callbacks still run for pointer selection.
    pub fn on_ctrl_activate(mut self, cb: Callback<FileTreeEvent>) -> Self {
        self.props.on_ctrl_activate = Some(cb);
        self
    }

    /// Let the user drag entries out of the app, to other applications.
    ///
    /// When a drag begins on an entry, in a host terminal that supports drag and drop (see
    /// [`crate::dnd`]), `offer` decides what it offers from the entry's [`FileTreeEvent`]. For the
    /// common case, offering the entry itself, use [`Self::drag_files_out`].
    pub fn host_drag(
        mut self,
        offer: impl Fn(&FileTreeEvent) -> Option<crate::dnd::HostDrag> + 'static,
    ) -> Self {
        self.props.host_drag = Some(mod_private::FileTreeHostDrag(std::rc::Rc::new(offer)));
        self
    }

    /// Let the user drag files and directories out of the app: a drop in a file manager copies
    /// them, and a drop in an editor or a shell gets their paths.
    ///
    /// The tree's paths must name files on this machine, as they do when it reads them itself.
    /// Use [`Self::host_drag`] to offer something else, such as a move, or to hear how a drag
    /// ended.
    pub fn drag_files_out(self) -> Self {
        self.host_drag(|entry| Some(crate::dnd::HostDrag::files([entry.path.as_ref()])))
    }

    /// Handle a right-button press on a visible entry without selecting, activating,
    /// or toggling it. The file event carries its full path and kind; the mouse
    /// event provides a terminal-content-space anchor for a context menu.
    pub fn on_context_menu(
        mut self,
        cb: Callback<(FileTreeEvent, crate::core::event::MouseEvent)>,
    ) -> Self {
        self.props.on_context_menu = Some(cb);
        self
    }

    /// Fired when a row is activated (Enter, or click when `activate_on_click` is true).
    pub fn on_activate(mut self, cb: Callback<FileTreeEvent>) -> Self {
        self.props.on_activate = Some(cb);
        self
    }

    /// Set expand/collapse callback.
    pub fn on_toggle(mut self, cb: Callback<FileTreeToggleEvent>) -> Self {
        self.props.on_toggle = Some(cb);
        self
    }
}

impl From<FileTree> for Element {
    fn from(file_tree: FileTree) -> Self {
        let root_key = file_tree.props.root.clone();
        crate::child(component::FileTreeComponent::new, file_tree.props).key(root_key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};
    use std::sync::Arc;

    #[test]
    fn untracked_code_is_an_unstaged_change() {
        use git::{GitChangeState, status_from_code};
        let status = status_from_code("??").expect("untracked is a change");
        assert_eq!(status.unstaged, Some(GitChangeState::Untracked));
        assert_eq!(status.staged, None);
    }

    #[test]
    fn rename_code_is_a_staged_change_and_ignored_is_none() {
        use git::{GitChangeState, status_from_code};
        let status = status_from_code("R ").expect("a rename is a change");
        assert_eq!(status.staged, Some(GitChangeState::Renamed));
        assert!(status_from_code("!!").is_none(), "ignored is not a change");
    }

    #[test]
    fn conflicting_status_wins_priority() {
        use git::insert_status;
        use git::{GitChangeState, GitFileStatus};
        let mut statuses = HashMap::new();
        let key: Arc<str> = "/repo/src/app.rs".into();

        insert_status(
            &mut statuses,
            key.clone(),
            GitFileStatus::new(None, Some(GitChangeState::Modified)),
        );
        insert_status(
            &mut statuses,
            key.clone(),
            GitFileStatus::new(None, Some(GitChangeState::Conflicted)),
        );
        insert_status(
            &mut statuses,
            key.clone(),
            GitFileStatus::new(None, Some(GitChangeState::Added)),
        );

        assert_eq!(
            statuses.get(key.as_ref()).copied().and_then(|s| s.unstaged),
            Some(GitChangeState::Conflicted)
        );
    }

    #[test]
    fn parses_numstat_line() {
        use git::parse_git_numstat_line;

        let parsed = parse_git_numstat_line("30\t2\tsrc/lib.rs");

        assert_eq!(
            parsed.map(|(path, stat)| (path, stat.added, stat.removed)),
            Some(("src/lib.rs".to_string(), 30, 2))
        );
    }

    #[test]
    fn parses_braced_numstat_rename_destination() {
        use git::parse_git_numstat_line;

        let parsed = parse_git_numstat_line("4\t1\tsrc/{old => new}/file.rs");

        assert_eq!(
            parsed.map(|(path, stat)| (path, stat.added, stat.removed)),
            Some(("src/new/file.rs".to_string(), 4, 1))
        );
    }

    #[test]
    fn ignores_binary_numstat_line() {
        use git::parse_git_numstat_line;

        assert_eq!(parse_git_numstat_line("-\t-\tassets/logo.png"), None);
    }

    #[test]
    fn git_view_builders_update_props() {
        let tree = FileTree::new(".")
            .git_changed_only(true)
            .git_diff_stats(true);

        assert_eq!(tree.props.change_view, FileTreeChangeView::ChangedOnly);
        assert!(tree.props.git_diff_stats);

        let tree = tree.git_changed_only(false);
        assert_eq!(tree.props.change_view, FileTreeChangeView::AllFiles);
    }

    #[test]
    fn indent_width_defaults_to_two_and_can_be_compacted() {
        assert_eq!(FileTree::new(".").props.indent_width, 2);
        assert_eq!(FileTree::new(".").indent_width(1).props.indent_width, 1);
        assert!(FileTree::new(".").props.show_root);
        assert!(!FileTree::new(".").show_root(false).props.show_root);
    }

    #[test]
    fn highlight_changed_labels_builder_updates_props() {
        let tree = FileTree::new(".").highlight_changed_labels(true);

        assert!(tree.props.highlight_changed_labels);

        let tree = tree.highlight_changed_labels(false);
        assert!(!tree.props.highlight_changed_labels);
    }

    #[test]
    fn label_style_builders_update_props() {
        let directory_style = Style::new().fg(Color::Blue).bold();
        let file_style = Style::new().fg(Color::Green);

        let tree = FileTree::new(".")
            .directory_label_style(directory_style)
            .file_label_style(file_style);

        assert_eq!(tree.props.directory_label_style, directory_style);
        assert_eq!(tree.props.file_label_style, file_style);
    }

    #[test]
    fn item_style_builders_store_optional_styles() {
        let row = Style::new().bg(Color::Blue);
        let icon = Style::new().fg(Color::Cyan);
        let label = Style::new().fg(Color::Green).bold();
        let suffix = Style::new().dim();

        let style = FileTreeItemStyle::new()
            .row(row)
            .icon(icon)
            .label(label)
            .suffix(suffix);

        assert_eq!(style.row, Some(row));
        assert_eq!(style.icon, Some(icon));
        assert_eq!(style.label, Some(label));
        assert_eq!(style.suffix, Some(suffix));
    }

    #[test]
    fn path_and_suffix_style_builders_update_props() {
        let item_style = FileTreeItemStyle::new().label(Style::new().fg(Color::Green));
        let suffix_style = Style::new().dim();
        let tree = FileTree::new("/repo")
            .path_style("src/main.rs", item_style)
            .path_styles([("src/lib.rs", item_style.suffix(suffix_style))])
            .change_suffix_style(suffix_style)
            .change_suffix_priority(FileTreeSuffixPriority::Suffix);

        assert_eq!(tree.props.path_styles.get("src/main.rs"), Some(&item_style));
        assert_eq!(tree.props.change_suffix_style, suffix_style);
        assert_eq!(
            tree.props.change_suffix_priority,
            FileTreeSuffixPriority::Suffix
        );

        let tree = tree
            .git_suffix_style(Style::new().italic())
            .git_suffix_priority(FileTreeSuffixPriority::Label);
        assert_eq!(tree.props.change_suffix_style, Style::new().italic());
        assert_eq!(
            tree.props.change_suffix_priority,
            FileTreeSuffixPriority::Label
        );
    }

    #[test]
    fn crate_root_export_compiles() {
        let _: crate::FileTreeItemStyle = FileTreeItemStyle::new();
        let _: crate::FileTreeSuffixPriority = FileTreeSuffixPriority::Suffix;
    }

    #[test]
    fn entry_source_defaults_to_local_and_builds_provided_listings() {
        let tree = FileTree::new("/repo");
        assert_eq!(tree.props.entry_source, FileTreeEntrySource::Local);
        let tree = tree.entry_refresh_token(7);
        assert_eq!(tree.props.entry_refresh_token, 7);

        let listing = FileTreeDirectoryListing::new(
            ".",
            [
                FileTreeEntry::directory("src"),
                FileTreeEntry::file("README.md")
                    .git_status(GitFileStatus::new(None, Some(GitChangeState::Modified)))
                    .ignored(true),
            ],
        );
        let source = FileTreeEntrySource::provided([listing.clone()]);
        let tree = tree.entry_source(source.clone());

        assert_eq!(source, FileTreeEntrySource::Provided(vec![listing]));
        assert_eq!(tree.props.entry_source, source);
    }

    #[test]
    fn change_view_builders_update_source_agnostic_props() {
        let changes = vec![FileTreeChange::new(
            "src/main.rs",
            FileTreeChangeStatus::Modified,
        )];
        let tree = FileTree::new("/repo")
            .change_source(FileTreeChangeSource::Provided(changes.clone()))
            .change_view(FileTreeChangeView::ChangedOnly)
            .show_diff_stats(true);

        assert_eq!(
            tree.props.change_source,
            FileTreeChangeSource::Provided(changes)
        );
        assert_eq!(tree.props.change_view, FileTreeChangeView::ChangedOnly);
        assert!(tree.props.git_diff_stats);
    }

    #[test]
    fn controlled_tree_state_builders_update_props() {
        let tree = FileTree::new("/repo")
            .selected(3)
            .selected_path("src/main.rs")
            .reveal_path("src")
            .select_path("tests/tree.rs")
            .force_scroll_to_selected(true)
            .expanded_paths(["/repo/src", "/repo/tests"]);

        assert_eq!(tree.props.selected, Some(3));
        assert_eq!(tree.props.selected_path.as_deref(), Some("src/main.rs"));
        assert_eq!(tree.props.reveal_path.as_deref(), Some("src"));
        assert_eq!(tree.props.select_path.as_deref(), Some("tests/tree.rs"));
        assert!(tree.props.force_scroll_to_selected);
        assert_eq!(
            tree.props.expanded_paths,
            Some(HashSet::from([
                Arc::<str>::from("/repo/src"),
                Arc::<str>::from("/repo/tests")
            ]))
        );
    }

    /// The placeholder is prose rather than a row, so it insets independently of the tree, which
    /// stays flush with the surface.
    #[test]
    fn empty_state_builders_update_props() {
        let tree = FileTree::new("/repo");
        assert_eq!(tree.props.empty_text_padding, Padding::default());

        let tree = tree
            .empty_text("No changes")
            .empty_text_style(Style::new().dim())
            .empty_text_padding((0, 0, 0, 1));

        assert_eq!(tree.props.empty_text.as_deref(), Some("No changes"));
        assert_eq!(tree.props.empty_text_style, Style::new().dim());
        assert_eq!(tree.props.empty_text_padding, Padding::from((0, 0, 0, 1)));
    }

    #[test]
    fn provided_snapshot_resolves_absolute_and_rejects_outside_paths() {
        let changes = vec![
            FileTreeChange::new("/repo/src/main.rs", FileTreeChangeStatus::Modified),
            FileTreeChange::new("/elsewhere/ignored.rs", FileTreeChangeStatus::Deleted),
            FileTreeChange::new("../escape.rs", FileTreeChangeStatus::Added),
        ];

        let snapshot = git::provided_change_snapshot("/repo", &changes);

        assert_eq!(snapshot.changed_paths, vec![Arc::from("/repo/src/main.rs")]);
    }

    #[test]
    fn provided_snapshot_preserves_windows_paths_on_a_posix_host() {
        let changes = [FileTreeChange::new(
            r"src\main.rs",
            FileTreeChangeStatus::Modified,
        )];

        let snapshot = git::provided_change_snapshot(r"C:\repo", &changes);

        assert_eq!(
            snapshot.changed_paths,
            vec![Arc::from(r"C:\repo\src\main.rs")]
        );
    }

    #[test]
    fn provided_snapshot_accepts_absolute_paths_under_relative_root() {
        let root = std::path::Path::new("relative-provided-root");
        let absolute = std::env::current_dir()
            .unwrap()
            .join(root)
            .join("src")
            .join("main.rs");
        let changes = vec![FileTreeChange::new(
            absolute.to_string_lossy().into_owned(),
            FileTreeChangeStatus::Modified,
        )];

        let snapshot = git::provided_change_snapshot(root.to_str().unwrap(), &changes);

        assert_eq!(
            snapshot.changed_paths,
            vec![Arc::from(absolute.to_string_lossy().as_ref())]
        );
    }

    #[test]
    fn crate_root_exports_file_tree_change_api() {
        let _tree: crate::FileTree = FileTree::new("/repo");
        let change =
            crate::FileTreeChange::new("src/main.rs", crate::FileTreeChangeStatus::Modified);
        let _source = crate::FileTreeChangeSource::provided([change]);
        let _view: crate::FileTreeChangeView = crate::FileTreeGitView::ChangedOnly;
        let _kind: crate::FileKind = FileKind::File;
        let listing =
            crate::FileTreeDirectoryListing::new(".", [crate::FileTreeEntry::file("README.md")]);
        let _entry_source = crate::FileTreeEntrySource::provided([listing]);
        let _request: Option<crate::FileTreeEntryRequest> = None;
        let _cache = crate::FileTreeGitStatusCache::new();
    }

    #[test]
    fn merges_status_and_diff_stat_decorations() {
        use git::{
            GitChangeState, GitDiffStat, GitFileDecorations, GitFileStatus, insert_decoration,
        };

        let mut entries = HashMap::new();
        let key: Arc<str> = "/repo/src/app.rs".into();

        insert_decoration(
            &mut entries,
            key.clone(),
            GitFileDecorations {
                status: GitFileStatus::new(None, Some(GitChangeState::Modified)),
                diff_stat: None,
                direct: true,
            },
        );
        insert_decoration(
            &mut entries,
            key.clone(),
            GitFileDecorations {
                status: GitFileStatus::new(None, None),
                diff_stat: Some(GitDiffStat {
                    added: 10,
                    removed: 4,
                }),
                direct: false,
            },
        );

        let decoration = entries.get(key.as_ref()).copied().unwrap();
        assert_eq!(decoration.status.unstaged, Some(GitChangeState::Modified));
        assert_eq!(
            decoration.diff_stat,
            Some(GitDiffStat {
                added: 10,
                removed: 4
            })
        );
        assert!(decoration.direct);
    }
}
