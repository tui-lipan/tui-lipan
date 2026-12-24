//! Native end of the optional `lipan dev` handoff. Each launch has its own private directory.
//! Only the process named by the supervisor may consume a checkpoint or answer a request.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{AppRunner, Component};

const LIMIT: u64 = 8 * 1024 * 1024;
const INTERVAL: Duration = Duration::from_millis(100);

#[derive(Deserialize, Serialize)]
struct Checkpoint {
    root: String,
    components: Value,
    interaction: Value,
}

pub(super) struct Session {
    dir: PathBuf,
    next: Instant,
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
        })
    }

    pub(super) fn resumes_screen(&self) -> bool {
        self.dir.join("resume").is_file()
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

    pub(super) fn restore<C: Component>(&self, app: &mut AppRunner<C>) -> Option<Value> {
        let Some(checkpoint) = File::open(self.dir.join("restore"))
            .ok()
            .and_then(|file| read_checkpoint(file, std::any::type_name::<C>()))
        else {
            // Track component identities from the first mount, including memoized children.
            app.core.restore_reload_state(Value::Null);
            return None;
        };
        app.core.restore_reload_state(checkpoint.components);
        Some(checkpoint.interaction)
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
        if fs::remove_file(self.dir.join("failed")).is_ok() {
            app.core.ctx.toast().push(crate::Toast::new(
                "lipan dev build failed. Check the build log.",
            ));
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

fn read_checkpoint(file: File, root: &str) -> Option<Checkpoint> {
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > LIMIT {
        return None;
    }
    let state: Checkpoint = serde_json::from_slice(&bytes).ok()?;
    (state.root == root).then_some(state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_complete_checkpoint_for_the_same_app_can_restore_interaction() {
        let dir = tempfile::tempdir().unwrap();
        let session = Session {
            dir: dir.path().into(),
            next: Instant::now(),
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
        assert!(read("Other").is_none());
        assert_eq!(read("Editor").unwrap().interaction, "toolbar");
        fs::write(&path, b"{").unwrap();
        assert!(read("Editor").is_none());
    }
}
