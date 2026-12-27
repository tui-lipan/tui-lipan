//! Conservative diagnostics for confident mistakes inside `rsx!`.
//!
//! Unfinished edits (unclosed nodes, trailing partial words, empty values) and
//! unknown or third-party custom widgets are left quiet to avoid false positives.

use super::catalog::{Catalog, ChildAcceptance};
use super::position;
use super::scan::{self, ParsedChild, ParsedNode};
use serde_json::{Value, json};
use std::ops::Range;

const SEVERITY_ERROR: u8 = 1;

pub fn collect(text: &str, catalog: &Catalog) -> Vec<Value> {
    let is_node =
        |qualifier: Option<&str>, name: &str| catalog.resolve_node(qualifier, name).is_some();
    let nodes = scan::parse_nodes(text, &is_node);
    let mut diagnostics = Vec::new();
    for node in &nodes {
        diagnose_node(text, node, catalog, &mut diagnostics);
    }
    diagnostics
}

fn diagnose_node(text: &str, parsed: &ParsedNode<'_>, catalog: &Catalog, out: &mut Vec<Value>) {
    // 1. `child:` / `children:` are unconditionally rejected by `rsx!` for every node.
    for prop in &parsed.properties {
        if matches!(prop.name, "child" | "children") {
            push(
                out,
                text,
                &prop.range,
                "disallowed-child-prop",
                format!("don't use `{}:` in rsx! - add children directly", prop.name),
            );
        }
    }

    // Remaining checks apply only to known built-in nodes using bare or `tui_lipan` paths.
    if !scan::is_builtin_path(parsed.qualifier) {
        return;
    }
    let Some(spec) = catalog.node(parsed.name).filter(|node| node.is_builtin()) else {
        return;
    };

    // 2. Non-Element companion at the root of `rsx!`.
    if parsed.is_root && !spec.element {
        push(
            out,
            text,
            &parsed.name_range,
            "non-element-root",
            format!(
                "`{}` does not convert into `Element` and cannot be the root of `rsx!`",
                parsed.name
            ),
        );
    }

    // 3. Missing required constructor key on a closed, non-incomplete node.
    if parsed.closed
        && !parsed.incomplete
        && let Some(required_key) = spec.key.as_deref()
        && !parsed
            .properties
            .iter()
            .any(|prop| prop.name == required_key)
    {
        push(
            out,
            text,
            &parsed.name_range,
            "missing-constructor-key",
            format!("`{}` requires `{required_key}: ...` property", parsed.name),
        );
    }

    // 4. Unsupported `key:` on non-Element companions and unknown properties on built-ins.
    for prop in &parsed.properties {
        if matches!(prop.name, "child" | "children") {
            continue;
        }
        if prop.name == "key" && catalog.is_no_key_type(parsed.name) {
            push(
                out,
                text,
                &prop.range,
                "unsupported-key",
                format!("`key:` is not supported for `{}`", parsed.name),
            );
            continue;
        }
        if !spec.accepts_property(prop.name) {
            let suggestion = spec
                .suggest_property(prop.name)
                .map(|best| format!(" (did you mean `{best}`?)"))
                .unwrap_or_default();
            push(
                out,
                text,
                &prop.range,
                "unknown-property",
                format!(
                    "unknown property `{}` on `{}`{suggestion}",
                    prop.name, parsed.name
                ),
            );
        }
    }

    // 5. Child rules from `UiChildren`.
    match &spec.children {
        ChildAcceptance::Unknown => {}
        ChildAcceptance::None => {
            // Only flag direct children (and direct `for`/`if` blocks) so a disallowed
            // control-flow block doesn't duplicate diagnostics for every child inside it.
            if let Some(direct) = parsed.child_groups.first() {
                for child in direct {
                    let range = match child {
                        ParsedChild::Node { range, .. } | ParsedChild::ControlFlow { range } => {
                            range
                        }
                    };
                    push(
                        out,
                        text,
                        range,
                        "unexpected-child",
                        format!("`{}` does not accept children in `rsx!`", parsed.name),
                    );
                }
            }
        }
        ChildAcceptance::Typed {
            child: expected,
            multiple,
        } => {
            for group in &parsed.child_groups {
                let mut node_count = 0usize;
                for child in group {
                    let ParsedChild::Node {
                        name: child_name,
                        qualifier,
                        range,
                    } = child
                    else {
                        continue;
                    };
                    node_count += 1;
                    if !*multiple && node_count > 1 {
                        push(
                            out,
                            text,
                            range,
                            "too-many-children",
                            format!(
                                "`{}` accepts only one child; group siblings in a stack such as `VStack`",
                                parsed.name
                            ),
                        );
                    }
                    if !scan::is_builtin_path(*qualifier) {
                        continue;
                    }
                    let Some(child_spec) = catalog.node(child_name).filter(|n| n.is_builtin())
                    else {
                        continue;
                    };
                    let compatible = if expected == "Element" {
                        child_spec.element
                    } else {
                        *child_name == expected.as_str()
                    };
                    if !compatible {
                        push(
                            out,
                            text,
                            range,
                            "invalid-child-type",
                            format!(
                                "`{}` expects `{expected}` children, not `{child_name}`",
                                parsed.name
                            ),
                        );
                    }
                }
            }
        }
    }
}

fn push(out: &mut Vec<Value>, text: &str, range: &Range<usize>, code: &str, message: String) {
    out.push(json!({
        "range": position::range(text, range),
        "severity": SEVERITY_ERROR,
        "code": code,
        "source": "lipan",
        "message": message,
    }));
}
