//! One data-control connection per operation. Copy keeps that connection on
//! an owner thread until the last seat cancels or the compositor disconnects.

use std::{
    fs::File,
    io::{Read, Write},
    os::fd::AsFd,
    path::PathBuf,
};

use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle, delegate_noop, event_created_child,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_registry::WlRegistry, wl_seat::WlSeat},
};
use wayland_protocols::ext::data_control::v1::client::{
    ext_data_control_device_v1 as ext_device,
    ext_data_control_manager_v1::ExtDataControlManagerV1 as Ext,
    ext_data_control_offer_v1 as ext_offer, ext_data_control_source_v1 as ext_source,
};
use wayland_protocols_wlr::data_control::v1::client::{
    zwlr_data_control_device_v1 as wlr_device,
    zwlr_data_control_manager_v1::ZwlrDataControlManagerV1 as Wlr,
    zwlr_data_control_offer_v1 as wlr_offer, zwlr_data_control_source_v1 as wlr_source,
};

use super::Result;
use crate::dnd::{file_uri, file_uri_path, parse_uri_list};

const URI: &str = "text/uri-list";
const TEXT: &[&str] = &[
    "text/plain;charset=utf-8",
    "UTF8_STRING",
    "text/plain",
    "STRING",
    "TEXT",
];
#[cfg(feature = "clipboard-images")]
const PNG: &str = "image/png";

pub(super) struct Clipboard {
    connection: Connection,
    queue: EventQueue<State>,
    state: State,
}

#[derive(Default)]
struct State {
    devices: Vec<Seat>,
    // The protocol sends MIME events immediately before each selection.
    pending: Vec<String>,
    payload: Option<Payload>,
}

struct Payload {
    formats: Vec<&'static str>,
    bytes: Vec<u8>,
}

struct Seat {
    device: Device,
    active: bool,
    has_primary: bool,
    regular: Option<Selection>,
    primary: Option<Selection>,
}

enum Device {
    Ext(Ext, ext_device::ExtDataControlDeviceV1),
    Wlr(Wlr, wlr_device::ZwlrDataControlDeviceV1),
}

struct Selection {
    offer: Offer,
    formats: Vec<String>,
}

enum Offer {
    Ext(ext_offer::ExtDataControlOfferV1),
    Wlr(wlr_offer::ZwlrDataControlOfferV1),
}

impl Clipboard {
    pub(super) fn connect() -> Result<Self> {
        let connection = Connection::connect_to_env()?;
        let (globals, mut queue) = registry_queue_init(&connection)?;
        let qh = queue.handle();
        let mut state = State::default();
        let seats = globals.contents().with_list(|globals| {
            globals
                .iter()
                .filter(|global| global.interface == WlSeat::interface().name)
                .map(|global| global.name)
                .collect::<Vec<_>>()
        });
        for name in seats {
            let seat = globals.registry().bind(name, 1, &qh, ());
            let index = state.devices.len();
            let device = if let Ok(manager) = globals.bind::<Ext, _, _>(&qh, 1..=1, ()) {
                let device = manager.get_data_device(&seat, &qh, index);
                Device::Ext(manager, device)
            } else {
                let manager = globals.bind::<Wlr, _, _>(&qh, 1..=2, ())?;
                let device = manager.get_data_device(&seat, &qh, index);
                Device::Wlr(manager, device)
            };
            state.devices.push(Seat {
                device,
                active: true,
                has_primary: false,
                regular: None,
                primary: None,
            });
        }
        queue.roundtrip(&mut state)?;
        if !state.devices.iter().any(|s| s.active) {
            return Err("no Wayland seat".into());
        }
        Ok(Self {
            connection,
            queue,
            state,
        })
    }

    fn selection(&self, primary: bool) -> Option<&Selection> {
        let seat = self.state.devices.iter().find(|seat| seat.active)?;
        if primary {
            seat.primary.as_ref()
        } else {
            seat.regular.as_ref()
        }
    }

    fn receive(
        &self,
        primary: bool,
        mime: fn(&[String]) -> Option<&str>,
    ) -> Result<Option<Vec<u8>>> {
        let Some(selection) = self.selection(primary) else {
            return Ok(None);
        };
        let Some(format) = mime(&selection.formats) else {
            return Ok(None);
        };
        let (mut reader, writer) = std::io::pipe()?;
        match &selection.offer {
            Offer::Ext(offer) => offer.receive(format.to_owned(), writer.as_fd()),
            Offer::Wlr(offer) => offer.receive(format.to_owned(), writer.as_fd()),
        }
        drop(writer);
        self.queue.flush()?;
        // Keep the connection alive until the source closes the pipe.
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes)?;
        Ok(Some(bytes))
    }

    fn copy(mut self, primary: bool, formats: Vec<&'static str>, bytes: Vec<u8>) -> Result<()> {
        let qh = self.queue.handle();
        for (index, seat) in self.state.devices.iter_mut().enumerate() {
            if !seat.active {
                continue;
            }
            if primary && !seat.has_primary {
                return Err("primary selection unsupported".into());
            }
            macro_rules! publish {
                ($manager:ident, $device:ident) => {{
                    let source = $manager.create_data_source(&qh, index);
                    for &format in &formats {
                        source.offer(format.to_owned());
                    }
                    if primary {
                        $device.set_primary_selection(Some(&source));
                    } else {
                        $device.set_selection(Some(&source));
                    }
                }};
            }
            match &seat.device {
                Device::Ext(manager, device) => publish!(manager, device),
                Device::Wlr(manager, device) => publish!(manager, device),
            }
        }
        self.state.payload = Some(Payload { formats, bytes });
        // Confirm ownership before returning. Dispatch requests only in the
        // worker so a slow reader cannot block the UI during copy.
        self.connection.roundtrip()?;
        std::thread::Builder::new()
            .name("clipboard-owner".into())
            .spawn(move || {
                while self.state.devices.iter().any(|s| s.active) {
                    if self.queue.blocking_dispatch(&mut self.state).is_err() {
                        break;
                    }
                }
            })?;
        Ok(())
    }

    pub(super) fn text(&self, primary: bool) -> Result<Option<String>> {
        Ok(self
            .receive(primary, text_format)?
            .map(String::from_utf8)
            .transpose()?)
    }

    pub(super) fn set_text(self, text: &str, primary: bool) -> Result<()> {
        self.copy(primary, TEXT.to_vec(), text.as_bytes().to_vec())
    }

    pub(super) fn files(&self) -> Result<Vec<PathBuf>> {
        let Some(bytes) =
            self.receive(false, |types| types.iter().any(|t| t == URI).then_some(URI))?
        else {
            return Ok(Vec::new());
        };
        Ok(parse_uri_list(&bytes)
            .iter()
            .filter_map(|uri| file_uri_path(uri))
            .collect())
    }

    pub(super) fn set_files(self, paths: &[PathBuf]) -> Result<()> {
        let uris: Vec<_> = paths
            .iter()
            .filter_map(|path| file_uri(&path.canonicalize().ok()?))
            .collect();
        if uris.is_empty() {
            return Err("no valid file paths".into());
        }
        // As with arboard, allow plain text clients to paste the same URI list.
        let mut formats = vec![URI];
        formats.extend_from_slice(TEXT);
        self.copy(false, formats, uris.join("\n").into_bytes())
    }

    #[cfg(feature = "clipboard-images")]
    pub(super) fn png(&self) -> Result<Option<Vec<u8>>> {
        let png = self.receive(false, png_format)?;
        if png.as_ref().is_some_and(Vec::is_empty) {
            return Err("received an empty PNG".into());
        }
        Ok(png)
    }

    #[cfg(feature = "clipboard-images")]
    pub(super) fn has_png(&self) -> bool {
        self.selection(false)
            .is_some_and(|s| png_format(&s.formats).is_some())
    }

    #[cfg(feature = "clipboard-images")]
    pub(super) fn set_png(self, bytes: Vec<u8>) -> Result<()> {
        self.copy(false, vec![PNG], bytes)
    }
}

#[cfg(feature = "clipboard-images")]
fn png_format(types: &[String]) -> Option<&str> {
    types.iter().any(|t| t == PNG).then_some(PNG)
}

// Preserve wl-clipboard's text selection priority and script/markup fallbacks.
fn text_format(types: &[String]) -> Option<&str> {
    TEXT[..2]
        .iter()
        .copied()
        .find(|&mime| types.iter().any(|t| t == mime))
        .or_else(|| {
            types.iter().map(String::as_str).find(|mime| {
                mime.starts_with("text/")
                    || TEXT.contains(mime)
                    || mime.contains("json")
                    || ["script", "xml", "yaml", "csv", "ini"]
                        .iter()
                        .any(|suffix| mime.ends_with(suffix))
            })
        })
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: <WlRegistry as Proxy>::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
delegate_noop!(State: ignore WlSeat);
delegate_noop!(State: ignore Ext);
delegate_noop!(State: ignore Wlr);

// Both protocols have the same events. WLR version 1 omits primary selection.
macro_rules! data_control {
    ($variant:ident, $device:ident, $d:ident, $offer:ident, $o:ident, $source:ident, $s:ident) => {
        impl Dispatch<$device::$d, usize> for State {
            event_created_child!(State, $device::$d, [
                $device::EVT_DATA_OFFER_OPCODE => ($offer::$o, ())
            ]);
            fn event(
                state: &mut Self,
                device: &$device::$d,
                event: $device::Event,
                &index: &usize,
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                use $device::Event;
                let seat = &mut state.devices[index];
                let (slot, offer) = match event {
                    Event::Selection { id } => (&mut seat.regular, id),
                    Event::PrimarySelection { id } => {
                        seat.has_primary = true;
                        (&mut seat.primary, id)
                    }
                    Event::Finished => {
                        device.destroy();
                        seat.active = false;
                        return;
                    }
                    _ => return,
                };
                if let Some(Selection { offer: Offer::$variant(old), .. }) = slot.take() {
                    old.destroy();
                }
                *slot = offer.map(|offer| Selection {
                    formats: std::mem::take(&mut state.pending),
                    offer: Offer::$variant(offer),
                });
            }
        }

        impl Dispatch<$offer::$o, ()> for State {
            fn event(
                state: &mut Self,
                _: &$offer::$o,
                event: $offer::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                if let $offer::Event::Offer { mime_type } = event {
                    state.pending.push(mime_type);
                }
            }
        }

        impl Dispatch<$source::$s, usize> for State {
            fn event(
                state: &mut Self,
                source: &$source::$s,
                event: $source::Event,
                &index: &usize,
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                match event {
                    $source::Event::Send { mime_type, fd } => {
                        // Some clients pass nonblocking pipes. Clear the flag
                        // so large selections cannot be truncated at capacity.
                        if let Some(payload) = &state.payload
                            && payload.formats.contains(&mime_type.as_str())
                            && rustix::fs::fcntl_setfl(&fd, rustix::fs::OFlags::empty()).is_ok()
                        {
                            let _ = File::from(fd).write_all(&payload.bytes);
                        }
                    }
                    $source::Event::Cancelled => {
                        source.destroy();
                        state.devices[index].active = false;
                    }
                    _ => {}
                }
            }
        }
    };
}

data_control!(
    Ext,
    ext_device,
    ExtDataControlDeviceV1,
    ext_offer,
    ExtDataControlOfferV1,
    ext_source,
    ExtDataControlSourceV1
);
data_control!(
    Wlr,
    wlr_device,
    ZwlrDataControlDeviceV1,
    wlr_offer,
    ZwlrDataControlOfferV1,
    wlr_source,
    ZwlrDataControlSourceV1
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefer_utf8_over_legacy_text_and_markup_in_mixed_offers() {
        let formats = [
            "text/html",
            "STRING",
            "UTF8_STRING",
            "text/plain;charset=utf-8",
        ]
        .map(String::from);
        assert_eq!(text_format(&formats), Some("text/plain;charset=utf-8"));
        assert_eq!(text_format(&formats[..3]), Some("UTF8_STRING"));
        assert_eq!(text_format(&formats[..1]), Some("text/html"));
        assert_eq!(text_format(&["image/png".into()]), None);
    }
}
