use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::pattern::Patterns;

/// Higher priority sources win even when a lower priority file is nearer.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Source {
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
#[derive(Clone)]
pub(super) struct Rules {
    files: Arc<Vec<Arc<File>>>,
    global: Option<Arc<Patterns>>,
    /// Byte offset of the closest repository root, falling back to the search root.
    global_base: usize,
}

impl Rules {
    pub(super) fn parents(root: &Path) -> Self {
        Self::with_global(root, global_excludes())
    }

    fn with_global(root: &Path, global: Option<PathBuf>) -> Self {
        let mut rules = Self {
            files: Arc::default(),
            global: global
                .and_then(|path| Patterns::parse(&read(&path)?))
                .map(Arc::new),
            global_base: root.as_os_str().len(),
        };
        let parents: Vec<_> = root.ancestors().skip(1).collect();
        for dir in parents.into_iter().rev() {
            rules.enter(dir);
        }
        rules
    }

    pub(super) fn enter(&mut self, dir: &Path) {
        let git = dir.join(".git");
        let common = if git.is_dir() {
            Some(git)
        } else if let Some(contents) = read(&git)
            && let Some(path) = contents.trim().strip_prefix("gitdir: ")
        {
            // A linked worktree's exclude file belongs to its common Git directory.
            let git = dir.join(path);
            Some(
                read(&git.join("commondir"))
                    .map(|s| git.join(s.trim()))
                    .unwrap_or(git),
            )
        } else {
            None
        };
        if let Some(common) = common {
            self.global_base = dir.as_os_str().len();
            self.add(dir, common.join("info/exclude"), Source::Exclude);
        }
        // Git does not follow a .gitignore symlink in the working tree.
        let ignore = dir.join(".gitignore");
        if !ignore.is_symlink() {
            self.add(dir, ignore, Source::Gitignore);
        }
        self.add(dir, dir.join(".ignore"), Source::Ignore);
    }

    fn add(&mut self, dir: &Path, path: PathBuf, source: Source) {
        let Some(contents) = read(&path) else { return };
        let Some(patterns) = (match source {
            Source::Ignore => Patterns::parse_ignore(&contents),
            Source::Exclude | Source::Gitignore => Patterns::parse(&contents),
        }) else {
            return;
        };
        let files = Arc::make_mut(&mut self.files);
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
        let check = |patterns: &Patterns, base| {
            let path = path.get(base..)?.trim_start_matches('/').as_bytes();
            patterns.ignored(path, name, is_dir)
        };
        self.files
            .iter()
            .find_map(|file| check(&file.patterns, file.base))
            .or_else(|| check(self.global.as_ref()?, self.global_base))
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
    let mut configs = Vec::new();
    if let Some(global) = env::var_os("GIT_CONFIG_GLOBAL") {
        configs.push(PathBuf::from(global));
    } else {
        configs.extend(home.as_ref().map(|p| p.join(".gitconfig")));
        configs.extend(xdg.as_ref().map(|p| p.join("git/config")));
    }
    let no_system = env::var("GIT_CONFIG_NOSYSTEM").is_ok_and(|value| {
        !matches!(
            value.to_ascii_lowercase().as_str(),
            "" | "0" | "false" | "no" | "off"
        )
    });
    if !no_system {
        configs.push(
            env::var_os("GIT_CONFIG_SYSTEM")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/etc/gitconfig")),
        );
    }
    configs
        .into_iter()
        .find_map(|path| excludes_path(&read(&path)?, home.as_deref()))
        .or_else(|| xdg.map(|p| p.join("git/ignore")))
}

// Only direct core.excludesFile assignments are needed here. Do not follow
// config includes or try to evaluate conditional Git configuration.
fn excludes_path(contents: &str, home: Option<&Path>) -> Option<PathBuf> {
    let mut core = false;
    let mut path = None;
    for line in contents
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
    {
        if let Some(header) = line.strip_prefix('[') {
            core = header
                .split_once(']')
                .is_some_and(|(section, _)| section.eq_ignore_ascii_case("core"));
        } else if core
            && let Some((key, raw)) = line.split_once('=')
            && key.trim().eq_ignore_ascii_case("excludesFile")
            && let Some(value) = config_value(raw.trim())
        {
            path = Some(match (value.strip_prefix("~/"), home) {
                (Some(relative), Some(home)) => home.join(relative),
                _ => PathBuf::from(value),
            });
        }
    }
    path
}

fn config_value(raw: &str) -> Option<String> {
    let mut value = String::new();
    let mut quoted = false;
    let mut chars = raw.chars();
    let mut end = 0;
    while let Some(c) = chars.next() {
        match c {
            '#' | ';' if !quoted => break,
            '"' => quoted = !quoted,
            '\\' => value.push(match chars.next()? {
                'n' => '\n',
                't' => '\t',
                'b' => '\x08',
                c @ ('\\' | '"') => c,
                _ => return None,
            }),
            c => value.push(c),
        }
        if quoted || !c.is_whitespace() {
            end = value.len();
        }
    }
    value.truncate(end);
    (!quoted).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_core_excludes_file_is_used_and_comments_outside_quotes_are_ignored() {
        let home = Path::new("home");
        let config = "[core]\nexcludesFile = ~/old\n[CORE] # comment\n   excludesFile = \"~/my #rules\" ; comment\n[other]\nexcludesFile = later\n";
        assert_eq!(
            excludes_path(config, Some(home)),
            Some(home.join("my #rules"))
        );
        assert_eq!(
            excludes_path("[core]\nEXCLUDESFILE = path # comment", None),
            Some("path".into())
        );
        assert_eq!(excludes_path("[other]\nexcludesFile = later", None), None);
    }

    #[test]
    fn global_anchors_use_the_repository_even_when_search_starts_below_it() {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path();
        let root = repo.join("src");
        fs::create_dir_all(repo.join(".git")).unwrap();
        fs::create_dir_all(&root).unwrap();
        let global = repo.join("global");
        fs::write(&global, "/src/hidden\n/visible\n*.{log,tmp}\n").unwrap();
        let rules = Rules::with_global(&root, Some(global));
        let ignored = |name| rules.ignored(&root.join(name).to_string_lossy(), name, false);
        assert_eq!(ignored("hidden"), Some(true));
        assert_eq!(ignored("visible"), None);
        assert_eq!(ignored("app.log"), None);
        assert_eq!(ignored("app.{log,tmp}"), Some(true));
    }
}
