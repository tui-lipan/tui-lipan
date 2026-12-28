//! Wire protocol types, framing and flood detection for embedded extensions.

use std::io::{self, BufRead};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tui_lipan::automation::AutomationId;

use crate::view::{Event, Node};

pub(crate) const PROTOCOL_VERSION: u32 = 1;
pub(crate) const MAX_LINE_BYTES: usize = 1024 * 1024;
pub(crate) const MAX_STDERR_LINE_BYTES: usize = 2048;

/// Errors returned synchronously by [`crate::embed::ExtensionProcess`].
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum EmbedError {
    /// Spawning the child process failed.
    #[error("failed to spawn extension process: {0}")]
    Spawn(#[from] io::Error),
    /// The bounded outgoing queue to the child process is full.
    #[error("extension outgoing queue is full")]
    QueueFull,
    /// The extension process has already exited or been shut down.
    #[error("extension process has exited")]
    Closed,
    /// Serializing an outgoing JSON message failed.
    #[error("failed to serialize outgoing message: {0}")]
    Serialize(#[from] serde_json::Error),
}

/// Handshake payload sent once to an extension immediately after spawn.
#[derive(Debug, Clone, PartialEq)]
pub struct Init {
    /// Host application name.
    pub host: String,
    /// Host application version.
    pub host_version: String,
    /// Arbitrary JSON settings passed to the extension.
    pub settings: Value,
}

/// Validated view tree for one surface along with the last processed event sequence number.
#[derive(Debug, Clone, PartialEq)]
pub struct SurfaceView {
    pub(crate) root: Node,
    pub(crate) ack: u64,
}

/// Opaque UI event produced by a remote surface to send back to its extension.
#[derive(Debug, Clone, PartialEq)]
pub struct SurfaceEvent {
    pub(crate) surface: Arc<str>,
    pub(crate) seq: u64,
    pub(crate) event: Event,
}

impl SurfaceEvent {
    /// Whether a button was pressed, rather than a value edited. A host whose main input should keep
    /// the keyboard can take focus back here.
    pub fn is_press(&self) -> bool {
        matches!(self.event, Event::Press { .. })
    }
}

/// Messages sent from the host application to an extension process.
#[derive(Debug, Clone)]
pub enum HostMessage {
    /// UI interaction event emitted by a mounted surface.
    View(SurfaceEvent),
    /// Application-specific JSON message.
    Message {
        /// Message name.
        name: String,
        /// JSON payload.
        data: Value,
    },
}

/// Events emitted by an extension process on background threads.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum ProcessEvent {
    /// The extension completed the `init`/`ready` handshake.
    Ready,
    /// A surface view was created, updated, or (`None`) removed.
    View {
        /// Target surface name.
        surface: Arc<str>,
        /// Validated view tree, or `None` to remove the surface.
        view: Option<Arc<SurfaceView>>,
    },
    /// Application-specific JSON message from the extension.
    Message {
        /// Message name.
        name: String,
        /// JSON payload.
        data: Value,
    },
    /// One line read from the extension's stderr, truncated to 2 KiB.
    Stderr(String),
    /// The extension terminated. Delivered exactly once and always last.
    Exited {
        /// `None` on clean exit or host drop; `Some` on crash, protocol error, timeout or flood.
        error: Option<String>,
    },
}

#[derive(Serialize)]
struct WireInit<'a> {
    op: &'static str,
    protocol: u32,
    host: WireHost<'a>,
    settings: &'a Value,
}

#[derive(Serialize)]
struct WireHost<'a> {
    name: &'a str,
    version: &'a str,
}

#[derive(Serialize)]
struct WireEvent<'a> {
    op: &'static str,
    surface: &'a str,
    seq: u64,
    #[serde(flatten)]
    event: &'a Event,
}

#[derive(Serialize)]
struct WireMessage<'a> {
    op: &'static str,
    name: &'a str,
    data: &'a Value,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
pub(crate) enum IncomingWire {
    Ready {
        protocol: u32,
    },
    View {
        surface: Arc<str>,
        #[serde(default)]
        ack: u64,
        root: Option<Node>,
    },
    Message {
        name: String,
        #[serde(default)]
        data: Value,
    },
}

pub(crate) fn encode_init(init: &Init) -> Result<Vec<u8>, EmbedError> {
    let wire = WireInit {
        op: "init",
        protocol: PROTOCOL_VERSION,
        host: WireHost {
            name: &init.host,
            version: &init.host_version,
        },
        settings: &init.settings,
    };
    encode_line(&wire)
}

pub(crate) fn encode_host_message(message: &HostMessage) -> Result<Vec<u8>, EmbedError> {
    match message {
        HostMessage::View(ev) => encode_line(&WireEvent {
            op: "event",
            surface: &ev.surface,
            seq: ev.seq,
            event: &ev.event,
        }),
        HostMessage::Message { name, data } => encode_line(&WireMessage {
            op: "message",
            name,
            data,
        }),
    }
}

fn encode_line(value: &impl Serialize) -> Result<Vec<u8>, EmbedError> {
    let mut bytes = serde_json::to_vec(value)?;
    bytes.push(b'\n');
    Ok(bytes)
}

pub(crate) fn parse_incoming(line: &[u8]) -> Result<IncomingWire, String> {
    let message: IncomingWire =
        serde_json::from_slice(line).map_err(|err| format!("invalid protocol message: {err}"))?;
    if let IncomingWire::View { surface, root, .. } = &message {
        AutomationId::try_new(surface.clone())
            .map_err(|err| format!("invalid surface ID {surface:?}: {err}"))?;
        if let Some(root) = root {
            root.validate_for_surface(Some(surface))
                .map_err(|err| format!("invalid view for surface {surface:?}: {err}"))?;
        }
    }
    Ok(message)
}

pub(crate) enum LineRead {
    Line(Vec<u8>),
    Eof,
    TooLong,
}

/// Read one `\n`-terminated line up to `max_bytes` (inclusive of `\n`).
pub(crate) fn read_bounded_line(
    reader: &mut impl BufRead,
    max_bytes: usize,
) -> io::Result<LineRead> {
    let mut line = Vec::new();
    let mut total = 0usize;
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return Ok(if total == 0 {
                LineRead::Eof
            } else {
                LineRead::Line(line)
            });
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            let chunk_len = pos + 1;
            if total + chunk_len > max_bytes {
                reader.consume(chunk_len);
                return Ok(LineRead::TooLong);
            }
            line.extend_from_slice(&available[..chunk_len]);
            reader.consume(chunk_len);
            return Ok(LineRead::Line(line));
        }
        let chunk_len = available.len();
        if total + chunk_len >= max_bytes {
            reader.consume(chunk_len);
            return Ok(LineRead::TooLong);
        }
        line.extend_from_slice(available);
        total += chunk_len;
        reader.consume(chunk_len);
    }
}

/// Read one line from stderr, keeping at most `max_bytes` and discarding any remainder.
pub(crate) fn read_truncated_stderr_line(
    reader: &mut impl BufRead,
    max_bytes: usize,
) -> io::Result<Option<String>> {
    let mut kept = Vec::new();
    let mut saw_any = false;
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            if !saw_any {
                return Ok(None);
            }
            break;
        }
        saw_any = true;
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            let take = pos.min(max_bytes.saturating_sub(kept.len()));
            kept.extend_from_slice(&available[..take]);
            reader.consume(pos + 1);
            break;
        }
        let take = available.len().min(max_bytes.saturating_sub(kept.len()));
        kept.extend_from_slice(&available[..take]);
        let len = available.len();
        reader.consume(len);
    }
    if kept.last() == Some(&b'\r') {
        kept.pop();
    }
    let mut text = String::from_utf8_lossy(&kept).into_owned();
    if text.len() > max_bytes {
        let mut end = max_bytes;
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    Ok(Some(text))
}

/// Detects sustained message rates exceeding `max_per_sec` across `window`, and a burst that uses the
/// whole window's allowance at once.
pub(crate) struct RateLimiter {
    bucket_duration: Duration,
    bucket_limit: usize,
    required_buckets: usize,
    bucket_start: Instant,
    bucket_count: usize,
    streak: usize,
}

impl RateLimiter {
    pub(crate) fn new(max_per_sec: usize, window: Duration, now: Instant) -> Self {
        let required_buckets = 5usize;
        let bucket_duration = (window / required_buckets as u32).max(Duration::from_millis(1));
        let bucket_limit = ((max_per_sec as f64) * bucket_duration.as_secs_f64()).ceil() as usize;
        Self {
            bucket_duration,
            bucket_limit: bucket_limit.max(1),
            required_buckets,
            bucket_start: now,
            bucket_count: 0,
            streak: 0,
        }
    }

    /// Record one message at `now`. Returns `true` when the sustained flood threshold is breached.
    pub(crate) fn record(&mut self, now: Instant) -> bool {
        let elapsed = now.saturating_duration_since(self.bucket_start);
        if elapsed >= self.bucket_duration {
            let steps = (elapsed.as_nanos() / self.bucket_duration.as_nanos()) as usize;
            if self.bucket_count > self.bucket_limit {
                self.streak += 1;
            } else {
                self.streak = 0;
            }
            if steps > 1 {
                self.streak = 0;
            }
            self.bucket_start += self
                .bucket_duration
                .saturating_mul(steps.min(u32::MAX as usize) as u32);
            self.bucket_count = 0;
        }
        self.bucket_count += 1;
        self.streak >= self.required_buckets
            || self.bucket_count > self.bucket_limit * self.required_buckets
    }
}
