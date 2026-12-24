//! What the Inspect tab knows, as the JSON a control client reads.

use serde_json::{Value, json};

use super::inspect::Inspection;
use super::trace::{InputTrace, StepKind};
use crate::style::Rect;

fn rect(rect: Rect) -> Value {
    json!({ "x": rect.x, "y": rect.y, "w": rect.w, "h": rect.h })
}

fn micros(time: std::time::Duration) -> u64 {
    u64::try_from(time.as_micros()).unwrap_or(u64::MAX)
}

/// `covered_by` is what a click in the middle of the widget reaches instead of it.
pub(crate) fn inspection(
    found: &Inspection,
    covered_by: Option<&str>,
    focus: &[String],
) -> Vec<u8> {
    let mut reply = json!({
        "widget": found.widget(),
        "path": found.path[..=found.depth],
        "automation_id": found.automation_id,
        "bounds": rect(found.bounds),
        "visible": rect(found.visible),
        "clipped_by": found.clipped_by,
        "covered_by": covered_by,
        "overlay": found.overlay.as_ref().map(|overlay| json!({
            "name": overlay.name,
            "blocks_pointer": overlay.blocks_pointer,
            "beneath": overlay.beneath,
        })),
        "focus": focus,
    });
    if let Some(source) = &found.source {
        reply["source"] = json!({
            "file": source.file,
            "line": source.line,
            "column": source.column,
        });
        if let Some(component) = &source.component {
            reply["source"]["component"] = json!(component);
        }
    }
    reply.to_string().into_bytes()
}

/// `finished` says whether every command had answered.
pub(crate) fn trace(trace: &InputTrace, finished: bool) -> Vec<u8> {
    let steps: Vec<_> = trace
        .steps
        .iter()
        .map(|step| {
            let (kind, component) = match &step.kind {
                StepKind::Dispatch => ("dispatch", None),
                StepKind::Command(name) => ("command", Some(name.as_ref())),
                StepKind::Update(name) => ("update", Some(name.as_ref())),
                StepKind::Layout => ("layout", None),
                StepKind::Paint => ("paint", None),
            };
            json!({
                "step": kind,
                "component": component,
                "at_us": micros(step.at),
                "took_us": micros(step.took),
                "count": step.count,
            })
        })
        .collect();
    json!({
        "event": trace.event,
        "target": trace.target,
        "handler": trace.handler,
        "total_us": micros(trace.total()),
        "in_commands_us": micros(trace.waited()),
        "steps": steps,
        "truncated": trace.truncated,
        "finished": finished,
    })
    .to_string()
    .into_bytes()
}
