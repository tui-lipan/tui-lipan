//! Verify an accepted build in disposable sessions. The terminal child never
//! receives scripted input. One worker runs at a time, keeping only the latest request.
use super::Watcher;
use super::{Events, Supervisor, build, diagnostic};
use crate::verify::{Launch, failure, run_scenario, scenario::Scenario, visual};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::ffi::OsString;
use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Instant;

#[derive(Clone)]
pub(super) struct Cases {
    root: PathBuf,
    single: bool,
    excluded: HashSet<PathBuf>,
}

impl Cases {
    fn new(path: &Path, excluded: &HashSet<PathBuf>) -> io::Result<Self> {
        let root = path.canonicalize().map_err(|e| {
            io::Error::new(
                e.kind(),
                format!("cannot watch scenarios at {}: {e}", path.display()),
            )
        })?;
        let single = root.is_file();
        if !single && !root.is_dir() {
            return Err(io::Error::other(
                "--verify needs a scenario file or directory",
            ));
        }
        if excluded.contains(&root) {
            return Err(io::Error::other(
                "scenario path conflicts with an output path",
            ));
        }
        Ok(Self {
            root,
            single,
            excluded: excluded.clone(),
        })
    }

    pub fn directory(&self) -> &Path {
        if self.single {
            self.root.parent().unwrap_or(&self.root)
        } else {
            &self.root
        }
    }

    fn includes(&self, path: &Path) -> bool {
        if self.single {
            path == self.root
        } else {
            !self.excluded.contains(path)
                && path.parent() == Some(&self.root)
                && path
                    .file_name()
                    .is_some_and(|s| !s.as_encoded_bytes().starts_with(b"."))
                && matches!(
                    path.extension().and_then(|s| s.to_str()),
                    Some("json" | "yaml" | "yml")
                )
        }
    }

    fn is_input(&self, path: &Path) -> bool {
        self.includes(path)
            || (path.extension().is_some_and(|ext| ext == "png")
                && path.parent().is_some_and(|parent| {
                    parent.extension().is_some_and(|ext| ext == "baselines")
                        && self.includes(&parent.with_extension(""))
                }))
    }

    // Only accepted PNGs are inputs. Temp files and generated diffs must
    // never turn a failed screenshot assertion into a verification loop.
    pub fn inputs(&self) -> io::Result<Vec<PathBuf>> {
        let mut paths = self.files()?;
        let mut images = Vec::new();
        for path in &paths {
            let dir = path.with_added_extension("baselines");
            if !dir.is_symlink()
                && let Ok(entries) = dir.read_dir()
            {
                for entry in entries.flatten() {
                    if entry.file_type().is_ok_and(|ty| ty.is_file())
                        && self.is_input(&entry.path())
                    {
                        images.push(entry.path());
                    }
                }
            }
        }
        paths.extend(images);
        Ok(paths)
    }

    fn files(&self) -> io::Result<Vec<PathBuf>> {
        if self.single {
            if !self.root.symlink_metadata()?.is_file() {
                return Err(io::Error::other("expected regular scenario file"));
            }
            return Ok(vec![self.root.clone()]);
        }
        let mut paths = Vec::new();
        for entry in self.root.read_dir()? {
            let entry = entry?;
            if self.includes(&entry.path()) && entry.file_type()?.is_file() {
                paths.push(entry.path());
            }
        }
        paths.sort();
        Ok(paths)
    }

    fn load(&self) -> Suite {
        match self.files() {
            Ok(paths) if !paths.is_empty() => paths
                .into_iter()
                .map(|file| {
                    let scenario = Scenario::read(&file);
                    (file, scenario)
                })
                .collect(),
            Ok(_) => vec![(
                self.root.clone(),
                Err("no .json, .yaml or .yml scenarios found".into()),
            )],
            Err(e) => vec![(self.root.clone(), Err(e.to_string()))],
        }
    }
}

type Suite = Vec<(PathBuf, Result<Scenario, String>)>;

fn run(
    exe: PathBuf,
    args: Vec<OsString>,
    cargo: Vec<OsString>,
    suite: Suite,
    cancel: &AtomicBool,
    artifacts: &Path,
) -> Value {
    let start = Instant::now();
    let mut reports = Vec::new();
    for (file, scenario) in suite {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let mut report = match scenario {
            Ok(scenario) => {
                let baselines = visual::Baselines::live(&file, artifacts);
                let launch = Launch {
                    exe: &exe,
                    args: &args,
                    cargo: &cargo,
                    file: &file,
                };
                run_scenario(&launch, &scenario, &baselines, true, cancel)
            }
            Err(error) => json!({"ok":false,"runs":[],"error":error}),
        };
        report["path"] = json!(file.to_string_lossy());
        reports.push(report);
    }
    let ok = !reports.is_empty() && reports.iter().all(|r| r["ok"] == true);
    json!({"ok":ok,"scenarios":reports,"duration_ms":start.elapsed().as_millis()})
}

struct Task {
    cancel: Arc<AtomicBool>,
    worker: JoinHandle<Value>,
    artifacts: tempfile::TempDir,
}

pub(super) struct Live {
    cases: Cases,
    args: Vec<OsString>,
    cargo: Vec<OsString>,
    suite: Suite,
    accepted: Option<PathBuf>,
    pending: bool,
    task: Option<Task>,
    last_artifacts: Option<tempfile::TempDir>,
    failed: bool,
}

impl Live {
    pub fn new(
        path: &Path,
        args: &[OsString],
        cargo: &mut Vec<OsString>,
        watcher: &mut Watcher,
    ) -> io::Result<Self> {
        let cases = Cases::new(path, watcher.exclusions())?;
        let alias = cargo
            .iter()
            .filter_map(|s| s.to_str())
            .flat_map(|s| s.split([',', ' ', '=']))
            .find_map(|s| s.strip_suffix("/dev-reload"))
            .unwrap_or("tui-lipan");
        if !cargo
            .iter()
            .filter_map(|s| s.to_str())
            .flat_map(|s| s.split([',', ' ', '=']))
            .any(|s| s.ends_with("/ui-snapshot-json"))
        {
            cargo.extend([
                "--features".into(),
                format!("{alias}/ui-snapshot-json").into(),
            ]);
        }
        let mut live = Self {
            cases,
            args: args.to_vec(),
            cargo: vec![],
            suite: vec![],
            accepted: None,
            pending: false,
            task: None,
            last_artifacts: None,
            failed: false,
        };
        watcher.track_cases(&live.cases);
        live.reload(cargo);
        Ok(live)
    }

    fn reload(&mut self, cargo: &mut Vec<OsString>) -> bool {
        self.suite = self.cases.load();
        let before = cargo.len();
        if self
            .suite
            .iter()
            .any(|(_, r)| r.as_ref().is_ok_and(Scenario::has_screenshots))
        {
            visual::enable_png(cargo);
        }
        self.cargo.clone_from(cargo);
        before != cargo.len()
    }

    pub fn ready(&mut self, exe: PathBuf) {
        self.failed = false;
        self.accepted = Some(exe);
        self.pending = true;
    }

    // Only scenario edits can reuse a previous executable. A failed or
    // superseded build must never produce a green report for stale source.
    pub fn changed(
        &mut self,
        paths: &[PathBuf],
        cargo: &mut Vec<OsString>,
        events: &mut Events,
    ) -> bool {
        self.cancel(events);
        let rebuild = self.reload(cargo);
        if !rebuild && self.accepted.is_some() && paths.iter().all(|p| self.cases.is_input(p)) {
            self.pending = true;
            return true;
        }
        self.accepted = None;
        false
    }

    pub fn cancel(&mut self, events: &mut Events) {
        self.pending = false;
        if let Some(task) = &self.task
            && !task.cancel.swap(true, Ordering::Relaxed)
        {
            events.note("verify_superseded");
        }
    }

    pub fn poll(
        &mut self,
        watcher: &mut Watcher,
        events: &mut Events,
        log: &Path,
        dir: Option<&Path>,
    ) {
        if let Some(task) = &self.task
            && !task.worker.is_finished()
        {
            return;
        }
        // Recheck the accepted inputs before publishing or starting work. A
        // change can already be on disk while its notification is in flight.
        if (self.task.is_some() || self.pending) && !watcher.stable() {
            return;
        }
        if let Some(task) = self.task.take() {
            let result = task.worker.join();
            if !task.cancel.load(Ordering::Relaxed) {
                self.last_artifacts = Some(task.artifacts);
                publish(
                    &mut self.failed,
                    result.unwrap_or_else(
                        |_| json!({"ok":false,"scenarios":[],"error":"verification worker failed"}),
                    ),
                    events,
                    log,
                    dir,
                );
            }
        }
        if self.pending
            && let Some(exe) = self.accepted.clone()
        {
            self.pending = false;
            let args = self.args.clone();
            let cargo = self.cargo.clone();
            let suite = std::mem::take(&mut self.suite);
            let cancel = Arc::new(AtomicBool::new(false));
            let flag = cancel.clone();
            events.note("verify_started");
            let spawn = || -> io::Result<Task> {
                let artifacts = tempfile::tempdir()?;
                let root = artifacts.path().to_owned();
                let worker = thread::Builder::new()
                    .name("lipan-verify".into())
                    .spawn(move || run(exe, args, cargo, suite, &flag, &root))?;
                Ok(Task {
                    cancel,
                    worker,
                    artifacts,
                })
            };
            match spawn() {
                Ok(task) => self.task = Some(task),
                Err(e) => publish(
                    &mut self.failed,
                    json!({"ok":false,"scenarios":[],"error":e.to_string()}),
                    events,
                    log,
                    dir,
                ),
            }
        }
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.cancel.store(true, Ordering::Relaxed);
            let _ = task.worker.join();
        }
    }
}

fn publish(failed: &mut bool, report: Value, events: &mut Events, log: &Path, dir: Option<&Path>) {
    let cases = report["scenarios"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let message = if let Some(case) = cases.iter().find(|r| r["ok"] != true) {
        let path = Path::new(case["path"].as_str().unwrap_or_default());
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let error = case["runs"]
            .as_array()
            .and_then(|runs| runs.iter().find(|r| r["ok"] == false))
            .map(|r| {
                format!(
                    "{} · {}",
                    r["viewport"].as_str().unwrap_or_default(),
                    r["error"].as_str().unwrap_or_default()
                )
            })
            .unwrap_or_else(|| case["error"].as_str().unwrap_or("invalid scenario").into());
        format!("Verification failed · {name} · {error}")
    } else if let Some(error) = report["error"].as_str() {
        format!("Verification failed · {error}")
    } else {
        format!(
            "Verified {} scenarios in {}ms",
            cases.len(),
            report["duration_ms"]
        )
    };
    if let Some(dir) = dir {
        let details = explain(cases);
        if let Ok(mut file) = fs::OpenOptions::new().append(true).open(log) {
            let _ = writeln!(file, "{details}{report}");
        }
        if !io::stderr().is_terminal() {
            let _ = writeln!(
                io::stderr(),
                "lipan dev: {}{}",
                message.replace(char::is_control, ""),
                details.trim_end()
            );
        }
        if *failed || report["ok"] != true {
            let _ = diagnostic::notify(dir, &message);
            *failed = report["ok"] != true;
        }
    }
    events.emit("verify_finished", report);
}

/// Every failed run in words, each on its own lines.
fn explain(cases: &[Value]) -> String {
    let mut out = String::new();
    for case in cases {
        for run in case["runs"].as_array().into_iter().flatten() {
            let failure = &run["failure"];
            if failure.is_null() {
                continue;
            }
            let field = |value: &Value| {
                let text = value.as_str().unwrap_or_default();
                text.replace(char::is_control, "")
            };
            let step = match failure["step"].as_u64() {
                Some(step) => format!("  ·  step {step}  {}", field(&failure["name"])),
                None => String::new(),
            };
            out += &format!(
                "\n  {}  {}{step}\n    {}\n{}",
                field(&run["viewport"]),
                field(&case["path"]),
                field(&failure["error"]),
                failure::text(failure)
            );
        }
    }
    out
}

impl Supervisor {
    pub(super) fn headless(&mut self, dir: &Path) -> io::Result<()> {
        let live = self.live.as_mut().expect("--json requires --verify");
        let mut build = true;
        while !self.stopping.load(Ordering::Relaxed) && self.events.stdout {
            if build {
                build = false;
                let start = Instant::now();
                let result = build::build(
                    &self.options.cargo,
                    Some(&mut || Ok(self.stopping.load(Ordering::Relaxed))),
                    &mut |_| {},
                );
                if self.stopping.load(Ordering::Relaxed) {
                    break;
                }
                if self.watcher.superseded() {
                    self.events.note("superseded");
                } else {
                    let ms = start.elapsed().as_millis();
                    // Cargo can replace or clean its output between viewports.
                    // Publish a private executable atomically, even if a cancelled
                    // worker is finishing its last request against the previous one.
                    match result.and_then(|exe| {
                        let temp = tempfile::NamedTempFile::new_in(dir)?;
                        fs::copy(exe, temp.path())?;
                        let pinned = dir.join("app");
                        temp.persist(&pinned)?;
                        Ok(pinned)
                    }) {
                        Ok(exe) => {
                            self.events
                                .emit("build_succeeded", json!({"duration_ms":ms}));
                            live.ready(exe);
                        }
                        Err(err) => self.events.emit(
                            "build_failed",
                            json!({"duration_ms":ms,"error":diagnostic::summary(&err.to_string())}),
                        ),
                    }
                }
            }
            if let Some(paths) = self.watcher.changes()
                && !live.changed(&paths, &mut self.options.cargo, &mut self.events)
            {
                self.events.build(&paths);
                build = true;
                continue;
            }
            live.poll(&mut self.watcher, &mut self.events, &self.log, None);
            self.watcher.wait();
        }
        live.cancel(&mut self.events);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirected_output_and_artifacts_are_not_scenarios_but_baselines_trigger_checks() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().canonicalize().unwrap();
        let output = dir.join("results.json");
        let case = dir.join("flow.yaml");
        let baseline = case
            .with_added_extension("baselines")
            .join("main-80x24.png");
        fs::create_dir(baseline.parent().unwrap()).unwrap();
        for path in [
            &case,
            &output,
            &baseline,
            &dir.join(".save.json"),
            &dir.join("actual.png"),
        ] {
            fs::write(path, "fixture").unwrap();
        }
        let ignored = HashSet::from([output.clone()]);
        for path in [&dir, &case] {
            let cases = Cases::new(path, &ignored).unwrap();
            assert_eq!(cases.files().unwrap(), std::slice::from_ref(&case));
            assert_eq!(cases.inputs().unwrap(), [case.clone(), baseline.clone()]);
        }
        assert!(Cases::new(&output, &ignored).is_err());
    }
}
