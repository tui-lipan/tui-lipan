//! Agent-oriented UI snapshots combining rendered frames and semantic widget metadata.

#[cfg(feature = "ui-snapshot-png")]
mod baseline;
mod describe;
mod format;
mod keys;
mod kind;

mod options;
mod recording;
mod request;
mod script;
mod sketch;
mod slot;

use describe::{describe_widgets, key_for_node};

#[cfg(feature = "ui-snapshot-png")]
pub use baseline::{BaselineComparison, BaselineOutcome, SnapshotBaseline};
pub use describe::UiWidgetDesc;
pub use format::UiSnapshot;
pub use kind::UiWidgetKind;
pub use options::{UiSnapshotFileFormat, UiSnapshotFormatOptions, UiSnapshotOptions};
pub use recording::Recording;
pub(crate) use recording::resolve_actions;
pub(crate) use request::{PendingUiSnapshot, UiSnapshotRequest};
pub(crate) use script::{compile_script, execute_step};
#[cfg(test)]
pub(crate) use script::{execute, parse_script};
pub use sketch::Sketch;
pub use slot::UiSnapshotSlot;

use crate::core::node::NodeTree;
use crate::render::capture_render::{
    CaptureInteraction, render_to_captured_frame_with_interaction,
};
use crate::style::Rect;

/// Build a combined visual + semantic UI snapshot from runtime state.
pub(crate) fn build_ui_snapshot(
    tree: &NodeTree,
    viewport: Rect,
    interaction: CaptureInteraction,
    effect_phase: u64,
    screen_background: Option<crate::render::style::Style>,
    options: &UiSnapshotOptions,
) -> UiSnapshot {
    let CaptureInteraction {
        focused, hovered, ..
    } = interaction;
    let frame = render_to_captured_frame_with_interaction(
        tree,
        viewport,
        interaction,
        effect_phase,
        screen_background,
        Vec::new(),
    );
    let widgets = describe_widgets(tree, focused, hovered, options);
    UiSnapshot {
        viewport,
        frame,
        widgets,
        focus_key: key_for_node(tree, focused),
        hover_key: key_for_node(tree, hovered),
    }
}

/// Write a snapshot to disk using the requested format.
pub(crate) fn write_snapshot(
    snapshot: &UiSnapshot,
    path: &std::path::Path,
    format: UiSnapshotFileFormat,
) -> crate::Result<()> {
    let content = match format {
        UiSnapshotFileFormat::Markdown => snapshot.to_markdown().into_bytes(),
        #[cfg(feature = "ui-snapshot-json")]
        UiSnapshotFileFormat::Json => snapshot.to_json_pretty().into_bytes(),
        #[cfg(not(feature = "ui-snapshot-json"))]
        UiSnapshotFileFormat::Json => {
            return Err(std::io::Error::other(
                "JSON snapshots require the `ui-snapshot-json` feature",
            )
            .into());
        }
        #[cfg(feature = "ui-snapshot-png")]
        UiSnapshotFileFormat::Png => snapshot.to_png_default()?,
        #[cfg(not(feature = "ui-snapshot-png"))]
        UiSnapshotFileFormat::Png => {
            return Err(std::io::Error::other(
                "PNG snapshots require the `ui-snapshot-png` feature",
            )
            .into());
        }
    };
    std::fs::write(path, content).map_err(crate::Error::from)
}
