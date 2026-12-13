mod pattern;
mod rules;

use std::path::Path;
use std::sync::{Arc, Mutex, mpsc};
use std::thread;

use super::super::fs::{FileKind, LoadedEntry, scan_directory};
use super::ExplorerCandidate;
use rules::Rules;

/// One sender per pending or active directory. Dropping the last job closes
/// the queue and releases every waiting worker, including on read errors.
struct Directory {
    path: Arc<str>,
    rules: Rules,
    queue: mpsc::Sender<Directory>,
}

pub(super) fn collect_entries(
    root: &Path,
    show_hidden: bool,
    max_entries_per_dir: usize,
) -> Vec<ExplorerCandidate> {
    let (queue, receiver) = mpsc::channel();
    let mut entries = Vec::new();
    let directory = Directory {
        path: Arc::from(root.to_string_lossy().as_ref()),
        rules: Rules::parents(root),
        queue,
    };
    directory.scan(show_hidden, max_entries_per_dir, &mut entries);

    // Stay on this thread for flat trees. Each worker accumulates its own
    // results, so files never need to pass through the directory queue.
    if let Ok(first) = receiver.try_recv() {
        let workers = thread::available_parallelism()
            .map(|n| n.get().min(8))
            .unwrap_or(2);
        let jobs = Mutex::new(receiver);
        thread::scope(|scope| {
            let run = || {
                let mut local = Vec::new();
                loop {
                    let job = jobs.lock().unwrap_or_else(|e| e.into_inner()).recv();
                    let Ok(job) = job else { break };
                    job.scan(show_hidden, max_entries_per_dir, &mut local);
                }
                local
            };
            let handles: Vec<_> = (1..workers)
                .filter_map(|_| thread::Builder::new().spawn_scoped(scope, run).ok())
                .collect();
            first.scan(show_hidden, max_entries_per_dir, &mut entries);
            entries.extend(run());
            for handle in handles {
                entries.extend(handle.join().expect("FileTree search worker panicked"));
            }
        });
    }
    entries.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    entries
}

impl Directory {
    fn scan(mut self, show_hidden: bool, cap: usize, entries: &mut Vec<ExplorerCandidate>) {
        self.rules.enter(Path::new(self.path.as_ref()));
        // Ignored entries take up display slots. Select loadable rows before
        // applying ignores, so we never descend into a dropped directory.
        let mut explicit = Vec::new();
        let selection = scan_directory(&self.path, show_hidden, cap, |child, name| {
            let Ok(file_type) = child.file_type() else {
                return;
            };
            let path = child.path();
            let Some(path) = path.to_str() else { return };
            if self.rules.ignored(path, name, file_type.is_dir()) == Some(false) {
                explicit.push(LoadedEntry {
                    path: path.into(),
                    name: name.into(),
                    kind: FileKind::from_file_type(&file_type),
                });
            }
        });
        let Ok(selection) = selection else { return };
        let (mut children, omitted) = selection.unordered();
        // An explicit negation can opt hidden entries in unless the tree
        // has already capped its listing to a specific set of rows.
        if omitted == 0 {
            children.extend(explicit);
        }
        for child in children {
            let is_dir = child.kind == FileKind::Directory;
            match self.rules.ignored(&child.path, &child.name, is_dir) {
                Some(true) => continue,
                #[cfg(windows)]
                None if !show_hidden => {
                    use std::os::windows::fs::MetadataExt;
                    if std::fs::symlink_metadata(child.path.as_ref())
                        .is_ok_and(|m| m.file_attributes() & 2 != 0)
                    {
                        continue;
                    }
                }
                _ => {}
            }
            if is_dir {
                let _ = self.queue.send(Self {
                    path: child.path.clone(),
                    rules: self.rules.clone(),
                    queue: self.queue.clone(),
                });
            }
            entries.push(ExplorerCandidate {
                path: child.path,
                label: child.name,
                is_dir,
            });
        }
    }
}
