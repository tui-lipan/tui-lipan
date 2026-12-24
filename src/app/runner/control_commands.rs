//! Answering what comes over the live-control channel.

use super::headless::{HeadlessActionHost, automation_error_code};
use super::*;

/// Whether this build answers `inspect` and `trace`.
const CAN_INSPECT: bool = cfg!(all(feature = "devtools", feature = "ui-snapshot-json"));

// The bitmap renderer uses 16 × 32 RGB pixels per cell. Limit each image
// to 96 MiB before allocation. The encoded reply limit alone cannot bound
// memory for a mostly blank image or its subsequent comparison.
const MAX_BITMAP_CELLS: u32 = 65_536;

impl<C: Component> AppRunner<C> {
    /// Answer every queued control request. Returns whether the UI changed.
    #[cfg(unix)]
    pub(super) fn drain_control_requests(&mut self) -> bool {
        let mut dirty = false;
        loop {
            let Some(request) = self.control_queue.pop() else {
                return dirty;
            };
            dirty |= self.handle_control(request);
        }
    }

    /// Run one control command on the UI thread and reply to the client.
    ///
    /// Returns whether the UI changed and needs repainting.
    pub(super) fn handle_control(&mut self, request: control::ControlRequest) -> bool {
        use control::{ControlCommand, ControlReply};

        if request.cancelled.load(std::sync::atomic::Ordering::Acquire) {
            let _ = request.reply.send(ControlReply::Err {
                code: "CANCELLED",
                message: format!("request `{}` was cancelled", request.id),
            });
            return false;
        }
        if std::time::Instant::now() >= request.deadline {
            let _ = request.reply.send(ControlReply::Err {
                code: "DEADLINE_EXCEEDED",
                message: format!("request `{}` expired before execution", request.id),
            });
            return false;
        }
        // A restricted socket never reaches the developer command parser,
        // even for malformed requests or clients that skip negotiation.
        #[cfg(all(unix, feature = "mcp"))]
        if self.mcp.is_some() {
            return self.handle_mcp(request);
        }
        let command = match control::parse_command(&request.command) {
            Ok(command) => command,
            Err(message) => {
                let _ = request.reply.send(ControlReply::Err {
                    code: "MALFORMED_REQUEST",
                    message,
                });
                return false;
            }
        };

        let mut dirty = false;
        let reply = match command {
            ControlCommand::Hello => ControlReply::Ok(
                format!(
                    "{{\"protocol\":1,\"max_request_bytes\":65536,\"max_response_bytes\":16777216,\
                     \"semantic_json\":{},\"png\":{},\"semantic_value_redaction\":true,\
                     \"pixel_redaction\":false,\
                     \"semantic_selectors\":true,\"persistent_operations\":true,\
                     \"inspect\":{},\"trace\":{},\
                     \"controlled_clock\":{}}}",
                    cfg!(feature = "ui-snapshot-json"),
                    cfg!(feature = "ui-snapshot-png"),
                    CAN_INSPECT,
                    CAN_INSPECT,
                    self.core.ctx.env().clock.mode() == crate::automation::ClockMode::Controlled
                )
                .into_bytes(),
            ),
            ControlCommand::Ping => ControlReply::Ok(b"pong".to_vec()),
            ControlCommand::Keys => ControlReply::Ok(self.control_keys().into_bytes()),
            ControlCommand::Quit => {
                self.core.ctx.request_quit();
                ControlReply::Ok(Vec::new())
            }
            #[cfg(all(feature = "devtools", feature = "ui-snapshot-json"))]
            ControlCommand::Inspect(target) => match self.control_inspect(&target) {
                Ok(payload) => ControlReply::Ok(payload),
                Err(message) => ControlReply::Err {
                    code: "TARGET_ERROR",
                    message,
                },
            },
            #[cfg(all(feature = "devtools", feature = "ui-snapshot-json"))]
            ControlCommand::Trace(script) => {
                // Even a script that fails may have changed something first.
                dirty = true;
                match self.control_trace(&script, request.deadline, &request.cancelled) {
                    Ok(payload) => ControlReply::Ok(payload),
                    Err(err) => ControlReply::Err {
                        code: automation_error_code(&err),
                        message: err.to_string(),
                    },
                }
            }
            #[cfg(not(all(feature = "devtools", feature = "ui-snapshot-json")))]
            ControlCommand::Inspect(_) | ControlCommand::Trace(_) => ControlReply::Err {
                code: "UNSUPPORTED",
                message: "inspect and trace need `--features devtools,ui-snapshot-json`".into(),
            },
            ControlCommand::Highlight(target) => match self.control_highlight(target.as_ref()) {
                Ok(message) => {
                    dirty = true;
                    ControlReply::Ok(message.into_bytes())
                }
                Err(err) => ControlReply::Err {
                    code: "TARGET_ERROR",
                    message: err.to_string(),
                },
            },
            ControlCommand::Act(script) => {
                match self.control_act(&script, request.deadline, &request.cancelled) {
                    Ok(payload) => {
                        dirty = true;
                        ControlReply::Ok(payload)
                    }
                    Err(err) => ControlReply::Err {
                        code: automation_error_code(&err),
                        message: err.to_string(),
                    },
                }
            }
            // Check the mounted viewport here, including any preceding resize.
            ControlCommand::Snapshot(control::SnapshotFormat::PngBitmap)
                if {
                    let viewport = self.core.viewport();
                    u32::from(viewport.w) * u32::from(viewport.h) > MAX_BITMAP_CELLS
                } =>
            {
                ControlReply::Err {
                    code: "BITMAP_TOO_LARGE",
                    message: format!(
                        "snapshot png-bitmap supports at most {MAX_BITMAP_CELLS} cells"
                    ),
                }
            }
            ControlCommand::Snapshot(format) => match self.control_snapshot(format) {
                Ok(payload) if payload.len() <= control::MAX_RESPONSE_BYTES => {
                    ControlReply::Ok(payload)
                }
                Ok(payload) => ControlReply::Err {
                    code: "RESPONSE_TOO_LARGE",
                    message: format!(
                        "response is {} bytes; limit is {}",
                        payload.len(),
                        control::MAX_RESPONSE_BYTES
                    ),
                },
                Err(err) => ControlReply::Err {
                    code: "SNAPSHOT_ERROR",
                    message: err.to_string(),
                },
            },
        };

        let _ = request.reply.send(reply);
        dirty
    }

    /// Newline-separated automation IDs currently in the tree.
    ///
    /// This is the client's index of what it can target, the way a browser tool
    /// lists element refs.
    pub(super) fn control_keys(&self) -> String {
        let semantic_tree = self.core.semantic_tree(self.focus.focused);
        let mut ids: Vec<String> = semantic_tree
            .nodes()
            .filter_map(|node| node.automation_id.as_ref().map(|id| id.as_ref().to_owned()))
            .collect();
        ids.sort();
        ids.dedup();
        ids.join("\n")
    }

    /// Run an action script against the live tree.
    pub(super) fn control_act(
        &mut self,
        script: &str,
        deadline: std::time::Instant,
        cancelled: &std::sync::atomic::AtomicBool,
    ) -> std::result::Result<Vec<u8>, crate::automation::AutomationError> {
        let actions = crate::ui_snapshot::compile_script(script)?;
        let mut checkpoint_results = Vec::new();
        for action in &actions {
            if cancelled.load(std::sync::atomic::Ordering::Acquire) {
                return Err(crate::automation::AutomationError::Cancelled);
            }
            if std::time::Instant::now() >= deadline {
                return Err(crate::automation::AutomationError::DeadlineExceeded);
            }
            let bounds = self.core.viewport();
            if let Some(checkpoint) = self.control_action(action, bounds, deadline, cancelled)? {
                for artifact in checkpoint.artifacts {
                    if let Some(path) = artifact.path {
                        checkpoint_results.push(path.display().to_string());
                    } else if let Some(bytes) = artifact.bytes {
                        checkpoint_results.push(String::from_utf8_lossy(&bytes).into_owned());
                    }
                }
            }
        }
        Ok(checkpoint_results.join("\n").into_bytes())
    }

    /// Run one action against the live tree.
    pub(super) fn control_action(
        &mut self,
        action: &crate::automation::AutomationStep,
        bounds: crate::style::Rect,
        deadline: std::time::Instant,
        cancelled: &std::sync::atomic::AtomicBool,
    ) -> std::result::Result<
        Option<crate::automation::Checkpoint>,
        crate::automation::AutomationError,
    > {
        let mut host = HeadlessActionHost {
            runner: self,
            bounds,
            deadline: Some(deadline),
            cancelled: Some(cancelled),
            controlled_operations: false,
        };
        crate::session::execute_operation(&mut host, &action.kind)
    }

    /// Tint a widget, or clear the tint.
    pub(super) fn control_highlight(
        &mut self,
        target: Option<&control::WidgetTarget>,
    ) -> Result<String> {
        let Some(target) = target else {
            self.highlight = None;
            return Ok(String::new());
        };
        let rect = match target {
            control::WidgetTarget::AutomationId(id) => {
                let id = crate::automation::AutomationId::try_new(id.clone()).map_err(|error| {
                    std::io::Error::other(format!("invalid automation ID: {error}"))
                })?;
                self.rect_for_automation_id(&id).ok_or_else(|| {
                    std::io::Error::other(format!(
                        "no widget with automation ID `{}` is currently rendered",
                        id.as_ref()
                    ))
                })?
            }
            control::WidgetTarget::Cell(x, y) => self
                .smallest_rect_at(*x, *y)
                .ok_or_else(|| std::io::Error::other(format!("no widget covers cell {x},{y}")))?,
        };
        self.highlight = Some(rect);
        Ok(format!("{},{} {}x{}", rect.x, rect.y, rect.w, rect.h))
    }

    /// Rect of the smallest widget covering a cell.
    ///
    /// Smallest rather than topmost: an inspector should land on the leaf a user
    /// would say they are pointing at, not the panel that happens to contain it.
    pub(super) fn smallest_rect_at(&self, x: u16, y: u16) -> Option<crate::style::Rect> {
        let (x, y) = (i16::try_from(x).ok()?, i16::try_from(y).ok()?);
        self.core
            .tree
            .iter()
            .map(|node| node.rect)
            .filter(|rect| {
                rect.w > 0
                    && rect.h > 0
                    && x >= rect.x
                    && y >= rect.y
                    && x < rect.x.saturating_add(rect.w as i16)
                    && y < rect.y.saturating_add(rect.h as i16)
            })
            .min_by_key(|rect| u32::from(rect.w) * u32::from(rect.h))
    }

    /// Capture the live UI in the requested format.
    fn control_snapshot(&mut self, format: control::SnapshotFormat) -> Result<Vec<u8>> {
        if let Some(id) = self.core.duplicate_automation_id() {
            return Err(std::io::Error::other(format!("duplicate automation ID `{id}`")).into());
        }
        let _highlight = crate::render::common::push_render_highlight(self.highlight());
        let _animations = self.core.capture_animations();
        let _snapshot = crate::ui_snapshot::build_ui_snapshot(
            &self.core.tree,
            self.core.viewport(),
            self.capture_interaction(),
            self.core.ctx.env().effect_phase.get(),
            self.resolved_screen_background(),
            &crate::ui_snapshot::UiSnapshotOptions::default(),
        );
        let semantics = self.core.semantic_tree(self.focus.focused);

        match format {
            control::SnapshotFormat::Markdown => {
                Ok(crate::automation::semantic_markdown(&semantics))
            }
            control::SnapshotFormat::Json => {
                #[cfg(feature = "ui-snapshot-json")]
                {
                    Ok(crate::automation::semantic_json(&semantics))
                }
                #[cfg(not(feature = "ui-snapshot-json"))]
                {
                    Err(
                        std::io::Error::other("JSON snapshots need `--features ui-snapshot-json`")
                            .into(),
                    )
                }
            }
            control::SnapshotFormat::Png | control::SnapshotFormat::PngBitmap => {
                #[cfg(feature = "ui-snapshot-png")]
                {
                    if format == control::SnapshotFormat::PngBitmap {
                        _snapshot.to_png(&crate::PngOptions {
                            text_renderer: crate::PngTextRenderer::Bitmap,
                            ..Default::default()
                        })
                    } else {
                        _snapshot.to_png_default()
                    }
                }
                #[cfg(not(feature = "ui-snapshot-png"))]
                {
                    Err(
                        std::io::Error::other("PNG snapshots need `--features ui-snapshot-png`")
                            .into(),
                    )
                }
            }
        }
    }
}
