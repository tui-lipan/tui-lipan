//! Nonblocking filesystem watcher for `lipan dev`.

use std::collections::{BTreeMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime};
use std::{env, fs, io};

const DEBOUNCE: Duration = Duration::from_millis(150);
const RACY: Duration = Duration::from_secs(2);
const MAX_HASH: u64 = 2 * 1024 * 1024;

type Snapshot = BTreeMap<PathBuf, (u64, Option<SystemTime>, Option<u64>)>;

pub(super) struct Watcher {
    root: PathBuf,
    ignored: HashSet<PathBuf>,
    baseline: Snapshot,
    pending: Option<(Snapshot, Instant)>,
}

impl Watcher {
    pub(super) fn new(args: &[OsString]) -> io::Result<Self> {
        let env_t = env::var_os("CARGO_TARGET_DIR").filter(|v| !v.is_empty());
        Self::new_in(env::current_dir()?, args, env_t.map(PathBuf::from))
    }

    pub(super) fn changed(&mut self) -> io::Result<bool> {
        self.poll_at(Instant::now())
    }

    fn new_in(base: PathBuf, args: &[OsString], env_t: Option<PathBuf>) -> io::Result<Self> {
        let (root, ignored) = discover_root(&normalize(&base), args, env_t.as_deref())?;
        let baseline = scan(&root, &ignored, None, SystemTime::now());
        Ok(Self {
            root,
            ignored,
            baseline,
            pending: None,
        })
    }

    fn poll_at(&mut self, now: Instant) -> io::Result<bool> {
        let wall = SystemTime::now();
        let prev = self.pending.as_ref().map_or(&self.baseline, |(s, _)| s);
        let cur = scan(&self.root, &self.ignored, Some(prev), wall);
        if !differs(&self.baseline, &cur) {
            self.pending = None;
            return Ok(false);
        }
        match &mut self.pending {
            Some((snap, last)) if !differs(snap, &cur) => {
                if now.saturating_duration_since(*last) >= DEBOUNCE {
                    self.pending = None;
                    self.baseline = cur;
                    return Ok(true);
                }
            }
            _ => self.pending = Some((cur, now)),
        }
        Ok(false)
    }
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

fn scan(
    root: &Path,
    ignored: &HashSet<PathBuf>,
    prev: Option<&Snapshot>,
    wall: SystemTime,
) -> Snapshot {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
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
            let Some(n) = name.to_str() else { continue };
            let path = dir.join(&name);
            if kind.is_dir() {
                let skip = n != ".cargo"
                    && (n.starts_with('.') || n == "node_modules" || (n == "target" && has_toml));
                if !skip && !ignored.contains(&path) {
                    stack.push(path);
                }
            } else if (kind.is_file() || kind.is_symlink())
                && !n.starts_with('.')
                && (n.ends_with(".rs") || n == "Cargo.toml" || (in_cargo && n == "config.toml"))
                && let Ok(meta) = fs::metadata(&path)
                && meta.is_file()
            {
                let (len, mtime) = (meta.len(), meta.modified().ok());
                let racy =
                    mtime.is_none_or(|m| !matches!(wall.duration_since(m), Ok(d) if d > RACY));
                let had = prev
                    .and_then(|s| s.get(&path))
                    .is_some_and(|p| p.0 == len && p.1 == mtime && p.2.is_some());
                let hash = ((racy || had) && len <= MAX_HASH)
                    .then(|| hash_file(&path))
                    .flatten();
                out.insert(path, (len, mtime, hash));
            }
        }
    }
    out
}

fn differs(a: &Snapshot, b: &Snapshot) -> bool {
    a.len() != b.len()
        || a.iter().zip(b.iter()).any(|((pa, fa), (pb, fb))| {
            pa != pb
                || fa.0 != fb.0
                || fa.1 != fb.1
                || matches!((fa.2, fb.2), (Some(x), Some(y)) if x != y)
        })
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
        let mut w = Watcher::new_in(p.to_path_buf(), &args, Some(p.join("env-out"))).unwrap();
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
        assert!(!w.poll_at(t).unwrap() && !w.poll_at(t + s(1)).unwrap());
        put(&p.join("src/main.rs"), "fn main() { /* 2 */ }\n");
        assert!(!w.poll_at(t + s(2)).unwrap());
        put(&p.join("src/main.rs"), "fn main() { /* 3 */ }\n");
        assert!(
            !w.poll_at(t + Duration::from_millis(2080)).unwrap()
                && !w.poll_at(t + Duration::from_millis(2180)).unwrap()
        );
        assert!(
            w.poll_at(t + Duration::from_millis(2230)).unwrap() && !w.poll_at(t + s(3)).unwrap()
        );
        put(&p.join("src/.main.rs.tmp"), "fn main() { /* 4 */ }\n");
        assert!(!w.poll_at(t + s(4)).unwrap());
        fs::rename(p.join("src/.main.rs.tmp"), p.join("src/main.rs")).unwrap();
        assert!(!w.poll_at(t + s(4)).unwrap() && w.poll_at(t + s(4) + DEBOUNCE).unwrap());
        put(&p.join("src/sub/mod.rs"), "pub fn hi() {}\n");
        assert!(!w.poll_at(t + s(5)).unwrap() && w.poll_at(t + s(5) + DEBOUNCE).unwrap());
        fs::remove_file(p.join("src/sub/mod.rs")).unwrap();
        assert!(!w.poll_at(t + s(6)).unwrap() && w.poll_at(t + s(6) + DEBOUNCE).unwrap());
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
        let mut w = Watcher::new_in(p.to_path_buf(), &args, None).unwrap();
        let (t, s) = (Instant::now(), Duration::from_secs);
        put(&p.join("cfg-out/debug/gen.rs"), "fn g() {}\n");
        assert!(!w.poll_at(t).unwrap() && !w.poll_at(t + s(1)).unwrap());
        put(&p.join("lib/src/main.rs"), "fn main() { /* 2 */ }\n");
        assert!(!w.poll_at(t + s(2)).unwrap() && w.poll_at(t + s(2) + DEBOUNCE).unwrap());
        put(
            &p.join(".cargo/config.toml"),
            "[build]\ntarget-dir=\"cfg-out\"\njobs=2\n",
        );
        assert!(!w.poll_at(t + s(3)).unwrap() && w.poll_at(t + s(3) + DEBOUNCE).unwrap());
        assert!(
            Watcher::new(&["--manifest-path".into(), p.join("nope/Cargo.toml").into()]).is_err()
        );
    }
}
