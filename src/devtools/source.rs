//! Where the app gave a widget its automation ID.

use std::cell::Cell;
use std::hash::{Hash, Hasher};
use std::panic::Location;
use std::path::{Component, Path, PathBuf};

use crate::core::nested::short_type_name;

thread_local! {
    /// The type name of the component whose view is running.
    static OWNER: Cell<Option<&'static str>> = const { Cell::new(None) };
}

/// Names the component whose view runs until this is dropped.
pub(crate) struct ViewOwner {
    outer: Option<&'static str>,
}

impl ViewOwner {
    pub(crate) fn enter(owner: Option<&'static str>) -> Self {
        Self {
            outer: OWNER.replace(owner),
        }
    }

    pub(crate) fn current() -> Option<&'static str> {
        OWNER.get()
    }
}

impl Drop for ViewOwner {
    fn drop(&mut self) {
        OWNER.set(self.outer);
    }
}

/// The call that made an automation ID part of an element. It travels inside the ID, so whatever
/// moves the ID moves it too, but two IDs are the same wherever they were assigned.
#[derive(Clone, Copy, Default)]
pub(crate) struct CallSite {
    location: Option<&'static Location<'static>>,
    owner: Option<&'static str>,
}

impl CallSite {
    #[track_caller]
    pub(crate) fn here() -> Self {
        Self {
            location: Some(Location::caller()),
            owner: ViewOwner::current(),
        }
    }

    /// The place in the app's own code, if that is where the call was.
    pub(crate) fn resolve(self) -> Option<Source> {
        let location = self.location?;
        Some(Source {
            file: app_file(location.file(), file!())?,
            line: location.line(),
            column: location.column(),
            component: self
                .owner
                .filter(|owner| !owner.starts_with("tui_lipan::"))
                .map(short_type_name),
        })
    }
}

impl PartialEq for CallSite {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for CallSite {}

impl Hash for CallSite {
    fn hash<H: Hasher>(&self, _: &mut H) {}
}

impl PartialOrd for CallSite {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for CallSite {
    fn cmp(&self, _: &Self) -> std::cmp::Ordering {
        std::cmp::Ordering::Equal
    }
}

/// A place in the app's own code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Source {
    /// Relative to the root of the app's Cargo workspace, with `/` between folders.
    pub(crate) file: String,
    pub(crate) line: u32,
    pub(crate) column: u32,
    /// Whose view made the call.
    pub(crate) component: Option<String>,
}

/// `file` without `.` and `..` steps, if it belongs to the app.
///
/// Cargo gives the compiler paths relative to the workspace for the packages in it, and absolute
/// ones for every other dependency. Those are not the app's, and name folders of this machine.
/// `this_file` tells where the framework is when the workspace contains it as well.
fn app_file(file: &str, this_file: &str) -> Option<String> {
    let mut path = PathBuf::new();
    for part in Path::new(file).components() {
        match part {
            Component::Normal(part) => path.push(part),
            Component::CurDir => {}
            Component::ParentDir if path.pop() => {}
            _ => return None,
        }
    }
    let framework = Path::new(this_file).ancestors().nth(2)?;
    if path.starts_with(framework) {
        return None;
    }
    let parts: Vec<_> = path.iter().filter_map(|part| part.to_str()).collect();
    (!parts.is_empty()).then(|| parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::app_file;

    #[test]
    fn only_files_of_the_app_are_named() {
        let registry = "/home/me/.cargo/registry/src/index/tui-lipan-1.0.0/src/devtools/source.rs";
        let here = "src/devtools/source.rs";
        let vendored = "vendor/tui-lipan/src/devtools/source.rs";
        for (file, framework, expected) in [
            ("src/main.rs", registry, Some("src/main.rs")),
            ("src/main.rs", vendored, Some("src/main.rs")),
            ("src/../shared/./form.rs", registry, Some("shared/form.rs")),
            ("examples/todo.rs", here, Some("examples/todo.rs")),
            (
                "crates/cli/src/main.rs",
                here,
                Some("crates/cli/src/main.rs"),
            ),
            ("src/core/element.rs", here, None),
            ("vendor/tui-lipan/src/core/element.rs", vendored, None),
            ("/home/me/shared/src/lib.rs", registry, None),
            ("../shared/src/lib.rs", registry, None),
        ] {
            assert_eq!(app_file(file, framework).as_deref(), expected, "{file}");
        }
    }
}
