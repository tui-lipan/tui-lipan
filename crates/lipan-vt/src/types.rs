/// Clipboard destination requested by a child through OSC 52.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalClipboardTarget {
    /// The regular clipboard (`OSC 52;c`).
    Clipboard,
    /// The primary selection (`OSC 52;p` or `OSC 52;s`).
    Selection,
}

/// A decoded request from a child to store text in a clipboard through OSC 52.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct TerminalClipboardEvent {
    /// Clipboard destination requested by the child.
    pub target: TerminalClipboardTarget,
    /// Decoded UTF-8 text supplied by the child.
    pub text: String,
}

/// Cell size in pixels, as the host draws it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalCellSize {
    /// Cell width in pixels.
    pub width: u16,
    /// Cell height in pixels.
    pub height: u16,
}

impl Default for TerminalCellSize {
    /// Use a 10 by 20 pixel cell when the host cannot measure it.
    fn default() -> Self {
        Self::new(10, 20)
    }
}

impl TerminalCellSize {
    /// Clamp both axes to at least one pixel.
    pub fn new(width: u16, height: u16) -> Self {
        Self {
            width: width.max(1),
            height: height.max(1),
        }
    }
}
/// xterm's `modifyOtherKeys` level, set by a child with `CSI > 4 ; <level> m`.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ModifyOtherKeys {
    /// Keys are sent in the legacy encoding.
    #[default]
    Off,
    /// Modified keys the legacy encoding cannot tell apart, such as `Ctrl+1` or `Ctrl+Shift+A`,
    /// are sent as `CSI 27 ; <mod> ; <codepoint> ~`.
    Level1,
    /// Every key that types text with Ctrl or Alt, or with Shift where xterm sends it so (letters,
    /// ``@[\\]^_`{|}~`` and Space), and `Enter`, `Tab`, `Backspace` and `Esc` with a modifier, is
    /// sent as `CSI 27 ; <mod> ; <codepoint> ~`.
    Level2,
}

impl TerminalClipboardEvent {
    /// Build a decoded clipboard request without touching the host clipboard.
    pub fn new(target: TerminalClipboardTarget, text: String) -> Self {
        Self { target, text }
    }
}
