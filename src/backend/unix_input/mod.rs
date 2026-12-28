//! Unix host protocol. Decode in wire order so changes to pixel reporting apply to exactly
//! the pointer reports after the host's acknowledgement, even within a single read.
mod frame;
mod key;
pub(crate) use key::set_all_keys;
pub(crate) mod tty;

use crate::app::input::pixel_mouse::{self, PointerReport};
use crate::core::event::{KeyMods, MouseButton};
use crate::host::{HostEvent, HostPointer, HostPointerKind};
use crate::style::ColorScheme;
pub(crate) use frame::{Frame, Framer};

#[derive(Default)]
pub(crate) struct Decoder {
    frames: Framer,
    keyboard: key::Keyboard,
}

pub(crate) enum Report<'a> {
    Host(HostEvent),
    Cursor(u16, u16),
    PixelMode(u16),
    CellSize(u16, u16),
    Osc(&'a [u8]),
}

impl Decoder {
    pub(crate) fn at_input_boundary(&self) -> bool {
        self.frames.at_input_boundary()
    }
    pub(crate) fn settle(&mut self) -> Option<HostEvent> {
        if self.frames.settle() {
            key::legacy(&[27])
        } else {
            None
        }
    }

    pub(crate) fn advance(&mut self, byte: u8) -> Option<Report<'_>> {
        let event = match self.frames.advance(byte)? {
            Frame::Osc(body) => return Some(Report::Osc(body)),
            Frame::Paste(body) => HostEvent::Paste(
                String::from_utf8(body)
                    .unwrap_or_else(|err| String::from_utf8_lossy(err.as_bytes()).into_owned()),
            ),
            Frame::Input(input) => match input {
                b"\x1b[I" => HostEvent::Focus(true),
                b"\x1b[O" => {
                    self.keyboard.focus_lost();
                    HostEvent::Focus(false)
                }
                b"\x1b[?997;1n" => HostEvent::ColorScheme(ColorScheme::Dark),
                b"\x1b[?997;2n" => HostEvent::ColorScheme(ColorScheme::Light),
                [27, b'[', b'M', button, x, y] => pointer(
                    button.checked_sub(32)?,
                    u16::from(x.checked_sub(32)?),
                    u16::from(y.checked_sub(32)?),
                    false,
                )?,
                [27, b'[', b'[', n @ b'A'..=b'E'] => {
                    self.keyboard.sequence("", b'P' + (n - b'A'))?
                }
                [27, b'O', end] => self.keyboard.sequence("", *end)?,
                [27, b'[', body @ .., end] => {
                    let params = std::str::from_utf8(body).ok()?;
                    match end {
                        b'y' => {
                            return Some(Report::PixelMode(
                                params
                                    .strip_prefix("?1016;")?
                                    .strip_suffix('$')?
                                    .parse()
                                    .ok()?,
                            ));
                        }
                        b't' => {
                            let (height, width) = pair(params.strip_prefix("6;")?)?;
                            return Some(Report::CellSize(width, height));
                        }
                        b'R' if !params.is_empty() => {
                            let (row, col) = pair(params)?;
                            return Some(Report::Cursor(col - 1, row - 1));
                        }
                        b'M' | b'm' => {
                            let (button, coords) = params.split_once(';')?;
                            let button = if let Some(sgr) = button.strip_prefix('<') {
                                sgr.parse().ok()?
                            } else {
                                button.parse::<u8>().ok()?.checked_sub(32)?
                            };
                            let (x, y) = pair(coords)?;
                            pointer(button, x, y, *end == b'm')?
                        }
                        _ if params.starts_with(['?', '>', '<', '=']) => return None,
                        _ => self.keyboard.sequence(params, *end)?,
                    }
                }
                _ => key::legacy(input)?,
            },
        };
        Some(Report::Host(event))
    }
}

fn pair(s: &str) -> Option<(u16, u16)> {
    let (a, b) = s.split_once(';')?;
    let (a, b) = (a.parse().ok()?, b.parse().ok()?);
    (a != 0 && b != 0).then_some((a, b))
}

fn pointer(flags: u8, x: u16, y: u16, release: bool) -> Option<HostEvent> {
    use HostPointerKind::*;
    let kind = match flags & 0b1110_0011 {
        3 => Up(MouseButton::Left),
        35 | 96 | 97 => Moved,
        64 => ScrollUp,
        65 => ScrollDown,
        66 => ScrollLeft,
        67 => ScrollRight,
        // Bit 7 marks buttons 8 to 11, the first two of which are the side buttons.
        n @ (0..=2 | 32..=34 | 128..=131 | 160..=163) => {
            let button = match n & !32 {
                0 => MouseButton::Left,
                1 => MouseButton::Middle,
                2 => MouseButton::Right,
                128 => MouseButton::Back,
                129 => MouseButton::Forward,
                130 => MouseButton::Button10,
                _ => MouseButton::Button11,
            };
            if release {
                Up(button)
            } else if n & 32 != 0 {
                Drag(button)
            } else {
                Down(button)
            }
        }
        _ => return None,
    };
    let mut pointer = HostPointer::new(kind, x.checked_sub(1)?, y.checked_sub(1)?);
    pointer.modifiers = KeyMods {
        shift: flags & 4 != 0,
        alt: flags & 8 != 0,
        ctrl: flags & 16 != 0,
        ..Default::default()
    };
    if let PointerReport::Pixels(position) = pixel_mouse::read_report(pointer.column, pointer.row) {
        (pointer.column, pointer.row) = position.cell;
        pointer.sub_cell = Some(position.sub_cell);
    }
    Some(HostEvent::Pointer(pointer))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::event::{KeyCode, KeyEventKind, PhysicalKey};

    #[test]
    fn only_a_lone_escape_settles_between_reads() {
        let mut decoder = Decoder::default();
        for (bytes, code, mods) in [
            (b"\x1b\xc5\x82".as_slice(), KeyCode::Char('ł'), KeyMods::ALT),
            (b"\x1bOP", KeyCode::F(1), KeyMods::NONE),
            (b"\x1b[[E", KeyCode::F(5), KeyMods::NONE),
            (b"\x1b[1;5D", KeyCode::Left, KeyMods::CTRL),
            (b"\x1b[Z", KeyCode::BackTab, KeyMods::SHIFT),
            (b"\x1b[27;5;45~", KeyCode::Char('-'), KeyMods::CTRL),
            (b"\x1b[97:65;2u", KeyCode::Char('A'), KeyMods::NONE),
            (b"\x1b[322;5u", KeyCode::Char('ł'), KeyMods::CTRL),
            (b"\x1c", KeyCode::Char('4'), KeyMods::CTRL),
        ] {
            let (&last, rest) = bytes.split_last().unwrap();
            for (i, &byte) in rest.iter().enumerate() {
                assert!(decoder.advance(byte).is_none());
                if i > 0 {
                    assert!(decoder.settle().is_none());
                }
            }
            let Some(Report::Host(HostEvent::Key(key))) = decoder.advance(last) else {
                panic!("missing {bytes:?}")
            };
            assert_eq!((key.code, key.mods), (code, mods), "{bytes:?}");
        }
        assert!(decoder.advance(27).is_none());
        assert!(matches!(decoder.settle(),Some(HostEvent::Key(k)) if k.code==KeyCode::Esc));
        assert!(decoder.settle().is_none());
    }

    #[test]
    fn side_and_extra_buttons_are_told_from_the_first_three() {
        let mut decoder = Decoder::default();
        for (report, kind) in [
            ("<128;3;4M", HostPointerKind::Down(MouseButton::Back)),
            ("<129;3;4m", HostPointerKind::Up(MouseButton::Forward)),
            ("<162;3;4M", HostPointerKind::Drag(MouseButton::Button10)),
            ("<139;3;4M", HostPointerKind::Down(MouseButton::Button11)),
            // The oldest form counts from 32.
            ("160;3;4M", HostPointerKind::Down(MouseButton::Back)),
        ] {
            let bytes = format!("\x1b[{report}");
            let (&last, rest) = bytes.as_bytes().split_last().unwrap();
            for &byte in rest {
                assert!(decoder.advance(byte).is_none());
            }
            let Some(Report::Host(HostEvent::Pointer(pointer))) = decoder.advance(last) else {
                panic!("missing {report}")
            };
            assert_eq!(pointer.kind, kind, "{report}");
            assert_eq!(pointer.modifiers.alt, report.contains("139"), "{report}");
        }
    }

    #[test]
    fn keypad_identity_and_locks_survive_fragmented_csi_u() {
        let mut decoder = Decoder::default();
        for &byte in b"\x1b[57400;193:2" {
            assert!(decoder.advance(byte).is_none());
        }
        let Some(Report::Host(HostEvent::Key(key))) = decoder.advance(b'u') else {
            panic!("missing key")
        };
        assert_eq!(key.code, KeyCode::Char('1'));
        assert_eq!(key.kind, KeyEventKind::Repeat);
        assert_eq!(key.physical, Some(PhysicalKey::Numpad1));
        assert!(key.locks.caps_lock && key.locks.num_lock);
    }

    #[test]
    fn control_strings_and_paste_never_answer_queries() {
        let mut decoder = Decoder::default();
        let body = "\x1b[?1016;1$y\x1b[6;22;11t\x1b]72;t=q\x07\x1b[?997;1n\x1b[97;1;65u";
        let stream = format!("\x1bP{body}\x1b\\\x1b[200~{body}\x1b[201~");
        let mut events = Vec::new();
        for byte in stream.bytes() {
            if let Some(report) = decoder.advance(byte) {
                let Report::Host(event) = report else {
                    panic!("leaked a control reply")
                };
                events.push(event);
            }
        }
        assert_eq!(events, [HostEvent::Paste(body.into())]);
        assert!(decoder.at_input_boundary());
    }

    #[test]
    fn incomplete_utf8_and_oversize_controls_recover_at_the_next_boundary() {
        let mut decoder = Decoder::default();
        for byte in b"\x1b]"
            .iter()
            .copied()
            .chain(std::iter::repeat_n(b'a', 20000))
            .chain(b"\x1b[?1016;1$y\x07\xc5".iter().copied())
        {
            assert!(decoder.advance(byte).is_none());
        }
        assert!(
            matches!(decoder.advance(b'x'),Some(Report::Host(HostEvent::Key(k))) if k.code==KeyCode::Char('x'))
        );
    }

    #[test]
    fn legacy_alt_shortcuts_do_not_block_subsequent_input() {
        let alt_shift = KeyMods {
            alt: true,
            shift: true,
            ..KeyMods::NONE
        };
        let cases = [
            (b"\x1bX".as_slice(), KeyCode::Char('X'), alt_shift),
            (b"\x1b_".as_slice(), KeyCode::Char('_'), KeyMods::ALT),
            (b"\x1b^".as_slice(), KeyCode::Char('^'), KeyMods::ALT),
        ];

        for (shortcut, expected_code, expected_mods) in cases {
            // Same-buffer stream: shortcut followed by ASCII, UTF-8, and SGR mouse input.
            let mut decoder = Decoder::default();
            let mut stream = Vec::new();
            stream.extend_from_slice(shortcut);
            stream.extend_from_slice("abł\x1b[<0;7;9M".as_bytes());
            let events: Vec<_> = stream
                .into_iter()
                .filter_map(|byte| match decoder.advance(byte)? {
                    Report::Host(event) => Some(event),
                    _ => None,
                })
                .collect();
            assert!(
                decoder.at_input_boundary(),
                "{shortcut:?} left decoder blocked"
            );
            assert!(decoder.settle().is_none());
            assert_eq!(events.len(), 5, "{shortcut:?}: {events:?}");
            assert!(
                matches!(
                    &events[0],
                    HostEvent::Key(k) if k.code == expected_code && k.mods == expected_mods
                ),
                "{shortcut:?}: {:?}",
                events[0]
            );
            assert!(
                matches!(&events[1], HostEvent::Key(k) if k.code == KeyCode::Char('a') && k.mods == KeyMods::NONE)
            );
            assert!(
                matches!(&events[2], HostEvent::Key(k) if k.code == KeyCode::Char('b') && k.mods == KeyMods::NONE)
            );
            assert!(
                matches!(&events[3], HostEvent::Key(k) if k.code == KeyCode::Char('ł') && k.mods == KeyMods::NONE)
            );
            assert!(matches!(
                &events[4],
                HostEvent::Pointer(HostPointer {
                    kind: HostPointerKind::Down(MouseButton::Left),
                    column: 6,
                    row: 8,
                    ..
                })
            ));

            // Split across chunks with settle() after the shortcut.
            let mut decoder = Decoder::default();
            assert!(decoder.advance(shortcut[0]).is_none());
            assert!(!decoder.at_input_boundary());
            let Some(Report::Host(HostEvent::Key(key))) = decoder.advance(shortcut[1]) else {
                panic!("split {shortcut:?} did not decode as an Alt key");
            };
            assert_eq!((key.code, key.mods), (expected_code, expected_mods));
            assert!(decoder.at_input_boundary());
            assert!(decoder.settle().is_none());
            assert!(matches!(
                decoder.advance(b'a'),
                Some(Report::Host(HostEvent::Key(k))) if k.code == KeyCode::Char('a')
            ));
            let mouse = b"\x1b[<0;7;9M"
                .iter()
                .find_map(|&byte| match decoder.advance(byte)? {
                    Report::Host(event) => Some(event),
                    _ => None,
                });
            assert!(matches!(
                mouse,
                Some(HostEvent::Pointer(HostPointer {
                    kind: HostPointerKind::Down(MouseButton::Left),
                    column: 6,
                    row: 8,
                    ..
                }))
            ));
        }

        // Alt+_ followed by Shift+G must decode as two keys, not start a Kitty APC string.
        let mut decoder = Decoder::default();
        let events: Vec<_> = b"\x1b_Ga"
            .iter()
            .filter_map(|&byte| match decoder.advance(byte)? {
                Report::Host(HostEvent::Key(k)) => Some((k.code, k.mods)),
                _ => None,
            })
            .collect();
        assert_eq!(
            events,
            [
                (KeyCode::Char('_'), KeyMods::ALT),
                (KeyCode::Char('G'), KeyMods::SHIFT),
                (KeyCode::Char('a'), KeyMods::NONE),
            ]
        );
        assert!(decoder.at_input_boundary());
    }
}
