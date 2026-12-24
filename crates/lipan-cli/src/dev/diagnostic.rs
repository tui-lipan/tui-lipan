//! Publish only a brief, plain-text diagnostic to the running app.
use std::io::{self, Write};
use std::path::Path;

pub(super) fn notify(dir: &Path, diagnostic: &str) -> io::Result<()> {
    let mut pending = tempfile::NamedTempFile::new_in(dir)?;
    pending.write_all(summary(diagnostic).as_bytes())?;
    pending.persist(dir.join("failed"))?;
    Ok(())
}

pub(super) fn summary(diagnostic: &str) -> String {
    // Drop compiler colors, OSC links and controls before looking for a
    // location. Do not copy excerpts from the user's source into the TUI.
    let mut lines = diagnostic.lines().filter_map(|line| {
        let plain = tui_lipan::RichText::from_ansi(line);
        let clean = plain.plain_content().replace(char::is_control, "");
        let text = clean.trim();
        (!text.is_empty()).then(|| text.chars().take(120).collect::<String>())
    });
    let mut fallback = None;
    while let Some(line) = lines.next() {
        if line.starts_with("error:") || line.starts_with("error[") {
            if let Some(next) = lines.next()
                && let Some(location) = next.strip_prefix("--> ")
            {
                return format!("{line}\n{location}");
            }
            return line;
        }
        // Prefer the actual startup error over the supervisor's exit status.
        if !line.starts_with("lipan dev build failed")
            && !line.starts_with("cargo build failed")
            && !line.starts_with("Replacement failed.")
            && !line.starts_with("app exited before ready")
        {
            fallback.get_or_insert(line);
        }
    }
    fallback.unwrap_or_else(|| "Reload failed".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marker_replaces_prior_failure_and_omits_warnings_and_source() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("failed");
        notify(dir.path(), "error: failed to run custom build command").unwrap();
        assert!(
            std::fs::read_to_string(&marker)
                .unwrap()
                .contains("custom build")
        );
        let diagnostic = concat!(
            "cargo build failed\nwarning: unused variable\n --> bad.rs:1:5\n",
            "\x1b[31merror[E0308]\x1b[0m: mismatched types\n",
            "  --> src/漢字.rs:2:7\n2 | let x = secret;",
        );
        notify(dir.path(), diagnostic).unwrap();
        assert_eq!(
            std::fs::read_to_string(marker).unwrap(),
            "error[E0308]: mismatched types\nsrc/漢字.rs:2:7"
        );
        assert_eq!(
            summary(
                "Replacement failed. Retrying the previous build.\napp exited before ready (42)\n\x1b]0;hidden\x07bad config\x1b[2J"
            ),
            "bad config"
        );
    }
}
