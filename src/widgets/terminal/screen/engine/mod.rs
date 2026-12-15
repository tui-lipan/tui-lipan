//! The emulator boundary behind [`TerminalScreen`](super::TerminalScreen).
//!
//! `TerminalScreen` owns everything that is tui-lipan logic: damage and snapshot accumulators,
//! mutation generations, the semantic mark history, graphics and media, the program-status store,
//! selection projection and presentation. Everything that parses VT bytes into a grid lives behind
//! [`TerminalEngine`], so a second emulator can sit beside the default one.
//!
//! The interface is shaped after libghostty-vt rather than after `alacritty_terminal`:
//!
//! - **In-band notifications.** An engine reports what happened while it parsed through an
//!   [`EngineObserver`], in stream order: PTY replies, the OSC sequences tui-lipan interprets
//!   itself, history evictions and hard resets. When the observer asks for an anchor, the engine
//!   hands it back with a [`CursorAnchor`] captured at the exact byte that asked, which is what a
//!   native callback sees. An engine that cannot report those sequences in-band reports them from
//!   [`TerminalEngine::scan_ahead`] instead, and positions the anchors once the screen has fed the
//!   bytes before them ([`TerminalEngine::anchor`]). Alacritty does that with a second VT parser.
//! - **Engine-provided line identity.** Evictions are counted by the engine
//!   ([`GridStep::evicted`]), and points that must follow text through a rewrap are tracked by it
//!   ([`ResizeRequest::track`]). Alacritty counts through the scrollback ledger and tracks with
//!   marker characters; Ghostty has tracked grid references for both.
//! - **Both screens readable.** [`TerminalEngine::with_primary_screen`] reads the primary screen
//!   while the alternate one is active. Alacritty swaps grids and repairs; Ghostty reads it.
//!
//! Grid reads are generic ([`TerminalEngine::row`] returns a concrete row type per engine) and
//! dispatch happens once per call through [`Engine`], never per cell.

use super::super::damage::TerminalDamage;
use super::{TerminalCellSize, TerminalClipboardEvent, TerminalColorPalette};

#[cfg(feature = "terminal")]
pub(super) mod alacritty;
#[cfg(feature = "terminal-ghostty")]
pub(super) mod ghostty;
#[cfg(all(test, any(feature = "terminal-rust", not(feature = "terminal"))))]
mod native_tests;
mod semantic;

#[cfg(all(test, feature = "terminal"))]
mod differential_tests;

#[cfg(feature = "terminal")]
pub(super) use alacritty::AlacrittyEngine;
#[cfg(test)]
pub(in crate::widgets::terminal) use semantic::SemanticTestDriver;

/// The emulator behind a [`TerminalScreen`](super::TerminalScreen).
///
/// [`TerminalScreen::new`](super::TerminalScreen::new) uses the default engine for the enabled features.
/// Pass another kind to
/// [`TerminalScreen::with_engine`](super::TerminalScreen::with_engine). Every `TerminalScreen`
/// method has the same contract across engines. See the terminal widget guide for differences.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum TerminalEngineKind {
    /// `alacritty_terminal`, the default.
    #[cfg(feature = "terminal")]
    #[default]
    Alacritty,
    /// Experimental Rust emulator. Enabled by `terminal-native` or `terminal-rust`.
    /// See the terminal guide for coverage and compatibility limits.
    #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
    #[cfg_attr(not(feature = "terminal"), default)]
    Native,
    /// libghostty-vt 1.0.2, the VT core of the Ghostty terminal, built with Zig through
    /// `tui-lipan-ghostty-vt-sys`. Needs the `terminal-ghostty` feature.
    #[cfg(feature = "terminal-ghostty")]
    Ghostty,
}

#[cfg(test)]
pub(super) const ENGINES: &[TerminalEngineKind] = &[
    #[cfg(feature = "terminal")]
    TerminalEngineKind::Alacritty,
    #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
    TerminalEngineKind::Native,
    #[cfg(feature = "terminal-ghostty")]
    TerminalEngineKind::Ghostty,
];

pub(super) use lipan_vt::engine::*;
/// The engine a screen runs, dispatched once per call.
///
/// Held inline: there is one per screen, and boxing the large Alacritty variant would put an
/// indirection on every call into it.
#[allow(clippy::large_enum_variant)]
pub(super) enum Engine {
    #[cfg(feature = "terminal")]
    Alacritty(AlacrittyEngine),
    #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
    Native(NativeEngine),
    #[cfg(feature = "terminal-ghostty")]
    Ghostty(ghostty::GhosttyEngine),
}

/// Run `$body` with `$engine` bound to the concrete engine, so generic grid reads monomorphize.
macro_rules! with_engine {
    ($engine:expr, $bound:ident => $body:expr) => {
        match $engine {
            #[cfg(feature = "terminal")]
            $crate::widgets::terminal::screen::engine::Engine::Alacritty($bound) => $body,
            #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
            $crate::widgets::terminal::screen::engine::Engine::Native($bound) => $body,
            #[cfg(feature = "terminal-ghostty")]
            $crate::widgets::terminal::screen::engine::Engine::Ghostty($bound) => $body,
        }
    };
}
pub(super) use with_engine;

macro_rules! forward {
    ($(fn $name:ident(&self $(, $arg:ident: $ty:ty)*) -> $ret:ty;)*) => {
        $(
            pub(super) fn $name(&self $(, $arg: $ty)*) -> $ret {
                with_engine!(self, engine => engine.$name($($arg),*))
            }
        )*
    };
    ($(fn $name:ident(&mut self $(, $arg:ident: $ty:ty)*) -> $ret:ty;)*) => {
        $(
            pub(super) fn $name(&mut self $(, $arg: $ty)*) -> $ret {
                with_engine!(self, engine => engine.$name($($arg),*))
            }
        )*
    };
}

impl Engine {
    pub(super) fn new(kind: TerminalEngineKind, config: EngineConfig) -> Self {
        match kind {
            #[cfg(feature = "terminal")]
            TerminalEngineKind::Alacritty => Self::Alacritty(AlacrittyEngine::new(config)),
            #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
            TerminalEngineKind::Native => Self::Native(NativeEngine::new(config)),
            #[cfg(feature = "terminal-ghostty")]
            TerminalEngineKind::Ghostty => Self::Ghostty(ghostty::GhosttyEngine::new(config)),
        }
    }

    pub(super) fn feed<O: EngineObserver>(&mut self, bytes: &[u8], observer: &mut O) -> GridStep {
        with_engine!(self, engine => engine.feed(bytes, observer))
    }

    pub(super) fn scan_ahead<O: EngineObserver>(
        &mut self,
        bytes: &[u8],
        observer: &mut O,
    ) -> Vec<(usize, EngineStop<O::Anchor>)> {
        with_engine!(self, engine => engine.scan_ahead(bytes, observer))
    }

    pub(super) fn anchor<O: EngineObserver>(
        &mut self,
        stop: EngineStop<O::Anchor>,
        observer: &mut O,
    ) -> GridStep {
        match stop {
            EngineStop::Observe(anchor) => {
                with_engine!(self, engine => engine.anchor(anchor, observer))
            }
            EngineStop::SaveCursor { alternate } => {
                #[cfg(not(feature = "terminal-ghostty"))]
                let _ = alternate;
                #[cfg(feature = "terminal-ghostty")]
                if let Self::Ghostty(engine) = self {
                    engine.capture_saved_cursor(alternate);
                }
                GridStep::default()
            }
        }
    }

    pub(super) fn commit_sync<O: EngineObserver>(&mut self, observer: &mut O) -> GridStep {
        with_engine!(self, engine => engine.commit_sync(observer))
    }

    #[cfg_attr(not(feature = "terminal-core-images"), allow(dead_code))]
    pub(super) fn resume_sync<O: EngineObserver>(&mut self, observer: &mut O) -> GridStep {
        with_engine!(self, engine => engine.resume_sync(observer))
    }

    pub(super) fn resize(&mut self, request: ResizeRequest<'_>) -> ResizeOutcome {
        with_engine!(self, engine => engine.resize(request))
    }

    pub(super) fn set_palette(&mut self, palette: &TerminalColorPalette) {
        let mut colors = Palette::default();
        if let Some(rgb) = palette.foreground.and_then(crate::style::Color::to_rgb) {
            colors.foreground = rgb;
        }
        if let Some(rgb) = palette.background.and_then(crate::style::Color::to_rgb) {
            colors.background = rgb;
        }
        for (slot, color) in colors.ansi.iter_mut().zip(palette.ansi) {
            if let Some(rgb) = color.to_rgb() {
                *slot = rgb;
            }
        }
        with_engine!(self, engine => engine.set_palette(&colors))
    }

    forward! {
        fn sync_pending(&self) -> bool;
        fn screen_lines(&self) -> usize;
        fn history_size(&self) -> usize;
        fn display_offset(&self) -> usize;
        fn modes(&self) -> ModeFlags;
        fn modify_other_keys(&self) -> crate::widgets::terminal::ModifyOtherKeys;
        fn mode_fingerprint(&self) -> u64;
        fn cursor(&self) -> GridPoint;
        fn display_cursor(&self) -> GridPoint;
        fn cursor_style(&self) -> EngineCursorStyle;
        fn cursor_color(&self) -> Option<(u8, u8, u8)>;
        fn title(&self) -> Option<String>;
        fn bell_count(&self) -> u64;
        fn clipboard_event_count(&self) -> usize;
    }

    forward! {
        fn reset(&mut self) -> ();
        fn compress_idle(&mut self) -> bool;
        fn set_default_cursor_style(&mut self, style: EngineCursorStyle) -> bool;
        fn set_report_geometry(&mut self, rows: u16, cols: u16, cell: TerminalCellSize) -> ();
        fn take_damage(&mut self) -> TerminalDamage;
        fn scroll_display_to(&mut self, offset: usize) -> ();
        fn drain_clipboard_events(&mut self) -> Vec<TerminalClipboardEvent>;
    }

    pub(super) fn alt_screen(&self) -> bool {
        self.modes().contains(ModeFlags::ALT_SCREEN)
    }

    /// Absolute retained lines of the active screen, history included.
    pub(super) fn total_lines(&self) -> usize {
        self.history_size() + self.screen_lines()
    }

    /// The cursor's absolute line, clamped to the retained grid.
    #[cfg_attr(not(feature = "terminal-core-images"), allow(dead_code))]
    pub(super) fn cursor_absolute_line(&self) -> usize {
        absolute_line(self.history_size(), self.cursor().line)
    }

    /// The scrollback limit the engine was built with.
    #[cfg(test)]
    pub(super) fn scrollback_limit(&self) -> usize {
        match self {
            #[cfg(feature = "terminal")]
            Self::Alacritty(engine) => engine.scrollback_len,
            #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
            Self::Native(engine) => engine.limit(),
            #[cfg(feature = "terminal-ghostty")]
            Self::Ghostty(engine) => engine.scrollback_limit(),
        }
    }

    #[cfg(all(test, feature = "terminal"))]
    pub(super) fn alacritty(&self) -> &AlacrittyEngine {
        match self {
            Self::Alacritty(engine) => engine,
            #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
            Self::Native(_) => panic!("not an Alacritty engine"),
            #[cfg(feature = "terminal-ghostty")]
            Self::Ghostty(_) => panic!("not an Alacritty engine"),
        }
    }

    #[cfg(all(test, feature = "terminal"))]
    pub(super) fn alacritty_mut(&mut self) -> &mut AlacrittyEngine {
        match self {
            Self::Alacritty(engine) => engine,
            #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
            Self::Native(_) => panic!("not an Alacritty engine"),
            #[cfg(feature = "terminal-ghostty")]
            Self::Ghostty(_) => panic!("not an Alacritty engine"),
        }
    }
}
