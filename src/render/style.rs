//! A resolved patch. Absent channels inherit the destination, including its background owner.
pub(crate) use crate::style::TerminalColor as Color;

bitflags::bitflags! {
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
    pub(crate) struct Modifier: u16 {
        const BOLD = 1;
        const DIM = 1 << 1;
        const ITALIC = 1 << 2;
        const UNDERLINED = 1 << 3;
        const SLOW_BLINK = 1 << 4;
        const RAPID_BLINK = 1 << 5;
        const REVERSED = 1 << 6;
        const HIDDEN = 1 << 7;
        const CROSSED_OUT = 1 << 8;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct Style {
    pub fg: Option<Color>,
    pub bg: Option<Color>,
    /// The resolved background still contains the destination's paint.
    pub blends_background: bool,
    pub underline_color: Option<Color>,
    pub add_modifier: Modifier,
    pub sub_modifier: Modifier,
}

impl Style {
    #[cfg(test)]
    pub fn new() -> Self {
        Self::default()
    }
    pub fn fg(mut self, color: Color) -> Self {
        self.fg = Some(color);
        self
    }
    pub fn bg(mut self, color: Color) -> Self {
        self.bg = Some(color);
        self.blends_background = false;
        self
    }
    pub fn underline_color(mut self, color: Color) -> Self {
        self.underline_color = Some(color);
        self
    }
    pub fn add_modifier(mut self, bits: Modifier) -> Self {
        self.sub_modifier.remove(bits);
        self.add_modifier.insert(bits);
        self
    }
    pub fn remove_modifier(mut self, bits: Modifier) -> Self {
        self.add_modifier.remove(bits);
        self.sub_modifier.insert(bits);
        self
    }
    pub fn patch(self, other: Self) -> Self {
        Self {
            fg: other.fg.or(self.fg),
            bg: other.bg.or(self.bg),
            blends_background: if other.bg.is_some() {
                other.blends_background
            } else {
                self.blends_background
            },
            underline_color: other.underline_color.or(self.underline_color),
            ..self
                .add_modifier(other.add_modifier)
                .remove_modifier(other.sub_modifier)
        }
    }
}
