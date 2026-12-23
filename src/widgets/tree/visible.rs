//! The rows a tree shows, kept per open branch. A branch that the application shares between
//! updates and whose expansion did not change keeps its rows.
use std::cell::OnceCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use super::guides::TreeBranch;
use super::types::{TreeBranchNodes, TreeExpansionMode, TreeNode, TreePath};
use super::{TreeEntry, TreeRow};
use crate::widgets::item_ids::identity_hash;
use crate::widgets::list::{CHUNK_ROWS, ListChunk, ListItems};

/// Which nodes are open, by index path. Clones share every branch that stays the same.
#[derive(Clone, Debug, Default)]
pub(crate) struct Expansion {
    open: bool,
    children: BTreeMap<usize, Rc<Expansion>>,
}

impl Expansion {
    /// The expansion the application gave its nodes.
    pub fn authored(node: &TreeNode) -> Self {
        let below = node.children.facts().expanded;
        Self {
            open: node.expanded,
            children: node
                .children
                .iter()
                .enumerate()
                .take(if below { usize::MAX } else { 0 })
                .filter(|(_, child)| child.facts().expanded)
                .map(|(index, child)| (index, Rc::new(Self::authored(child))))
                .collect(),
        }
    }

    /// Only the nodes from the root to `path`.
    pub fn along(path: &[usize]) -> Self {
        let mut out = Self {
            open: true,
            children: BTreeMap::new(),
        };
        if let Some((first, rest)) = path.split_first() {
            out.children.insert(*first, Rc::new(Self::along(rest)));
        }
        out
    }

    #[cfg(test)]
    pub fn is_open(&self, path: &[usize]) -> bool {
        match path.split_first() {
            None => self.open,
            Some((first, rest)) => self.children.get(first).is_some_and(|c| c.is_open(rest)),
        }
    }

    /// Flip the node at `path` and return its new state.
    pub fn toggle(&mut self, path: &[usize]) -> bool {
        let Some((first, rest)) = path.split_first() else {
            self.open = !self.open;
            return self.open;
        };
        let child = Rc::make_mut(self.children.entry(*first).or_default());
        let open = child.toggle(rest);
        if !child.open && child.children.is_empty() {
            self.children.remove(first);
        }
        open
    }
}

/// Whether two trees were given the same expansion. Shared branches are not visited.
pub(crate) fn same_authored(a: &TreeNode, b: &TreeNode) -> bool {
    if a.expanded != b.expanded {
        return false;
    }
    let (a, b) = (&a.children, &b.children);
    if a.ptr_eq(b) || !(a.facts().expanded || b.facts().expanded) {
        return true;
    }
    (0..a.len().max(b.len())).all(|index| match (a.get(index), b.get(index)) {
        (Some(a), Some(b)) => same_authored(a, b),
        (Some(only), None) | (None, Some(only)) => !only.facts().expanded,
        (None, None) => true,
    })
}

/// Where a node's open state comes from.
#[derive(Clone, Debug)]
pub(super) enum Open {
    /// The application controls it through its nodes.
    Authored,
    /// The tree keeps it. `None` is closed all the way down.
    Kept(Option<Rc<Expansion>>),
}

impl Open {
    fn child(&self, index: usize) -> Self {
        match self {
            Self::Authored => Self::Authored,
            Self::Kept(kept) => Self::Kept(
                kept.as_ref()
                    .and_then(|kept| kept.children.get(&index).cloned()),
            ),
        }
    }

    fn opens(&self, node: &TreeNode) -> bool {
        node.expansion_mode == TreeExpansionMode::AlwaysOpen
            || match self {
                Self::Authored => node.expanded,
                Self::Kept(kept) => kept.as_ref().is_some_and(|kept| kept.open),
            }
    }

    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Authored, Self::Authored) => true,
            (Self::Kept(Some(a)), Self::Kept(Some(b))) => Rc::ptr_eq(a, b),
            (Self::Kept(None), Self::Kept(None)) => true,
            _ => false,
        }
    }
}

/// Settings that decide how many rows there are and where they sit.
#[derive(Clone, Copy)]
pub(super) struct Shape<'a> {
    pub composed: bool,
    /// Blank cells between a node's branch and the guide of its children.
    pub child_gap: &'a dyn Fn(&TreeNode, &TreeBranch) -> u16,
}

/// The children of one open node.
#[derive(Debug)]
struct Level {
    nodes: TreeBranchNodes,
    open: Open,
    /// `None` for the top level.
    parent: Option<TreeBranch>,
    /// Identity of the parent node. A child without its own goes by its place under it.
    key: u64,
    gap: u16,
    runs: Vec<Run>,
    rows: usize,
    positions: usize,
    max_depth: usize,
}

/// Sibling rows with nothing between them, then the rows below the last one if it is open.
#[derive(Debug)]
struct Run {
    /// Index of the first sibling.
    first: usize,
    count: usize,
    /// List positions that blank lines take in front of the first row.
    spacers: usize,
    /// Row and list position where the run starts in its level.
    row: usize,
    position: usize,
    items: OnceCell<Rc<ListChunk>>,
    below: Option<Rc<Level>>,
}

impl Run {
    fn last(&self) -> usize {
        self.first + self.count - 1
    }
}

impl Level {
    fn new(
        nodes: &TreeBranchNodes,
        open: Open,
        parent: Option<TreeBranch>,
        key: u64,
        gap: u16,
        shape: Shape<'_>,
        old: Option<&Rc<Self>>,
    ) -> Rc<Self> {
        let old = old.filter(|old| old.parent == parent && old.key == key && old.gap == gap);
        if let Some(old) = old
            && old.nodes.ptr_eq(nodes)
            && old.open.same(&open)
        {
            return old.clone();
        }
        let mut level = Self {
            nodes: nodes.clone(),
            open,
            parent,
            key,
            gap,
            runs: Vec::new(),
            rows: 0,
            positions: 0,
            max_depth: 0,
        };
        for (index, node) in nodes.iter().enumerate() {
            level.push(index, node, shape, old);
        }
        if let Some(old) = old {
            level.reuse_items(old);
        }
        Rc::new(level)
    }

    fn push(&mut self, index: usize, node: &TreeNode, shape: Shape<'_>, old: Option<&Rc<Self>>) {
        let spacers = match (index > 0 && self.parent.is_none(), node.gap_before) {
            (false, _) | (_, 0) => 0,
            // One spacer of the gap's height: the scroll view's `gap` goes between each pair of
            // rows, so a spacer per line would widen the gap.
            _ if shape.composed => 1,
            (_, gap) => usize::from(gap),
        };
        let continues = self
            .runs
            .last()
            .is_some_and(|run| spacers == 0 && run.below.is_none() && run.count < CHUNK_ROWS);
        if !continues {
            self.runs.push(Run {
                first: index,
                count: 0,
                spacers,
                row: self.rows,
                position: self.positions,
                items: OnceCell::new(),
                below: None,
            });
            self.positions += spacers;
        }
        let branch = self.branch(index);
        self.max_depth = self.max_depth.max(branch.depth());
        let open = self.open.child(index);
        let below = (open.opens(node) && !node.children.is_empty()).then(|| {
            let gap = (shape.child_gap)(node, &branch);
            let old = old.and_then(|old| old.below(index));
            let key = self.identity(index);
            Self::new(&node.children, open, Some(branch), key, gap, shape, old)
        });
        self.rows += 1;
        self.positions += 1;
        if let Some(below) = &below {
            self.rows += below.rows;
            self.positions += below.positions;
            self.max_depth = self.max_depth.max(below.max_depth);
        }
        let run = self.runs.last_mut().expect("a run was just opened");
        run.count += 1;
        run.below = below;
    }

    /// Take over rows that look the same as before.
    fn reuse_items(&mut self, old: &Self) {
        let unchanged = |index: usize| {
            let (Some(node), Some(before)) = (self.nodes.get(index), old.nodes.get(index)) else {
                return false;
            };
            node.same_row(before)
                && (index + 1 == self.nodes.len()) == (index + 1 == old.nodes.len())
                && self.open.child(index).opens(node) == old.open.child(index).opens(before)
        };
        for run in &self.runs {
            if let Some(before) = old.run_at(run.first)
                && (before.first, before.count, before.spacers)
                    == (run.first, run.count, run.spacers)
                && let Some(items) = before.items.get()
                && (run.first..=run.last()).all(unchanged)
            {
                let _ = run.items.set(items.clone());
            }
        }
    }

    fn run_at(&self, index: usize) -> Option<&Run> {
        let at = self.runs.partition_point(|run| run.first <= index);
        self.runs
            .get(at.checked_sub(1)?)
            .filter(|run| index <= run.last())
    }

    fn below(&self, index: usize) -> Option<&Rc<Self>> {
        self.run_at(index)
            .filter(|run| run.last() == index)?
            .below
            .as_ref()
    }

    fn branch(&self, index: usize) -> TreeBranch {
        match &self.parent {
            Some(parent) => parent.child_with_gap(index + 1 == self.nodes.len(), self.gap),
            None => TreeBranch::root(),
        }
    }

    fn entry(&self, index: usize, icon_column: bool) -> TreeEntry<'_> {
        let node = &self.nodes[index];
        TreeEntry {
            node,
            expanded: self.open.child(index).opens(node),
            branch: self.branch(index),
            identity: self.identity(index),
            icon_column,
        }
    }

    fn identity(&self, index: usize) -> u64 {
        let own = self.nodes[index].item.identity();
        own.unwrap_or_else(|| identity_hash((self.key, index)))
    }
}

/// Everything a tree shows, addressed by row, by list position or by path. List positions also
/// count the blank lines in front of top-level nodes.
#[derive(Debug)]
pub(super) struct VisibleRows {
    top: Rc<Level>,
    /// Without a forest the top level holds only the root, which has an empty path.
    forest: bool,
    icon_column: bool,
    items: OnceCell<ListItems>,
}

impl VisibleRows {
    pub fn new(
        root: &TreeNode,
        forest: bool,
        icon_column: bool,
        expansion: Option<&Rc<Expansion>>,
        shape: Shape<'_>,
        old: Option<&Self>,
    ) -> Self {
        let old = old.map(|old| &old.top);
        let top = if forest {
            let open = expansion.map_or(Open::Authored, |e| Open::Kept(Some(e.clone())));
            Level::new(&root.children, open, None, 0, 0, shape, old)
        } else {
            let open = expansion.map_or(Open::Authored, |root| {
                Open::Kept(Some(Rc::new(Expansion {
                    open: true,
                    children: BTreeMap::from([(0, root.clone())]),
                })))
            });
            let nodes = [root.clone()].into_iter().collect();
            Level::new(&nodes, open, None, 0, 0, shape, old)
        };
        Self {
            top,
            forest,
            icon_column,
            items: OnceCell::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.top.rows
    }

    pub fn max_depth(&self) -> usize {
        self.top.max_depth
    }

    /// Find the level and sibling index of a row, visiting the open ancestors on the way.
    fn locate(&self, mut row: usize, mut visit: impl FnMut(usize)) -> Option<(&Level, usize)> {
        if row >= self.top.rows {
            return None;
        }
        let mut level = &*self.top;
        loop {
            let at = level.runs.partition_point(|run| run.row <= row);
            let run = level.runs.get(at.checked_sub(1)?)?;
            let offset = row - run.row;
            if offset < run.count {
                return Some((level, run.first + offset));
            }
            visit(run.last());
            row = offset - run.count;
            level = run.below.as_deref()?;
        }
    }

    pub fn node(&self, row: usize) -> Option<&TreeNode> {
        let (level, index) = self.locate(row, |_| {})?;
        level.nodes.get(index)
    }

    pub fn row(&self, row: usize) -> Option<TreeRow<'_>> {
        let mut path = Vec::new();
        let (level, index) = self.locate(row, |ancestor| path.push(ancestor))?;
        path.push(index);
        Some(TreeRow {
            path: self.path(&path),
            entry: level.entry(index, self.icon_column),
        })
    }

    fn path(&self, indices: &[usize]) -> TreePath {
        TreePath(indices[usize::from(!self.forest)..].into())
    }

    /// How many rows the row's visible descendants take.
    pub fn rows_below(&self, row: usize) -> usize {
        self.locate(row, |_| {})
            .and_then(|(level, index)| level.below(index))
            .map_or(0, |below| below.rows)
    }

    /// The row of a visible node.
    pub fn row_of(&self, path: &[usize]) -> Option<usize> {
        let mut indices = (!self.forest)
            .then_some(0)
            .into_iter()
            .chain(path.iter().copied());
        let mut index = indices.next()?;
        let mut level = &*self.top;
        let mut base = 0;
        loop {
            let run = level.run_at(index)?;
            let row = base + run.row + index - run.first;
            let Some(next) = indices.next() else {
                return Some(row);
            };
            level = level.below(index)?;
            index = next;
            base = row + 1;
        }
    }

    /// The first visible row whose node matches.
    pub fn find(&self, id: &crate::ItemId) -> Option<usize> {
        fn find(level: &Level, id: &crate::ItemId) -> Option<usize> {
            if !level.nodes.facts().ids {
                return None;
            }
            level.runs.iter().find_map(|run| {
                (run.first..=run.last())
                    .position(|index| level.nodes[index].item.id.as_ref() == Some(id))
                    .map(|offset| run.row + offset)
                    .or_else(|| Some(run.row + run.count + find(run.below.as_deref()?, id)?))
            })
        }
        find(&self.top, id)
    }

    pub fn position(&self, mut row: usize) -> Option<usize> {
        let mut level = (row < self.top.rows).then_some(&*self.top)?;
        let mut base = 0;
        loop {
            let at = level.runs.partition_point(|run| run.row <= row);
            let run = level.runs.get(at.checked_sub(1)?)?;
            let offset = row - run.row;
            base += run.position + run.spacers;
            if offset < run.count {
                return Some(base + offset);
            }
            base += run.count;
            row = offset - run.count;
            level = run.below.as_deref()?;
        }
    }

    /// The row at a list position, or `None` for a blank line: a gap is space between rows, not a
    /// row of its own.
    pub fn row_at(&self, mut position: usize) -> Option<usize> {
        let mut level = (position < self.top.positions).then_some(&*self.top)?;
        let mut base = 0;
        loop {
            let at = level.runs.partition_point(|run| run.position <= position);
            let run = level.runs.get(at.checked_sub(1)?)?;
            let offset = (position - run.position).checked_sub(run.spacers)?;
            base += run.row;
            if offset < run.count {
                return Some(base + offset);
            }
            base += run.count;
            position = offset - run.count;
            level = run.below.as_deref()?;
        }
    }

    /// List rows, building only the ones no earlier update built. `build` must depend only on
    /// what these rows were laid out for.
    pub fn items(&self, build: &dyn Fn(&TreeEntry<'_>) -> crate::widgets::ListItem) -> ListItems {
        fn collect(
            level: &Level,
            build: &dyn Fn(&TreeEntry<'_>) -> crate::widgets::ListItem,
            out: &mut Vec<Rc<ListChunk>>,
        ) {
            for run in &level.runs {
                let items = run.items.get_or_init(|| {
                    let rows = (run.first..=run.last()).map(|i| build(&level.entry(i, false)));
                    ListChunk::new(
                        std::iter::repeat_with(crate::widgets::ListItem::spacer)
                            .take(run.spacers)
                            .chain(rows)
                            .collect(),
                    )
                });
                out.push(items.clone());
                if let Some(below) = &run.below {
                    collect(below, build, out);
                }
            }
        }
        self.items
            .get_or_init(|| {
                let mut chunks = Vec::new();
                collect(&self.top, build, &mut chunks);
                ListItems::from_chunks(chunks, 0)
            })
            .clone()
    }

    /// Visit every row in order with the number of spacers in front of it.
    pub fn for_each<'a>(&'a self, mut visit: impl FnMut(usize, TreeRow<'a>)) {
        fn walk<'a>(
            rows: &'a VisibleRows,
            level: &'a Level,
            path: &mut Vec<usize>,
            visit: &mut dyn FnMut(usize, TreeRow<'a>),
        ) {
            for run in &level.runs {
                for index in run.first..=run.last() {
                    path.push(index);
                    let row = TreeRow {
                        path: rows.path(path),
                        entry: level.entry(index, rows.icon_column),
                    };
                    visit(if index == run.first { run.spacers } else { 0 }, row);
                    if index == run.last()
                        && let Some(below) = &run.below
                    {
                        walk(rows, below, path, visit);
                    }
                    path.pop();
                }
            }
        }
        walk(self, &self.top, &mut Vec::new(), &mut visit);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(root: &TreeNode, expansion: &Rc<Expansion>, old: Option<&VisibleRows>) -> VisibleRows {
        let shape = Shape {
            composed: false,
            child_gap: &|_, _| 0,
        };
        VisibleRows::new(root, true, false, Some(expansion), shape, old)
    }

    fn labels(rows: &VisibleRows, built: &std::cell::Cell<usize>) -> Vec<String> {
        rows.items(&|entry| {
            built.set(built.get() + 1);
            entry.node.item.clone()
        })
        .iter()
        .map(|item| item.plain_content())
        .collect()
    }

    #[test]
    fn an_edit_or_toggle_rebuilds_only_its_branch_and_matches_a_fresh_layout() {
        let branch = |b: usize, leaf: &str| {
            TreeNode::new(format!("{b}"))
                .expanded(true)
                .gap_before((b % 2) as u16)
                .children((0..100).map(|i| TreeNode::new(format!("{b}.{i} {leaf}"))))
        };
        let mut branches: Vec<_> = (0..6).map(|b| branch(b, "old")).collect();
        let root = |branches: &[TreeNode]| TreeNode::new("").children(branches.to_vec());
        let built = std::cell::Cell::new(0);
        let first = root(&branches);
        let mut expansion = Rc::new(Expansion::authored(&first));
        let before = rows(&first, &expansion, None);
        labels(&before, &built);
        assert_eq!(built.take(), 606);

        // The edited branch rebuilds its own rows; its heading and the other branches stay.
        branches[2] = branch(2, "new");
        let next = root(&branches);
        let edited = rows(&next, &expansion, Some(&before));
        let shown = labels(&edited, &built);
        assert_eq!(built.take(), 100);
        assert_eq!(shown, labels(&rows(&next, &expansion, None), &built));
        built.take();

        // Closing a branch rebuilds the headings that now form one run.
        assert!(!Rc::make_mut(&mut expansion).toggle(&[3]));
        let closed = rows(&next, &expansion, Some(&edited));
        let shown = labels(&closed, &built);
        assert!(built.take() <= 2);
        assert_eq!(shown, labels(&rows(&next, &expansion, None), &built));

        // Every way to address a row agrees, including past the blank lines.
        let mut row = 0;
        let mut position = 0;
        closed.for_each(|spacers, at| {
            for blank in 0..spacers {
                assert_eq!(closed.row_at(position + blank), None);
            }
            position += spacers;
            assert_eq!(closed.position(row), Some(position));
            assert_eq!(closed.row_at(position), Some(row));
            assert_eq!(closed.row_of(at.path.segments()), Some(row));
            assert_eq!(closed.row(row).unwrap().path, at.path);
            assert_eq!(shown[position], at.entry.node.item.plain_content());
            row += 1;
            position += 1;
        });
        assert_eq!((row, position), (closed.len(), shown.len()));
        assert_eq!(closed.row(row).map(|r| r.path), None);
        assert_eq!(closed.row_at(position), None);
    }
}
