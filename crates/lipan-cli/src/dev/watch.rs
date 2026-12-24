//! Source changes for `lipan dev`. Notifications are a hint, snapshots decide what changed.

use notify::{RecursiveMode, Watcher as _};
use std::collections::{BTreeMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};
use std::{env, fs, io};

const DEBOUNCE: Duration = Duration::from_millis(40);
const RESCAN: Duration = Duration::from_secs(3);
const RACY: Duration = Duration::from_secs(2);
const MAX_HASH: u64 = 2 * 1024 * 1024;

type Stamp = (u64, Option<SystemTime>, Option<u64>);
type Snapshot = BTreeMap<PathBuf, Stamp>;

pub(super) struct Watcher {
    root: PathBuf,
    ignored: HashSet<PathBuf>,
    extra: HashSet<PathBuf>,
    native: Option<notify::RecommendedWatcher>,
    dirty: Arc<AtomicBool>,
    last_scan: Instant,
    baseline: Snapshot,
    pending: Option<(Snapshot, Instant)>,
    #[cfg(unix)]
    cases: Option<super::live::Cases>,
}

impl Watcher {
    pub(super) fn with_paths(
        args: &[OsString],
        extra: &[PathBuf],
        excluded: &[PathBuf],
    ) -> io::Result<Self> {
        let env_t = env::var_os("CARGO_TARGET_DIR").filter(|v| !v.is_empty());
        Self::new_in(
            env::current_dir()?,
            args,
            env_t.map(PathBuf::from),
            extra,
            excluded,
        )
    }

    pub(super) fn root(&self) -> &Path {
        &self.root
    }

    pub(super) fn changes(&mut self) -> Option<Vec<PathBuf>> {
        let now = Instant::now();
        if self.native.is_some()
            && self.pending.is_none()
            && !self.dirty.swap(false, Ordering::Relaxed)
            && now.duration_since(self.last_scan) < RESCAN
        {
            return None;
        }
        self.last_scan = now;
        self.poll_at(now)
    }

    pub(super) fn wait(&self) {
        // Once a save starts, wait for the quiet window before rescanning.
        // Otherwise native notifications wake the watch loop immediately.
        if self.pending.is_some() {
            std::thread::sleep(DEBOUNCE);
        } else {
            std::thread::park_timeout(Duration::from_millis(50));
        }
    }

    // A native notification may still be in flight when Cargo exits. Compare
    // against the inputs we accepted at build start, without consuming the edit.
    pub(super) fn superseded(&mut self) -> bool {
        let cur = self.snapshot();
        if !differs(&self.baseline, &cur) {
            return false;
        }
        self.pending = Some((cur, Instant::now()));
        true
    }

    fn new_in(
        base: PathBuf,
        args: &[OsString],
        env_t: Option<PathBuf>,
        extra: &[PathBuf],
        excluded: &[PathBuf],
    ) -> io::Result<Self> {
        let base = normalize(&base);
        let (root, mut ignored) = discover_root(&base, args, env_t.as_deref())?;
        ignored.extend(excluded.iter().map(|p| normalize(&base.join(p))));
        // Broad asset watches such as `--watch .` must not observe our own
        // redirected output. Unix hosts with fd symlinks expose its file path.
        #[cfg(unix)]
        for fd in ["/dev/fd/1", "/dev/fd/2"] {
            if let Ok(path) = fs::canonicalize(fd)
                && path.is_file()
            {
                ignored.insert(path);
            }
        }
        let mut paths = HashSet::new();
        for path in extra {
            let full = normalize(&base.join(path));
            if path.as_os_str().is_empty() || !(full.is_dir() || full.is_file()) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "--watch needs an existing file or directory: {}",
                        path.display()
                    ),
                ));
            }
            if !full.ancestors().any(|dir| ignored.contains(dir)) {
                paths.insert(full);
            }
        }
        let dirty = Arc::new(AtomicBool::new(false));
        let native = subscribe(&root, &paths, &ignored, dirty.clone()).ok();
        let baseline = scan(&root, &paths, &ignored);
        Ok(Self {
            root,
            ignored,
            extra: paths,
            native,
            dirty,
            last_scan: Instant::now(),
            baseline,
            pending: None,
            #[cfg(unix)]
            cases: None,
        })
    }

    #[cfg(unix)]
    pub(super) fn exclusions(&self) -> &HashSet<PathBuf> {
        &self.ignored
    }

    #[cfg(unix)]
    pub(super) fn stable(&mut self) -> bool {
        self.pending.is_none() && !self.superseded()
    }

    #[cfg(unix)]
    pub(super) fn track_cases(&mut self, cases: &super::live::Cases) {
        // Watch the parent for a single file so atomic replacement works too.
        if let Some(native) = &mut self.native {
            let _ = native.watch(cases.directory(), RecursiveMode::NonRecursive);
        }
        self.cases = Some(cases.clone());
        self.baseline = self.snapshot();
    }

    fn snapshot(&self) -> Snapshot {
        let out = scan(&self.root, &self.extra, &self.ignored);
        #[cfg(unix)]
        if let Some(cases) = &self.cases {
            let mut out = out;
            let now = SystemTime::now();
            if let Ok(files) = cases.inputs() {
                for file in files {
                    record_file(&mut out, file, now);
                }
            }
            return out;
        }
        out
    }

    fn poll_at(&mut self, now: Instant) -> Option<Vec<PathBuf>> {
        let cur = self.snapshot();
        if !differs(&self.baseline, &cur) {
            self.pending = None;
            return None;
        }
        match &mut self.pending {
            Some((snap, last)) if !differs(snap, &cur) => {
                if now.saturating_duration_since(*last) >= DEBOUNCE {
                    self.pending = None;
                    let changes = changed_paths(&self.baseline, &cur);
                    self.baseline = cur;
                    return Some(changes);
                }
            }
            _ => self.pending = Some((cur, now)),
        }
        None
    }
}

// Avoid installing recursive watches inside Cargo output or .git. Coalesce
// events during builds into a single bit. A periodic scan covers dropped events
// and new top-level directories. If subscription fails, keep polling.
fn subscribe(
    root: &Path,
    extra: &HashSet<PathBuf>,
    ignored: &HashSet<PathBuf>,
    dirty: Arc<AtomicBool>,
) -> notify::Result<notify::RecommendedWatcher> {
    let supervisor = std::thread::current();
    let mut watcher = notify::RecommendedWatcher::new(
        move |result: notify::Result<notify::Event>| {
            if !matches!(result, Ok(event) if event.kind.is_access() && !event.need_rescan())
                && !dirty.swap(true, Ordering::Relaxed)
            {
                supervisor.unpark();
            }
        },
        notify::Config::default().with_follow_symlinks(false),
    )?;
    watcher.watch(root, RecursiveMode::NonRecursive)?;
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if entry.file_type()?.is_dir()
            && let Some(name) = entry.file_name().to_str()
            && !skip_directory(name, true)
            && !ignored.contains(&entry.path())
        {
            watcher.watch(&entry.path(), RecursiveMode::Recursive)?;
        }
    }
    for path in extra {
        // Watch a file's parent so an atomic rename doesn't detach the watch.
        if path.is_file()
            && let Some(parent) = path.parent()
        {
            watcher.watch(parent, RecursiveMode::NonRecursive)?;
        } else if path != root {
            watcher.watch(path, RecursiveMode::Recursive)?;
        }
    }
    Ok(watcher)
}

fn skip_directory(name: &str, package_root: bool) -> bool {
    name != ".cargo"
        && (name.starts_with('.') || name == "node_modules" || (name == "target" && package_root))
}

fn discover_root(
    base: &Path,
    args: &[OsString],
    env_t: Option<&Path>,
) -> io::Result<(PathBuf, HashSet<PathBuf>)> {
    let mut manifest = None;
    let mut ignored = HashSet::new();
    if let Some(d) = env_t {
        ignored.insert(normalize(&base.join(d)));
    }
    let mut it = args.iter().take_while(|a| *a != "--");
    while let Some(a) = it.next() {
        if a == "--manifest-path" {
            manifest = Some(PathBuf::from(it.next().ok_or(io::ErrorKind::InvalidInput)?));
        } else if a == "--target-dir" {
            let d = PathBuf::from(it.next().ok_or(io::ErrorKind::InvalidInput)?);
            ignored.insert(normalize(&base.join(d)));
        } else if let Some(s) = a.to_str() {
            if let Some(v) = s.strip_prefix("--manifest-path=") {
                manifest = Some(PathBuf::from(v));
            } else if let Some(v) = s.strip_prefix("--target-dir=") {
                ignored.insert(normalize(&base.join(v)));
            }
        }
    }
    let manifest = manifest.map(|p| normalize(&base.join(p)));
    if manifest.as_ref().is_some_and(|p| !p.exists()) {
        return Err(io::Error::new(io::ErrorKind::NotFound, "manifest missing"));
    }
    if let Some((ws, target, build)) = cargo_metadata(base, manifest.as_deref(), env_t) {
        ignored.extend([ws.join("target"), target].into_iter().chain(build));
        return Ok((ws, ignored));
    }
    let file = manifest
        .or_else(|| {
            base.ancestors()
                .map(|d| d.join("Cargo.toml"))
                .find(|p| p.is_file())
        })
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Cargo.toml missing"))?;
    let root = file
        .parent()
        .map(normalize)
        .unwrap_or_else(|| base.to_path_buf());
    ignored.insert(root.join("target"));
    Ok((root, ignored))
}

fn cargo_metadata(
    base: &Path,
    manifest: Option<&Path>,
    env_t: Option<&Path>,
) -> Option<(PathBuf, PathBuf, Option<PathBuf>)> {
    let mut cmd = Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    cmd.current_dir(base)
        .args(["metadata", "--no-deps", "--format-version", "1"]);
    if let Some(p) = manifest {
        cmd.arg("--manifest-path").arg(p);
    }
    match env_t {
        Some(d) => cmd.env("CARGO_TARGET_DIR", d),
        None => cmd.env_remove("CARGO_TARGET_DIR"),
    };
    let out = cmd.output().ok()?;
    let v: serde_json::Value = out
        .status
        .success()
        .then(|| serde_json::from_slice(&out.stdout).ok())??;
    let get = |k| v.get(k)?.as_str().map(|s| normalize(Path::new(s)));
    Some((
        get("workspace_root")?,
        get("target_directory")?,
        get("build_directory"),
    ))
}

fn scan(root: &Path, extra: &HashSet<PathBuf>, ignored: &HashSet<PathBuf>) -> Snapshot {
    let wall = SystemTime::now();
    let mut out = BTreeMap::new();
    let mut stack = Vec::new();
    if !extra.contains(root) {
        stack.push((root.to_path_buf(), false));
    }
    for path in extra {
        if path.is_dir() {
            stack.push((path.clone(), true));
        } else {
            record_file(&mut out, path.clone(), wall);
        }
    }
    while let Some((dir, all_files)) = stack.pop() {
        if ignored.contains(&dir) {
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let has_toml = dir.join("Cargo.toml").is_file();
        let in_cargo = dir.file_name() == Some(OsStr::new(".cargo"));
        for entry in entries.flatten() {
            let (name, Ok(kind)) = (entry.file_name(), entry.file_type()) else {
                continue;
            };
            let n = name.to_string_lossy();
            let path = entry.path();
            if ignored.contains(&path) || extra.contains(&path) {
                continue;
            }
            if kind.is_dir() {
                if !skip_directory(&n, has_toml) {
                    stack.push((path, all_files));
                }
            } else if (kind.is_file() || kind.is_symlink())
                && !n.starts_with('.')
                && ((all_files && n != "Cargo.lock")
                    || n.ends_with(".rs")
                    || n == "Cargo.toml"
                    || (in_cargo && n == "config.toml"))
            {
                record_file(&mut out, path, wall);
            }
        }
    }
    out
}

fn record_file(out: &mut Snapshot, path: PathBuf, wall: SystemTime) {
    if let Ok(meta) = fs::metadata(&path)
        && meta.is_file()
    {
        let (len, mtime) = (meta.len(), meta.modified().ok());
        let racy = mtime.is_none_or(|m| !matches!(wall.duration_since(m), Ok(d) if d > RACY));
        let hash = (racy && len <= MAX_HASH)
            .then(|| hash_file(&path))
            .flatten();
        out.insert(path, (len, mtime, hash));
    }
}

fn stamp_changed(a: &Stamp, b: &Stamp) -> bool {
    a.0 != b.0 || a.1 != b.1 || matches!((a.2, b.2), (Some(x), Some(y)) if x != y)
}

fn differs(a: &Snapshot, b: &Snapshot) -> bool {
    a.len() != b.len()
        || a.iter()
            .zip(b)
            .any(|((pa, fa), (pb, fb))| pa != pb || stamp_changed(fa, fb))
}

// Only materialize the paths once the batch settles. Include removed files.
fn changed_paths(before: &Snapshot, after: &Snapshot) -> Vec<PathBuf> {
    let mut paths: Vec<_> = before
        .iter()
        .filter(|(path, old)| after.get(*path).is_none_or(|new| stamp_changed(old, new)))
        .map(|(path, _)| path.clone())
        .collect();
    paths.extend(
        after
            .keys()
            .filter(|path| !before.contains_key(*path))
            .cloned(),
    );
    paths.sort_unstable();
    paths
}

fn hash_file(path: &Path) -> Option<u64> {
    let bytes = fs::read(path).ok()?;
    Some(bytes.into_iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    }))
}

fn normalize(path: &Path) -> PathBuf {
    if let Ok(c) = fs::canonicalize(path) {
        return c;
    }
    let (mut tail, mut cur) = (Vec::new(), path);
    while let Some(parent) = cur.parent() {
        tail.extend(cur.file_name().map(OsStr::to_os_string));
        if let Ok(mut c) = fs::canonicalize(parent) {
            tail.into_iter().rev().for_each(|x| c.push(x));
            return c;
        }
        cur = parent;
    }
    path.to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(p: &Path, body: &str) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, body).unwrap();
    }

    fn pkg(d: &Path, name: &str) {
        put(
            &d.join("Cargo.toml"),
            &format!("[package]\nname=\"{name}\"\nversion=\"0.1.0\"\nedition=\"2024\"\n"),
        );
        put(&d.join("src/main.rs"), "fn main() { /* 1 */ }\n");
    }

    #[test]
    fn edits_debounce_atomic_saves_and_ignores() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        pkg(p, "a");
        let args = ["--target-dir=cli-out", "--", "--manifest-path"].map(OsString::from);
        let mut w =
            Watcher::new_in(p.to_path_buf(), &args, Some(p.join("env-out")), &[], &[]).unwrap();
        let (t, s) = (Instant::now(), Duration::from_secs);
        for f in [
            ".git/x.rs",
            "target/x.rs",
            "cli-out/x.rs",
            "env-out/x.rs",
            "Cargo.lock",
            "stderr",
            "state.json",
            "src/.a.swp",
        ] {
            put(&p.join(f), "x");
        }
        assert!(w.poll_at(t).is_none() && w.poll_at(t + s(1)).is_none());
        put(&p.join("src/main.rs"), "fn main() { /* 2 */ }\n");
        assert!(w.poll_at(t + s(2)).is_none());
        put(&p.join("src/main.rs"), "fn main() { /* 3 */ }\n");
        let edited = t + s(2) + DEBOUNCE / 2;
        assert!(w.poll_at(edited).is_none());
        assert!(w.poll_at(edited + DEBOUNCE / 2).is_none());
        assert!(w.poll_at(edited + DEBOUNCE).is_some() && w.poll_at(t + s(3)).is_none());
        put(&p.join("src/.main.rs.tmp"), "fn main() { /* 4 */ }\n");
        assert!(w.poll_at(t + s(4)).is_none());
        fs::rename(p.join("src/.main.rs.tmp"), p.join("src/main.rs")).unwrap();
        assert!(w.poll_at(t + s(4)).is_none() && w.poll_at(t + s(4) + DEBOUNCE).is_some());
        put(&p.join("src/sub/mod.rs"), "pub fn hi() {}\n");
        assert!(w.poll_at(t + s(5)).is_none() && w.poll_at(t + s(5) + DEBOUNCE).is_some());
        fs::remove_file(p.join("src/sub/mod.rs")).unwrap();
        assert!(w.poll_at(t + s(6)).is_none() && w.poll_at(t + s(6) + DEBOUNCE).is_some());
    }

    #[test]
    fn extra_paths_track_atomic_file_saves_and_coalesce_changes_during_builds() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let app = base.join("app");
        pkg(&app, "app");
        let theme = app.join("assets/theme.json");
        let sibling = base.join("shared/src/lib.rs");
        let template = base.join("template.txt");
        put(&theme, "light");
        put(&sibling, "pub fn first() {}");
        put(&template, "old");
        let extra = ["assets", "../shared/src", "../template.txt", "assets"].map(PathBuf::from);
        let excluded = [PathBuf::from("assets/events.jsonl")];
        let mut watcher = Watcher::new_in(app.clone(), &[], None, &extra, &excluded).unwrap();

        put(&app.join("assets/events.jsonl"), "event");
        put(&app.join("target/out.rs"), "generated");
        put(&base.join("unrelated.txt"), "ignore");
        put(&app.join("ignored.json"), "ignore");
        assert!(!watcher.superseded());

        put(&theme, "dark");
        assert!(watcher.superseded());
        assert_eq!(
            watcher.poll_at(Instant::now() + DEBOUNCE),
            Some(vec![theme.clone()])
        );
        assert!(!watcher.superseded());

        put(&base.join("new"), "new template");
        fs::rename(base.join("new"), &template).unwrap();
        assert!(watcher.superseded());
        // More edits between discard and debounce must land in the same next build.
        put(&sibling, "pub fn second() {}");
        fs::remove_file(&theme).unwrap();
        let t = Instant::now();
        assert!(watcher.poll_at(t).is_none());
        assert_eq!(
            watcher.poll_at(t + DEBOUNCE),
            Some(vec![theme, sibling, template])
        );
        assert!(!watcher.superseded());
    }

    #[test]
    fn workspace_config_target_and_manifest_path() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        put(
            &p.join("Cargo.toml"),
            "[workspace]\nmembers=[\"app\",\"lib\"]\nresolver=\"3\"\n",
        );
        put(
            &p.join(".cargo/config.toml"),
            "[build]\ntarget-dir=\"cfg-out\"\n",
        );
        pkg(&p.join("lib"), "lib");
        pkg(&p.join("app"), "app");
        let args = [
            "--manifest-path".into(),
            p.join("app/Cargo.toml").into(),
            "-p".into(),
            "app".into(),
        ];
        let mut w = Watcher::new_in(p.to_path_buf(), &args, None, &[], &[]).unwrap();
        let (t, s) = (Instant::now(), Duration::from_secs);
        put(&p.join("cfg-out/debug/gen.rs"), "fn g() {}\n");
        assert!(w.poll_at(t).is_none() && w.poll_at(t + s(1)).is_none());
        put(&p.join("lib/src/main.rs"), "fn main() { /* 2 */ }\n");
        assert!(w.poll_at(t + s(2)).is_none() && w.poll_at(t + s(2) + DEBOUNCE).is_some());
        put(
            &p.join(".cargo/config.toml"),
            "[build]\ntarget-dir=\"cfg-out\"\njobs=2\n",
        );
        assert!(w.poll_at(t + s(3)).is_none() && w.poll_at(t + s(3) + DEBOUNCE).is_some());
        assert!(
            Watcher::with_paths(
                &["--manifest-path".into(), p.join("nope/Cargo.toml").into()],
                &[],
                &[]
            )
            .is_err()
        );
    }
}
