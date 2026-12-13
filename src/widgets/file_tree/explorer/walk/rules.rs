use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::pattern::Patterns;

/// Higher priority sources win even when a lower priority file is nearer.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Source {
    Global,
    Exclude,
    Gitignore,
    Ignore,
}

struct File {
    source: Source,
    base: usize,
    patterns: Patterns,
}

/// Share inherited files between siblings. Most directories add no rules.
#[derive(Clone, Default)]
pub(super) struct Rules(Arc<Vec<Arc<File>>>);

impl Rules {
    pub(super) fn parents(root: &Path) -> Self {
        let mut rules = Self::default();
        if let Some(global) = global_excludes() {
            rules.add(root, global, Source::Global);
        }
        let parents: Vec<_> = root.ancestors().skip(1).collect();
        for dir in parents.into_iter().rev() {
            rules.enter(dir);
        }
        rules
    }

    pub(super) fn enter(&mut self, dir: &Path) {
        let git = dir.join(".git");
        if git.is_dir() {
            self.add(dir, git.join("info/exclude"), Source::Exclude);
        } else if let Some(contents) = read(&git)
            && let Some(path) = contents.trim().strip_prefix("gitdir: ")
        {
            // A linked worktree's exclude file belongs to its common Git directory.
            let git = dir.join(path);
            let common = read(&git.join("commondir"))
                .map(|s| git.join(s.trim()))
                .unwrap_or(git);
            self.add(dir, common.join("info/exclude"), Source::Exclude);
        }
        self.add(dir, dir.join(".gitignore"), Source::Gitignore);
        self.add(dir, dir.join(".ignore"), Source::Ignore);
    }

    fn add(&mut self, dir: &Path, path: PathBuf, source: Source) {
        let Some(contents) = read(&path) else { return };
        let Some(patterns) = Patterns::parse(&contents) else {
            return;
        };
        let files = Arc::make_mut(&mut self.0);
        let index = files.partition_point(|file| file.source > source);
        files.insert(
            index,
            Arc::new(File {
                source,
                base: dir.as_os_str().len(),
                patterns,
            }),
        );
    }

    pub(super) fn ignored(&self, path: &str, name: &str, is_dir: bool) -> Option<bool> {
        #[cfg(windows)]
        let path = path.replace('\\', "/");
        self.0.iter().find_map(|file| {
            let path = path.get(file.base..)?.trim_start_matches('/').as_bytes();
            file.patterns.ignored(path, name, is_dir)
        })
    }
}

/// Ignore unreadable configuration and avoid opening named pipes and devices.
fn read(path: &Path) -> Option<String> {
    if !path.is_file() {
        return None;
    }
    Some(String::from_utf8_lossy(&fs::read(path).ok()?).into_owned())
}

fn global_excludes() -> Option<PathBuf> {
    let home = env::home_dir();
    let xdg = env::var_os("XDG_CONFIG_HOME")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|p| p.join(".config")));
    [
        env::var_os("GIT_CONFIG_GLOBAL").map(PathBuf::from),
        home.as_ref().map(|p| p.join(".gitconfig")),
        xdg.as_ref().map(|p| p.join("git/config")),
        env::var_os("GIT_CONFIG_SYSTEM")
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
            .or_else(|| Some(PathBuf::from("/etc/gitconfig"))),
    ]
    .into_iter()
    .flatten()
    .find_map(|path| excludes_path(&read(&path)?, home.as_deref()))
    .or_else(|| xdg.map(|p| p.join("git/ignore")))
}

fn excludes_path(contents: &str, home: Option<&Path>) -> Option<PathBuf> {
    contents.lines().rev().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        if !key.trim().eq_ignore_ascii_case("excludesFile") {
            return None;
        }
        let value = value.trim().trim_matches('"');
        if let Some(relative) = value.strip_prefix("~/")
            && let Some(home) = home
        {
            return Some(home.join(relative));
        }
        Some(PathBuf::from(value))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_exclude_path_handles_quoted_home_relative_names() {
        let home = Path::new("home");
        let config = "[core]\n   excludesFile = \"~/my rules\"\n";
        assert_eq!(
            excludes_path(config, Some(home)),
            Some(home.join("my rules"))
        );
    }
}
