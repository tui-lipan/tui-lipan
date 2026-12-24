//! Keep accepted baselines separate from disposable control sessions. Only an
//! explicit CLI flag can publish captures, after every viewport has passed.
use super::session::Session;
use serde_json::{Value, json};
use std::ffi::OsString;
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use tui_lipan::BaselineOutcome;

pub(crate) fn enable_png(cargo: &mut Vec<OsString>) {
    let mut features = cargo
        .iter()
        .filter_map(|s| s.to_str())
        .flat_map(|s| s.split([',', ' ', '=']));
    if features.clone().any(|f| f.ends_with("/ui-snapshot-png")) {
        return;
    }
    let alias = features
        .find_map(|f| f.strip_suffix("/ui-snapshot-json"))
        .unwrap_or("tui-lipan");
    cargo.extend([
        "--features".into(),
        format!("{alias}/ui-snapshot-png").into(),
    ]);
}

pub(crate) struct Baselines {
    dir: PathBuf,
    /// Whether the user chose `dir`.
    custom: bool,
    update: bool,
    artifacts: Option<PathBuf>,
}

pub(crate) struct Update {
    staged: tempfile::TempPath,
    path: PathBuf,
    create: bool,
}

impl Baselines {
    pub(crate) fn new(file: &Path, dir: Option<PathBuf>, update: bool) -> Self {
        Self {
            custom: dir.is_some(),
            dir: dir.unwrap_or_else(|| file.with_added_extension("baselines")),
            update,
            artifacts: None,
        }
    }

    pub(crate) fn live(file: &Path, artifacts: &Path) -> Self {
        Self::new(file, None, false).keep_in(artifacts)
    }

    /// Put the images of failed checks in a directory that the caller removes.
    pub(crate) fn keep_in(mut self, artifacts: &Path) -> Self {
        self.artifacts = Some(artifacts.to_owned());
        self
    }

    /// The directory to name on the command line, if it is not the default.
    pub(super) fn custom_dir(&self) -> Option<&Path> {
        self.custom.then_some(&self.dir)
    }

    pub(crate) fn check(
        &self,
        app: &mut Session,
        id: &str,
        viewport: &str,
        updates: &mut Vec<Update>,
    ) -> (Result<(), String>, Value) {
        let path = self.dir.join(format!("{id}-{viewport}.png"));
        let mut details =
            json!({"id":id, "baseline_path":path.to_string_lossy(), "status":"error"});
        let result = app.screenshot().and_then(|current| {
            self.compare(&path, &current, &mut details, updates)
                .map_err(|e| format!("{}: {e}", path.display()))
        });
        (result, details)
    }

    fn compare(
        &self,
        path: &Path,
        current: &[u8],
        details: &mut Value,
        updates: &mut Vec<Update>,
    ) -> io::Result<()> {
        if self.update {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&self.dir)?;
        }
        if self.dir.is_symlink() {
            return Err(io::Error::other("refusing symlink baseline directory"));
        }
        let baseline = read_baseline(path)?;
        if baseline.as_deref() == Some(current) {
            details["status"] = "match".into();
            return Ok(());
        }

        // Every failure gets a private directory. A stale diff cannot be
        // mistaken for this run, even if a baseline directory is read-only.
        let artifacts = tempfile::Builder::new()
            .prefix("lipan-verify-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(self.artifacts.clone().unwrap_or_else(std::env::temp_dir))?;
        let diff = artifacts.path().join("diff.png");
        let outcome = baseline
            .as_ref()
            .map(|bytes| {
                BaselineOutcome::compare_png(bytes, current, &diff, 0.0).map_err(io::Error::other)
            })
            .transpose()?;
        if matches!(outcome, Some(BaselineOutcome::Match { .. })) {
            details["status"] = "match".into();
            return Ok(());
        }
        if self.update {
            let mut file = tempfile::NamedTempFile::new_in(&self.dir)?;
            file.write_all(current)?;
            file.as_file().sync_all()?;
            updates.push(Update {
                staged: file.into_temp_path(),
                path: path.to_owned(),
                create: baseline.is_none(),
            });
            details["status"] = "staged".into();
            return Ok(());
        }

        let actual = artifacts.path().join("actual.png");
        fs::write(&actual, current)?;
        let _ = artifacts.keep();
        details["actual_path"] = actual.to_string_lossy().as_ref().into();
        let problem = match outcome {
            None => {
                details["status"] = "missing".into();
                "missing baseline".to_string()
            }
            Some(
                ref changed @ BaselineOutcome::Changed {
                    ratio,
                    changed_pixels,
                    total_pixels,
                    ..
                },
            ) => {
                details["status"] = "changed".into();
                details["ratio"] = ratio.into();
                details["changed_pixels"] = changed_pixels.into();
                details["total_pixels"] = total_pixels.into();
                details["diff_path"] = diff.to_string_lossy().as_ref().into();
                changed.summary("screenshot")
            }
            Some(ref resized @ BaselineOutcome::SizeChanged { baseline, current }) => {
                details["status"] = "size_changed".into();
                details["baseline_size"] = json!(baseline);
                details["actual_size"] = json!(current);
                resized.summary("screenshot")
            }
            _ => return Err(io::Error::other("unexpected comparison outcome")),
        };
        Err(io::Error::other(format!(
            "{problem}. Actual at {}. Review before using --update-baselines",
            actual.display()
        )))
    }
}

fn read_baseline(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match path.symlink_metadata() {
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
        Ok(meta) if !meta.is_file() => {
            return Err(io::Error::other("expected regular baseline file"));
        }
        _ => {}
    }
    // Same cap as the control channel response.
    const MAX: u64 = 16 * 1024 * 1024;
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX {
        return Err(io::Error::other("baseline exceeds 16 MiB"));
    }
    Ok(Some(bytes))
}

pub(super) fn publish(updates: Vec<Update>, runs: &mut [Value], quiet: bool) -> Result<(), String> {
    // Successful screenshot steps and their staged files share execution order.
    let staged_steps = runs
        .iter_mut()
        .flat_map(|run| run["steps"].as_array_mut().into_iter().flatten())
        .filter(|step| step["visual"]["status"] == "staged");
    for (
        Update {
            staged,
            path,
            create,
        },
        step,
    ) in updates.into_iter().zip(staged_steps)
    {
        let saved = if create {
            staged.persist_noclobber(&path)
        } else {
            staged.persist(&path)
        };
        saved.map_err(|e| format!("cannot write {}: {e}", path.display()))?;
        step["visual"]["status"] = if create { "created" } else { "updated" }.into();
        if !quiet {
            println!("  ✓ Saved {}", path.display());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn update_rejects_non_png_and_symlink_destinations() {
        let home = tempfile::tempdir().unwrap();
        let baselines = Baselines::new(&home.path().join("case.yaml"), None, true);
        let path = home.path().join("case.yaml.baselines/draft-80x24.png");
        let target = home.path().join("private");
        fs::write(&target, b"preserve").unwrap();
        let try_update = || {
            let mut updates = Vec::new();
            assert!(
                baselines
                    .compare(&path, b"capture", &mut json!({}), &mut updates)
                    .is_err()
            );
            assert!(updates.is_empty());
            assert_eq!(fs::read(&target).unwrap(), b"preserve");
        };
        symlink(home.path(), &baselines.dir).unwrap();
        try_update();
        fs::remove_file(&baselines.dir).unwrap();
        fs::create_dir(&baselines.dir).unwrap();
        symlink(&target, &path).unwrap();
        try_update();
        assert!(path.is_symlink());
        fs::remove_file(&path).unwrap();
        fs::write(&path, b"other").unwrap();
        try_update();
        assert_eq!(fs::read(path).unwrap(), b"other");
    }
}
