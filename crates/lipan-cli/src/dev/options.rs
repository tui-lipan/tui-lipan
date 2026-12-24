use std::ffi::OsString;
use std::io::{self, ErrorKind::InvalidInput};
use std::path::PathBuf;

#[derive(Default)]
pub(super) struct Options {
    pub cargo: Vec<OsString>,
    pub app: Vec<OsString>,
    pub watch: Vec<PathBuf>,
    pub events: Option<PathBuf>,
    pub explain: bool,
    pub verify: Option<PathBuf>,
    pub json: bool,
}

impl Options {
    pub fn parse(args: Vec<OsString>) -> io::Result<Self> {
        let mut options = Self::default();
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            if arg == "--" {
                options.app.extend(args);
                break;
            }
            if arg == "--explain-restore" {
                options.explain = true;
                continue;
            }
            if arg == "--json" {
                options.json = true;
                continue;
            }
            let mut path = |flag: &str| -> io::Result<PathBuf> {
                let value = if arg == flag {
                    args.next()
                        .filter(|s| !s.as_encoded_bytes().starts_with(b"-"))
                } else {
                    arg.to_str()
                        .and_then(|s| s.split_once('='))
                        .map(|(_, v)| v.into())
                };
                value
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
                    .ok_or_else(|| io::Error::new(InvalidInput, format!("{flag} requires a path")))
            };
            match arg.to_str().and_then(|s| s.split('=').next()) {
                Some("--verify") => {
                    if options.verify.replace(path("--verify")?).is_some() {
                        return Err(io::Error::new(InvalidInput, "use --verify only once"));
                    }
                }
                Some("--watch") => options.watch.push(path("--watch")?),
                Some("--events-jsonl") => {
                    if options.events.is_some() {
                        return Err(io::Error::new(InvalidInput, "use --events-jsonl only once"));
                    }
                    options.events = Some(path("--events-jsonl")?);
                }
                _ => options.cargo.push(arg),
            }
        }
        if options.json && options.verify.is_none() {
            return Err(io::Error::new(
                InvalidInput,
                "dev --json requires --verify PATH",
            ));
        }
        if options.json && (options.explain || options.events.is_some()) {
            return Err(io::Error::new(
                InvalidInput,
                "use --json for headless verification or --events-jsonl and --explain-restore with the interactive app",
            ));
        }
        #[cfg(not(unix))]
        if options.verify.is_some() {
            return Err(io::Error::new(
                InvalidInput,
                "dev --verify requires Unix control sockets",
            ));
        }
        Ok(options)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_consume_dev_options_before_the_separator() {
        let parse = |values: &[&str]| Options::parse(values.iter().map(OsString::from).collect());
        assert!(parse(&["--json"]).is_err());
        assert!(parse(&["--verify", "--json"]).is_err());
        assert!(parse(&["--verify=x", "--verify=y"]).is_err());
        assert!(parse(&["--verify=x", "--json", "--events-jsonl=y"]).is_err());
        #[cfg(unix)]
        {
            let opts = parse(&["--verify=ui cases", "--json", "--", "--json"]).unwrap();
            assert!(opts.json);
            assert_eq!(opts.verify, Some(PathBuf::from("ui cases")));
            assert_eq!(opts.app, ["--json"]);
        }
        let opts = parse(&[
            "--watch",
            "a b",
            "--bin=editor",
            "--events-jsonl=out",
            "--watch=assets",
            "--",
            "--watch",
            "--explain-restore",
        ])
        .unwrap();
        assert_eq!(opts.watch, [PathBuf::from("a b"), PathBuf::from("assets")]);
        assert_eq!(opts.events, Some("out".into()));
        assert_eq!(opts.cargo, ["--bin=editor"]);
        assert_eq!(opts.app, ["--watch", "--explain-restore"]);
        assert!(!opts.explain);
        assert!(parse(&["--watch", "--"]).is_err());
        assert!(parse(&["--events-jsonl="]).is_err());
        assert!(parse(&["--events-jsonl=a", "--events-jsonl", "b"]).is_err());
    }
}
