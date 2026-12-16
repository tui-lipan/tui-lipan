//! Lexical paths for application-provided entries. Only relative roots consult
//! the host. Normalized paths use one separator after the volume and between
//! names, so prefix checks and parent walks can work directly on the string.

use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Flavor {
    Posix,
    Windows,
    Verbatim,
}

impl Flavor {
    fn separator(self) -> char {
        match self {
            Self::Posix => '/',
            Self::Windows | Self::Verbatim => '\\',
        }
    }

    fn separates(self, c: char) -> bool {
        c == self.separator() || (self == Self::Windows && c == '/')
    }
}

fn has_drive(path: &str) -> bool {
    matches!(path.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic())
}

/// The volume excludes its root separator. A bare UNC share has an
/// implicit root, while a drive letter without a separator is relative.
fn volume(path: &str) -> Option<(Flavor, &str)> {
    if has_drive(path) && path[2..].starts_with(['/', '\\']) {
        return Some((Flavor::Windows, &path[..2]));
    }
    let (flavor, network) = if let Some(share) = path.strip_prefix(r"\\?\UNC\") {
        (Flavor::Verbatim, share)
    } else if let Some(device) = path.strip_prefix(r"\\?\") {
        if has_drive(device) {
            return device[2..]
                .starts_with('\\')
                .then_some((Flavor::Verbatim, &path[..6]));
        }
        let end = device.find('\\')?;
        return Some((Flavor::Windows, &path[..4 + end]));
    } else if let Some(device) = path.strip_prefix(r"\\.\") {
        let end = device.find(['/', '\\'])?;
        return Some((Flavor::Windows, &path[..4 + end]));
    } else if let [b'/' | b'\\', b'/' | b'\\', ..] = path.as_bytes() {
        (Flavor::Windows, &path[2..])
    } else {
        return path.starts_with('/').then_some((Flavor::Posix, ""));
    };

    let mut names = network.split(|c| flavor.separates(c));
    let server = names.next()?;
    let share = names.next().unwrap_or_default();
    // Require a genuine server/share pair for the implicit root. When a
    // separator follows the share, keep the prefix opaque even if malformed.
    let invalid = |name: &str| {
        matches!(name, "" | "." | "..")
            || name.contains(['/', ':', '?', '*', '"', '<', '>', '|', '\0'])
    };
    if server.is_empty() || (names.next().is_none() && (invalid(server) || invalid(share))) {
        return path.starts_with('/').then_some((Flavor::Posix, ""));
    }
    let end = path.len() - network.len() + server.len() + 1 + share.len();
    Some((flavor, &path[..end]))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ProvidedPath {
    path: String,
    flavor: Flavor,
    // Length in bytes of "/", "C:\", "\\server\share\", etc.
    root_len: usize,
}

impl ProvidedPath {
    pub(crate) fn root(root: &str) -> Self {
        if let Some((flavor, prefix)) = volume(root) {
            return Self::absolute(root, flavor, prefix);
        }
        let local = std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(root);
        let path = local.to_string_lossy();
        if let Some((flavor, prefix)) = volume(&path) {
            return Self::absolute(&path, flavor, prefix);
        }
        // A host without a working directory can still display relative trees.
        // On Windows a different drive's relative path can also stay relative.
        let prefix = if has_drive(&path) { 2 } else { 0 };
        let mut relative = Self::from_path(&path[..prefix]);
        relative.extend(&path[prefix..]);
        relative
    }

    fn absolute(path: &str, flavor: Flavor, prefix: &str) -> Self {
        let mut text = String::with_capacity(path.len().max(prefix.len() + 1));
        text.push_str(prefix);
        text.push(flavor.separator());
        let mut result = Self {
            path: text,
            flavor,
            root_len: prefix.len() + 1,
        };
        result.extend(&path[prefix.len()..]);
        result
    }

    /// The caller already normalized the path when creating the tree node.
    pub(crate) fn from_path(path: &str) -> Self {
        let (flavor, root_len) = match volume(path) {
            Some((flavor, prefix)) if prefix == path => {
                return Self::absolute(path, flavor, prefix);
            }
            Some((flavor, prefix)) => (flavor, prefix.len() + 1),
            None if has_drive(path) => (Flavor::Windows, 2),
            None => (Flavor::Posix, 0),
        };
        Self {
            path: path.to_owned(),
            flavor,
            root_len,
        }
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.path
    }

    pub(crate) fn file_name(&self) -> Option<&str> {
        self.components().next_back()
    }

    fn is_windows(&self) -> bool {
        self.flavor != Flavor::Posix
    }

    pub(crate) fn resolve(&self, path: &str) -> Option<Self> {
        let candidate = if let Some((flavor, prefix)) = volume(path) {
            if flavor != self.flavor {
                return None;
            }
            if flavor == Flavor::Windows && prefix.starts_with(r"\\?\") && path.contains('/') {
                // In a volume namespace, remove verbatim parent components
                // before accepting slash-separated names from a provider.
                let verbatim = Self::absolute(path, Flavor::Verbatim, prefix);
                if verbatim.invalid_windows_components() {
                    return None;
                }
                Self::absolute(verbatim.as_str(), flavor, prefix)
            } else {
                Self::absolute(path, flavor, prefix)
            }
        } else {
            // Drive-relative and incomplete UNC prefixes cannot select a
            // child of a Windows tree. A single leading slash keeps the volume.
            if self.is_windows()
                && (has_drive(path)
                    || path
                        .strip_prefix(r"\\")
                        .is_some_and(|tail| !tail.is_empty() && !tail.starts_with(['/', '\\'])))
            {
                return None;
            }
            self.join(path)
        };
        if candidate.invalid_windows_components() {
            return None;
        }
        candidate.starts_with(self).then_some(candidate)
    }

    fn invalid_windows_components(&self) -> bool {
        self.is_windows()
            && self
                .components()
                .any(|name| has_drive(name) || name.starts_with('/'))
    }

    fn extend(&mut self, path: &str) {
        let flavor = self.flavor;
        for part in path.split(|c| flavor.separates(c)) {
            match part {
                "" | "." => {}
                ".." => self.path.truncate(self.parent_len()),
                name => {
                    if self.path.len() > self.root_len {
                        self.path.push(flavor.separator());
                    }
                    self.path.push_str(name);
                }
            }
        }
    }

    pub(crate) fn join(&self, path: &str) -> Self {
        let base = if self.is_windows() && path.starts_with('\\') {
            &self.path[..self.root_len]
        } else {
            &self.path
        };
        let mut text = String::with_capacity(base.len() + 1 + path.len());
        text.push_str(base);
        let mut joined = Self {
            path: text,
            ..*self
        };
        joined.extend(path);
        joined
    }

    pub(crate) fn is_valid_name(&self, name: &str) -> bool {
        if self.is_windows() && has_drive(name) {
            return false;
        }
        let mut parts = name.split(|c| c == '/' || (self.is_windows() && c == '\\'));
        !matches!(parts.next(), None | Some("" | "." | ".."))
            && parts.all(|part| matches!(part, "" | "."))
    }

    fn relative_to(&self, root: &Self) -> Option<&str> {
        if self.flavor != root.flavor || self.root_len != root.root_len {
            return None;
        }
        let rest = self.path.strip_prefix(&root.path)?;
        if rest.is_empty() || root.path.len() == root.root_len {
            Some(rest)
        } else {
            rest.strip_prefix(self.flavor.separator())
        }
    }

    pub(crate) fn starts_with(&self, root: &Self) -> bool {
        self.relative_to(root).is_some()
    }

    pub(crate) fn strip_prefix(&self, root: &Self) -> Option<Self> {
        Some(Self {
            path: self.relative_to(root)?.to_owned(),
            flavor: self.flavor,
            root_len: 0,
        })
    }

    fn parent_len(&self) -> usize {
        self.path
            .rfind(self.flavor.separator())
            .unwrap_or_default()
            .max(self.root_len)
    }

    pub(crate) fn parent(&self) -> Option<Self> {
        (self.path.len() > self.root_len).then(|| Self {
            path: self.path[..self.parent_len()].to_owned(),
            ..*self
        })
    }

    pub(crate) fn components(&self) -> impl DoubleEndedIterator<Item = &str> {
        self.path[self.root_len..]
            .split(self.flavor.separator())
            .filter(|s| !s.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::ProvidedPath;

    #[test]
    fn posix_roots_keep_posix_paths_on_any_host() {
        let root = ProvidedPath::root("/home/user/repo");

        assert!(!root.is_windows());
        assert_eq!(
            root.resolve("src/main.rs").unwrap().as_str(),
            "/home/user/repo/src/main.rs"
        );
        assert_eq!(root.join("src").as_str(), "/home/user/repo/src");
    }

    #[test]
    fn windows_roots_keep_windows_paths_on_any_host() {
        let root = ProvidedPath::root(r"C:\home\user\repo");

        assert!(root.is_windows());
        assert_eq!(
            root.resolve("src/main.rs").unwrap().as_str(),
            r"C:\home\user\repo\src\main.rs"
        );
        assert_eq!(root.join("src").as_str(), r"C:\home\user\repo\src");
    }

    #[test]
    fn resolution_rejects_traversal_prefix_siblings_and_other_flavors() {
        let root = ProvidedPath::root("/remote/repo");

        assert!(root.resolve("../etc").is_none());
        assert!(root.resolve("src/../../etc").is_none());
        assert!(root.resolve("/remote/repo2/file").is_none());
        assert!(root.resolve(r"C:\remote\repo\file").is_none());
        assert_eq!(
            root.resolve("src/../README.md").unwrap().as_str(),
            "/remote/repo/README.md"
        );
        assert!(root.is_valid_name("main.rs"));
        assert!(!root.is_valid_name("a/b"));

        let windows = ProvidedPath::root(r"C:\remote\repo");
        assert!(windows.resolve(r"C:\remote\repo2\file").is_none());
        assert!(windows.resolve(r"C:\remote\repo\..\etc").is_none());
        assert!(!windows.is_valid_name(r"a\b"));
    }

    #[test]
    fn unc_shares_have_a_root_with_or_without_a_trailing_separator() {
        for share in [r"\\server\share", r"\\?\UNC\server\share", "//server/share"] {
            let root = ProvidedPath::root(share);
            let canonical = format!("{share}\\");
            assert_eq!(root.as_str(), canonical);
            assert_eq!(root, ProvidedPath::root(&canonical));
            assert!(root.file_name().is_none());
            assert!(root.parent().is_none());
            assert_eq!(root.resolve(share).unwrap(), root);
            let child = root.resolve(r"src\..\目录").unwrap();
            assert_eq!(child.parent().unwrap(), root);
            assert_eq!(child.strip_prefix(&root).unwrap().as_str(), "目录");
            assert_eq!(root.resolve(r"..\..\目录").unwrap(), child);
            assert!(root.resolve(&format!(r"{share}2\file")).is_none());
        }
    }

    #[test]
    fn windows_relative_paths_cannot_switch_volumes_or_escape_the_tree() {
        let root = ProvidedPath::root(r"C:\repo");
        for path in [
            r"C:src",
            r"D:foo",
            r"dir\D:foo",
            r"\\host",
            r"\\?\",
            r"\repo2\file",
            r"\\host\share",
            r"\\?\C:\repo\src",
            r"..\other",
        ] {
            assert!(root.resolve(path).is_none(), "{path:?}");
        }
        assert_eq!(root.resolve(r"\repo\src").unwrap(), root.join("src"));
        assert!(!root.is_valid_name("C:file"));
        let unix = ProvidedPath::root("/repo");
        assert!(unix.resolve(r"\\server\share").is_none());
        for path in [
            r"\\server",
            r"\\server\..",
            r"\\server\C:",
            r"./\\server\share",
        ] {
            assert_eq!(unix.resolve(path).unwrap(), unix.join(path));
        }
        assert_eq!(
            unix.resolve(r"C:src\file").unwrap().as_str(),
            r"/repo/C:src\file"
        );
    }

    #[test]
    fn volume_namespace_resolves_verbatim_parents_before_slashes() {
        let root = ProvidedPath::root(r"\\?\Volume{xyz}\work");
        assert!(root.resolve(r"\\?\Volume{xyz}\work/src\..").is_none());
        assert_eq!(
            root.resolve(r"\\?\Volume{xyz}\work/src").unwrap(),
            root.join("src")
        );
    }

    #[test]
    fn verbatim_drives_keep_forward_slashes_inside_a_component() {
        let root = ProvidedPath::root(r"\\?\C:\work");
        let file = root.resolve(r"docs\src/main.rs").unwrap();
        assert_eq!(file.file_name(), Some("src/main.rs"));
        assert_eq!(file.parent().unwrap().as_str(), r"\\?\C:\work\docs");
        assert_eq!(
            file.strip_prefix(&root)
                .unwrap()
                .components()
                .collect::<Vec<_>>(),
            ["docs", "src/main.rs"]
        );
        assert!(root.resolve(r"docs\..\..\other").is_none());
        assert!(root.resolve(r"docs\/other").is_none());
    }
}
