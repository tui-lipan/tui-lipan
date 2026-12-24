//! Notifications for one file, including replacement of any symlink or directory leading to it.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use notify::event::{CreateKind, DataChange, EventKind, ModifyKind, RemoveKind};
use notify::{RecursiveMode, Watcher};

/// How an event affects the watched path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PathChange {
    /// The file's contents may have changed.
    Contents,
    /// An entry on the path was created, removed or renamed, so watches may be stale.
    Structure,
}

/// Watches the directories that decide what `path` currently resolves to.
pub(crate) struct PathWatcher {
    path: PathBuf,
    watcher: notify::RecommendedWatcher,
    watched_dirs: HashMap<PathBuf, Option<DirIdentity>>,
    plan: WatchPlan,
}

impl PathWatcher {
    /// Start watching. Fails when the file's own directory cannot be watched.
    pub(crate) fn new(path: &Path, events: impl notify::EventHandler) -> notify::Result<Self> {
        // A bare file name has no parent to watch, and events carry absolute paths.
        let path = std::path::absolute(path).map_err(notify::Error::io)?;
        let primary_dir = non_empty_parent(&path).unwrap_or(&path).to_path_buf();
        let mut watcher = notify::recommended_watcher(events)?;
        watcher.watch(&primary_dir, RecursiveMode::NonRecursive)?;

        let identity = dir_identity(&primary_dir);
        let mut path_watcher = Self {
            path,
            watcher,
            watched_dirs: HashMap::from([(primary_dir, identity)]),
            plan: WatchPlan::default(),
        };
        path_watcher.refresh(false);
        Ok(path_watcher)
    }

    #[cfg(all(test, feature = "theme-reload"))]
    pub(crate) fn watches(&self, dir: &Path) -> bool {
        self.watched_dirs.contains_key(dir)
    }

    /// Follow the path again and move watches to the directories it now goes through.
    ///
    /// Returns whether every one of them is watched. If not, later changes can go unnoticed.
    pub(crate) fn refresh(&mut self, force_rebind: bool) -> bool {
        let plan = WatchPlan::for_path(&self.path);
        let desired: HashSet<&PathBuf> = plan.dirs.iter().collect();
        let stale: Vec<PathBuf> = self
            .watched_dirs
            .keys()
            .filter(|dir| !desired.contains(*dir))
            .cloned()
            .collect();
        for dir in stale {
            let _ = self.watcher.unwatch(&dir);
            self.watched_dirs.remove(&dir);
        }

        let mut complete = true;
        for dir in &plan.dirs {
            let current_id = dir_identity(dir);
            let previous_id = self.watched_dirs.get(dir).copied();
            if !force_rebind && current_id.is_some() && previous_id == Some(current_id) {
                continue;
            }
            // Forget the old watch first, so a directory that fails now is tried again later.
            if self.watched_dirs.remove(dir).is_some() {
                let _ = self.watcher.unwatch(dir);
            }
            if current_id.is_some() && self.watcher.watch(dir, RecursiveMode::NonRecursive).is_ok()
            {
                self.watched_dirs.insert(dir.clone(), current_id);
            } else {
                complete = false;
            }
        }

        self.plan = plan;
        complete
    }

    /// Classify an event, or return `None` when it does not concern the path.
    pub(crate) fn change(&self, event: &notify::Event) -> Option<PathChange> {
        if !is_relevant_kind(&event.kind) || !self.plan.matches_event(event) {
            return None;
        }
        Some(match event.kind {
            EventKind::Modify(ModifyKind::Name(_))
            | EventKind::Create(_)
            | EventKind::Remove(_) => PathChange::Structure,
            _ => PathChange::Contents,
        })
    }
}

const MAX_SYMLINK_HOPS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DirIdentity {
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
}

fn dir_identity(path: &Path) -> Option<DirIdentity> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_dir() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some(DirIdentity {
            dev: meta.dev(),
            ino: meta.ino(),
        })
    }
    #[cfg(not(unix))]
    {
        Some(DirIdentity {})
    }
}

/// Directories to watch and the exact paths/entry names inside them that matter for `path`.
#[derive(Debug, Default)]
struct WatchPlan {
    dirs: Vec<PathBuf>,
    targets: HashSet<PathBuf>,
}

impl WatchPlan {
    fn for_path(path: &Path) -> Self {
        let mut plan = Self::default();
        let mut seen = HashSet::new();
        plan.follow(&mut seen, path, 0);
        plan
    }

    /// Watch `path`, resolving symlinks from left to right, including the final component.
    ///
    /// `read_link` on the whole path follows ancestor symlinks in the kernel, so a
    /// file that is itself a symlink (`generation/theme/app.toml -> /store/.../app.toml`
    /// under `state/current -> generation`) would skip `current`. Walking components
    /// in order records each link before following it. Replacing `current` notifies
    /// the directory that contains that link.
    fn follow(&mut self, seen: &mut HashSet<PathBuf>, path: &Path, hops: usize) {
        if hops > MAX_SYMLINK_HOPS {
            return;
        }
        let path = normalize_lexical(path);
        if path.as_os_str().is_empty() || !seen.insert(path.clone()) {
            return;
        }

        // The entry itself, plus its parent, so a directory swap of that parent is visible.
        self.record_entry(&path);
        if let Some(parent) = non_empty_parent(&path) {
            self.record_entry(parent);
        }

        let mut prefix = PathBuf::new();
        let components: Vec<std::path::Component<'_>> = path.components().collect();
        for (index, component) in components.iter().enumerate() {
            prefix.push(component.as_os_str());
            if !matches!(component, std::path::Component::Normal(_)) {
                continue;
            }
            let Ok(link_target) = std::fs::read_link(&prefix) else {
                continue;
            };
            self.record_entry(&prefix);
            let mut resolved = resolve_link_target(&prefix, &link_target);
            for rest in components.iter().skip(index + 1) {
                resolved.push(rest.as_os_str());
            }
            self.follow(seen, &resolved, hops + 1);
            return;
        }
    }

    fn record_entry(&mut self, entry: &Path) {
        self.targets.insert(entry.to_path_buf());
        if let Some(parent) = non_empty_parent(entry)
            && !self.dirs.iter().any(|existing| existing == parent)
        {
            self.dirs.push(parent.to_path_buf());
        }
    }

    fn matches_event(&self, event: &notify::Event) -> bool {
        event.paths.iter().any(|event_path| {
            if self.targets.contains(event_path) {
                return true;
            }
            let Some(event_name) = event_path.file_name() else {
                return false;
            };
            let event_parent = non_empty_parent(event_path);
            self.targets.iter().any(|target| {
                target.file_name() == Some(event_name)
                    && match (event_parent, non_empty_parent(target)) {
                        (Some(left), Some(right)) => {
                            left == right || left.file_name() == right.file_name()
                        }
                        _ => true,
                    }
            })
        })
    }
}

fn non_empty_parent(path: &Path) -> Option<&Path> {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
}

fn resolve_link_target(link_path: &Path, target: &Path) -> PathBuf {
    if target.is_absolute() {
        target.to_path_buf()
    } else if let Some(parent) = non_empty_parent(link_path) {
        parent.join(target)
    } else {
        target.to_path_buf()
    }
}

/// Collapse `.` and `..` without resolving symlinks, so a joined link target such as
/// `themes/../state/current` is watched as `state/current`.
fn normalize_lexical(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => match out.components().next_back() {
                Some(Component::Normal(_)) => {
                    out.pop();
                }
                _ => out.push(component),
            },
            other => out.push(other),
        }
    }
    out
}

fn is_relevant_kind(kind: &EventKind) -> bool {
    matches!(
        kind,
        EventKind::Any
            | EventKind::Modify(ModifyKind::Any)
            | EventKind::Modify(ModifyKind::Data(DataChange::Any))
            | EventKind::Modify(ModifyKind::Data(_))
            | EventKind::Modify(ModifyKind::Name(_))
            | EventKind::Create(CreateKind::Any)
            | EventKind::Create(_)
            | EventKind::Remove(RemoveKind::Any)
            | EventKind::Remove(_)
    )
}
