//! Native end of the optional `lipan dev` handoff. Each launch has its own private directory.
//! Only the process named by the supervisor may consume a checkpoint or answer a request.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{AppRunner, Component};
use crate::backend::native_terminal::ScreenResume;

const LIMIT: u64 = 8 * 1024 * 1024;
const INTERVAL: Duration = Duration::from_millis(40);

#[derive(Deserialize, Serialize)]
struct Checkpoint {
    root: String,
    components: Value,
    interaction: Value,
}

pub(super) struct Restore {
    checkpoint: &'static str,
    interaction: Option<Value>,
    report: Option<PathBuf>,
}

impl Restore {
    pub(super) fn finish<C: Component>(self, app: &mut AppRunner<C>) {
        let interaction = self
            .interaction
            .map(|state| app.restore_reload_interaction(state))
            .unwrap_or_default();
        let (Some(path), Some(reload)) = (self.report, &app.core.components.reload) else {
            return;
        };
        // A missing report must never prevent an otherwise healthy app from
        // reaching ready. Only serialize the two aggregate summaries.
        #[derive(Serialize)]
        struct Report<'a, T> {
            checkpoint: &'static str,
            #[serde(flatten)]
            components: &'a T,
            #[serde(flatten)]
            interaction: super::reload_interaction::InteractionReport,
        }
        let report = Report {
            checkpoint: self.checkpoint,
            components: &reload.report,
            interaction,
        };
        if let Ok(file) = File::create_new(path) {
            let _ = serde_json::to_writer(file, &report);
        }
    }
}

pub(super) struct Session {
    dir: PathBuf,
    next: Instant,
    failure: Option<crate::overlay::OverlayId>,
}

impl Drop for Session {
    fn drop(&mut self) {
        // Declared before the terminal guard, so this runs after terminal teardown.
        // An abrupt process exit skips both drops and leaves "adopted" behind.
        let _ = fs::rename(self.dir.join("adopted"), self.dir.join("released"));
    }
}

impl Session {
    pub(super) fn connect() -> Option<Self> {
        let dir = PathBuf::from(std::env::var_os("TUI_LIPAN_DEV_RELOAD_V1")?);
        let owner = dir.join("owner");
        // spawn() returns the PID to the supervisor concurrently with our startup.
        let deadline = Instant::now() + Duration::from_secs(2);
        while !owner.exists() && dir.is_dir() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut pid = String::new();
        File::open(owner)
            .ok()?
            .take(20)
            .read_to_string(&mut pid)
            .ok()?;
        (pid == std::process::id().to_string()).then(|| Self {
            dir,
            next: Instant::now(),
            failure: None,
        })
    }

    pub(super) fn resume_screen(&self) -> Option<ScreenResume> {
        if !self.dir.join("resume").is_file() {
            return None;
        }
        Some(ScreenResume {
            #[cfg(unix)]
            silent: self.dir.join("resume-silent").is_file(),
        })
    }

    #[cfg(unix)]
    pub(super) fn note_silent_host(&self) {
        let _ = File::create_new(self.dir.join("silent"));
    }

    pub(super) fn adopted_screen(&self, inline: bool) {
        if self.dir.join("hold").is_file() {
            let marker = if inline { "released" } else { "adopted" };
            let _ = File::create_new(self.dir.join(marker));
        }
    }

    pub(super) fn hold_screen(&self) -> bool {
        // Only a supervisor that can release the screen if spawning fails opts in.
        self.dir.join("hold").is_file()
            && self.dir.join("saved").is_file()
            && File::create_new(self.dir.join("held")).is_ok()
    }

    pub(super) fn ready(&self) -> io::Result<()> {
        File::create_new(self.dir.join("ready"))?;
        Ok(())
    }

    pub(super) fn restore<C: Component>(&self, app: &mut AppRunner<C>) -> Restore {
        let state = File::open(self.dir.join("restore"))
            .map_err(|error| match error.kind() {
                io::ErrorKind::NotFound => "fresh",
                _ => "invalid",
            })
            .and_then(|file| read_checkpoint(file, std::any::type_name::<C>()));
        let (checkpoint, components, interaction) = match state {
            Ok(state) => ("compatible", state.components, Some(state.interaction)),
            Err(reason) => (reason, Value::Null, None),
        };
        // Track component identities from the first mount, including memoized children.
        app.core.restore_reload_state(components);
        Restore {
            checkpoint,
            interaction,
            report: self
                .dir
                .join("report")
                .is_file()
                .then(|| self.dir.join("restore.json")),
        }
    }

    pub(super) fn next_poll(&self) -> Duration {
        self.next.saturating_duration_since(Instant::now())
    }

    pub(super) fn poll<C: Component>(&mut self, app: &mut AppRunner<C>) -> bool {
        if Instant::now() < self.next {
            return false;
        }
        self.next = Instant::now() + INTERVAL;
        // The supervisor can be asked to stop while Cargo is busy. Take the normal
        // shutdown path so terminal settings and the control socket are restored.
        if self.dir.join("stop").is_file() {
            return true;
        }
        if let Some(toast) = self.failure_toast() {
            // The log only describes the most recent attempt. Replace the old
            // notification without touching notifications owned by the app.
            let notifications = app.core.ctx.toast();
            if let Some(old) = self.failure.take() {
                notifications.dismiss_immediately(old);
            }
            self.failure = Some(notifications.push(toast));
            app.core.ctx.request_full_repaint();
        }
        if !self.dir.join("reload").is_file() {
            return false;
        }
        let state = Checkpoint {
            root: std::any::type_name::<C>().into(),
            components: app.core.save_reload_state(),
            interaction: app.save_reload_interaction(),
        };
        match self.save(&state) {
            Ok(()) => true,
            Err(err) => {
                let _ = fs::remove_file(self.dir.join("reload"));
                app.core
                    .ctx
                    .toast()
                    .push(crate::Toast::new(format!("Reload skipped. {err}")));
                app.core.ctx.request_full_repaint();
                false
            }
        }
    }

    fn failure_toast(&self) -> Option<crate::Toast> {
        // Claim the marker before reading so a newer failure can't be lost.
        let path = self.dir.join("showing");
        fs::rename(self.dir.join("failed"), &path).ok()?;
        let mut message = String::new();
        if let Ok(file) = File::open(&path) {
            let _ = file.take(1024).read_to_string(&mut message);
        }
        let _ = fs::remove_file(path);
        message.retain(|c| !c.is_control() || c == '\n');
        if message.trim().is_empty() {
            // Older supervisors signal failures with an empty file.
            message = "Build failed".into();
        }
        let log = self
            .dir
            .parent()?
            .join("build.log")
            .display()
            .to_string()
            .replace(char::is_control, "");
        Some(
            crate::Toast::new(format!("{message}\nLog  {log}"))
                .title(Some("lipan dev"))
                .max_width(crate::Length::Px(68))
                .duration(7.0)
                .copy_text(log),
        )
    }

    fn save(&self, state: &Checkpoint) -> io::Result<()> {
        let bytes = serde_json::to_vec(state)?;
        if bytes.len() as u64 > LIMIT {
            return Err(io::Error::other("Saved state exceeds 8 MiB"));
        }
        // Only a complete checkpoint and a clean exit authorize a replacement.
        let pending = self.dir.join("writing");
        let mut file = File::create_new(&pending)?;
        let result = file.write_all(&bytes);
        drop(file);
        result
            .and_then(|()| fs::rename(&pending, self.dir.join("saved")))
            .inspect_err(|_| {
                let _ = fs::remove_file(&pending);
            })
    }
}

fn read_checkpoint(file: File, root: &str) -> Result<Checkpoint, &'static str> {
    let mut bytes = Vec::new();
    file.take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "invalid")?;
    if bytes.len() as u64 > LIMIT {
        return Err("invalid");
    }
    let state: Checkpoint = serde_json::from_slice(&bytes).map_err(|_| "invalid")?;
    if state.root != root {
        return Err("incompatible_root");
    }
    Ok(state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_only_contains_outcomes_and_requires_supervisor_opt_in() {
        use crate::{App, Context, Element, Rect, Update};

        struct Editor;
        impl Component for Editor {
            type Properties = ();
            type State = ();
            type Message = ();
            fn create_state(&self, _: &()) {}
            fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
                Update::none()
            }
            fn view(&self, _: &Context<Self>) -> Element {
                Element::default()
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let session = Session {
            dir: dir.path().into(),
            next: Instant::now(),
            failure: None,
        };
        let launch = || {
            let mut app = App::new().mount(Editor);
            let restore = session.restore(&mut app);
            app.mount(Rect {
                x: 0,
                y: 0,
                w: 40,
                h: 6,
            });
            restore.finish(&mut app);
        };
        let path = dir.path().join("restore.json");
        launch();
        assert!(!path.exists());
        File::create_new(dir.path().join("report")).unwrap();
        let mut checkpoint = Checkpoint {
            root: std::any::type_name::<Editor>().into(),
            components: serde_json::json!({
                "root_type": std::any::type_name::<Editor>(),
                "root": "c2VjcmV0",
                "children": { "secret-child": "c2VjcmV0" }
            }),
            interaction: serde_json::json!({
                "focus": { "key": "secret-button", "widget": "Button" },
                "scroll": { "secret-list": { "View": { "x": 0, "y": 2 } } }
            }),
        };
        let run = |state: &Checkpoint| {
            fs::write(
                dir.path().join("restore"),
                serde_json::to_vec(state).unwrap(),
            )
            .unwrap();
            launch();
            let bytes = fs::read_to_string(&path).unwrap();
            assert!(!bytes.contains("secret") && !bytes.contains("c2VjcmV0"));
            fs::remove_file(&path).unwrap();
            serde_json::from_str::<Value>(&bytes).unwrap()
        };
        let report = run(&checkpoint);
        assert_eq!(report["checkpoint"], "compatible");
        assert_eq!(report["rejected"], 1);
        assert_eq!(report["unmatched"], 1);
        assert_eq!(report["focus"], "missing");
        assert_eq!(report["scroll_missing"], 1);

        checkpoint.root = "Other".into();
        let report = run(&checkpoint);
        assert_eq!(report["checkpoint"], "incompatible_root");
        assert_eq!(report["fresh"], 1);
        assert_eq!(report["focus"], "none");
    }

    #[test]
    fn only_a_complete_checkpoint_for_the_same_app_can_restore_interaction() {
        let dir = tempfile::tempdir().unwrap();
        let session = Session {
            dir: dir.path().into(),
            next: Instant::now(),
            failure: None,
        };
        let path = dir.path().join("saved");
        let read = |root| read_checkpoint(File::open(&path).unwrap(), root);
        session
            .save(&Checkpoint {
                root: "Editor".into(),
                components: Value::Null,
                interaction: Value::from("toolbar"),
            })
            .unwrap();
        assert_eq!(read("Other").err(), Some("incompatible_root"));
        assert_eq!(read("Editor").unwrap().interaction, "toolbar");
        fs::write(&path, b"{").unwrap();
        assert_eq!(read("Editor").err(), Some("invalid"));
    }
}
