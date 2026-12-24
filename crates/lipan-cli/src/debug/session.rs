//! One private app, the scenario being stepped through and what it did so far.
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Write};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::AtomicBool;

use serde_json::{Value, json};

use super::tree;
use crate::verify::scenario::{self, Operation, Step};
use crate::verify::session::Session;
use crate::verify::{assertions, visual::Baselines};

/// The most steps a scenario file can hold.
const MAX_STEPS: usize = 4096;

pub(super) const COMMANDS: [(&str, &str); 17] = [
    ("scenario", "List the steps of the loaded file"),
    ("step [COUNT]", "Run the next steps of the file"),
    (
        "continue",
        "Run the file until a step fails or the file ends",
    ),
    ("act SCRIPT", "Send actions, such as click:#add; type:milk"),
    (
        "trace SCRIPT",
        "Act and time how the app handled the last input (needs devtools)",
    ),
    (
        "expect ASSERTION",
        "Check a control, such as { id: draft, focused: true }",
    ),
    (
        "tree [SELECTOR]",
        "Show the controls, or those inside a match",
    ),
    (
        "inspect [SELECTOR]",
        "Show everything known about one control, by default the focused one",
    ),
    (
        "history [STEP]",
        "Show what ran and what changed before and after",
    ),
    ("drop STEP", "Leave a step out of the saved file"),
    (
        "save NEW.json",
        "Save the steps so far for lipan replay or verify",
    ),
    (
        "snapshot NEW.json",
        "Save the current semantic tree for lipan diff",
    ),
    (
        "png NEW.png",
        "Save the screen as an image (needs ui-snapshot-png)",
    ),
    ("log", "Show the end of the app's stderr"),
    ("restart", "Start again with fresh state and no history"),
    ("help", "List the commands"),
    ("quit", "Stop the app and leave"),
];
pub(super) const SELECTORS: &str = "#id, @role, @role=Name, text~words or focused";

struct Entry {
    /// What `history` prints, without anything typed into a private control.
    report: Value,
    /// The step for the saved file.
    saved: Value,
    dropped: bool,
}

pub(super) struct Setup {
    pub executable: PathBuf,
    pub args: Vec<OsString>,
    pub viewport: String,
    pub scenario: Vec<Step>,
    pub baselines: Option<Baselines>,
    /// Holds the images of failed screenshot steps until the session ends.
    pub _images: tempfile::TempDir,
}

pub(super) struct Debugger<'a> {
    setup: Setup,
    cancel: &'a AtomicBool,
    /// `None` once the app has exited. The history stays available.
    app: Option<Session<'a>>,
    /// The snapshot at the end of the last step.
    last: Value,
    next: usize,
    history: Vec<Entry>,
    stderr: File,
}

type Reply = Result<Value, String>;

impl<'a> Debugger<'a> {
    pub(super) fn start(setup: Setup, cancel: &'a AtomicBool) -> Result<Self, String> {
        let (app, last, stderr) = launch(&setup, cancel)?;
        Ok(Self {
            setup,
            cancel,
            app: Some(app),
            last,
            next: 0,
            history: Vec::new(),
            stderr,
        })
    }

    pub(super) fn describe(&self) -> Value {
        let supports = |name| self.app.as_ref().is_some_and(|app| app.supports(name));
        json!({
            "viewport": self.setup.viewport,
            "scenario_steps": self.setup.scenario.len(),
            "devtools": supports("inspect") && supports("trace"),
            "png": supports("png"),
        })
    }

    /// Answer one command. An error is a message for the user and leaves the
    /// session open.
    pub(super) fn command(&mut self, verb: &str, arg: &str) -> Reply {
        let known = COMMANDS
            .iter()
            .map(|(usage, _)| usage.split_once(' ').unwrap_or((usage, "")))
            .find(|(name, _)| *name == verb);
        let Some((_, wanted)) = known else {
            return Err(format!("unknown command {verb:?}. Try help"));
        };
        let valid = match wanted {
            "" => arg.is_empty(),
            _ => wanted.starts_with('[') || !arg.is_empty(),
        };
        if !valid {
            return Err(format!("usage: {verb} {wanted}").trim_end().into());
        }
        match verb {
            "scenario" => Ok(self.scenario()),
            "step" => self.advance(match arg {
                "" => 1,
                _ => arg
                    .parse()
                    .ok()
                    .filter(|count| *count > 0)
                    .ok_or("usage: step [COUNT]")?,
            }),
            "continue" => self.advance(usize::MAX),
            "act" => self.manual(json!({"act": arg}), false),
            "trace" => {
                if !self.app()?.supports("trace") {
                    return Err(
                        "trace needs devtools. Start again with --features tui-lipan/devtools"
                            .into(),
                    );
                }
                self.manual(json!({"act": arg}), true)
            }
            "expect" => self.manual(json!({"expect": scenario::parse_yaml(arg)?}), false),
            "tree" => self.tree(arg),
            "inspect" => self.inspect(if arg.is_empty() { "focused" } else { arg }),
            "history" => self.history(arg),
            "drop" => self.drop_step(arg),
            "save" => self.save(Path::new(arg)),
            "snapshot" => {
                let snapshot = self.snapshot()?;
                let bytes = serde_json::to_vec(&snapshot).map_err(|error| error.to_string())?;
                let path = write_new(Path::new(arg), &bytes)?;
                Ok(json!({"path": path.to_string_lossy(), "schema": snapshot["schema"]}))
            }
            "png" => self.png(Path::new(arg)),
            "log" => self.log(),
            "restart" => {
                // Stop the old app first. Both could use the same fixture.
                self.app = None;
                self.history.clear();
                self.next = 0;
                let (app, last, stderr) = launch(&self.setup, self.cancel)?;
                (self.app, self.last, self.stderr) = (Some(app), last, stderr);
                Ok(self.describe())
            }
            _ => {
                let commands =
                    COMMANDS.map(|(usage, about)| json!({"usage": usage, "about": about}));
                Ok(json!({"commands": commands, "selectors": SELECTORS}))
            }
        }
    }

    pub(super) fn finish(self) -> Result<(), String> {
        self.app.map_or(Ok(()), Session::finish)
    }

    fn app(&mut self) -> Result<&mut Session<'a>, String> {
        self.app
            .as_mut()
            .ok_or_else(|| "the app is not running. Use restart, history, save or log".into())
    }

    fn snapshot(&mut self) -> Reply {
        let app = self.app()?;
        let error = match app.snapshot() {
            Ok(snapshot) => return Ok(snapshot),
            Err(error) => error,
        };
        let Some(status) = app.exited() else {
            return Err(error);
        };
        self.app = None;
        Err(format!("the app exited ({status}). Its stderr is in log"))
    }

    fn scenario(&self) -> Value {
        let steps: Vec<_> = self
            .setup
            .scenario
            .iter()
            .enumerate()
            .map(|(index, step)| {
                let mut listed = tree::outline(step.to_json());
                listed["name"] = step.name.as_str().into();
                listed["scenario_step"] = (index + 1).into();
                listed
            })
            .collect();
        json!({"scenario": steps, "next": self.next + 1})
    }

    fn advance(&mut self, count: usize) -> Reply {
        let total = self.setup.scenario.len();
        if total == 0 {
            return Err("no scenario loaded. Start with --scenario PATH".into());
        }
        if self.next == total {
            return Err("the scenario has ended. Use restart to run it again".into());
        }
        let mut steps = Vec::new();
        let mut error = None;
        while self.next < total && steps.len() < count {
            let step = self.setup.scenario[self.next].clone();
            let report = self.run(step, Some(self.next + 1), false);
            let report = match report {
                Ok(report) => report,
                // Nothing ran. Still report the steps before it.
                Err(reason) => {
                    error = Some(reason);
                    break;
                }
            };
            self.next += 1;
            let failed = report["ok"] == false;
            steps.push(report);
            if failed {
                break;
            }
        }
        let ok = error.is_none() && steps.iter().all(|step| step["ok"] == true);
        Ok(
            json!({"ok": ok, "error": error, "steps": steps, "next": self.next + 1, "scenario_steps": total}),
        )
    }

    fn manual(&mut self, step: Value, traced: bool) -> Reply {
        let step = scenario::step(&step)?;
        let report = self.run(step, None, traced)?;
        Ok(json!({"ok": report["ok"], "steps": [report]}))
    }

    /// Run one step and record it. An error means that nothing ran.
    fn run(&mut self, step: Step, scenario_step: Option<usize>, traced: bool) -> Reply {
        if self.history.len() == MAX_STEPS {
            return Err(format!("a scenario holds {MAX_STEPS} steps. Save it first"));
        }
        // Background work can move focus between steps. Look before typing.
        let before = self.snapshot()?;
        let viewport = self.setup.viewport.clone();
        let mut extra = json!({});
        let app = self
            .app
            .as_mut()
            .ok_or("the app is not running. Use restart")?;
        if traced {
            extra["traced"] = true.into();
        }
        let mut outcome = match &step.operation {
            Operation::Act(script) if traced => app
                .query(&format!("trace {script}"))
                .map(|trace| extra["trace"] = trace),
            Operation::Act(script) => app.act(script),
            Operation::Expect(_) => Ok(()),
            Operation::Screenshot(id) => match &self.setup.baselines {
                Some(baselines) => {
                    let (result, visual) = baselines.check(app, id, &viewport, &mut Vec::new());
                    extra["visual"] = visual;
                    result
                }
                None => Err("no baselines to compare with".into()),
            },
        };
        // The app may have changed or exited even when the step failed.
        let (after, ended) = match self.snapshot() {
            Ok(after) => (after, None),
            Err(error) => (before.clone(), Some(error)),
        };
        if let Operation::Expect(expect) = &step.operation {
            outcome = assertions::check(&after, expect);
        }
        if let Some(error) = ended {
            outcome = match outcome {
                Err(earlier) if self.app.is_some() => Err(earlier),
                _ => Err(error),
            };
        }

        let private = match &step.operation {
            Operation::Act(script) => tree::acts_privately(script, &before["root"], &after["root"]),
            Operation::Expect(expect) => {
                tree::expects_privately(expect, &before["root"], &after["root"])
            }
            Operation::Screenshot(_) => false,
        };
        let mut saved = step.to_json();
        if private {
            let name = saved.get("name").cloned();
            saved = json!({"redacted": true});
            if let Some(name) = name {
                saved["name"] = name;
            }
            // A trace names the last key.
            if let Some(extra) = extra.as_object_mut() {
                extra.remove("trace");
            }
        }
        let background = tree::compare(&self.last, &before);
        let changes = tree::compare(&before, &after);
        let mut report = json!({
            "step": self.history.len() + 1,
            "scenario_step": scenario_step,
            "ok": outcome.is_ok(),
            "error": outcome.as_ref().err(),
            "background": background.list,
            "changes": changes.list,
            "changes_omitted": changes.omitted,
            "moved": changes.moved,
        });
        for part in [&saved, &extra] {
            for (key, value) in part.as_object().into_iter().flatten() {
                report[key.as_str()] = value.clone();
            }
        }
        report["name"] = step.name.as_str().into();
        if outcome.is_err() {
            let targets = match &step.operation {
                Operation::Act(script) => tree::targets(script)
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
                Operation::Expect(expect) => {
                    vec![format!("#{}", expect["id"].as_str().unwrap_or_default())]
                }
                Operation::Screenshot(_) => Vec::new(),
            };
            let root = &after["root"];
            report["targets"] = targets
                .iter()
                .map(|target| describe(root, target))
                .collect();
            report["focused"] = tree::focused(root).map(tree::brief).into();
        }
        self.last = after;
        self.history.push(Entry {
            report: report.clone(),
            saved,
            dropped: false,
        });
        Ok(report)
    }

    fn tree(&mut self, selector: &str) -> Reply {
        let snapshot = self.snapshot()?;
        let nodes = if selector.is_empty() {
            vec![snapshot["root"].clone()]
        } else {
            let found = select(&snapshot["root"], selector)?;
            let last = found.iter().filter_map(|chain| chain.last());
            last.map(|node| (*node).clone()).collect()
        };
        Ok(json!({"viewport": snapshot["viewport"], "nodes": nodes}))
    }

    fn inspect(&mut self, selector: &str) -> Reply {
        let snapshot = self.snapshot()?;
        let mut found = select(&snapshot["root"], selector)?;
        if found.len() > 1 && selector != "focused" {
            return Err(format!(
                "{} widgets match {selector}. Use tree {selector} to tell them apart",
                found.len()
            ));
        }
        let chain = found.pop().unwrap_or_default();
        let (node, parents) = chain.split_last().ok_or("no widget matches")?;
        let mut details = tree::brief(node);
        details["text"] = node["text"].clone();
        let mut reply = json!({
            "node": details,
            "parents": parents.iter().map(|node| tree::brief(node)).collect::<Vec<_>>(),
        });
        let app = self.app()?;
        if app.supports("inspect")
            && let Some(id) = node["automation_id"].as_str()
        {
            reply["devtools"] = app.query(&format!("inspect #{id}"))?;
        }
        Ok(reply)
    }

    fn number(&self, arg: &str) -> Result<usize, String> {
        arg.parse::<usize>()
            .ok()
            .filter(|number| (1..=self.history.len()).contains(number))
            .ok_or_else(|| match self.history.len() {
                0 => "no steps yet".into(),
                last => format!("expected a step from 1 to {last}"),
            })
    }

    fn history(&self, arg: &str) -> Reply {
        let entries = if arg.is_empty() {
            &self.history[..]
        } else {
            let number = self.number(arg)?;
            &self.history[number - 1..number]
        };
        let steps: Vec<_> = entries
            .iter()
            .map(|entry| {
                let mut step = entry.report.clone();
                step["dropped"] = entry.dropped.into();
                step
            })
            .collect();
        Ok(json!({"history": steps}))
    }

    fn drop_step(&mut self, arg: &str) -> Reply {
        let number = self.number(arg)?;
        let entry = &mut self.history[number - 1];
        entry.dropped = true;
        let acted = entry.saved.get("act").is_some() || entry.saved.get("redacted").is_some();
        let changed = entry.report["changes"] != json!([]);
        Ok(json!({"step": number, "changed_app": acted && changed}))
    }

    fn save(&self, path: &Path) -> Reply {
        let kept: Vec<_> = self.history.iter().filter(|entry| !entry.dropped).collect();
        let steps: Vec<_> = kept.iter().map(|entry| entry.saved.clone()).collect();
        let text = scenario::render(&self.setup.viewport, &steps)?;
        let path = write_new(path, text.as_bytes())?;
        // Count within the file, as replay does.
        let numbers = |wanted: &dyn Fn(&Entry) -> bool| -> Vec<usize> {
            let kept = kept.iter().enumerate();
            kept.filter(|(_, entry)| wanted(entry))
                .map(|(index, _)| index + 1)
                .collect()
        };
        Ok(json!({
            "path": path.to_string_lossy(),
            "saved_steps": steps.len(),
            "failing": numbers(&|entry| entry.report["ok"] == false),
            "redacted": numbers(&|entry| entry.report["redacted"] == true),
            "traced": numbers(&|entry| entry.report["traced"] == true),
            "screenshots": numbers(&|entry| entry.report["screenshot"].is_string()),
        }))
    }

    fn png(&mut self, path: &Path) -> Reply {
        let app = self.app()?;
        if !app.supports("png") {
            return Err(
                "png needs image support. Start again with --features tui-lipan/ui-snapshot-png"
                    .into(),
            );
        }
        let image = app.screenshot()?;
        let path = write_new(path, &image)?;
        Ok(json!({"path": path.to_string_lossy()}))
    }

    fn log(&self) -> Reply {
        const TAIL: u64 = 16 * 1024;
        // The app shares this file's cursor. Read without moving it.
        let read = || -> io::Result<(Vec<u8>, bool)> {
            let start = self.stderr.metadata()?.len().saturating_sub(TAIL);
            let mut bytes = vec![0; TAIL as usize];
            let mut len = 0;
            while len < bytes.len() {
                match self.stderr.read_at(&mut bytes[len..], start + len as u64)? {
                    0 => break,
                    read => len += read,
                }
            }
            bytes.truncate(len);
            Ok((bytes, start > 0))
        };
        let (bytes, truncated) =
            read().map_err(|e| format!("cannot read the app's stderr: {e}"))?;
        Ok(json!({"log": String::from_utf8_lossy(&bytes), "truncated": truncated}))
    }
}

fn launch<'a>(setup: &Setup, cancel: &'a AtomicBool) -> Result<(Session<'a>, Value, File), String> {
    // Unlinked from the start, so a crash of lipan leaves no output behind.
    let stderr = tempfile::tempfile().map_err(|e| e.to_string())?;
    let sink = stderr.try_clone().map_err(|e| e.to_string())?;
    let mut app = Session::start(
        &setup.executable,
        &setup.args,
        &setup.viewport,
        cancel,
        Stdio::from(sink),
    )?;
    let first = app.snapshot()?;
    if first["schema"] != "tui-lipan.semantic/2" {
        return Err("expected a tui-lipan.semantic/2 snapshot".into());
    }
    Ok((app, first, stderr))
}

/// What a failed step pointed at, or what else it could have meant.
fn describe(root: &Value, selector: &str) -> Value {
    let found = tree::find(root, selector);
    let nodes: Vec<_> = found
        .iter()
        .filter_map(|chain| chain.last())
        .take(5)
        .map(|node| tree::brief(node))
        .collect();
    let mut target = json!({"selector": selector, "count": found.len(), "nodes": nodes});
    if found.is_empty() {
        target["ids"] = tree::similar(root, selector).into();
    }
    target
}

fn select<'t>(root: &'t Value, selector: &str) -> Result<Vec<Vec<&'t Value>>, String> {
    if !tree::is_selector(selector) {
        return Err("expected #id, @role, @role=Name, text~words or focused".into());
    }
    let found = tree::find(root, selector);
    if found.is_empty() {
        let ids = tree::similar(root, selector);
        let hint = if ids.is_empty() {
            "No widget has an automation ID".into()
        } else {
            format!("IDs on screen: {}", ids.join(" "))
        };
        return Err(match selector {
            "focused" => "nothing has focus".into(),
            _ => format!("no widget matches {selector}. {hint}"),
        });
    }
    Ok(found)
}

/// Write a private file in one go. Never replace or follow an existing one.
fn write_new(path: &Path, bytes: &[u8]) -> Result<PathBuf, String> {
    let write = || -> io::Result<PathBuf> {
        let path = std::path::absolute(path)?;
        let dir = path.parent().unwrap_or(Path::new("/"));
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        file.write_all(bytes)?;
        file.as_file().sync_all()?;
        file.persist_noclobber(&path).map_err(|e| e.error)?;
        Ok(path)
    };
    write().map_err(|error| match error.kind() {
        io::ErrorKind::AlreadyExists => {
            format!("{} already exists. Choose a new file", path.display())
        }
        _ => format!("cannot write {}: {error}", path.display()),
    })
}
