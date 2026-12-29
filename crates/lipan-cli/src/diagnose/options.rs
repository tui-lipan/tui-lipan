//! Command-line option parsing for `lipan diagnose`.
use std::ffi::OsString;
use std::path::PathBuf;

use super::sweep;
use crate::verify::enable_semantic_json;
use crate::verify::scenario::Scenario;

#[derive(Default)]
pub(super) struct Options {
    pub scenario: Option<PathBuf>,
    pub viewport: Option<String>,
    pub sweep: Option<Vec<String>>,
    pub json: bool,
    pub strict: bool,
    pub accessibility: bool,
    pub cargo: Vec<OsString>,
    pub app: Vec<OsString>,
}

impl Options {
    pub(super) fn parse(args: &[OsString]) -> Result<Self, String> {
        let mut options = Self::default();
        let mut iter = args.iter();
        while let Some(arg) = iter.next() {
            if arg == "--" {
                break;
            }
            let Some(text) = arg.to_str() else {
                options.cargo.push(arg.clone());
                continue;
            };
            let (flag, inline) = match text.split_once('=') {
                Some((flag, value)) => (flag, Some(value)),
                None => (text, None),
            };
            match flag {
                "--json" | "--strict" | "--accessibility" => {
                    if inline.is_some() {
                        return Err(format!("{flag} does not take a value"));
                    }
                    match flag {
                        "--json" => options.json = true,
                        "--strict" => options.strict = true,
                        "--accessibility" => options.accessibility = true,
                        _ => {}
                    }
                }
                "--update-baselines" => {
                    return Err(
                        "--update-baselines is not supported by diagnose; screenshot baselines are never modified"
                            .into(),
                    );
                }
                "--baseline-dir" => {
                    return Err(
                        "--baseline-dir is not supported by diagnose; screenshot steps are skipped"
                            .into(),
                    );
                }
                "--viewport" | "--sweep" | "--scenario" => {
                    let value = match inline {
                        Some(v) if !v.is_empty() => OsString::from(v),
                        Some(_) => return Err(format!("{flag} requires a value")),
                        None => iter
                            .next()
                            .filter(|v| !v.is_empty() && !v.as_encoded_bytes().starts_with(b"-"))
                            .cloned()
                            .ok_or_else(|| format!("{flag} requires a value"))?,
                    };
                    options.set_value(flag, &value)?;
                }
                _ => options.cargo.push(arg.clone()),
            }
        }
        if options.viewport.is_some() && options.sweep.is_some() {
            return Err("use either --viewport or --sweep, not both".into());
        }
        options.app = iter.cloned().collect();
        enable_semantic_json(&mut options.cargo);
        Ok(options)
    }

    fn set_value(&mut self, flag: &str, value: &OsString) -> Result<(), String> {
        let repeated = match flag {
            "--scenario" => self.scenario.replace(PathBuf::from(value)).is_some(),
            "--viewport" => {
                let raw = value.to_str().ok_or("expected WIDTHxHEIGHT")?;
                self.viewport.replace(sweep::parse_viewport(raw)?).is_some()
            }
            "--sweep" => {
                let raw = value
                    .to_str()
                    .ok_or("expected START..END[:STEP]xHEIGHT, e.g. 40..120:10x24")?;
                self.sweep.replace(sweep::parse(raw)?).is_some()
            }
            _ => return Ok(()),
        };
        if repeated {
            return Err(format!("use {flag} only once"));
        }
        Ok(())
    }

    /// Resolve viewports without letting a scenario override an explicit
    /// `--viewport` or `--sweep`.
    pub(super) fn resolve_viewports(&self, scenario: Option<&Scenario>) -> Vec<String> {
        if let Some(viewports) = &self.sweep {
            return viewports.clone();
        }
        if let Some(viewport) = &self.viewport {
            return vec![viewport.clone()];
        }
        if let Some(scenario) = scenario {
            return scenario.viewports.clone();
        }
        vec!["80x24".into()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Options, String> {
        Options::parse(&args.iter().map(OsString::from).collect::<Vec<_>>())
    }

    #[test]
    fn separates_diagnose_cargo_and_app_arguments() {
        let options = parse(&[
            "--example",
            "todo",
            "--sweep",
            "40..60:10x24",
            "--scenario=case.yaml",
            "--strict",
            "--accessibility",
            "--json",
            "--",
            "--sweep",
            "bad",
            "--strict",
            "--update-baselines",
        ])
        .unwrap();
        assert_eq!(
            options.sweep.as_deref(),
            Some(&["40x24".into(), "50x24".into(), "60x24".into()][..])
        );
        assert_eq!(options.scenario, Some(PathBuf::from("case.yaml")));
        assert!(options.strict);
        assert!(options.accessibility);
        assert!(options.json);
        assert_eq!(
            options.cargo,
            [
                "--example",
                "todo",
                "--features",
                "tui-lipan/ui-snapshot-json"
            ]
        );
        assert_eq!(
            options.app,
            ["--sweep", "bad", "--strict", "--update-baselines"]
        );
    }

    #[test]
    fn preserves_renamed_semantic_json_feature() {
        let options = parse(&[
            "--bin",
            "app",
            "--features",
            "lipan_alias/ui-snapshot-json",
            "--viewport=100x30",
        ])
        .unwrap();
        assert_eq!(options.viewport.as_deref(), Some("100x30"));
        assert_eq!(
            options.cargo,
            ["--bin", "app", "--features", "lipan_alias/ui-snapshot-json"]
        );
    }

    #[test]
    fn rejects_conflicting_repeated_missing_and_baseline_flags() {
        for bad in [
            &["--viewport", "80x24", "--sweep", "40..60:10x24"][..],
            &["--viewport", "80x24", "--viewport", "100x30"],
            &["--sweep", "40..60:10x24", "--sweep=40..50:5x24"],
            &["--scenario", "a.yaml", "--scenario", "b.yaml"],
            &["--viewport"],
            &["--viewport="],
            &["--sweep", "--json"],
            &["--scenario"],
            &["--json=true"],
            &["--strict=1"],
            &["--accessibility=1"],
            &["--update-baselines"],
            &["--update-baselines=true"],
            &["--baseline-dir", "dir"],
            &["--baseline-dir=dir"],
        ] {
            assert!(parse(bad).is_err(), "expected error for {bad:?}");
        }
    }

    #[test]
    fn sweep_and_viewport_override_scenario_viewports() {
        let scenario = Scenario::parse(
            r#"{"version":1,"viewports":["80x24","120x40"],"steps":[{"act":"key:Tab"}]}"#,
        )
        .unwrap();

        let with_sweep = parse(&["--sweep", "40..60:10x24"]).unwrap();
        assert_eq!(
            with_sweep.resolve_viewports(Some(&scenario)),
            ["40x24", "50x24", "60x24"]
        );

        let with_viewport = parse(&["--viewport", "72x20"]).unwrap();
        assert_eq!(with_viewport.resolve_viewports(Some(&scenario)), ["72x20"]);

        let scenario_only = parse(&[]).unwrap();
        assert_eq!(
            scenario_only.resolve_viewports(Some(&scenario)),
            ["80x24", "120x40"]
        );

        let default = parse(&[]).unwrap();
        assert_eq!(default.resolve_viewports(None), ["80x24"]);
    }
}
