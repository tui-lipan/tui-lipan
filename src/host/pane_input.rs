//! Reverse half of the local pane connection. The PTY keeps
//! keyboard shortcuts, terminal focus, paste and session ownership.
use std::io::{self, Write};

use serde::{Deserialize, Serialize};

use super::{HostEvent, HostPointerKind, ScrollDelta};
#[cfg(unix)]
use super::{HostPointer, HostScroll, Preedit};
use crate::core::event::{KeyMods, MouseButton};
use crate::dnd::DirectDrop;

const MAX_TEXT: usize = 4096;
const MAX_MESSAGE: usize = 16 * 1024;

/// One desktop event accepted by a connected native pane.
///
/// A multiplexer queues these on the connection that supplied the displayed
/// frame. A worker sends them in order using [`write_to`](Self::write_to).
pub struct PaneInput(Packet);

#[cfg(feature = "terminal")]
#[derive(Default)]
pub(super) struct Route {
    pub(super) visible: std::cell::Cell<bool>,
    pub(super) hovering: std::cell::Cell<bool>,
    pub(super) drag_over: std::cell::Cell<bool>,
    pub(super) composing: std::cell::Cell<bool>,
    pub(super) grab: std::cell::Cell<Option<MouseButton>>,
}

#[derive(Serialize, Deserialize)]
enum Packet {
    Pointer(Location, Action, bool),
    Scroll(Location, bool, f64, f64),
    Leave,
    Preedit(String, Option<(usize, usize)>),
    Commit(String),
    Files(Vec<std::path::PathBuf>),
    Direct(DirectDrop),
    Focus(u64, u64),
    Activate(u64, u64),
}

#[derive(Serialize, Deserialize)]
enum Action {
    Down(u8),
    Up(u8),
    Drag(u8),
    Move,
}

#[derive(Serialize, Deserialize)]
struct Location {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    text_hit: Option<super::TextHit>,
    col: u16,
    row: u16,
    sub: Option<(u16, u16)>,
    mods: [bool; 6],
}

impl Location {
    #[cfg(feature = "terminal")]
    fn new(col: u16, row: u16, sub: Option<(u16, u16)>, mods: KeyMods) -> Self {
        Self {
            col,
            row,
            sub,
            text_hit: None,
            mods: [
                mods.ctrl,
                mods.alt,
                mods.shift,
                mods.super_key,
                mods.hyper,
                mods.meta,
            ],
        }
    }

    fn modifiers(&self) -> KeyMods {
        let [ctrl, alt, shift, super_key, hyper, meta] = self.mods;
        KeyMods {
            ctrl,
            alt,
            shift,
            super_key,
            hyper,
            meta,
        }
    }
}

fn valid_text(text: &str) -> bool {
    text.len() <= MAX_TEXT && !text.chars().any(char::is_control)
}

fn valid_files(paths: &[std::path::PathBuf]) -> bool {
    !paths.is_empty()
        && paths.len() <= 64
        && paths
            .iter()
            .all(|p| p.is_absolute() && p.to_str().is_some_and(valid_text))
}

fn valid_drop(event: &DirectDrop) -> bool {
    let (position, valid) = match event {
        DirectDrop::Leave => return true,
        DirectDrop::Over { position, .. } => (position, true),
        DirectDrop::Text { position, text } => (
            position,
            !text.is_empty()
                && text.len() <= MAX_MESSAGE
                && text
                    .chars()
                    .all(|c| !c.is_control() || matches!(c, '\r' | '\n' | '\t')),
        ),
        DirectDrop::Files { position, paths } => (position, valid_files(paths)),
    };
    valid
        && position.cell_x <= u32::from(u16::MAX)
        && position.cell_y <= u32::from(u16::MAX)
        && position.pixel_x >= 0
        && position.pixel_y >= 0
}

fn valid_scroll(x: f64, y: f64) -> bool {
    x.abs() <= 65535.0 && y.abs() <= 65535.0
}

fn valid_composition(text: &str, cursor: Option<(usize, usize)>) -> bool {
    valid_text(text)
        && cursor.is_none_or(|(a, b)| text.is_char_boundary(a) && text.is_char_boundary(b))
}

impl PaneInput {
    #[cfg(feature = "terminal")]
    pub(crate) fn from_event(event: HostEvent) -> Option<Self> {
        // An app closes the connection on a button it does not know, so the others reach it as
        // terminal input instead.
        fn button(b: MouseButton) -> Option<u8> {
            match b {
                MouseButton::Left => Some(0),
                MouseButton::Right => Some(1),
                MouseButton::Middle => Some(2),
                _ => None,
            }
        }
        let packet = match event {
            HostEvent::Pointer(p) => {
                let action = match p.kind {
                    HostPointerKind::Down(b) => Action::Down(button(b)?),
                    HostPointerKind::Up(b) => Action::Up(button(b)?),
                    HostPointerKind::Drag(b) => Action::Drag(button(b)?),
                    HostPointerKind::Moved => Action::Move,
                    _ => return None,
                };
                let mut location = Location::new(p.column, p.row, p.sub_cell, p.modifiers);
                location.text_hit = p.text_hit;
                Packet::Pointer(location, action, p.outside)
            }
            HostEvent::SemanticAction(action) => {
                let generation = action.pane_generation?;
                let target = action.target.raw();
                match action.kind {
                    super::HostSemanticActionKind::Focus => Packet::Focus(generation, target),
                    super::HostSemanticActionKind::Activate => Packet::Activate(generation, target),
                    _ => return None,
                }
            }
            HostEvent::FilesDropped(paths) if valid_files(&paths) => Packet::Files(paths),
            HostEvent::DirectDrop(drop) if valid_drop(&drop) => Packet::Direct(drop),
            HostEvent::PointerLeft => Packet::Leave,
            HostEvent::Scroll(s) => {
                let (pixels, x, y) = match s.delta {
                    ScrollDelta::Pixels { x, y } => (true, x, y),
                    ScrollDelta::Notches { x, y } => (false, x, y),
                };
                if !valid_scroll(x, y) {
                    return None;
                }
                Packet::Scroll(
                    Location::new(s.column, s.row, s.sub_cell, s.modifiers),
                    pixels,
                    x,
                    y,
                )
            }
            HostEvent::Preedit(p) if valid_composition(&p.text, p.cursor) => {
                Packet::Preedit(p.text, p.cursor)
            }
            HostEvent::Text(t) if valid_text(&t) => Packet::Commit(t),
            _ => return None,
        };
        if matches!(
            packet,
            Packet::Files(_) | Packet::Direct(DirectDrop::Files { .. } | DirectDrop::Text { .. })
        ) && serde_json::to_vec(&packet).ok()?.len() > MAX_MESSAGE
        {
            return None;
        }
        Some(Self(packet))
    }

    /// Pointer modifiers for button, motion and scroll reports. A host can
    /// apply its focus-follows-mouse policy without inspecting wire bytes.
    pub fn pointer_modifiers(&self) -> Option<KeyMods> {
        match &self.0 {
            Packet::Pointer(location, ..) | Packet::Scroll(location, ..) => {
                Some(location.modifiers())
            }
            _ => None,
        }
    }

    /// Accessibility requests must go only to the connection whose frame
    /// provided the target, even when typing goes to multiple panes.
    pub fn is_accessibility_action(&self) -> bool {
        matches!(self.0, Packet::Focus(..) | Packet::Activate(..))
    }

    /// A press, scroll, accessibility action, committed text or completed
    /// drop answers the pane's attention mark. Motion, release and
    /// composition alone do not.
    pub fn is_activation(&self) -> bool {
        matches!(
            self.0,
            Packet::Pointer(_, Action::Down(_), _) | Packet::Scroll(..) | Packet::Commit(_)
        ) || self.is_drop()
            || self.is_accessibility_action()
    }

    /// Whether this packet delivers a completed drop to exactly one recipient.
    /// Hosts can distinguish it from typing, drag previews and pointer activation.
    pub fn is_drop(&self) -> bool {
        matches!(
            self.0,
            Packet::Files(_) | Packet::Direct(DirectDrop::Files { .. } | DirectDrop::Text { .. })
        )
    }

    /// Write one length-prefixed message. Close the connection on any error.
    pub fn write_to(&self, mut writer: impl Write) -> io::Result<()> {
        let bytes = serde_json::to_vec(&self.0)?;
        if bytes.len() > MAX_MESSAGE {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        writer.write_all(&(bytes.len() as u16).to_le_bytes())?;
        writer.write_all(&bytes)
    }

    #[cfg(unix)]
    pub(crate) fn read_from(mut reader: impl io::Read) -> io::Result<HostEvent> {
        fn button(index: u8) -> io::Result<MouseButton> {
            match index {
                0 => Ok(MouseButton::Left),
                1 => Ok(MouseButton::Right),
                2 => Ok(MouseButton::Middle),
                _ => Err(io::ErrorKind::InvalidData.into()),
            }
        }
        let mut size = [0; 2];
        reader.read_exact(&mut size)?;
        let len = usize::from(u16::from_le_bytes(size));
        if len > MAX_MESSAGE {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut bytes = vec![0; len];
        reader.read_exact(&mut bytes)?;
        Ok(match serde_json::from_slice(&bytes)? {
            Packet::Pointer(l, action, outside) => {
                let kind = match action {
                    Action::Down(i) => HostPointerKind::Down(button(i)?),
                    Action::Up(i) => HostPointerKind::Up(button(i)?),
                    Action::Drag(i) => HostPointerKind::Drag(button(i)?),
                    Action::Move => HostPointerKind::Moved,
                };
                let mut p = HostPointer::new(kind, l.col, l.row);
                p.modifiers = l.modifiers();
                p.sub_cell = l.sub;
                p.text_hit = l.text_hit;
                p.outside = outside;
                HostEvent::Pointer(p)
            }
            Packet::Scroll(l, pixels, x, y) if valid_scroll(x, y) => {
                let delta = if pixels {
                    ScrollDelta::Pixels { x, y }
                } else {
                    ScrollDelta::Notches { x, y }
                };
                let mut s = HostScroll::new(delta, l.col, l.row);
                s.modifiers = l.modifiers();
                s.sub_cell = l.sub;
                HostEvent::Scroll(s)
            }
            packet @ (Packet::Focus(generation, id) | Packet::Activate(generation, id)) => {
                HostEvent::SemanticAction(super::HostSemanticAction {
                    target: crate::automation::SemanticNodeId::from_pane(id),
                    kind: if matches!(packet, Packet::Focus(..)) {
                        super::HostSemanticActionKind::Focus
                    } else {
                        super::HostSemanticActionKind::Activate
                    },
                    pane_generation: Some(generation),
                })
            }
            Packet::Leave => HostEvent::PointerLeft,
            Packet::Direct(drop) if valid_drop(&drop) => HostEvent::DirectDrop(drop),
            Packet::Preedit(t, c) if valid_composition(&t, c) => {
                HostEvent::Preedit(Preedit::new(t, c))
            }
            Packet::Commit(t) if valid_text(&t) => HostEvent::Text(t),
            Packet::Files(paths) if valid_files(&paths) => HostEvent::FilesDropped(paths),
            _ => return Err(io::ErrorKind::InvalidData.into()),
        })
    }
}
