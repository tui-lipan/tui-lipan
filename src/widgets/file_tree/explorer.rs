use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[cfg(not(target_arch = "wasm32"))]
mod walk;
use crate::utils::matcher::{Matcher, PreparedText};

use super::fs::normalize_path;
#[cfg(all(test, not(target_arch = "wasm32")))]
use super::fs::read_directory;
use super::provided_path::ProvidedPath;
#[cfg(not(target_arch = "wasm32"))]
use walk::collect_entries;

/// How many matches an explorer query shows unless the application sets
/// `FileTree::explorer_max_matches`.
pub(crate) const DEFAULT_MAX_MATCHES: usize = 1_000;

#[derive(Clone, Debug, Default)]
pub(crate) struct ExplorerFilter {
    pub(crate) visible_paths: HashSet<Arc<str>>,
    pub(crate) expanded_paths: HashSet<Arc<str>>,
    pub(crate) label_hits: HashMap<Arc<str>, Vec<u32>>,
    pub(crate) primary_match_directory: Option<Arc<str>>,
    /// Every entry the query matched.
    pub(crate) match_count: usize,
    /// The best-scoring matches the tree shows, at most the match limit.
    pub(crate) shown_count: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct ExplorerCandidate {
    pub(crate) path: Arc<str>,
    pub(crate) label: Arc<str>,
    pub(crate) is_dir: bool,
}

/// What a walk depends on. A cached index answers a query only while all of it still holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ExplorerIndexKey {
    pub(crate) root: Arc<str>,
    pub(crate) show_hidden: bool,
    pub(crate) max_entries_per_dir: usize,
}

/// One searchable entry, with the strings the matcher reads prepared once rather than per query.
#[derive(Debug)]
struct IndexedCandidate {
    path: Arc<str>,
    is_dir: bool,
    label: PreparedText,
    /// The path below the root. Matching the absolute path would let the root's own spelling
    /// match: under `/home/user/project`, a query of `proj` would match every entry.
    relative: PreparedText,
}

/// Every entry an explorer query can match, in path order.
#[derive(Debug)]
pub(crate) struct ExplorerIndex {
    key: Option<ExplorerIndexKey>,
    root_path: Arc<str>,
    provided_paths: bool,
    candidates: Vec<IndexedCandidate>,
    // Never hold this lock while scoring rows. Concurrent queries may finish
    // out of order, so always compare against the cached query itself.
    previous: Mutex<Option<Arc<PreviousSearch>>>,
}

#[derive(Debug)]
struct PreviousSearch {
    query: String,
    indices: Vec<usize>,
}

struct ExplorerQuery {
    label: Matcher,
    path: Option<Matcher>,
}

impl ExplorerQuery {
    fn new(query: &str) -> Self {
        Self {
            label: Matcher::explorer(query),
            path: should_fuzzy_match_full_path(query)
                .then(|| Matcher::explorer(&query.replace('\\', "/"))),
        }
    }

    fn refines(&self, old: &Self) -> bool {
        self.label.can_refine(&old.label)
            && match (&self.path, &old.path) {
                (None, _) => true,
                (Some(current), Some(previous)) => current.can_refine(previous),
                (Some(_), None) => false,
            }
    }
}

impl ExplorerIndex {
    /// Index entries the tree already holds, such as provided listings or a changed-only view.
    pub(crate) fn from_candidates(
        root_path: &Arc<str>,
        candidates: impl IntoIterator<Item = ExplorerCandidate>,
        provided_paths: bool,
    ) -> Self {
        let candidates = candidates
            .into_iter()
            .map(|candidate| index_candidate(candidate, root_path, provided_paths))
            .collect();
        Self {
            key: None,
            root_path: root_path.clone(),
            provided_paths,
            candidates,
            previous: Mutex::default(),
        }
    }

    /// Walk the filesystem under `key.root`, honoring ignore files.
    pub(crate) fn walk(key: ExplorerIndexKey) -> Self {
        let root = PathBuf::from(key.root.as_ref());
        let root_path = normalize_path(&root);
        let entries = collect_entries(
            Path::new(root_path.as_ref()),
            key.show_hidden,
            key.max_entries_per_dir,
        );
        let mut index = Self::from_candidates(&root_path, entries, false);
        index.key = Some(key);
        index
    }

    /// Match `query` and keep the `max_matches` best-scoring entries.
    ///
    /// A filename match outranks a match that needs the directories above it, so `comp` lists
    /// `component.rs` before `src/compat/mod.rs`. Ties keep path order.
    pub(crate) fn search(&self, query: &str, max_matches: usize) -> ExplorerFilter {
        let query = query.trim();
        if query.is_empty() {
            return ExplorerFilter::default();
        }

        let mut pattern = ExplorerQuery::new(query);
        let previous = self
            .previous
            .lock()
            .ok()
            .and_then(|slot| slot.clone())
            .filter(|old| pattern.refines(&ExplorerQuery::new(&old.query)));
        let mut positions = Vec::new();
        let mut hits = Vec::new();
        let visit = |index: usize| {
            let candidate = &self.candidates[index];
            let rank = if let Some((score, _)) = pattern
                .label
                .score_prepared(&candidate.label, &mut positions)
            {
                (true, score)
            } else if let Some(path) = &mut pattern.path
                && let Some((score, _)) = path.score_prepared(&candidate.relative, &mut positions)
            {
                (false, score)
            } else {
                return;
            };
            hits.push(SearchHit { rank, index });
        };
        if let Some(previous) = previous {
            previous.indices.iter().copied().for_each(visit);
        } else {
            (0..self.candidates.len()).for_each(visit);
        }

        // A row outside the display cap may be the only hit on the next key.
        let complete = Arc::new(PreviousSearch {
            query: query.to_owned(),
            indices: hits.iter().map(|hit| hit.index).collect(),
        });
        if let Ok(mut slot) = self.previous.lock() {
            *slot = Some(complete);
        }

        let match_count = hits.len();
        let max_matches = max_matches.max(1);
        if hits.len() > max_matches {
            hits.select_nth_unstable_by(max_matches, SearchHit::best_first);
            hits.truncate(max_matches);
        }
        hits.sort_unstable_by(SearchHit::best_first);

        let mut filter = ExplorerFilter {
            match_count,
            shown_count: hits.len(),
            ..ExplorerFilter::default()
        };
        for hit in &hits {
            let candidate = &self.candidates[hit.index];
            include_path_with_ancestors(
                &mut filter.visible_paths,
                &candidate.path,
                &self.root_path,
                self.provided_paths,
            );

            let (label_matched, _) = hit.rank;
            if label_matched {
                let mut label_hits = Vec::new();
                pattern
                    .label
                    .indices_prepared(&candidate.label, &mut label_hits);
                if !label_hits.is_empty() {
                    filter.label_hits.insert(candidate.path.clone(), label_hits);
                }
            }

            let entry_dir = entry_directory_path(
                &candidate.path,
                candidate.is_dir,
                &self.root_path,
                self.provided_paths,
            );
            include_path_with_ancestors(
                &mut filter.expanded_paths,
                &entry_dir,
                &self.root_path,
                self.provided_paths,
            );
            if filter.primary_match_directory.is_none() {
                filter.primary_match_directory = Some(entry_dir);
            }
        }

        if !filter.visible_paths.is_empty() {
            filter.visible_paths.insert(self.root_path.clone());
        }

        if !filter.expanded_paths.is_empty() {
            filter.expanded_paths.insert(self.root_path.clone());
        }

        filter
    }
}

#[derive(Clone, Copy)]
struct SearchHit {
    /// Whether the filename matched, then the matcher's score.
    rank: (bool, u32),
    index: usize,
}

impl SearchHit {
    fn best_first(left: &Self, right: &Self) -> Ordering {
        right
            .rank
            .cmp(&left.rank)
            .then_with(|| left.index.cmp(&right.index))
    }
}

/// The last walk a tree's explorer made, so the next keystroke filters it instead of walking again.
///
/// A search fills the slot from its worker. The tree replaces the whole cache, rather than
/// emptying it, when what it walked may have changed: a walk still running then fills a cache
/// nothing reads anymore.
#[derive(Debug, Default)]
pub(crate) struct ExplorerIndexCache {
    index: Mutex<Option<Arc<ExplorerIndex>>>,
}

impl ExplorerIndexCache {
    /// The cached index for `key`, walking first when there is none or it walked something else.
    pub(crate) fn get_or_walk(&self, key: ExplorerIndexKey) -> Arc<ExplorerIndex> {
        if let Some(index) = self.cached(&key) {
            return index;
        }
        let index = Arc::new(ExplorerIndex::walk(key));
        if let Ok(mut slot) = self.index.lock() {
            *slot = Some(Arc::clone(&index));
        }
        index
    }

    fn cached(&self, key: &ExplorerIndexKey) -> Option<Arc<ExplorerIndex>> {
        let slot = self.index.lock().ok()?;
        slot.as_ref()
            .filter(|index| index.key.as_ref() == Some(key))
            .cloned()
    }
}

fn index_candidate(
    candidate: ExplorerCandidate,
    root_path: &Arc<str>,
    provided_paths: bool,
) -> IndexedCandidate {
    let relative = relative_path(&candidate.path, root_path, provided_paths);
    IndexedCandidate {
        label: PreparedText::new(candidate.label),
        relative: PreparedText::new(relative),
        path: candidate.path,
        is_dir: candidate.is_dir,
    }
}

fn relative_path(path: &str, root_path: &str, provided_paths: bool) -> String {
    let relative = if provided_paths {
        let root = ProvidedPath::from_path(root_path);
        ProvidedPath::from_path(path)
            .strip_prefix(&root)
            .map_or_else(
                || path.to_string(),
                |relative| relative.as_str().to_string(),
            )
    } else {
        Path::new(path).strip_prefix(root_path).map_or_else(
            |_| path.to_string(),
            |relative| relative.to_string_lossy().into_owned(),
        )
    };
    if relative.contains('\\') {
        relative.replace('\\', "/")
    } else {
        relative
    }
}

fn should_fuzzy_match_full_path(query: &str) -> bool {
    query.contains('/') || query.contains('\\') || !query.contains('.')
}

#[cfg(target_arch = "wasm32")]
fn collect_entries(
    _root: &Path,
    _show_hidden: bool,
    _max_entries_per_dir: usize,
) -> Vec<ExplorerCandidate> {
    Vec::new()
}

fn entry_directory_path(
    path: &Arc<str>,
    is_dir: bool,
    root_path: &Arc<str>,
    provided_paths: bool,
) -> Arc<str> {
    if is_dir {
        return path.clone();
    }

    if provided_paths {
        ProvidedPath::from_path(path.as_ref())
            .parent()
            .map(|parent| Arc::<str>::from(parent.as_str()))
            .unwrap_or_else(|| root_path.clone())
    } else {
        Path::new(path.as_ref())
            .parent()
            .map(|parent| Arc::<str>::from(parent.to_string_lossy().as_ref()))
            .unwrap_or_else(|| root_path.clone())
    }
}

fn include_path_with_ancestors(
    visible: &mut HashSet<Arc<str>>,
    path: &Arc<str>,
    root_path: &Arc<str>,
    provided_paths: bool,
) {
    if provided_paths {
        include_provided_path_with_ancestors(visible, path, root_path);
        return;
    }

    let mut current = PathBuf::from(path.as_ref());
    loop {
        visible.insert(Arc::from(current.to_string_lossy().as_ref()));
        if current.as_os_str().is_empty() || current.as_path() == Path::new(root_path.as_ref()) {
            break;
        }
        if !current.pop() {
            break;
        }
    }
}

fn include_provided_path_with_ancestors(
    visible: &mut HashSet<Arc<str>>,
    path: &Arc<str>,
    root_path: &Arc<str>,
) {
    let root = ProvidedPath::from_path(root_path.as_ref());
    let Some(current) = ProvidedPath::from_path(path.as_ref()).strip_prefix(&root) else {
        return;
    };
    let mut full_path = root.clone();
    let components: Vec<_> = current.components().collect();
    for component in components {
        if !component.is_normal() {
            continue;
        }
        full_path = full_path.join_name(component.as_normal_str().unwrap_or_default());
        visible.insert(Arc::from(full_path.as_str()));
    }
    visible.insert(Arc::from(root.as_str()));
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn search_respects_gitignore_patterns() {
        let root = unique_test_dir("search_respects_gitignore_patterns");
        fs::create_dir_all(root.join("kept")).expect("create kept");
        fs::create_dir_all(root.join("ignored")).expect("create ignored");
        fs::write(root.join(".gitignore"), "ignored/\n*.tmp\n").expect("write gitignore");
        fs::write(root.join("kept").join("visible.txt"), "ok").expect("write kept file");
        fs::write(root.join("ignored").join("secret.txt"), "nope").expect("write ignored file");
        fs::write(root.join("note.tmp"), "nope").expect("write ignored tmp file");

        let entries = collect_entries(Path::new(normalize_path(&root).as_ref()), true, 10_000);
        let visible_path = normalize_path(&root.join("kept").join("visible.txt"));
        let ignored_path = normalize_path(&root.join("ignored").join("secret.txt"));
        let ignored_tmp_path = normalize_path(&root.join("note.tmp"));

        assert!(entries.iter().any(|entry| entry.path == visible_path));
        assert!(entries.iter().all(|entry| entry.path != ignored_path));
        assert!(entries.iter().all(|entry| entry.path != ignored_tmp_path));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn search_respects_gitignore_patterns_with_show_hidden_disabled() {
        let root = unique_test_dir("search_respects_gitignore_patterns_with_show_hidden_disabled");
        fs::create_dir_all(root.join("kept")).expect("create kept");
        fs::create_dir_all(root.join("ignored")).expect("create ignored");
        fs::write(root.join(".gitignore"), "ignored/\n*.tmp\n").expect("write gitignore");
        fs::write(root.join("kept").join("visible.txt"), "ok").expect("write kept file");
        fs::write(root.join("ignored").join("secret.txt"), "nope").expect("write ignored file");
        fs::write(root.join("note.tmp"), "nope").expect("write ignored tmp file");

        let entries = collect_entries(Path::new(normalize_path(&root).as_ref()), false, 10_000);
        let visible_path = normalize_path(&root.join("kept").join("visible.txt"));
        let ignored_path = normalize_path(&root.join("ignored").join("secret.txt"));
        let ignored_tmp_path = normalize_path(&root.join("note.tmp"));
        let gitignore_path = normalize_path(&root.join(".gitignore"));

        assert!(entries.iter().any(|entry| entry.path == visible_path));
        assert!(entries.iter().all(|entry| entry.path != ignored_path));
        assert!(entries.iter().all(|entry| entry.path != ignored_tmp_path));
        assert!(entries.iter().all(|entry| entry.path != gitignore_path));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn search_obeys_parent_and_nested_ignores_and_source_priority() {
        let temp = tempfile::tempdir().expect("create tree");
        let parent = temp.path();
        let root = parent.join("project");
        fs::create_dir_all(parent.join(".git/info")).unwrap();
        fs::create_dir_all(root.join("src/cache")).unwrap();
        fs::create_dir_all(root.join("tests")).unwrap();
        fs::write(parent.join(".git/info/exclude"), "*.bak\n").unwrap();
        fs::write(
            parent.join(".gitignore"),
            "/project/drop\n!save.bak\n*.log\n",
        )
        .unwrap();
        fs::write(root.join(".ignore"), "private.rs\n!.visible\n").unwrap();
        fs::write(
            root.join("src/.gitignore"),
            "\u{feff}!keep.log\r\n!private.rs\ncache/\n!cache/file\n",
        )
        .unwrap();
        for path in [
            "drop",
            "src/drop",
            "src/keep.log",
            "tests/keep.log",
            "src/cache/file",
            "src/private.rs",
            "save.bak",
            "drop.bak",
            ".visible",
            ".hidden",
            "tests/cache",
        ] {
            fs::write(root.join(path), "").unwrap();
        }

        let entries = collect_entries(&root, false, 100);
        let mut files: Vec<_> = entries
            .iter()
            .filter(|entry| !entry.is_dir)
            .map(|entry| {
                Path::new(entry.path.as_ref())
                    .strip_prefix(&root)
                    .unwrap()
                    .to_path_buf()
            })
            .collect();
        files.sort();
        assert_eq!(
            files,
            [
                ".visible",
                "save.bak",
                "src/drop",
                "src/keep.log",
                "tests/cache"
            ]
            .map(PathBuf::from)
        );
    }

    #[test]
    fn search_uses_the_linked_worktrees_common_excludes_and_tolerates_missing_roots() {
        let temp = tempfile::tempdir().expect("create worktree");
        let root = temp.path().join("work");
        assert!(collect_entries(&root, false, 100).is_empty());
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(temp.path().join("repo/info")).unwrap();
        fs::create_dir_all(temp.path().join("repo/worktrees/branch")).unwrap();
        fs::write(root.join(".git"), "gitdir: ../repo/worktrees/branch\n").unwrap();
        fs::write(
            temp.path().join("repo/worktrees/branch/commondir"),
            "../..\n",
        )
        .unwrap();
        fs::write(temp.path().join("repo/info/exclude"), "ignored\n").unwrap();
        fs::write(root.join("ignored"), "").unwrap();
        fs::write(root.join("visible"), "").unwrap();
        let entries = collect_entries(&root, false, 100);
        assert_eq!(entries.len(), 1);
        assert_eq!(&*entries[0].label, "visible");
    }

    #[test]
    fn search_expands_braces_in_ignore_while_keeping_gitignore_literal() {
        let temp = tempfile::tempdir().expect("create tree");
        let root = temp.path();
        for dir in [".git/info", "dist", "build", "coverage", "src/build"] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        fs::write(
            root.join(".ignore"),
            "*.{log,tmp}\n{dist,build,coverage}/\n!keep.{log,tmp}\n",
        )
        .unwrap();
        fs::write(root.join(".gitignore"), "*.{bak,old}\n").unwrap();
        fs::write(root.join(".git/info/exclude"), "*.{swp,swo}\n").unwrap();

        for path in [
            "app.log",
            "cache.tmp",
            "keep.log",
            "keep.tmp",
            "dist/bundle.js",
            "build/out.o",
            "coverage/lcov.info",
            "src/build/gen.js",
            "dist_file.txt",
            "src/main.rs",
            "notes.bak",
            "notes.old",
            "literal.{bak,old}",
            "edit.swp",
            "literal.{swp,swo}",
        ] {
            fs::write(root.join(path), "").unwrap();
        }

        let entries = collect_entries(root, false, 100);
        let mut files: Vec<_> = entries
            .iter()
            .filter(|entry| !entry.is_dir)
            .map(|entry| {
                Path::new(entry.path.as_ref())
                    .strip_prefix(root)
                    .unwrap()
                    .to_path_buf()
            })
            .collect();
        files.sort();
        assert_eq!(
            files,
            [
                "dist_file.txt",
                "edit.swp",
                "keep.log",
                "keep.tmp",
                "notes.bak",
                "notes.old",
                "src/main.rs",
            ]
            .map(PathBuf::from)
        );

        let root_str = root.to_string_lossy().to_string();
        let log_search = search_filesystem(&root_str, "log", false, 100);
        let keep_log = normalize_path(&root.join("keep.log"));
        let app_log = normalize_path(&root.join("app.log"));
        assert!(log_search.visible_paths.contains(keep_log.as_ref()));
        assert!(!log_search.visible_paths.contains(app_log.as_ref()));

        let bundle_search = search_filesystem(&root_str, "bundle", false, 100);
        assert_eq!(bundle_search.match_count, 0);
    }

    #[test]
    fn search_keeps_mixed_path_brace_rules_anchored_to_the_ignore_root() {
        let temp = tempfile::tempdir().expect("create monorepo");
        let root = temp.path();
        for dir in ["dist", "packages/foo/dist", "src/dist", "sub"] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        fs::write(
            root.join(".ignore"),
            "{dist,packages/*/dist}/\n{*.log,sub/*.tmp}\n",
        )
        .unwrap();
        for path in [
            "dist/root.js",
            "packages/foo/dist/pkg.js",
            "src/dist/keep.js",
            "root.log",
            "sub/keep.log",
            "sub/drop.tmp",
            "src/dist/keep.tmp",
        ] {
            fs::write(root.join(path), "").unwrap();
        }

        let entries = collect_entries(root, false, 100);
        let mut files: Vec<_> = entries
            .iter()
            .filter(|entry| !entry.is_dir)
            .map(|entry| {
                Path::new(entry.path.as_ref())
                    .strip_prefix(root)
                    .unwrap()
                    .to_path_buf()
            })
            .collect();
        files.sort();
        assert_eq!(
            files,
            ["src/dist/keep.js", "src/dist/keep.tmp", "sub/keep.log"].map(PathBuf::from)
        );

        let root_str = root.to_string_lossy().to_string();
        let search = search_filesystem(&root_str, "keep.js", false, 100);
        let keep_js = normalize_path(&root.join("src/dist/keep.js"));
        assert!(search.visible_paths.contains(keep_js.as_ref()));
    }

    #[test]
    fn search_collects_visible_and_expanded_paths_for_matches() {
        let root = unique_test_dir("search_collects_visible_and_expanded_paths_for_matches");
        fs::create_dir_all(root.join("src").join("nested")).expect("create tree");
        fs::write(
            root.join("src").join("nested").join("target.rs"),
            "fn main() {}",
        )
        .expect("write file");

        let root_str = root.to_string_lossy().to_string();
        let filter = search_filesystem(&root_str, "target", true, 10_000);

        let root_path = normalize_path(&root);
        let src_path = normalize_path(&root.join("src"));
        let nested_path = normalize_path(&root.join("src").join("nested"));
        let file_path = normalize_path(&root.join("src").join("nested").join("target.rs"));

        assert_eq!(filter.match_count, 1);
        assert!(filter.visible_paths.contains(root_path.as_ref()));
        assert!(filter.visible_paths.contains(src_path.as_ref()));
        assert!(filter.visible_paths.contains(nested_path.as_ref()));
        assert!(filter.visible_paths.contains(file_path.as_ref()));

        assert!(filter.expanded_paths.contains(root_path.as_ref()));
        assert!(filter.expanded_paths.contains(src_path.as_ref()));
        assert!(filter.expanded_paths.contains(nested_path.as_ref()));
        assert!(!filter.expanded_paths.contains(file_path.as_ref()));

        let file_hits = filter
            .label_hits
            .get(file_path.as_ref())
            .expect("expected label hits for matched file");
        assert!(!file_hits.is_empty());

        assert_eq!(
            filter.primary_match_directory.as_deref(),
            Some(nested_path.as_ref())
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn query_with_extension_filters_by_filename_not_path_fuzzy_noise() {
        let root = unique_test_dir("query_with_extension_filters_by_filename_not_path_fuzzy_noise");
        fs::create_dir_all(root.join("src").join("layout")).expect("create src/layout");
        fs::create_dir_all(root.join("tests")).expect("create tests");

        fs::write(root.join("src").join("layout.rs"), "mod layout;").expect("write layout.rs");
        fs::write(
            root.join("tests").join("layout_integration.rs"),
            "#[test] fn it_works() {}",
        )
        .expect("write layout_integration.rs");
        fs::write(
            root.join("src").join("layout").join("reconcile.rs"),
            "pub fn x() {}",
        )
        .expect("write reconcile.rs");

        let root_str = root.to_string_lossy().to_string();
        let filter = search_filesystem(&root_str, "layout.rs", true, 10_000);

        let layout_file = normalize_path(&root.join("src").join("layout.rs"));
        let layout_integration_file =
            normalize_path(&root.join("tests").join("layout_integration.rs"));
        let reconcile_file = normalize_path(&root.join("src").join("layout").join("reconcile.rs"));

        assert!(filter.visible_paths.contains(layout_file.as_ref()));
        assert!(
            filter
                .visible_paths
                .contains(layout_integration_file.as_ref())
        );
        assert!(!filter.visible_paths.contains(reconcile_file.as_ref()));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn search_candidates_only_uses_provided_candidates() {
        let root = unique_test_dir("search_candidates_only_uses_provided_candidates");
        let root_path = normalize_path(&root);
        let included_path = normalize_path(&root.join("src").join("target.rs"));
        let omitted_path = normalize_path(&root.join("other").join("target.rs"));

        let filter = ExplorerIndex::from_candidates(
            &root_path,
            [ExplorerCandidate {
                path: included_path.clone(),
                label: Arc::from("target.rs"),
                is_dir: false,
            }],
            false,
        )
        .search("target", usize::MAX);

        assert_eq!(filter.match_count, 1);
        assert!(filter.visible_paths.contains(included_path.as_ref()));
        assert!(!filter.visible_paths.contains(omitted_path.as_ref()));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn provided_candidate_search_uses_windows_parents_on_a_posix_host() {
        let root: Arc<str> = Arc::from(r"C:\remote\repo");
        let candidate = ExplorerCandidate {
            path: Arc::from(r"C:\remote\repo\src\target.rs"),
            label: Arc::from("target.rs"),
            is_dir: false,
        };

        let filter =
            ExplorerIndex::from_candidates(&root, [candidate], true).search("target", usize::MAX);

        assert!(filter.visible_paths.contains(r"C:\remote\repo"));
        assert!(filter.visible_paths.contains(r"C:\remote\repo\src"));
        assert!(
            filter
                .visible_paths
                .contains(r"C:\remote\repo\src\target.rs")
        );
        assert_eq!(
            filter.primary_match_directory.as_deref(),
            Some(r"C:\remote\repo\src")
        );
    }

    #[test]
    fn matching_ignores_the_root_path() {
        let root = unique_test_dir("matching_ignores_the_root_path_projxyz");
        fs::create_dir_all(root.join("src")).expect("create src");
        fs::write(root.join("src").join("main.rs"), "").expect("write main.rs");
        fs::write(root.join("README.md"), "").expect("write readme");

        let root_str = root.to_string_lossy().to_string();
        let filter = search_filesystem(&root_str, "projxyz", true, 10_000);

        assert_eq!(filter.match_count, 0);
        assert!(filter.visible_paths.is_empty());

        let filter = search_filesystem(&root_str, "src/main", true, 10_000);
        assert_eq!(filter.match_count, 1);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn search_keeps_the_best_matches_and_counts_them_all() {
        let root: Arc<str> = Arc::from("/repo");
        let candidate = |path: &str, is_dir: bool| ExplorerCandidate {
            path: Arc::from(format!("/repo/{path}")),
            label: Arc::from(path.rsplit('/').next().unwrap_or(path)),
            is_dir,
        };
        let index = ExplorerIndex::from_candidates(
            &root,
            [
                candidate("compat", true),
                candidate("compat/mod.rs", false),
                candidate("src", true),
                candidate("src/component.rs", false),
            ],
            false,
        );

        let all = index.search("comp", usize::MAX);
        assert_eq!(all.match_count, 3);
        assert_eq!(all.shown_count, 3);

        let best = index.search("component", 1);
        assert_eq!(best.match_count, 1);
        assert!(best.visible_paths.contains("/repo/src/component.rs"));

        let capped = index.search("comp", 1);
        assert_eq!(capped.match_count, 3);
        assert_eq!(capped.shown_count, 1);
        // `compat/mod.rs` matches only through its directory, so the two filename matches
        // outrank it, and the first of those in path order wins the tie for the one slot.
        assert!(!capped.visible_paths.contains("/repo/compat/mod.rs"));
        assert_eq!(capped.visible_paths.len(), 2);

        // The uncapped candidate set must survive refinement. Deleting a
        // character and relaxing an exclusion both require a fresh scan.
        let refined = index.search("component", 1);
        assert!(refined.visible_paths.contains("/repo/src/component.rs"));
        assert_eq!(index.search("comp", 1).match_count, 3);
        assert_eq!(index.search("comp !comp", 1).match_count, 0);
        assert_eq!(index.search("comp !compat", 1).match_count, 1);
    }

    #[test]
    fn walk_keeps_what_the_tree_lists_in_a_capped_directory() {
        let root = unique_test_dir("walk_keeps_what_the_tree_lists");
        fs::create_dir_all(root.join("b_dir")).expect("create b_dir");
        fs::write(root.join("b_dir").join("inner.rs"), "").expect("write inner");
        fs::write(root.join("a.rs"), "").expect("write a");
        fs::write(root.join("c.rs"), "").expect("write c");

        let canonical = normalize_path(&root);
        let entries = collect_entries(Path::new(canonical.as_ref()), true, 1);
        let paths: Vec<&str> = entries.iter().map(|entry| entry.path.as_ref()).collect();

        // The tree lists directories first, so with room for one entry it shows `b_dir`.
        let b_dir = Path::new(canonical.as_ref()).join("b_dir");
        let inner = b_dir.join("inner.rs");
        assert_eq!(
            paths,
            [
                b_dir.to_string_lossy().as_ref(),
                inner.to_string_lossy().as_ref()
            ]
        );
        assert_searchable_entries_are_loadable(&entries, true, 1);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn ignored_entries_take_the_tree_slots_they_fill() {
        let root = unique_test_dir("ignored_entries_take_tree_slots");
        fs::create_dir_all(&root).expect("create root");
        fs::write(root.join(".gitignore"), "*.log\n").expect("write gitignore");
        fs::write(root.join("a.log"), "").expect("write a.log");
        fs::write(root.join("b.log"), "").expect("write b.log");
        fs::write(root.join("z.rs"), "").expect("write z.rs");

        let canonical = normalize_path(&root);
        // The tree shows the two ignored logs and leaves `z.rs` out, so search cannot offer it.
        let entries = collect_entries(Path::new(canonical.as_ref()), false, 2);
        assert!(entries.is_empty(), "{entries:?}");

        let entries = collect_entries(Path::new(canonical.as_ref()), false, 3);
        assert_eq!(entries.len(), 1);
        assert_searchable_entries_are_loadable(&entries, false, 3);

        let _ = fs::remove_dir_all(&root);
    }

    fn assert_searchable_entries_are_loadable(
        entries: &[ExplorerCandidate],
        show_hidden: bool,
        max_entries_per_dir: usize,
    ) {
        for entry in entries {
            let parent = Path::new(entry.path.as_ref()).parent().expect("parent");
            let listing =
                read_directory(&parent.to_string_lossy(), show_hidden, max_entries_per_dir);
            assert!(
                listing
                    .entries
                    .iter()
                    .any(|listed| listed.path == entry.path),
                "{} is searchable but the tree cannot list it",
                entry.path
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn walk_spells_a_symlink_by_its_own_name() {
        let root = unique_test_dir("walk_spells_a_symlink_by_its_own_name");
        fs::create_dir_all(&root).expect("create root");
        fs::write(root.join("AGENTS.md"), "").expect("write target");
        std::os::unix::fs::symlink("AGENTS.md", root.join("CLAUDE.md")).expect("symlink");

        std::os::unix::fs::symlink(".", root.join("loop")).expect("symlink directory");
        fs::write(root.join("rules"), "CLAUDE.md\n").unwrap();
        std::os::unix::fs::symlink("rules", root.join(".gitignore")).unwrap();

        let root_str = root.to_string_lossy().to_string();
        let filter = search_filesystem(&root_str, "claude", true, 10_000);
        let link = normalize_path(&root).to_string() + "/CLAUDE.md";

        assert_eq!(filter.match_count, 1);
        assert!(filter.visible_paths.contains(link.as_str()));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn index_cache_reuses_its_walk_until_the_key_changes() {
        let root = unique_test_dir("index_cache_reuses_its_walk");
        fs::create_dir_all(&root).expect("create root");
        fs::write(root.join("first.rs"), "").expect("write first");
        let key = ExplorerIndexKey {
            root: Arc::from(root.to_string_lossy().as_ref()),
            show_hidden: true,
            max_entries_per_dir: 10_000,
        };
        let cache = ExplorerIndexCache::default();

        let walked = cache.get_or_walk(key.clone());
        fs::write(root.join("second.rs"), "").expect("write second");
        let reused = cache.get_or_walk(key.clone());
        assert!(Arc::ptr_eq(&walked, &reused));
        assert_eq!(reused.search("second", usize::MAX).match_count, 0);

        let rewalked = cache.get_or_walk(ExplorerIndexKey {
            show_hidden: false,
            ..key
        });
        assert_eq!(rewalked.search("second", usize::MAX).match_count, 1);

        let _ = fs::remove_dir_all(&root);
    }

    fn search_filesystem(
        root: &str,
        query: &str,
        show_hidden: bool,
        max_entries_per_dir: usize,
    ) -> ExplorerFilter {
        ExplorerIndex::walk(ExplorerIndexKey {
            root: Arc::from(root),
            show_hidden,
            max_entries_per_dir,
        })
        .search(query, usize::MAX)
    }

    fn unique_test_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "tui_lipan_file_tree_{name}_{}_{}",
            std::process::id(),
            nanos
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }
}
