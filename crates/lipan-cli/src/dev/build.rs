use std::ffi::{OsStr, OsString};
use std::io::{self, ErrorKind::InvalidData, ErrorKind::InvalidInput};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

use serde_json::Value;

pub(super) fn build(
    args: &[OsString],
    cancel: Option<&mut dyn FnMut() -> io::Result<bool>>,
    progress: &mut dyn FnMut(&str),
) -> io::Result<PathBuf> {
    let cargo = env::var_os("CARGO").filter(|v| !v.is_empty());
    build_with(
        cargo.as_deref().unwrap_or(OsStr::new("cargo")),
        None,
        args,
        cancel,
        progress,
    )
}

fn build_with(
    cargo: &OsStr,
    cwd: Option<&Path>,
    args: &[OsString],
    cancel: Option<&mut dyn FnMut() -> io::Result<bool>>,
    progress: &mut dyn FnMut(&str),
) -> io::Result<PathBuf> {
    let has_fmt = args.iter().take_while(|a| *a != "--").any(|a| {
        let b = a.as_encoded_bytes();
        b == b"--message-format" || b.starts_with(b"--message-format=")
    });
    if has_fmt {
        return Err(io::Error::new(
            InvalidInput,
            "`--message-format` is reserved",
        ));
    }
    let mut cmd = Command::new(cargo);
    cmd.args(["build", "--message-format=json-render-diagnostics"])
        .args(args);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    let out = super::compiler::run(&mut cmd, cancel, progress)?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let msg = stderr.trim();
        let detail = if msg.is_empty() {
            format!("cargo build failed ({})", out.status)
        } else {
            format!("cargo build failed ({}):\n{msg}", out.status)
        };
        return Err(io::Error::other(detail));
    }
    verify_executable(&parse_executable(&out.stdout)?, cwd)
}

fn parse_executable(stdout: &[u8]) -> io::Result<PathBuf> {
    let text = std::str::from_utf8(stdout).map_err(|e| io::Error::new(InvalidData, e))?;
    let mut found = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let msg: Value = serde_json::from_str(line).map_err(|e| io::Error::new(InvalidData, e))?;
        match msg["reason"].as_str() {
            Some("compiler-artifact") => found.extend(parse_artifact(&msg)?),
            Some("build-finished") if msg["success"].as_bool() != Some(true) => {
                return Err(io::Error::new(InvalidData, "cargo build did not finish"));
            }
            Some(_) => {}
            None => return Err(io::Error::new(InvalidData, "missing cargo `reason`")),
        }
    }
    found.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    match found.as_slice() {
        [] => Err(io::Error::new(
            InvalidInput,
            "no executable built; use `--bin <name>`",
        )),
        [(None, name, _)] => {
            let msg = format!("non-runnable `{name}`; use `--bin <name>` or `--example <name>`");
            Err(io::Error::new(InvalidInput, msg))
        }
        [(Some(_), _, path)] => Ok(path.clone()),
        many => {
            let names: Vec<_> = many.iter().map(|(_, n, _)| n.as_str()).collect();
            let hint = many
                .iter()
                .find_map(|(f, n, _)| f.map(|f| format!("{f} {n}")))
                .unwrap_or_else(|| "--bin <name>".into());
            let list = names.join(", ");
            let msg = format!("built {} executables ({list}); use `{hint}`", many.len());
            Err(io::Error::new(InvalidInput, msg))
        }
    }
}

fn parse_artifact(msg: &Value) -> io::Result<Option<(Option<&'static str>, String, PathBuf)>> {
    let bad = || io::Error::new(InvalidData, "malformed compiler-artifact");
    let path = match msg.get("executable") {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(s)) if !s.is_empty() && !s.contains('\0') => PathBuf::from(s),
        _ => return Err(bad()),
    };
    let name = msg["target"]["name"].as_str().filter(|s| !s.is_empty());
    let name = name.ok_or_else(bad)?;
    let kinds: Vec<&str> = msg["target"]["kind"]
        .as_array()
        .and_then(|a| a.iter().map(Value::as_str).collect())
        .filter(|k: &Vec<&str>| !k.is_empty())
        .ok_or_else(bad)?;
    if kinds.contains(&"custom-build") {
        return Ok(None);
    }
    let test = msg["profile"]["test"].as_bool().ok_or_else(bad)?;
    let flag = match (test, kinds.contains(&"bin"), kinds.contains(&"example")) {
        (false, true, _) => Some("--bin"),
        (false, false, true) => Some("--example"),
        _ => None,
    };
    Ok(Some((flag, name.to_owned(), path)))
}

fn verify_executable(path: &Path, cwd: Option<&Path>) -> io::Result<PathBuf> {
    let abs = match cwd {
        Some(dir) if !path.is_absolute() => std::path::absolute(dir.join(path))?,
        _ => std::path::absolute(path)?,
    };
    if !fs::metadata(&abs)?.is_file() {
        return Err(io::Error::new(
            InvalidData,
            format!("not a file: {}", abs.display()),
        ));
    }
    Ok(abs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use io::ErrorKind::NotFound;

    fn art(name: &str, kind: &str, test: bool, exe: Option<&str>) -> String {
        let exe = exe.map_or("null".into(), |p| serde_json::to_string(p).unwrap());
        let t = format!(r#"{{"name":"{name}","kind":["{kind}"]}}"#);
        format!(
            r#"{{"reason":"compiler-artifact","target":{t},"profile":{{"test":{test}}},"executable":{exe}}}"#
        )
    }

    #[test]
    fn validates_flags_artifacts_and_paths() {
        let bad_flag = |xs: &[&str]| {
            let os: Vec<_> = xs.iter().map(OsString::from).collect();
            build_with(OsStr::new("cargo"), None, &os, None, &mut |_| {})
                .unwrap_err()
                .kind()
        };
        assert_eq!(bad_flag(&["--message-format=json"]), InvalidInput);
        assert_eq!(bad_flag(&["--message-format", "short"]), InvalidInput);

        let ok = [
            art("l", "lib", false, None),
            art("b", "custom-build", false, Some("/tmp/build")),
            art("ex", "example", false, Some("/tmp/café/日本語 app")),
            r#"{"reason":"build-finished","success":true}"#.into(),
        ];
        let got = parse_executable(ok.join("\n").as_bytes()).unwrap();
        assert_eq!(got, PathBuf::from("/tmp/café/日本語 app"));

        let kind = |s: &str| parse_executable(s.as_bytes()).unwrap_err().kind();
        let multi = [
            art("b", "bin", false, Some("/b")),
            art("a", "bin", false, Some("/a")),
        ];
        let err = parse_executable(multi.join("\n").as_bytes()).unwrap_err();
        assert!(err.to_string().contains("--bin a"));
        assert_eq!(kind(""), InvalidInput);
        assert_eq!(kind(&art("t", "bin", true, Some("/t"))), InvalidInput);
        assert_eq!(kind("bad"), InvalidData);
        assert_eq!(
            kind(r#"{"reason":"compiler-artifact","executable":7}"#),
            InvalidData
        );

        let dir = tempfile::tempdir().unwrap();
        let vk = |p: &Path| verify_executable(p, None).unwrap_err().kind();
        assert_eq!(vk(&dir.path().join("x")), NotFound);
        assert_eq!(vk(dir.path()), InvalidData);
    }

    #[test]
    fn builds_unicode_targets_and_reports_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let proj = tmp.path().join("space dir 日本語");
        let target = tmp.path().join("target café");
        fs::create_dir_all(proj.join("src")).unwrap();
        fs::create_dir_all(proj.join("examples")).unwrap();
        let toml = "[package]\nname=\"p\"\nversion=\"0.1.0\"\nedition=\"2024\"\n[[bin]]\nname=\"a\"\npath=\"src/a.rs\"\n[[bin]]\nname=\"b\"\npath=\"src/b.rs\"\n";
        fs::write(proj.join("Cargo.toml"), toml).unwrap();
        for f in ["src/a.rs", "src/b.rs", "examples/ex.rs"] {
            fs::write(proj.join(f), "fn main() {}\n").unwrap();
        }
        let cargo = env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo"));
        let run = |extra: &[&str]| {
            let mut args = vec![OsString::from("--target-dir"), target.clone().into()];
            args.extend(extra.iter().map(OsString::from));
            build_with(&cargo, Some(&proj), &args, None, &mut |_| {})
        };
        assert!(run(&[]).unwrap_err().to_string().contains("--bin a"));
        let bin = run(&["--bin", "a"]).unwrap();
        assert!(bin.is_absolute() && bin.is_file() && bin.starts_with(&target));
        let ex = run(&["--example", "ex"]).unwrap();
        assert!(ex.is_absolute() && ex.is_file());
        fs::write(
            proj.join("src/a.rs"),
            "fn main() { let _: usize = \"x\"; }\n",
        )
        .unwrap();
        let err = run(&["--bin", "a"]).unwrap_err().to_string();
        assert!(err.contains("mismatched types") || err.contains("E0308"));
    }
}
