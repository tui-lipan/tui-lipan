//! Incremental decoder shared by the grid and the semantic observer.
//! Printable runs normally bypass this decoder entirely. Only an incomplete
//! scalar, an escape header or a bounded OSC can retain input between reads.
pub(super) const MAX_OSC_BYTES: usize = 4 * 1024 * 1024;
const MAX_PARAMS: usize = 32;

#[derive(Default)]
pub(super) struct Params {
    values: [u16; MAX_PARAMS],
    ends: [u8; MAX_PARAMS],
    groups: usize,
    index: usize,
}

impl Params {
    fn clear(&mut self) {
        self.groups = 0;
        self.index = 0;
        self.values[0] = 0;
    }

    // The active number occupies one slot even when omitted. This keeps
    // empty colon subparameters distinct from semicolon-separated arguments.
    #[inline]
    fn push(&mut self, b: u8) -> bool {
        if b.is_ascii_digit() {
            let value = &mut self.values[self.index];
            *value = value.saturating_mul(10).saturating_add(u16::from(b - b'0'));
        } else {
            if self.index + 1 == MAX_PARAMS {
                return false;
            }
            if b == b';' {
                self.finish();
            }
            self.index += 1;
            self.values[self.index] = 0;
        }
        true
    }

    fn finish(&mut self) {
        self.ends[self.groups] = (self.index + 1) as u8;
        self.groups += 1;
    }

    pub(super) fn parse(bytes: &[u8]) -> Option<Self> {
        let mut params = Self::default();
        for &b in bytes {
            if !params.push(b) {
                return None;
            }
        }
        params.finish();
        Some(params)
    }

    pub(super) fn len(&self) -> usize {
        self.index + 1
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = &[u16]> {
        let mut start = 0;
        self.ends[..self.groups].iter().map(move |&end| {
            let group = &self.values[start..usize::from(end)];
            start = usize::from(end);
            group
        })
    }
}

pub(super) trait Perform {
    fn print(&mut self, _c: char) {}
    fn execute(&mut self, _byte: u8) {}
    fn esc_dispatch(&mut self, _inter: &[u8], _ignore: bool, _byte: u8) {}
    fn csi_dispatch(&mut self, _params: &Params, _inter: &[u8], _ignore: bool, _action: char) {}
    fn osc_dispatch(&mut self, _params: &[&[u8]], _bell: bool) {}
    fn cancel_osc(&mut self, params: &[&[u8]]) {
        self.osc_dispatch(params, false);
    }
    fn hook(&mut self, _params: &Params, _inter: &[u8], _ignore: bool, _action: char) {}
    fn put(&mut self, _byte: u8) {}
    fn unhook(&mut self) {}
    fn cancel_dcs(&mut self) {}
    fn terminated(&self) -> bool {
        false
    }
}

#[derive(Default, PartialEq, Eq, Clone, Copy)]
enum State {
    #[default]
    Ground,
    Utf8,
    Escape,
    Header {
        dcs: bool,
        stage: Stage,
    },
    Dcs,
    DcsEscape,
    Osc,
    Discard,
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Stage {
    Start,
    Numbers,
    Intermediate,
    Invalid,
}

#[derive(Default)]
pub(super) struct Parser {
    state: State,
    params: Params,
    markers: [u8; 2],
    count: usize,
    overflow: bool,
    scalar: [u8; 4],
    used: usize,
    osc: Vec<u8>,
    osc_bytes: usize,
}

impl Parser {
    pub(super) fn in_ground(&self) -> bool {
        self.state == State::Ground
    }

    #[cfg(feature = "image-placeholders")]
    pub(super) fn in_osc(&self) -> bool {
        self.state == State::Osc
    }

    pub(super) fn advance(&mut self, out: &mut impl Perform, input: &[u8]) {
        for &b in input {
            self.step(out, b);
        }
    }

    pub(super) fn advance_until_terminated(
        &mut self,
        out: &mut impl Perform,
        input: &[u8],
    ) -> usize {
        for (i, &b) in input.iter().enumerate() {
            self.step(out, b);
            if out.terminated() {
                return i + 1;
            }
        }
        input.len()
    }

    // Return to the run scanner as soon as the current control finishes.
    pub(super) fn one(&mut self, out: &mut impl Perform, input: &[u8]) -> usize {
        for (i, &b) in input.iter().enumerate() {
            self.step(out, b);
            if self.in_ground() {
                return i + 1;
            }
        }
        input.len()
    }

    fn escape(&mut self) {
        self.count = 0;
        self.overflow = false;
        self.state = State::Escape;
    }

    fn marker(&mut self, b: u8) {
        if self.count == self.markers.len() {
            self.overflow = true;
        } else {
            self.markers[self.count] = b;
            self.count += 1;
        }
    }

    fn step(&mut self, out: &mut impl Perform, b: u8) {
        use State::*;
        match self.state {
            Osc => return self.osc_byte(out, b),
            Dcs => {
                match b {
                    0x1b => {
                        out.unhook();
                        self.state = DcsEscape;
                    }
                    0x18 | 0x1a | 0x9c => {
                        out.unhook();
                        out.cancel_dcs();
                        self.state = Ground;
                        if b != 0x9c {
                            out.execute(b);
                        }
                    }
                    0..=0x7e => out.put(b),
                    _ => {}
                }
                return;
            }
            DcsEscape => {
                if b != b'\\' {
                    out.cancel_dcs();
                }
                self.escape();
            }
            Utf8 => {
                self.scalar[self.used] = b;
                self.state = Ground;
                match str::from_utf8(&self.scalar[..=self.used]) {
                    Ok(text) => {
                        if let Some(c) = text.chars().next() {
                            if c.is_control() {
                                out.execute(c as u8);
                            } else {
                                out.print(c);
                            }
                        }
                        return;
                    }
                    Err(e) if e.error_len().is_none() => {
                        self.used += 1;
                        self.state = Utf8;
                        return;
                    }
                    // The offending byte starts another token, possibly ESC.
                    Err(_) => out.print(char::REPLACEMENT_CHARACTER),
                }
            }
            _ => {}
        }
        match b {
            0x1b => return self.escape(),
            0x18 | 0x1a => {
                self.state = Ground;
                return out.execute(b);
            }
            _ => {}
        }
        match self.state {
            Ground => match b {
                0..=31 | 0x80..=0x9f => out.execute(b),
                32..=127 => out.print(char::from(b)),
                0xc2..=0xf4 => {
                    self.scalar[0] = b;
                    self.used = 1;
                    self.state = Utf8;
                }
                _ => out.print(char::REPLACEMENT_CHARACTER),
            },
            Escape => match b {
                0..=31 => out.execute(b),
                32..=47 => self.marker(b),
                b'[' | b'P' if self.count == 0 => {
                    self.params.clear();
                    self.state = Header {
                        dcs: b == b'P',
                        stage: Stage::Start,
                    };
                }
                b']' if self.count == 0 => {
                    self.osc_bytes = 0;
                    self.state = Osc;
                }
                b'X' | b'^' | b'_' if self.count == 0 => self.state = Discard,
                48..=126 => {
                    out.esc_dispatch(&self.markers[..self.count], self.overflow, b);
                    self.state = Ground;
                }
                _ => {}
            },
            Header { dcs, stage } => self.header(out, b, dcs, stage),
            _ => {}
        }
    }

    fn header(&mut self, out: &mut impl Perform, b: u8, dcs: bool, stage: Stage) {
        use Stage::*;
        let next = match b {
            0..=31 => {
                if !dcs {
                    out.execute(b);
                }
                return;
            }
            64..=126 => {
                self.state = State::Ground;
                if stage != Invalid {
                    self.params.finish();
                    let markers = &self.markers[..self.count];
                    if dcs {
                        out.hook(&self.params, markers, self.overflow, char::from(b));
                        self.state = State::Dcs;
                    } else {
                        out.csi_dispatch(&self.params, markers, self.overflow, char::from(b));
                    }
                }
                return;
            }
            32..=47 if stage != Invalid => {
                self.marker(b);
                Intermediate
            }
            b'0'..=b';' if matches!(stage, Start | Numbers) => {
                self.overflow |= !self.params.push(b);
                Numbers
            }
            b'<'..=b'?' if stage == Start => {
                self.marker(b);
                Numbers
            }
            32..=63 if dcs => {
                self.state = State::Discard;
                return;
            }
            32..=63 => Invalid,
            _ => return,
        };
        self.state = State::Header { dcs, stage: next };
    }

    fn osc_byte(&mut self, out: &mut impl Perform, b: u8) {
        if !matches!(b, 7 | 0x18 | 0x1a | 0x1b) {
            if self.osc_bytes <= MAX_OSC_BYTES {
                self.osc_bytes += 1;
                if self.osc_bytes > MAX_OSC_BYTES {
                    self.osc = Vec::new();
                } else if b >= 32 {
                    self.osc.push(b);
                }
            }
            return;
        }
        if self.osc_bytes <= MAX_OSC_BYTES {
            let mut fields = [&[][..]; 16];
            let mut count = 0;
            for field in self.osc.split(|&v| v == b';').take(fields.len()) {
                fields[count] = field;
                count += 1;
            }
            if matches!(b, 0x18 | 0x1a) {
                out.cancel_osc(&fields[..count]);
            } else {
                out.osc_dispatch(&fields[..count], b == 7);
            }
            self.osc.clear();
        }
        if b == 0x1b {
            self.escape();
        } else {
            self.state = State::Ground;
        }
    }
}
