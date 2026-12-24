//! Optional machine-readable progress. Keep raw compiler output, actions and checkpoint
//! payloads out of persistent logs. Headless stdout includes a short compiler diagnostic.
use serde_json::{Value, json};
use std::fs::{File, OpenOptions};
use std::io::{self, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

pub(super) struct Events {
    file: Option<File>,
    pub stdout: bool,
    start: Instant,
    attempt: u64,
    pub pid: Option<u32>,
    dropped: bool,
    explain: bool,
    summary: Option<String>,
}

impl Events {
    pub fn new(path: Option<&Path>, explain: bool, start: Instant) -> io::Result<Self> {
        let file = path
            .map(|path| {
                let mut options = OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    options.mode(0o600);
                }
                options.open(path).map_err(|e| {
                    io::Error::new(
                        e.kind(),
                        format!("cannot create event file {}: {e}", path.display()),
                    )
                })
            })
            .transpose()?;
        Ok(Self {
            file,
            stdout: false,
            start,
            attempt: 0,
            pid: None,
            dropped: false,
            explain,
            summary: None,
        })
    }

    pub fn report_requested(&self) -> bool {
        self.explain || self.file.is_some()
    }

    pub fn build(&mut self, paths: &[PathBuf]) {
        self.attempt += 1;
        if self.file.is_some() || self.stdout {
            let paths: Vec<_> = paths.iter().map(|p| p.to_string_lossy()).collect();
            self.emit("build_started", json!({"paths": paths}));
        }
    }

    pub fn note(&mut self, event: &str) {
        if self.file.is_some() || self.stdout {
            self.emit(event, json!({}));
        }
    }

    pub fn ready(&mut self, dir: &Path, recovered: bool) {
        let mut details = json!({});
        if self.report_requested()
            && let Some(report) = read_report(dir)
        {
            if self.explain && self.attempt > 1 {
                let summary = format!(
                    "{} · {} restored, {} fresh, {} rejected, {} invalid, {} unmatched · focus {} · scroll {} restored, {} missing, {} incompatible",
                    report["checkpoint"].as_str().unwrap_or_default(),
                    report["restored"],
                    report["fresh"],
                    report["rejected"],
                    report["invalid"],
                    report["unmatched"],
                    report["focus"].as_str().unwrap_or_default(),
                    report["scroll_restored"],
                    report["scroll_missing"],
                    report["scroll_incompatible"]
                );
                if io::stderr().is_terminal() {
                    // Print after the app gives the terminal back.
                    self.summary = Some(summary);
                } else {
                    let _ = writeln!(io::stderr(), "lipan dev: restore {summary}");
                }
            }
            details["restore"] = report;
        }
        self.emit(if recovered { "recovered" } else { "ready" }, details);
    }

    pub(super) fn emit(&mut self, event: &str, mut record: Value) {
        if self.file.is_none() && !self.stdout {
            return;
        }
        record["version"] = json!(1);
        record["event"] = json!(event);
        record["attempt"] = json!(self.attempt);
        record["elapsed_ms"] = json!(self.start.elapsed().as_secs_f64() * 1000.);
        record["pid"] = json!(self.pid);
        let mut line = record.to_string();
        line.push('\n');
        let result = if self.stdout {
            io::stdout().lock().write_all(line.as_bytes())
        } else if let Some(file) = &mut self.file {
            file.write_all(line.as_bytes())
        } else {
            return;
        };
        if result.is_err() {
            // A full disk must not strand a live raw-mode child.
            self.file = None;
            self.stdout = false;
            self.dropped = true;
        }
    }

    pub fn finish(&mut self) {
        self.pid = None;
        self.note("stopped");
        if let Some(summary) = &self.summary {
            let _ = writeln!(io::stderr(), "  ↳ Last restore  {summary}");
        }
        if self.dropped {
            let _ = writeln!(
                io::stderr(),
                "lipan dev: event output failed. The log may be incomplete."
            );
        }
    }
}

// Copy only known aggregates. A newer runner can extend the private report
// without unexpectedly putting labels or payloads into a persistent event log.
fn read_report(dir: &Path) -> Option<Value> {
    let file = File::open(dir.join("restore.json")).ok()?;
    let data: Value = serde_json::from_reader(file.take(4096)).ok()?;
    let checkpoint = data["checkpoint"].as_str()?;
    let focus = data["focus"].as_str()?;
    if !matches!(
        checkpoint,
        "compatible" | "fresh" | "invalid" | "incompatible_root"
    ) || !matches!(
        focus,
        "none" | "restored" | "missing" | "incompatible" | "invalid"
    ) {
        return None;
    }
    let mut report = json!({"checkpoint":checkpoint, "focus":focus});
    for key in [
        "restored",
        "fresh",
        "rejected",
        "invalid",
        "unmatched",
        "scroll_restored",
        "scroll_missing",
        "scroll_incompatible",
    ] {
        report[key] = json!(data[key].as_u64()?);
    }
    Some(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_stream_does_not_overwrite_an_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events");
        std::fs::write(&path, "sentinel").unwrap();
        assert!(Events::new(Some(&path), false, Instant::now()).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"sentinel");
    }
}
