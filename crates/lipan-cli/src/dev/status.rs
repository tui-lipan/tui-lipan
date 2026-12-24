//! Only the foreground build owns a terminal line. During the app, report to logs only.
use std::ffi::OsString;
use std::io::{self, IsTerminal, Write};
use std::path::Path;
use std::time::{Duration, Instant};
use std::{env, fmt};

fn interactive() -> bool {
    io::stderr().is_terminal() && env::var_os("TERM").is_none_or(|term| term != "dumb")
}

fn paint(code: &str, text: impl fmt::Display) -> String {
    if interactive() && env::var_os("NO_COLOR").is_none_or(|v| v.is_empty()) {
        format!("\x1b[{code}m{text}\x1b[0m")
    } else {
        text.to_string()
    }
}

pub(super) fn elapsed(time: Duration) -> String {
    if time.as_secs() < 1 {
        format!("{}ms", time.as_millis())
    } else {
        format!("{:.1}s", time.as_secs_f64())
    }
}

pub(super) fn target(args: &[OsString]) -> String {
    for flag in ["--example", "--bin", "--package", "-p"] {
        for (i, arg) in args.iter().enumerate() {
            if arg == flag
                && let Some(name) = args.get(i + 1)
            {
                return name.to_string_lossy().into_owned();
            }
            if let Some(name) = arg.to_string_lossy().strip_prefix(&format!("{flag}=")) {
                return name.to_owned();
            }
        }
    }
    env::current_dir()
        .ok()
        .and_then(|dir| dir.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "workspace".into())
}

pub(super) fn heading(args: &[OsString]) {
    let name = target(args).replace(char::is_control, "");
    eprintln!(
        "{} {}  {}  {name}",
        paint("1;36", "lipan dev"),
        paint("2", concat!("v", env!("CARGO_PKG_VERSION"))),
        paint("2", "›")
    );
}

pub(super) fn watching(root: &Path, log: &Path) {
    eprintln!(
        "  {} Watching {}  {}",
        paint("36", "↻"),
        root.display(),
        paint("2", "· quit the app to stop")
    );
    eprintln!("  {} {}", paint("2", "↳ Build log"), log.display());
}

pub(super) fn finished(reloads: usize, duration: Duration) {
    let plural = if reloads == 1 { "" } else { "s" };
    let _ = writeln!(
        io::stderr(),
        "  {} Stopped  {}",
        paint("36", "◆"),
        paint(
            "2",
            format!("{reloads} reload{plural} · {}", elapsed(duration))
        )
    );
}

// Keep the animated line within the viewport, including wide crate names.
fn fit(activity: &str, columns: usize) -> String {
    let mut label: String = activity.chars().take(columns).collect();
    if label.len() == activity.len() && tui_lipan::RichText::from(label.clone()).width() <= columns
    {
        return label;
    }
    while !label.is_empty() && tui_lipan::RichText::from(label.clone()).width() >= columns {
        label.pop();
    }
    if columns > 0 {
        label.push('…');
    }
    label
}

fn columns() -> usize {
    #[cfg(unix)]
    if let Ok(size) = rustix::termios::tcgetwinsize(io::stderr())
        && size.ws_col > 0
    {
        return size.ws_col.into();
    }
    80
}

pub(crate) fn initial_build(args: &[OsString]) -> io::Result<std::path::PathBuf> {
    build_with_status(args, None)
}

#[cfg(unix)]
pub(crate) fn cancellable_build(
    args: &[OsString],
    stopping: &std::sync::atomic::AtomicBool,
) -> io::Result<std::path::PathBuf> {
    build_with_status(
        args,
        Some(&mut || Ok(stopping.load(std::sync::atomic::Ordering::Relaxed))),
    )
}

fn build_with_status(
    args: &[OsString],
    cancel: Option<&mut dyn FnMut() -> io::Result<bool>>,
) -> io::Result<std::path::PathBuf> {
    let start = Instant::now();
    let animated = interactive();
    let mut last = None;
    let mut progress = |activity: &str| {
        if !animated {
            return;
        }
        let time = start.elapsed();
        let tick = time.as_millis() / 80;
        if last == Some(tick) {
            return;
        }
        last = Some(tick);
        const FRAMES: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
        let icon = FRAMES[tick as usize % FRAMES.len()];
        let clock = format!("{:.1}s", time.as_secs_f64());
        let label = fit(activity, columns().saturating_sub(7 + clock.len()));
        let _ = write!(
            io::stderr(),
            "\r\x1b[2K  {} {label}  {}",
            paint("36", icon),
            paint("2", clock)
        );
    };
    progress("Preparing Cargo build");
    let result = super::build::build(args, cancel, &mut progress);
    if animated {
        let _ = write!(io::stderr(), "\r\x1b[2K");
    }
    let duration = elapsed(start.elapsed());
    match &result {
        Ok(path) => eprintln!(
            "  {} Built {}  {}",
            paint("1;32", "✓"),
            path.file_name().unwrap_or_default().to_string_lossy(),
            paint("2", duration)
        ),
        Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
        Err(_) => eprintln!(
            "  {} Build failed  {}",
            paint("1;31", "✗"),
            paint("2", duration)
        ),
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_fits_wide_names_and_identifies_the_selected_target() {
        assert_eq!(fit("abc日本語", 6), "abc日…");
        assert_eq!(fit("abc日本語", 9), "abc日本語");
        assert_eq!(fit("abc", 0), "");
        assert_eq!(
            target(&["-p".into(), "lib".into(), "--example=demo".into()]),
            "demo"
        );
    }
}
