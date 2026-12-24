//! Keep the event paths and row counts with the same branches as Tree's shared rows.
//! Inserting a file near the top then needs no renumbering of subsequent branches.

use super::*;
use std::rc::Rc;

#[derive(Clone, Debug)]
pub(super) struct RowIndex {
    entry: Option<VisibleFileTreeEntry>,
    receded: bool,
    rows: usize,
    children: Option<Rc<[RowIndex]>>,
}

impl RowIndex {
    fn children(&self) -> &[Self] {
        self.children.as_deref().unwrap_or_default()
    }

    pub(super) fn get(&self, path: &crate::widgets::TreePath) -> Option<&VisibleFileTreeEntry> {
        path.segments()
            .iter()
            .try_fold(self, |node, &index| node.children().get(index))?
            .entry
            .as_ref()
    }

    pub(super) fn index(&self, path: &str) -> Option<usize> {
        if self
            .entry
            .as_ref()
            .is_some_and(|entry| entry.path.as_ref() == path)
        {
            return Some(0);
        }
        let mut offset = usize::from(self.entry.is_some());
        if self.rows == offset {
            return None;
        }
        for child in self.children() {
            if let Some(entry) = &child.entry
                && contains_path(&entry.path, path)
                && let Some(row) = child.index(path)
            {
                return Some(offset + row);
            }
            offset += child.rows;
        }
        None
    }

    pub(super) fn row(&self, mut index: usize) -> Option<&Self> {
        if index >= self.rows {
            return None;
        }
        if self.entry.is_some() {
            if index == 0 {
                return Some(self);
            }
            index -= 1;
        }
        for child in self.children() {
            if index < child.rows {
                return child.row(index);
            }
            index -= child.rows;
        }
        // A loading, error or pending placeholder has no file identity.
        None
    }

    pub(super) fn path(&self) -> Option<&Arc<str>> {
        Some(&self.entry.as_ref()?.path)
    }

    pub(super) fn lifted(&self) -> Option<&Arc<str>> {
        self.path().filter(|_| self.receded)
    }

    #[cfg(test)]
    pub(super) fn values(&self) -> impl Iterator<Item = &VisibleFileTreeEntry> {
        let mut stack = vec![self];
        std::iter::from_fn(move || {
            while let Some(node) = stack.pop() {
                stack.extend(node.children().iter().rev());
                if let Some(entry) = &node.entry {
                    return Some(entry);
                }
            }
            None
        })
    }
}

/// Both host and provider paths are normalized. A backslash in a POSIX component can
/// cause an extra descent, but only an exact path match ever selects a row.
pub(super) fn contains_path(parent: &str, path: &str) -> bool {
    path.strip_prefix(parent).is_some_and(|tail| {
        tail.is_empty() || parent.ends_with(['/', '\\']) || tail.starts_with(['/', '\\'])
    })
}

#[derive(Clone, Debug, Default)]
pub(super) struct Rows {
    previous: Option<FileTreeProjection>,
    styles: Option<GitStyles>,
    path_styles: HashMap<Arc<str>, FileTreeItemStyle>,
    dirty: HashSet<Arc<str>>,
}

impl Rows {
    pub(super) fn invalidate(&mut self, path: &str) {
        if self.previous.is_none() {
            return;
        }
        self.dirty.insert(Arc::from(path));
        for (end, _) in path.match_indices(['/', '\\']) {
            self.dirty.insert(Arc::from(&path[..end]));
        }
    }

    pub(super) fn project(
        &mut self,
        node: &FsNode,
        ctx: &ProjectionBuildContext<'_>,
        source_is_empty: bool,
    ) -> FileTreeProjection {
        let reusable =
            ctx.explorer_filter.is_none() && ctx.props.change_view == FileTreeChangeView::AllFiles;
        let old = self.previous.take();
        let base = old.as_ref().filter(|_| {
            reusable && self.styles == Some(ctx.git_styles) && &self.path_styles == ctx.path_styles
        });
        let (root, lookup) = build_branch(
            node,
            true,
            ctx,
            base.map(|p| (&p.root, &*p.lookup)),
            &self.dirty,
        );
        let projection = FileTreeProjection {
            root,
            lookup: Rc::new(lookup),
            source_is_empty,
        };
        self.dirty.clear();
        if reusable {
            self.styles = Some(ctx.git_styles);
            self.path_styles.clone_from(ctx.path_styles);
            self.previous = Some(projection.clone());
        }
        projection
    }
}

fn build_branch(
    node: &FsNode,
    is_root: bool,
    ctx: &ProjectionBuildContext<'_>,
    previous: Option<(&TreeNode, &RowIndex)>,
    dirty: &HashSet<Arc<str>>,
) -> (TreeNode, RowIndex) {
    let (mut tree, receded) = build_row(node, is_root, ctx);
    let entry = (!is_root || ctx.props.show_root).then(|| VisibleFileTreeEntry {
        path: node.path.clone(),
        kind: node.kind,
    });
    let mut rows = usize::from(entry.is_some());
    let mut children = Vec::new();

    if node.is_dir() {
        let placeholder = if node.loading {
            Some(TreeNode::new(ctx.props.loading_label.clone()))
        } else if !node.loaded {
            Some(TreeNode::new(" "))
        } else {
            node.error
                .as_ref()
                .map(|error| TreeNode::new(format!("{} {error}", ctx.props.error_prefix)))
        };
        if let Some(placeholder) = placeholder {
            rows += usize::from(tree.expanded);
            tree = tree.child(placeholder);
        } else if tree.expanded || ctx.explorer_filter.is_some() {
            // Key by path, since inserting a directory can shift every sibling's TreePath.
            let mut retained = HashMap::new();
            if let Some((old, index)) = previous {
                for (child, row) in old.children.iter().zip(index.children()) {
                    if let Some(entry) = &row.entry
                        && entry.kind == FileKind::Directory
                    {
                        retained.insert(&entry.path, (child, row));
                    }
                }
            }
            for child in &node.children {
                if ctx
                    .explorer_filter
                    .is_some_and(|f| !f.visible_paths.contains(&child.path))
                {
                    continue;
                }
                let old = child
                    .is_dir()
                    .then(|| retained.remove(&child.path))
                    .flatten();
                let (subtree, index) = match old {
                    Some((tree, index)) if !dirty.contains(&child.path) => {
                        (tree.clone(), index.clone())
                    }
                    _ => build_branch(child, false, ctx, old, dirty),
                };
                if tree.expanded {
                    rows += index.rows;
                }
                tree = tree.child(subtree);
                children.push(index);
            }
        }
    }
    let children = (!children.is_empty()).then(|| children.into());
    (
        tree,
        RowIndex {
            entry,
            receded,
            rows,
            children,
        },
    )
}

/// Only row contents are cached. Tree-level focus, callbacks, scroll and selection
/// settings are applied anew on each view.
pub(super) fn same_row_options(a: &FileTreeProps, b: &FileTreeProps) -> bool {
    a.show_root == b.show_root
        && a.root_collapsible == b.root_collapsible
        && a.show_icons == b.show_icons
        && a.icon_style == b.icon_style
        && a.icon_palette == b.icon_palette
        && a.icon_overrides == b.icon_overrides
        && a.icon_gap == b.icon_gap
        && a.directory_icon == b.directory_icon
        && a.opened_directory_icon == b.opened_directory_icon
        && a.file_icon == b.file_icon
        && a.symlink_icon == b.symlink_icon
        && a.other_icon == b.other_icon
        && a.directory_label_style == b.directory_label_style
        && a.file_label_style == b.file_label_style
        && a.hidden_style == b.hidden_style
        && a.ignored_style == b.ignored_style
        && a.loading_label == b.loading_label
        && a.error_prefix == b.error_prefix
        && a.git_status == b.git_status
        && a.highlight_changed_labels == b.highlight_changed_labels
        && a.git_diff_stats == b.git_diff_stats
        && a.git_icon_style == b.git_icon_style
        && a.git_status_padding_right == b.git_status_padding_right
        && a.git_marker_modified == b.git_marker_modified
        && a.git_marker_added == b.git_marker_added
        && a.git_marker_deleted == b.git_marker_deleted
        && a.git_marker_renamed == b.git_marker_renamed
        && a.git_marker_untracked == b.git_marker_untracked
        && a.git_marker_conflicted == b.git_marker_conflicted
        && a.change_suffix_style == b.change_suffix_style
        && a.change_suffix_priority == b.change_suffix_priority
        && a.symlink_targets == b.symlink_targets
        && a.symlink_target_arrow == b.symlink_target_arrow
        && a.symlink_target_style == b.symlink_target_style
}
