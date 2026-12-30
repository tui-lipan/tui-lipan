#![forbid(unsafe_code)]
mod debug;
mod dev;
mod diagnose;
mod guide;
mod lsp;
mod playground;
mod semantic_diff;
#[cfg(test)]
#[allow(dead_code)]
mod starter;
mod verify;
mod widgets;

use std::io::{self, IsTerminal};
use std::path::Path;
use std::process::{Command, ExitCode};
use std::{env, fs};

const HELP: &str =
    "lipan new [--agent] DIR  Create a counter, optionally with agent guidance and a scenario
lipan dev [options]      Rebuild on save, keeping compatible app state
lipan verify [options]   Check a YAML or JSON scenario headlessly (Unix)
lipan debug [options]    Step through a scenario and inspect the UI (Unix)
lipan diagnose [options] Diagnose layout and sweep viewports headlessly (Unix)
lipan record [options]   Record a native interaction scenario
lipan replay [options]   Replay a recording headlessly (Unix)
lipan diff BEFORE AFTER  Compare two semantic JSON snapshots
lipan playground [opts]  Explore widget builders interactively (+ --registry)
lipan widgets [options]  List every widget (offline, + --registry)
lipan describe <widget>  Show a widget's properties, callbacks and examples
lipan lsp [options]      Serve rsx! completion, hover, definitions and diagnostics
lipan doctor             Report Rust tools and terminal capabilities
lipan check              Check the current package with Cargo
lipan run                Run the current package with Cargo";

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let result = match args.as_slice() {
        [cmd, rest @ ..] if cmd == "debug" => return debug::run(rest),
        [cmd, rest @ ..] if cmd == "diagnose" => return diagnose::run(rest),
        [cmd, rest @ ..] if cmd == "record" || cmd == "verify" || cmd == "replay" => {
            return verify::run(cmd == "record", rest);
        }
        [cmd, rest @ ..] if cmd == "diff" => return semantic_diff::run(rest),
        [cmd, rest @ ..] if cmd == "dev" => dev::run(rest.to_vec()),
        [cmd, rest @ ..] if cmd == "new" => new_app(rest),
        [cmd, rest @ ..] if cmd == "playground" => return playground::run(rest),
        [cmd, rest @ ..] if cmd == "widgets" || cmd == "describe" => {
            return widgets::run(cmd == "describe", rest);
        }
        [cmd, rest @ ..] if cmd == "lsp" => return lsp::run(rest),
        [cmd] if cmd == "doctor" => doctor(),
        [cmd] if cmd == "check" || cmd == "run" => {
            Command::new("cargo").arg(cmd).status().and_then(|status| {
                if status.success() {
                    Ok(())
                } else {
                    Err(io::Error::other(format!(
                        "cargo {} failed ({status})",
                        cmd.display()
                    )))
                }
            })
        }
        [] => {
            println!("{HELP}");
            Ok(())
        }
        [cmd] if cmd == "help" || cmd == "--help" || cmd == "-h" => {
            println!("{HELP}");
            Ok(())
        }
        _ => Err(io::Error::new(io::ErrorKind::InvalidInput, HELP)),
    };
    if let Err(error) = result {
        eprintln!("lipan: {error}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

/// The dependency `lipan new` adds. `scripts/check-install-snippets.py` keeps
/// it on the current release series, like the install snippets in the docs.
const DEPENDENCY: &str = r#"
tui-lipan = "0.64"
"#;

fn new_app(args: &[std::ffi::OsString]) -> io::Result<()> {
    const USAGE: &str = "lipan new [--agent] <directory>\n\nCreate a counter in a new directory. Add --agent for AGENTS.md and scenarios/add.yaml.";
    let (dir, agent) = match args {
        [flag] if flag == "-h" || flag == "--help" => {
            println!("{USAGE}");
            return Ok(());
        }
        [dir] => (dir, false),
        [flag, dir] if flag == "--agent" => (dir, true),
        [dir, flag] if flag == "--agent" => (dir, true),
        _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, USAGE)),
    };
    if dir.is_empty() || dir.as_encoded_bytes().starts_with(b"-") {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, USAGE));
    }
    scaffold(Path::new(dir), agent)
}

fn scaffold(dir: &Path, agent: bool) -> io::Result<()> {
    // Let Cargo validate the package name and escape the manifest. Never
    // replace an existing tree. The template is compiled as a test module.
    let result = Command::new("cargo")
        .args(["new", "--bin", "--edition", "2024", "--vcs", "none", "--"])
        .arg(dir)
        .status()?;
    if !result.success() {
        return Err(io::Error::other("cargo new failed"));
    }
    let manifest = dir.join("Cargo.toml");
    let mut contents = fs::read_to_string(&manifest)?;
    contents.push_str(DEPENDENCY.trim_start());
    fs::write(manifest, contents)?;
    fs::write(dir.join("src/main.rs"), include_str!("starter.rs"))?;
    if agent {
        fs::create_dir(dir.join("scenarios"))?;
        fs::write(
            dir.join("scenarios/add.yaml"),
            include_str!("../templates/add.yaml"),
        )?;
        fs::write(dir.join("AGENTS.md"), include_str!("../templates/agent.md"))?;
        println!(
            "Created {} with AGENTS.md and scenarios/add.yaml. Run cargo test in the new directory.",
            dir.display()
        );
    } else {
        println!(
            "Created {}. Run lipan run in the new directory.",
            dir.display()
        );
    }
    Ok(())
}

fn doctor() -> io::Result<()> {
    let mut missing = false;
    for tool in ["rustc", "cargo"] {
        match Command::new(tool).arg("--version").output() {
            Ok(out) if out.status.success() => print!("{}", String::from_utf8_lossy(&out.stdout)),
            _ => {
                println!("{tool} unavailable");
                missing = true;
            }
        }
    }
    println!(
        "stdin TTY     {}\nstdout TTY    {}",
        io::stdin().is_terminal(),
        io::stdout().is_terminal()
    );
    for name in ["TERM", "COLORTERM", "NO_COLOR"] {
        println!("{name:13} {:?}", env::var(name).ok());
    }
    if missing {
        Err(io::Error::other(
            "Install a Rust toolchain (Rust 1.96 or later)",
        ))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn new_app_preserves_existing_work() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("hello");
        new_app(&[dir.clone().into_os_string()]).unwrap();
        assert!(!dir.join("AGENTS.md").exists());
        assert!(!dir.join("scenarios").exists());
        assert!(
            fs::read_to_string(dir.join("Cargo.toml"))
                .unwrap()
                .contains("tui-lipan =")
        );
        let main = dir.join("src/main.rs");
        fs::write(&main, "personal edits").unwrap();
        assert!(scaffold(&dir, true).is_err());
        assert_eq!(fs::read_to_string(main).unwrap(), "personal edits");
    }

    #[test]
    fn agent_starter_has_a_readable_scenario_and_preserves_local_instructions() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("my-counter");
        let path = dir.clone().into_os_string();
        new_app(&["--agent".into(), path.clone()]).unwrap();
        let scenario = verify::scenario::Scenario::read(&dir.join("scenarios/add.yaml")).unwrap();
        assert_eq!(scenario.viewports, ["80x24", "120x40"]);
        let guide = dir.join("AGENTS.md");
        assert!(
            fs::read_to_string(&guide)
                .unwrap()
                .contains("scenarios/add.yaml")
        );
        fs::write(&guide, "local rules").unwrap();
        assert!(new_app(&[path, "--agent".into()]).is_err());
        assert_eq!(fs::read_to_string(guide).unwrap(), "local rules");

        let bad = temp.path().join("123-invalid");
        assert!(new_app(&[bad.clone().into_os_string(), "--agent".into()]).is_err());
        assert!(!bad.exists());
    }
}
