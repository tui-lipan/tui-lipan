use serde_json::{Value, json};
use std::io::Read;
use std::path::Path;

const MAX_BYTES: u64 = 1024 * 1024;

pub(crate) struct Scenario {
    pub viewports: Vec<String>,
    pub(crate) steps: Vec<Step>,
}

#[derive(Clone)]
pub(crate) struct Step {
    pub name: String,
    pub operation: Operation,
}

#[derive(Clone)]
pub(crate) enum Operation {
    Act(String),
    Expect(Value),
    Screenshot(String),
}

impl Step {
    pub(crate) fn to_json(&self) -> Value {
        let (label, content) = match &self.operation {
            Operation::Act(script) => ("act", json!(script)),
            Operation::Expect(expect) => ("expect", expect.clone()),
            Operation::Screenshot(id) => ("screenshot", json!(id)),
        };
        let mut step = json!({label: content});
        if self.name != label {
            step["name"] = self.name.as_str().into();
        }
        step
    }
}

/// Write steps as a file that [`Scenario::read`] accepts.
pub(crate) fn render(viewport: &str, steps: &[Value]) -> Result<String, String> {
    if steps.is_empty() {
        return Err("no steps to save".into());
    }
    let scenario = json!({"version": 1, "viewport": viewport, "steps": steps});
    let mut text = serde_json::to_string_pretty(&scenario).map_err(|e| e.to_string())?;
    text.push('\n');
    if text.len() as u64 > MAX_BYTES {
        return Err("scenario exceeds 1 MiB".into());
    }
    Ok(text)
}

fn read_input(path: &Path) -> Result<String, String> {
    let mut input = String::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(MAX_BYTES + 1).read_to_string(&mut input))
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if input.len() > MAX_BYTES as usize {
        return Err("scenario exceeds 1 MiB".into());
    }
    Ok(input)
}

pub(super) fn recording_summary(path: &Path) -> Result<(usize, usize), String> {
    let doc: Value = serde_json::from_str(&read_input(path)?).map_err(|_| "invalid recording")?;
    let steps = doc["steps"].as_array().ok_or("missing recorded steps")?;
    if doc["truncated"] == true {
        return Err(format!(
            "recording reached the 4096-step limit. Saved {} steps to {}. Record a shorter session for a complete replay.",
            steps.len(),
            path.display()
        ));
    }
    Ok((
        steps.len(),
        steps.iter().filter(|s| s.get("redacted").is_some()).count(),
    ))
}

impl Scenario {
    pub fn read(path: &Path) -> Result<Self, String> {
        Self::parse(&read_input(path)?)
    }

    pub(crate) fn has_screenshots(&self) -> bool {
        self.steps
            .iter()
            .any(|s| matches!(s.operation, Operation::Screenshot(_)))
    }

    pub(crate) fn parse(input: &str) -> Result<Self, String> {
        let doc = parse_yaml(input)?;
        let root = doc.as_object().ok_or("expected a scenario object")?;
        if doc["truncated"] == true {
            return Err("incomplete recording. Record a shorter session or review the saved steps and remove the truncated flag to replay only that portion".into());
        }
        if root
            .keys()
            .any(|k| !matches!(k.as_str(), "version" | "viewport" | "viewports" | "steps"))
        {
            return Err("expected only version, viewport or viewports, and steps".into());
        }
        if doc["version"] != 1 {
            return Err("expected scenario version 1".into());
        }
        let viewports = match (root.get("viewport"), root.get("viewports")) {
            (None, None) => vec!["80x24".into()],
            (Some(single), None) => vec![viewport(single)?],
            (None, Some(Value::Array(list))) if (1..=16).contains(&list.len()) => {
                list.iter().map(viewport).collect::<Result<_, _>>()?
            }
            _ => return Err("use viewport or a list of 1–16 viewports".into()),
        };
        let mut screenshots = std::collections::HashSet::new();
        let steps: Vec<Step> = doc["steps"]
            .as_array()
            .filter(|s| (1..=4096).contains(&s.len()))
            .ok_or("expected 1–4096 steps")?
            .iter()
            .enumerate()
            .map(|(i, s)| step(s).map_err(|e| format!("step {}: {e}", i + 1)))
            .collect::<Result<_, _>>()?;
        for step in &steps {
            if let Operation::Screenshot(id) = &step.operation
                && !screenshots.insert(id)
            {
                return Err(format!("duplicate screenshot id {id}"));
            }
        }
        if !screenshots.is_empty() {
            for (index, size) in viewports.iter().enumerate() {
                if viewports[..index].contains(size) {
                    return Err("screenshot viewports must be unique".into());
                }
            }
        }
        Ok(Self { viewports, steps })
    }
}

pub(crate) fn parse_yaml(input: &str) -> Result<Value, String> {
    // Use the same duplicate-key policy for YAML and JSON. Source snippets
    // in parser errors could disclose recorded input.
    let options = serde_saphyr::options! { alias_limits: serde_saphyr::alias_limits! { max_total_replayed_events: 0 } };
    serde_saphyr::from_str_with_options(input, options).map_err(|e| {
        let at = e.location().map_or_else(String::new, |p| {
            format!(" at line {}, column {}", p.line(), p.column())
        });
        format!("invalid YAML or JSON{at}")
    })
}

fn viewport(value: &Value) -> Result<String, String> {
    let size = value.as_str().ok_or("expected a viewport like 80x24")?;
    check_size(size)?;
    Ok(size.into())
}

pub(crate) fn check_size(size: &str) -> Result<(), String> {
    let (width, height) = size.split_once('x').ok_or("expected WIDTHxHEIGHT")?;
    let dimension = |s: &str| s.parse::<u16>().unwrap_or_default();
    if !(1..=1024).contains(&dimension(width)) || !(1..=512).contains(&dimension(height)) {
        return Err("viewport must be between 1x1 and 1024x512".into());
    }
    Ok(())
}

pub(crate) fn step(value: &Value) -> Result<Step, String> {
    let fields = value.as_object().ok_or("expected a step object")?;
    if fields.contains_key("redacted") {
        return Err("recording contains private or unsupported input. Replace this step with a safe action before replay".into());
    }
    if fields
        .keys()
        .any(|k| !matches!(k.as_str(), "name" | "act" | "expect" | "screenshot"))
    {
        return Err("expected only name, act, expect or screenshot".into());
    }
    let (label, operation) = match (
        fields.get("act"),
        fields.get("expect"),
        fields.get("screenshot"),
    ) {
        (Some(Value::String(script)), None, None) => {
            if script.len() > 60 * 1024
                || script.contains(['\n', '\r', '\0'])
                || script.split(';').all(|s| s.trim().is_empty())
            {
                return Err("expected one nonempty script line up to 60 KiB".into());
            }
            for action in script.split(';') {
                if let Some((verb, arg)) = action.split_once(':')
                    && verb.trim() == "resize"
                {
                    check_size(arg.trim())?;
                }
            }
            ("act", Operation::Act(script.clone()))
        }
        (None, Some(expect @ Value::Object(_)), None) => {
            #[cfg(unix)]
            super::assertions::validate(expect)?;
            ("expect", Operation::Expect(expect.clone()))
        }
        (None, None, Some(Value::String(id))) => {
            if !(1..=64).contains(&id.len())
                || !id.bytes().all(|b| {
                    b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_')
                })
            {
                return Err(
                    "screenshot needs 1–64 lowercase ASCII letters, digits, hyphens or underscores"
                        .into(),
                );
            }
            ("screenshot", Operation::Screenshot(id.clone()))
        }
        _ => return Err("provide exactly one act, expect or screenshot".into()),
    };
    let name = match fields.get("name") {
        None => label.to_owned(),
        Some(Value::String(s))
            if !s.trim().is_empty() && s.len() <= 160 && !s.chars().any(char::is_control) =>
        {
            s.clone()
        }
        _ => return Err("name must be a short printable string".into()),
    };
    Ok(Step { name, operation })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yaml_and_json_preserve_literal_actions() {
        let scenario = Scenario::parse(include_str!("../../scenarios/todo.yaml")).unwrap();
        assert_eq!(scenario.viewports, ["80x24", "120x40"]);
        let recorded = Scenario::parse(
            r#"{"version":1,"viewport":"92x30","steps":[{"act":"key:Tab"},{"act":"key:é"}]}"#,
        )
        .unwrap();
        assert_eq!(recorded.viewports, ["92x30"]);
        assert!(matches!(&recorded.steps[1].operation, Operation::Act(s) if s == "key:é"));
    }

    #[test]
    fn reject_unsafe_or_ambiguous_steps_before_launch() {
        let incomplete = r#"{"version":1,"truncated":true,"steps":[{"act":"key:Tab"}]}"#;
        assert!(
            Scenario::parse(incomplete)
                .err()
                .unwrap()
                .contains("incomplete")
        );
        for step in [
            r#"{"screenshot":"../outside"}"#,
            r#"{"screenshot":"/absolute"}"#,
            r#"{"screenshot":""}"#,
            r#"{"screenshot":"draft","act":"key:a"}"#,
            r#"{"screenshot":"draft"},{"screenshot":"draft"}"#,
            r#"{"act":"key:a","redacted":true}"#,
            r#"{"act":"key:a","expect":{}}"#,
            r#"{"act":"key:a","act":"key:b"}"#,
            r#"{"act":"key:a\nquit"}"#,
            r#"{"act":"key:a; resize : 65535x65535"}"#,
            r#"{"act":"key:a","name":"\u001b[31m"}"#,
        ] {
            let input = format!(r#"{{"version":1,"steps":[{step}]}}"#);
            assert!(Scenario::parse(&input).is_err(), "{input}");
        }
    }
}
