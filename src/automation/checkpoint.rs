use std::path::PathBuf;
use std::sync::Arc;

use super::AutomationError;

mod excerpt;
mod json;
mod markdown;
pub(crate) use json::semantic_json;
pub(crate) use markdown::semantic_markdown;

/// Evidence sink configured for named checkpoints.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum CheckpointSink {
    /// Write agent-readable Markdown files into this directory.
    Markdown {
        /// Output directory.
        directory: PathBuf,
    },
    /// Write semantic JSON files into this directory.
    Json {
        /// Output directory.
        directory: PathBuf,
    },
    /// Write PNG files into this directory.
    Png {
        /// Output directory.
        directory: PathBuf,
    },
    /// Return an in-memory recording marker without writing a file.
    RecordingMarker,
    /// Compare deterministic PNGs against this baseline directory.
    Baseline {
        /// Baseline directory.
        directory: PathBuf,
        /// Maximum accepted changed-pixel ratio.
        tolerance: f64,
    },
}

/// One artifact produced by a checkpoint.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct CheckpointArtifact {
    /// Sink format.
    pub format: CheckpointFormat,
    /// Encoded bytes, when the sink returns an in-memory artifact.
    pub bytes: Option<Arc<[u8]>>,
    /// Written path, when the sink writes a file.
    pub path: Option<PathBuf>,
    /// Typed baseline result, when applicable.
    pub baseline: Option<CheckpointBaseline>,
}

/// Successful visual-baseline outcome.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum CheckpointBaseline {
    /// No baseline existed and one was created.
    Created,
    /// The capture matched within tolerance.
    Matched {
        /// Changed-pixel ratio.
        ratio: f64,
    },
    /// Update mode accepted and replaced the baseline.
    Updated,
}

/// Closed set of checkpoint artifact formats.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CheckpointFormat {
    /// Markdown report.
    Markdown,
    /// Semantic JSON.
    Json,
    /// PNG image.
    Png,
    /// Recording timeline marker.
    RecordingMarker,
    /// Visual baseline comparison.
    Baseline,
}

/// Evidence committed for one named generation.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Checkpoint {
    /// Checkpoint name.
    pub name: Arc<str>,
    /// Session generation.
    pub generation: u64,
    /// Artifacts in configured sink order.
    pub artifacts: Vec<CheckpointArtifact>,
}

pub(crate) fn validate_checkpoint_support(sinks: &[CheckpointSink]) -> Result<(), AutomationError> {
    for sink in sinks {
        match sink {
            CheckpointSink::Json { .. } if !cfg!(feature = "ui-snapshot-json") => {
                return Err(AutomationError::UnsupportedFormat("semantic JSON"));
            }
            CheckpointSink::Png { .. } | CheckpointSink::Baseline { .. }
                if !cfg!(feature = "ui-snapshot-png") =>
            {
                return Err(AutomationError::UnsupportedFormat("PNG"));
            }
            _ => {}
        }
    }
    Ok(())
}

pub(crate) fn validate_checkpoint_name(name: &str) -> Result<(), AutomationError> {
    if name.is_empty()
        || name == "."
        || name == ".."
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(AutomationError::InvalidCheckpointName(name.to_owned()));
    }
    Ok(())
}
