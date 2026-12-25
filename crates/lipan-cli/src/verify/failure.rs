//! Explain a failed run with what is safe to share: automation IDs, roles, states
//! and geometry. Names, values, typed text and app arguments stay out, because a
//! public label can still repeat what a user typed.
use std::cmp::Reverse;
use std::ffi::{OsStr, OsString};
use std::fmt::Write;

use serde_json::{Value, json};
use tui_lipan::AutomationId;

use super::Launch;
use super::scenario::{Operation, Step};
use super::selector::{actions, children, find, focused, is_selector, similar, waits_for};
use super::session::{Fault, Session};

const HIDDEN: &str = "(hidden)";
const MAX_TARGETS: usize = 4;
const MAX_MATCHES: usize = 3;
const MAX_PARENTS: usize = 3;
/// On each side of the target.
const MAX_NEIGHBORS: usize = 2;
const MAX_IDS: usize = 8;
const MAX_ERROR: usize = 1000;
const MAX_LABEL: usize = 160;

/// A failure before the first step or after the last one.
pub(super) fn outside_steps(kind: &str, error: &str) -> Value {
    json!({"version": 1, "kind": kind, "error": cut(error, MAX_ERROR)})
}

/// Explain why `step` failed. `seen` is the snapshot that an assertion checked.
/// Any other failure takes one now, if the app still answers.
pub(super) fn at_step(
    app: &mut Session,
    number: usize,
    step: &Step,
    error: String,
    seen: Option<Value>,
    visual: Option<&Value>,
) -> (String, Value) {
    let (operation, default_kind) = match &step.operation {
        Operation::Act(_) => ("act", "action"),
        Operation::Expect(_) => ("expect", "assertion"),
        Operation::Screenshot(_) => ("screenshot", "screenshot"),
    };
    let fault = if seen.is_some() { None } else { app.fault() };
    let code = match fault {
        Some(Fault::Refused(code)) => Some(code),
        _ => None,
    };
    app.hurry();
    let ui = seen.or_else(|| match fault {
        Some(Fault::Lost) => None,
        _ => app.snapshot().ok(),
    });
    let exit = if ui.is_none() && matches!(app.fault(), Some(Fault::Lost)) {
        app.exited()
    } else {
        None
    };
    let (kind, error) = match exit {
        Some(status) => (
            "exited",
            format!("the app exited before this step finished ({status})"),
        ),
        None if ui.is_none()
            && (fault == Some(Fault::Lost) || code == Some("DEADLINE_EXCEEDED")) =>
        {
            ("unresponsive", error)
        }
        None => (default_kind, error),
    };

    let mut failure = outside_steps(kind, &error);
    if let Some(code) = code {
        failure["code"] = code.into();
    }
    if let Some(id) = app.duplicate_id() {
        failure["duplicate_ids"] = json!([id]);
    }
    failure["step"] = number.into();
    failure["name"] = step.name.as_str().into();
    failure["operation"] = operation.into();
    if let Some(visual) = visual {
        failure["visual"] = visual.clone();
    }
    let wanted = match &step.operation {
        Operation::Act(script) => targets(script),
        Operation::Expect(expect) => {
            failure["expect"] = outline(expect);
            let id = expect["id"].as_str().unwrap_or_default();
            vec![Target {
                action: "expect".into(),
                selector: format!("#{id}"),
            }]
        }
        Operation::Screenshot(_) => Vec::new(),
    };
    let root = ui.as_ref().map(|ui| &ui["root"]);
    let mut found: Vec<_> = wanted
        .iter()
        .map(|target| (target, root.map(|root| find(root, &target.selector))))
        .collect();
    // The app does not say which action failed. Start with the likely ones.
    found.sort_by_key(|(target, matches)| {
        Reverse(
            matches
                .as_ref()
                .is_some_and(|found| suspect(code, target, found)),
        )
    });
    omitted(&mut failure, "targets_omitted", found.len(), MAX_TARGETS);
    failure["targets"] = found
        .iter()
        .take(MAX_TARGETS)
        .map(|(target, matches)| {
            let mut report = describe(root, target, matches.as_deref());
            if let Some([chain]) = matches.as_deref()
                && let Some(id) = chain.last().and_then(|node| node["automation_id"].as_str())
                && app.supports("inspect")
                && let Ok(answer) = app.query(&format!("inspect #{id}"))
            {
                report["devtools"] = devtools(&answer);
            }
            report
        })
        .collect();
    if let (Some(ui), Some(root)) = (&ui, root) {
        failure["screen"] = json!({"w": ui["viewport"]["w"], "h": ui["viewport"]["h"]});
        failure["focused"] = focused(root).map(details).into();
        if code == Some("DUPLICATE_AUTOMATION_ID") {
            failure["duplicate_ids"] = duplicates(root).into();
        }
    }
    (error, failure)
}

/// Count what a limit leaves out, if anything.
fn omitted(report: &mut Value, key: &str, total: usize, kept: usize) {
    if total > kept {
        report[key] = (total - kept).into();
    }
}

struct Target {
    action: String,
    selector: String,
}

/// The widgets a script points at, following the grammar in
/// `src/ui_snapshot/script.rs`. Typed text is never a target.
fn targets(script: &str) -> Vec<Target> {
    let mut found = Vec::new();
    for (verb, arg) in actions(script) {
        let mut label = verb.to_owned();
        let ends = match verb {
            "click" | "rclick" | "mclick" | "hover" => vec![arg.to_owned()],
            "focus" if matches!(arg, "next" | "prev") => continue,
            "focus" if is_selector(arg) && arg != "focused" => vec![arg.to_owned()],
            "focus" => vec![format!("#{arg}")],
            "drag" => match arg.split_once('>') {
                Some((from, to)) => vec![from.to_owned(), to.to_owned()],
                None => continue,
            },
            "scroll" => match arg.rsplit_once(',') {
                Some((target, _)) => vec![target.to_owned()],
                None => continue,
            },
            "wait-for" => {
                let Some((predicate, selector)) = waits_for(arg) else {
                    continue;
                };
                // What follows the equals sign can be private.
                let predicate = predicate.split('=').next().unwrap_or_default().trim();
                if matches!(
                    predicate,
                    "exists"
                        | "missing"
                        | "in-view"
                        | "focused"
                        | "enabled"
                        | "disabled"
                        | "selected"
                        | "value"
                        | "text"
                        | "count"
                ) {
                    label = format!("{verb}:{predicate}");
                }
                vec![selector.to_owned()]
            }
            _ => continue,
        };
        for selector in ends {
            // Scripts accept repeated hashes before an ID.
            let selector = match selector.trim().strip_prefix('#') {
                Some(id) => format!("#{}", id.trim().trim_start_matches('#')),
                None => selector.trim().to_owned(),
            };
            found.push(Target {
                action: label.clone(),
                selector,
            });
        }
    }
    found
}

/// The selector without words that may repeat what is on the screen.
fn public_selector(selector: &str) -> String {
    let cell = |text: &str| {
        let numbers = text.split_once(',');
        numbers.is_some_and(|(x, y)| {
            x.trim().parse::<u16>().is_ok() && y.trim().parse::<u16>().is_ok()
        })
    };
    if let Some(id) = selector.strip_prefix('#') {
        if AutomationId::try_new(id.to_owned()).is_ok() {
            return selector.into();
        }
        return format!("#{HIDDEN}");
    }
    if let Some(role) = selector.strip_prefix('@') {
        let (role, name) = match role.split_once('=') {
            Some((role, _)) => (role, format!("={HIDDEN}")),
            None => (role, String::new()),
        };
        if role.len() <= 20 && role.bytes().all(|b| b.is_ascii_lowercase() || b == b'-') {
            return format!("@{role}{name}");
        }
    } else if selector.starts_with("text~") {
        return format!("text~{HIDDEN}");
    } else if cell(selector.strip_prefix("cell:").unwrap_or(selector)) {
        return selector.into();
    }
    HIDDEN.into()
}

fn outline(expect: &Value) -> Value {
    let mut expect = expect.clone();
    for key in ["value", "text_contains"] {
        if let Some(text) = expect.get_mut(key) {
            *text = HIDDEN.into();
        }
    }
    expect["id"] = cut(expect["id"].as_str().unwrap_or_default(), MAX_LABEL).into();
    expect
}

fn suspect(code: Option<&str>, target: &Target, found: &[Vec<&Value>]) -> bool {
    let any = |key: &str| {
        let mut nodes = found.iter().filter_map(|chain| chain.last());
        nodes.any(|node| node[key] == false)
    };
    match code {
        Some("NO_MATCH") => found.is_empty(),
        Some("AMBIGUOUS_MATCH" | "DUPLICATE_AUTOMATION_ID") => found.len() > 1,
        Some("NOT_IN_VIEW") => any("in_view"),
        Some("NOT_ACTIONABLE") => any("actionable"),
        Some("DEADLINE_EXCEEDED") => target.action.starts_with("wait-for"),
        _ => false,
    }
}

fn describe(root: Option<&Value>, target: &Target, found: Option<&[Vec<&Value>]>) -> Value {
    let selector = public_selector(&target.selector);
    let mut report = json!({"selector": selector, "action": target.action, "matches": null});
    // A cell belongs to no one control in the semantic tree.
    let (Some(root), Some(found), true) = (root, found, is_selector(&target.selector)) else {
        return report;
    };
    report["matches"] = found.len().into();
    let nodes = found.iter().take(MAX_MATCHES).filter_map(|chain| {
        let (node, parents) = chain.split_last()?;
        let mut node = details(node);
        if found.len() == 1 {
            surround(&mut node, parents, chain);
        } else {
            let mut ids = parents.iter().rev().map(|parent| &parent["automation_id"]);
            node["parent_id"] = ids.find(|id| !id.is_null()).cloned().into();
        }
        Some(node)
    });
    report["nodes"] = nodes.collect();
    if found.is_empty() {
        let mut ids = similar(root, &target.selector);
        ids.truncate(MAX_IDS);
        report["ids"] = ids.into();
    }
    report
}

/// Identity, geometry and state of a control. Everything textual is left out.
fn details(node: &Value) -> Value {
    let mut kept = outline_node(node);
    for key in ["enabled", "focused", "in_view", "actionable"] {
        kept[key] = node[key].clone();
    }
    for key in [
        "covered",
        "read_only",
        "busy",
        "modal",
        "invalid",
        "overlay_order",
        "truncated",
    ] {
        if !node[key].is_null() && node[key] != false && node[key] != json!([]) {
            kept[key] = node[key].clone();
        }
    }
    if let Some(sensitivity) = node["value"]["sensitivity"].as_str() {
        kept["sensitivity"] = sensitivity.into();
    }
    kept
}

/// Leaves out an absent ID and a clip that changes nothing.
fn outline_node(node: &Value) -> Value {
    let mut kept = json!({"role": node["role"], "bounds": node["bounds"]});
    if !node["automation_id"].is_null() {
        kept["automation_id"] = node["automation_id"].clone();
    }
    if node["clipped_bounds"] != node["bounds"] {
        kept["clipped_bounds"] = node["clipped_bounds"].clone();
    }
    kept
}

/// Add the containers, nearest first, and the controls that share its space.
fn surround(report: &mut Value, parents: &[&Value], chain: &[&Value]) {
    // A wrapper that only repeats the size of its content explains nothing.
    let telling: Vec<_> = (0..parents.len())
        .rev()
        .filter(|depth| {
            let (node, inner) = (chain[*depth], chain[depth + 1]);
            !node["automation_id"].is_null() || node["bounds"] != inner["bounds"]
        })
        .collect();
    let nearest = telling.iter().take(MAX_PARENTS);
    report["parents"] = nearest.map(|depth| outline_node(chain[*depth])).collect();
    omitted(report, "parents_omitted", telling.len(), MAX_PARENTS);
    let shared = (0..parents.len())
        .rev()
        .find(|depth| children(chain[*depth]).len() > 1);
    let Some(depth) = shared else {
        return;
    };
    let siblings = children(chain[depth]);
    let own = siblings
        .iter()
        .position(|node| std::ptr::eq(node, chain[depth + 1]))
        .unwrap_or_default();
    let start = own.saturating_sub(MAX_NEIGHBORS);
    let end = siblings.len().min(own + MAX_NEIGHBORS + 1);
    report["neighbors"] = (start..end)
        .filter(|index| *index != own)
        .map(|index| outline_node(&siblings[index]))
        .collect();
    omitted(report, "neighbors_omitted", siblings.len(), end - start);
}

fn ids(root: &Value) -> Vec<&str> {
    let mut ids = Vec::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        ids.extend(node["automation_id"].as_str());
        stack.extend(children(node));
    }
    ids.sort_unstable();
    ids
}

fn duplicates(root: &Value) -> Vec<String> {
    let ids = ids(root);
    let mut repeated: Vec<_> = ids
        .windows(2)
        .filter(|pair| pair[0] == pair[1])
        .map(|pair| pair[0].to_owned())
        .collect();
    repeated.dedup();
    repeated.truncate(MAX_IDS);
    repeated
}

/// What only DevTools knows. Widget labels end in a quoted key, which apps often
/// derive from their data.
fn devtools(answer: &Value) -> Value {
    let label = |value: &Value| {
        let kind = value.as_str()?.split(" \"").next()?;
        Some(cut(kind, MAX_LABEL))
    };
    let mut kept = json!({});
    for key in ["widget", "clipped_by", "covered_by"] {
        if let Some(label) = label(&answer[key]) {
            kept[key] = label.into();
        }
    }
    let source = &answer["source"];
    if let Some(file) = source["file"].as_str() {
        kept["source"] = json!({"file": cut(file, MAX_LABEL)});
        for key in ["line", "column"] {
            if source[key].is_u64() {
                kept["source"][key] = source[key].clone();
            }
        }
        if let Some(component) = label(&source["component"]) {
            kept["source"]["component"] = component.into();
        }
    }
    kept
}

fn cut(text: &str, limit: usize) -> String {
    match text.char_indices().nth(limit) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.into(),
    }
}

/// A command that runs the same steps at `viewport` in the debugger, which stops
/// at the failure and exits with an error. App arguments may hold secrets, so the
/// report only says that they are missing.
pub(super) fn reproduce(
    launch: &Launch,
    baseline_dir: Option<&OsStr>,
    viewport: &str,
    kind: &str,
) -> Value {
    let (cargo, mut omitted) = cargo_options(launch.cargo);
    if !launch.args.is_empty() {
        omitted.push("app arguments");
    }
    // The end of stderr usually names the panic.
    let input = match kind {
        "exited" => "printf '%s\\n' continue log",
        _ => "echo continue",
    };
    let command = || {
        let mut command = format!(
            "{input} | lipan debug --scenario {} --viewport {viewport}",
            quote(launch.file.as_os_str())?
        );
        if let Some(dir) = baseline_dir {
            command += &format!(" --baseline-dir {}", quote(dir)?);
        }
        for option in &cargo {
            command += &format!(" {}", quote(OsStr::new(option))?);
        }
        Some(command)
    };
    json!({"command": command(), "omitted": omitted})
}

/// Keep the options that select what to build. Others, such as `--config`, can
/// hold credentials.
fn cargo_options(args: &[OsString]) -> (Vec<String>, Vec<&'static str>) {
    const SWITCHES: [&str; 5] = [
        "--release",
        "-r",
        "--all-features",
        "--no-default-features",
        "--offline",
    ];
    const VALUES: [&str; 9] = [
        "--example",
        "--bin",
        "--package",
        "-p",
        "--features",
        "-F",
        "--profile",
        "--target",
        "--manifest-path",
    ];
    // The debugger adds the snapshot features itself.
    const AUTOMATIC: [&str; 3] = [
        "tui-lipan/dev-reload",
        "tui-lipan/ui-snapshot-json",
        "tui-lipan/ui-snapshot-png",
    ];
    let mut kept = Vec::new();
    let mut complete = true;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let arg = arg.to_str().unwrap_or_default();
        if SWITCHES.contains(&arg) {
            kept.push(arg.to_owned());
            continue;
        }
        let short = arg.get(..2).filter(|flag| matches!(*flag, "-p" | "-F"));
        let (flag, value) = match (arg.split_once('='), short) {
            (_, Some(flag)) if arg.len() > 2 => (flag, Some(arg[2..].trim_start_matches('='))),
            (Some((flag, value)), _) => (flag, Some(value)),
            _ => (arg, None),
        };
        if !VALUES.contains(&flag) {
            complete = false;
            continue;
        }
        let value = value.or_else(|| args.next().and_then(|value| value.to_str()));
        match value {
            Some(value) if AUTOMATIC.contains(&value) => {}
            // A package can be named by a URL with a token in it.
            Some(value) if !value.contains("://") => kept.extend([flag.into(), value.into()]),
            _ => complete = false,
        }
    }
    let omitted = if complete {
        vec![]
    } else {
        vec!["other Cargo options"]
    };
    (kept, omitted)
}

/// Quote for a POSIX shell. There is no readable spelling of other bytes.
fn quote(word: &OsStr) -> Option<String> {
    let word = word
        .to_str()
        .filter(|word| !word.contains(char::is_control))?;
    let plain = |c: char| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c);
    if !word.is_empty() && word.chars().all(plain) {
        return Some(word.into());
    }
    Some(format!("'{}'", word.replace('\'', r"'\''")))
}

/// The report as indented lines, without the error that comes before them.
pub(crate) fn text(failure: &Value) -> String {
    let mut out = String::new();
    let mut line = |label: &str, text: String| {
        let text = text.replace(char::is_control, "");
        let _ = writeln!(out, "    {label:<9} {text}");
    };
    let list = |value: &Value| -> Vec<Value> { value.as_array().cloned().unwrap_or_default() };
    let screen = size(&failure["screen"]);
    if failure["screen"].is_object() && failure["viewport"] != screen.as_str() {
        line("Screen", format!("{screen} after a resize"));
    }
    for target in list(&failure["targets"]) {
        let selector = target["selector"].as_str().unwrap_or_default();
        let action = match target["action"].as_str().unwrap_or_default() {
            "expect" => String::new(),
            action => format!("{action} "),
        };
        let nodes = list(&target["nodes"]);
        match (target["matches"].as_u64(), nodes.as_slice()) {
            (Some(0), _) => {
                let ids: Vec<_> = list(&target["ids"]);
                let ids: Vec<_> = ids.iter().filter_map(Value::as_str).collect();
                let hint = match ids.as_slice() {
                    [] => "No control has an automation ID".into(),
                    ids => format!("IDs on screen: {}", ids.join(" ")),
                };
                line(
                    "Target",
                    format!("{action}{selector} is not on screen. {hint}"),
                );
            }
            (Some(1), [node]) => {
                line("Target", format!("{action}{selector} is {}", show(node)));
                for (label, key) in [("inside", "parents"), ("beside", "neighbors")] {
                    let around: Vec<_> = list(&node[key]).iter().take(3).map(show).collect();
                    if !around.is_empty() {
                        line("", format!("{label} {}", around.join(" · ")));
                    }
                }
            }
            (Some(count), nodes) => {
                line(
                    "Target",
                    format!("{action}{selector} matches {count} controls"),
                );
                nodes.iter().for_each(|node| line("", show(node)));
            }
            (None, _) => line("Target", format!("{action}{selector}")),
        }
        for (label, key) in [("clipped by", "clipped_by"), ("covered by", "covered_by")] {
            if let Some(found) = target["devtools"][key].as_str() {
                line("", format!("{label} {found}"));
            }
        }
        let source = &target["devtools"]["source"];
        if let Some(file) = source["file"].as_str() {
            let numbers = ["line", "column"]
                .iter()
                .filter_map(|key| source[*key].as_u64());
            let place = numbers.fold(file.to_owned(), |all, number| format!("{all}:{number}"));
            line("", format!("built at {place}"));
        }
    }
    let duplicates = list(&failure["duplicate_ids"]);
    if !duplicates.is_empty() {
        let ids: Vec<_> = duplicates.iter().filter_map(Value::as_str).collect();
        line("Repeated", format!("#{}", ids.join(" #")));
    }
    if failure["screen"].is_object() {
        let focused = &failure["focused"];
        let shown = |target: &Value| {
            let nodes = target["nodes"].as_array();
            nodes.is_some_and(|nodes| nodes.iter().any(|node| show(node) == show(focused)))
        };
        if focused.is_null() {
            line("Focus", "nothing".into());
        } else if !list(&failure["targets"]).iter().any(shown) {
            line("Focus", show(focused));
        }
    }
    let reproduce = &failure["reproduce"];
    let Some(command) = reproduce["command"].as_str() else {
        line(
            "Reproduce",
            "No command, because a path has unprintable characters".into(),
        );
        return out;
    };
    line("Reproduce", command.into());
    let omitted = list(&reproduce["omitted"]);
    if !omitted.is_empty() {
        let omitted: Vec<_> = omitted.iter().filter_map(Value::as_str).collect();
        line(
            "",
            format!("Add your {} to this command", omitted.join(" and ")),
        );
    }
    out
}

fn size(rect: &Value) -> String {
    format!("{}x{}", rect["w"], rect["h"])
}

/// One control, like `text-box #draft 43,2 24x3 focused`.
fn show(node: &Value) -> String {
    let place = |rect: &Value| format!("{},{} {}", rect["x"], rect["y"], size(rect));
    let mut text = node["role"].as_str().unwrap_or("unknown").replace('_', "-");
    if let Some(id) = node["automation_id"].as_str() {
        text += &format!(" #{id}");
    }
    text += &format!(" {}", place(&node["bounds"]));
    if node["in_view"] == false {
        text += " out of view";
    } else if node["clipped_bounds"].is_object() {
        text += &format!(" clipped to {}", place(&node["clipped_bounds"]));
    }
    if node["covered"] == true {
        text += " covered";
    }
    if node["enabled"] == false {
        text += " disabled";
    }
    if node["focused"] == true {
        text += " focused";
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(role: &str, id: Option<&str>, children: Vec<Value>) -> Value {
        let bounds = json!({"x": 0, "y": 0, "w": children.len() + 1, "h": 1});
        json!({
            "automation_id": id,
            "role": role,
            "name": "hunter2",
            "description": "hunter2",
            "value": {"text": "hunter2", "sensitivity": "public"},
            "text": {"lines": [{"text": "hunter2"}]},
            "enabled": true,
            "focused": id == Some("draft"),
            "in_view": true,
            "actionable": true,
            "truncated": [],
            "bounds": bounds,
            "clipped_bounds": bounds,
            "children": children,
        })
    }

    #[test]
    fn reports_name_targets_but_never_typed_or_compared_text() {
        let script = "type:hunter2 #hunter2; key:h; click:#a; focus:b; drag:@row=hunter2>cell:2,3; \
                      scroll:text~hunter2,down; wait-for:value=hunter2,#c,50; click:#hunter2!; \
                      drag:#a>text~x>#hunter2; click:hunter2; nope:hunter2; hover:@hunter2; focus:next";
        let found: Vec<_> = targets(script)
            .iter()
            .map(|target| format!("{} {}", target.action, public_selector(&target.selector)))
            .collect();
        assert_eq!(
            found,
            [
                "click #a",
                "focus #b",
                "drag @row=(hidden)",
                "drag cell:2,3",
                "scroll text~(hidden)",
                "wait-for:value #c",
                "click #(hidden)",
                "drag #a",
                "drag text~(hidden)",
                "click (hidden)",
                "hover (hidden)",
            ]
        );
        let expect =
            json!({"id": "a", "min_width": 4, "value": "hunter2", "text_contains": "hunter2"});
        let expect = outline(&expect);
        assert_eq!(expect["min_width"], 4);
        assert!(!expect.to_string().contains("hunter2"), "{expect}");
        let answer = json!({
            "widget": "Row \"hunter2\"",
            "path": ["App", "Row \"hunter2\""],
            "covered_by": "Modal \"hunter2\"",
            "clipped_by": null,
            "source": {"file": "src/main.rs", "line": 4, "column": 9, "component": "App", "new": "hunter2"},
        });
        assert_eq!(
            devtools(&answer),
            json!({
                "widget": "Row",
                "covered_by": "Modal",
                "source": {"file": "src/main.rs", "line": 4, "column": 9, "component": "App"},
            })
        );
    }

    #[test]
    fn a_target_keeps_its_surroundings_within_limits() {
        let mut row: Vec<_> = (0..50).map(|_| node("button", None, vec![])).collect();
        row[25] = node("text_box", Some("draft"), vec![]);
        let mut root = node("group", Some("row"), row);
        for _ in 0..20 {
            root = node("group", Some("outer"), vec![root]);
        }
        let look = |selector: &str| {
            let target = Target {
                action: "click".into(),
                selector: selector.into(),
            };
            describe(Some(&root), &target, Some(&find(&root, selector)))
        };
        let draft = look("#draft");
        let node = &draft["nodes"][0];
        assert_eq!(node["parents"][0]["automation_id"], "row");
        assert_eq!(node["parents"].as_array().unwrap().len(), MAX_PARENTS);
        assert_eq!(node["parents_omitted"], 18);
        assert_eq!(node["neighbors"].as_array().unwrap().len(), 4);
        assert_eq!(node["neighbors_omitted"], 45);

        assert!(node.get("covered").is_none() && !show(node).contains("covered"));

        let buttons = look("@button=hunter2");
        assert_eq!(buttons["matches"], 49);
        assert_eq!(buttons["nodes"].as_array().unwrap().len(), MAX_MATCHES);
        assert_eq!(buttons["nodes"][0]["parent_id"], "row");
        assert_eq!(look("#darft")["ids"][0], "#draft");
        assert_eq!(duplicates(&root), ["outer"]);
        for report in [draft, buttons] {
            assert!(!report.to_string().contains("hunter2"), "{report}");
        }
    }

    #[test]
    fn a_refused_click_says_that_its_target_is_covered() {
        let mut save = node("button", Some("save"), vec![]);
        save["covered"] = true.into();
        save["actionable"] = false.into();
        save["clipped_bounds"]["h"] = 0.into();
        let root = node("group", None, vec![save]);
        let target = Target {
            action: "click".into(),
            selector: "#save".into(),
        };
        let found = find(&root, "#save");
        assert!(suspect(Some("NOT_ACTIONABLE"), &target, &found));
        let report = describe(Some(&root), &target, Some(&found));
        let save = &report["nodes"][0];
        assert_eq!(save["covered"], true);
        assert_eq!(
            show(save),
            "button #save 0,0 1x1 clipped to 0,0 1x0 covered"
        );
    }

    #[test]
    fn the_command_is_quoted_and_repeats_only_build_selection() {
        let words = |list: &[&str]| list.iter().map(OsString::from).collect::<Vec<_>>();
        let reproduce = |file: &str, cargo: &[&str], app: &[&str]| {
            let launch = Launch {
                exe: "app".as_ref(),
                args: &words(app),
                cargo: &words(cargo),
                file: file.as_ref(),
            };
            reproduce(&launch, Some(OsStr::new("a b")), "80x24", "assertion")
        };
        let report = reproduce(
            "it's $(x).yaml",
            &[
                "-pdemo",
                "--bin=my app",
                "--config",
                "env.TOKEN=\"hunter2\"",
                "--features",
                "tui-lipan/dev-reload",
                "-F",
                "ui/devtools",
                "--release",
            ],
            &["--token=hunter2"],
        );
        assert_eq!(
            report["command"],
            r"echo continue | lipan debug --scenario 'it'\''s $(x).yaml' --viewport 80x24 --baseline-dir 'a b' -p demo --bin 'my app' -F ui/devtools --release"
        );
        assert_eq!(
            report["omitted"],
            json!(["other Cargo options", "app arguments"])
        );
        assert!(!report.to_string().contains("hunter2"));
        let url = reproduce("a", &["-p", "git+https://hunter2@host/x"], &[]);
        assert!(!url.to_string().contains("hunter2"), "{url}");
        assert!(reproduce("a\u{1b}[2J", &[], &[])["command"].is_null());
    }
}
