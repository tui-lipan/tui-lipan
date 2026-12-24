#![forbid(unsafe_code)]
mod dev;
mod guide;
mod playground;
#[cfg(test)]
#[allow(dead_code)]
mod starter;
mod verify;
mod widgets;

use std::io::{self, IsTerminal};
use std::path::Path;
use std::process::{Command, ExitCode};
use std::{env, fs};

const HELP: &str = "lipan new <directory>    Create a counter app in a new directory
lipan dev [options]      Rebuild on save, keeping compatible app state
lipan verify [options]   Check a YAML or JSON scenario headlessly (Unix)
lipan record [options]   Record a native interaction scenario
lipan replay [options]   Replay a recording headlessly (Unix)
lipan playground         Explore widget builders interactively
lipan widgets [--json]   List every widget (offline)
lipan describe <widget>  Show a widget's properties, callbacks and examples
lipan doctor             Report Rust tools and terminal capabilities
lipan check              Check the current package with Cargo
lipan run                Run the current package with Cargo";

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let result = match args.as_slice() {
        [cmd, rest @ ..] if cmd == "record" || cmd == "verify" || cmd == "replay" => {
            return verify::run(cmd == "record", rest);
        }
        [cmd, rest @ ..] if cmd == "dev" => dev::run(rest.to_vec()),
        [cmd, dir] if cmd == "new" => scaffold(Path::new(dir)),
        [cmd] if cmd == "playground" => playground::run().map_err(io::Error::other),
        [cmd, rest @ ..] if cmd == "widgets" || cmd == "describe" => {
            return widgets::run(cmd == "describe", rest);
        }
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
tui-lipan = "0.60"
"#;

fn scaffold(dir: &Path) -> io::Result<()> {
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
    println!(
        "Created {}. Run lipan run in the new directory.",
        dir.display()
    );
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
        scaffold(&dir).unwrap();
        assert!(
            fs::read_to_string(dir.join("Cargo.toml"))
                .unwrap()
                .contains("tui-lipan =")
        );
        let main = dir.join("src/main.rs");
        fs::write(&main, "personal edits").unwrap();
        assert!(scaffold(&dir).is_err());
        assert_eq!(fs::read_to_string(main).unwrap(), "personal edits");
    }
}
