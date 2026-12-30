//! A copy stays with the pane the user dropped on. Its response is a single
//! input packet, never a request for the pane to read data from the host.
use std::sync::Arc;

use super::{Pane, Presentation};
use crate::dnd::{
    DataTarget, DirectDrop, DragPosition, DropOperation, ProgramCommand, TEXT_PLAIN,
    TEXT_PLAIN_UTF8, TaggedEvent, TerminalEvent, URI_LIST, file_uri_path, parse_uri_list,
};

// Also cap the raw stream, before converting URIs and encoding the pane packet.
const MAX_BYTES: usize = 16 * 1024;

#[derive(Default)]
pub(super) struct Drops {
    mimes: Vec<Arc<str>>,
    over: Option<Recipient>,
    pending: Option<Transfer>,
    // Already queued chunks after a refusal still belong to this transfer.
    consume_data: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Recipient {
    Outer,
    Pane(u64),
}

struct Transfer {
    namespace: u64,
    client: Option<u32>,
    target: DataTarget,
    files: bool,
    position: DragPosition,
    data: Vec<u8>,
    revoked: bool,
}

impl Transfer {
    fn payload(self) -> Option<DirectDrop> {
        let position = self.position;
        let text = String::from_utf8(self.data).ok()?;
        if self.files {
            let paths = parse_uri_list(text.as_bytes())
                .iter()
                .map(|uri| file_uri_path(uri))
                .collect::<Option<Vec<_>>>()?;
            Some(DirectDrop::Files { position, paths })
        } else {
            Some(DirectDrop::Text { position, text })
        }
    }
}

fn hit(panes: &[Pane], at: DragPosition) -> Option<(&Pane, DragPosition)> {
    // Composed panes already exclude host overlays, scrollback, selection
    // and overlapping later siblings. Check consent *after* finding the top one.
    let pane = panes.iter().rev().find(|pane| {
        let clip = pane.placement.clip;
        let x = i64::from(at.pixel_x) - i64::from(clip.x);
        let y = i64::from(at.pixel_y) - i64::from(clip.y);
        (0..i64::from(clip.width)).contains(&x) && (0..i64::from(clip.height)).contains(&y)
    })?;
    let p = pane.placement;
    if !pane.route.drag_and_drop
        || !pane.frame.accepts_direct_drops()
        || u32::try_from(at.pixel_x).ok()?.checked_div(p.cell.width)? != at.cell_x
        || u32::try_from(at.pixel_y).ok()?.checked_div(p.cell.height)? != at.cell_y
    {
        return None;
    }
    let pixel_x = at.pixel_x.checked_sub(p.origin.x)?;
    let pixel_y = at.pixel_y.checked_sub(p.origin.y)?;
    Some((
        pane,
        DragPosition {
            cell_x: u32::try_from(pixel_x).ok()? / p.cell.width,
            cell_y: u32::try_from(pixel_y).ok()? / p.cell.height,
            pixel_x,
            pixel_y,
        },
    ))
}

fn leave(panes: &[Pane], recipient: Option<Recipient>) {
    if let Some(Recipient::Pane(id)) = recipient
        && let Some(pane) = panes.iter().find(|p| p.namespace == id)
    {
        pane.route.leave_drop();
    }
}

fn finish(ok: bool) -> ProgramCommand {
    ProgramCommand::FinishDrop {
        operation: if ok {
            DropOperation::Copy
        } else {
            DropOperation::None
        },
    }
}

impl Drops {
    pub(super) fn revoke(&mut self, namespace: u64) {
        if let Some(transfer) = &mut self.pending
            && transfer.namespace == namespace
        {
            transfer.revoked = true;
        }
    }

    // None while reading more data, or when the host already ended the transfer.
    fn receive(&mut self, panes: &[Pane], event: TaggedEvent) -> Option<bool> {
        let mut pending = self.pending.take()?;
        let Some(pane) = panes.iter().find(|p| p.namespace == pending.namespace) else {
            return Some(false);
        };
        let TerminalEvent::Data {
            target,
            bytes,
            end,
            remote,
            kind,
        } = event.event
        else {
            pane.route.leave_drop();
            return None;
        };
        if pending.client != event.client_id
            || pending.target != target
            || remote
            || kind.is_some()
            || bytes.len() > MAX_BYTES - pending.data.len()
            || pending.revoked
            || !pane.route.drag_and_drop
            || !pane.frame.accepts_direct_drops()
        {
            pane.route.leave_drop();
            return Some(false);
        }
        pending.data.extend_from_slice(&bytes);
        if !end {
            self.pending = Some(pending);
            return None;
        }
        let sent = pending
            .payload()
            .is_some_and(|drop| pane.route.send_drop(drop));
        if !sent {
            pane.route.leave_drop();
        }
        Some(sent)
    }

    fn offered_type(&self) -> Option<(&'static str, usize)> {
        [URI_LIST, TEXT_PLAIN_UTF8, TEXT_PLAIN]
            .into_iter()
            .find_map(|mime| {
                self.mimes
                    .iter()
                    .position(|m| m.eq_ignore_ascii_case(mime))
                    .map(|i| (mime, i))
            })
    }
}

impl Presentation {
    /// Let the root handle all other targets, including their usual protocol.
    pub(crate) fn route_drop(
        &mut self,
        mut event: TaggedEvent,
        mut reply: impl FnMut(ProgramCommand),
        mut outer: impl FnMut(TaggedEvent),
    ) {
        let panes = &self.panes.visible;
        let drops = &mut self.panes.drops;
        if drops.over.is_none()
            && !drops.consume_data
            && !panes.iter().any(|p| p.route.drag_and_drop)
        {
            return outer(event);
        }
        let client = event.client_id;
        let (position, operations, dropping) = match &mut event.event {
            TerminalEvent::DragOver {
                position,
                operations,
                mimes,
            } => {
                if let Some(mimes) = mimes {
                    drops.mimes.clone_from(mimes);
                }
                (*position, *operations, false)
            }
            TerminalEvent::Drop {
                position,
                operations,
                mimes,
            } => {
                drops.mimes.clone_from(mimes);
                (*position, *operations, true)
            }
            TerminalEvent::DragLeave => {
                drops.mimes.clear();
                let over = drops.over.take();
                leave(panes, over);
                if !matches!(over, Some(Recipient::Pane(_))) {
                    outer(event);
                }
                return;
            }
            TerminalEvent::Data { .. } | TerminalEvent::DataError { .. } if drops.consume_data => {
                if let Some(result) = drops.receive(panes, event) {
                    reply(finish(result));
                }
                return;
            }
            _ => return outer(event),
        };
        // A new drag supersedes a drop the host has abandoned.
        if let Some(pending) = drops.pending.take() {
            leave(panes, Some(Recipient::Pane(pending.namespace)));
        }
        drops.consume_data = false;
        let previous = drops.over.take();
        // Preserve the outer app's own offers, e.g. moving a workspace between windows.
        let hit = drops.offered_type().and_then(|(mime, index)| {
            hit(panes, position).map(|(pane, local)| (pane, local, mime, index))
        });
        let recipient = hit.map_or(Recipient::Outer, |(p, ..)| Recipient::Pane(p.namespace));
        if previous != Some(recipient) {
            leave(panes, previous);
            if previous == Some(Recipient::Outer) {
                outer(TaggedEvent {
                    client_id: client,
                    event: TerminalEvent::DragLeave,
                });
            }
        }
        if !dropping {
            drops.over = Some(recipient);
        }
        let Some((pane, position, mime, index)) = hit else {
            if matches!(previous, Some(Recipient::Pane(_)))
                && let TerminalEvent::DragOver { mimes, .. } = &mut event.event
            {
                // The host sends types once. Re-enter the outer app with a full offer.
                *mimes = Some(drops.mimes.clone());
                reply(ProgramCommand::DropStatus {
                    operation: DropOperation::None,
                    mimes: None,
                });
            }
            if dropping {
                drops.mimes.clear();
            }
            return outer(event);
        };
        let allowed = operations.copy
            && !pane.dirty
            && pane.route.can_drop(previous == Some(recipient) && dropping);
        let files = mime == URI_LIST;
        if dropping {
            drops.mimes.clear();
            drops.consume_data = true;
            if !allowed {
                pane.route.leave_drop();
                return reply(finish(false));
            }
            let target = DataTarget::Mime {
                index: index as u32 + 1,
            };
            drops.pending = Some(Transfer {
                namespace: pane.namespace,
                client,
                target,
                files,
                position,
                data: Vec::new(),
                revoked: false,
            });
            reply(ProgramCommand::RequestData(target));
        } else {
            let accepted = allowed && pane.route.send_drop(DirectDrop::Over { position, files });
            if !accepted {
                pane.route.leave_drop();
            }
            reply(ProgramCommand::DropStatus {
                operation: if accepted {
                    DropOperation::Copy
                } else {
                    DropOperation::None
                },
                // Request the exact spelling from the platform's offer.
                mimes: accepted.then(|| vec![drops.mimes[index].clone()]),
            });
        }
    }
}
