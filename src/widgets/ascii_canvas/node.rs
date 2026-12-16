use std::cell::Cell;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::Duration;

use crate::core::node::{NodeKind, WidgetNode};
use crate::style::{Color, Length, Style};
use crate::utils::gradient::{ColorGradient, GradientDirection};

use super::animation::{AsciiPlayback, FrameSequence};
use super::{AsciiCanvas, AsciiCell};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AsciiCanvasRenderKey {
    hash: u64,
}

impl AsciiCanvasRenderKey {
    fn new(canvas: &AsciiCanvas) -> Self {
        let mut hasher = DefaultHasher::new();
        canvas.lines.hash(&mut hasher);
        canvas.cells.hash(&mut hasher);
        canvas.grid_size.hash(&mut hasher);
        canvas.style.hash(&mut hasher);
        canvas.background.hash(&mut hasher);
        canvas.gradient.hash(&mut hasher);
        // Hash color_map entries if present.
        if let Some(ref map) = canvas.color_map {
            map.hash(&mut hasher);
        }
        if let Some(ref map) = canvas.fg_color_map {
            map.hash(&mut hasher);
        }
        if let Some(ref map) = canvas.bg_color_map {
            map.hash(&mut hasher);
        }
        // Hash sequence identity + current frame for multi-frame mode
        if let Some(ref seq) = canvas.sequence {
            Arc::as_ptr(&seq.frames).hash(&mut hasher);
            seq.playback.hash(&mut hasher);
            canvas.current_frame.hash(&mut hasher);
        }
        Self {
            hash: hasher.finish(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AsciiCanvasWidgetKey {
    pub(crate) render_key: AsciiCanvasRenderKey,
    pub(crate) width: Length,
    pub(crate) height: Length,
}

impl AsciiCanvasWidgetKey {
    fn new(canvas: &AsciiCanvas, render_key: AsciiCanvasRenderKey) -> Self {
        Self {
            render_key,
            width: canvas.width,
            height: canvas.height,
        }
    }
}

#[derive(Clone)]
pub struct AsciiCanvasNode {
    pub lines: Vec<Arc<str>>,
    pub cells: Option<Arc<[AsciiCell]>>,
    pub grid_size: Option<(u16, u16)>,
    pub sequence: Option<Arc<FrameSequence>>,
    pub current_frame: usize,
    pub(crate) clock: Option<PlaybackClock>,
    pub style: Style,
    pub background: Option<Style>,
    pub width: Length,
    pub height: Length,
    pub gradient: Option<(ColorGradient, GradientDirection)>,
    /// Color remapping applied at render time (source → replacement), both channels.
    pub color_map: Option<Arc<[(Color, Color)]>>,
    /// Color remapping applied at render time, foreground only.
    pub fg_color_map: Option<Arc<[(Color, Color)]>>,
    /// Color remapping applied at render time, background only.
    pub bg_color_map: Option<Arc<[(Color, Color)]>>,
    pub(crate) render_key: AsciiCanvasRenderKey,
    pub(crate) widget_key: AsciiCanvasWidgetKey,
}

impl Default for AsciiCanvasNode {
    fn default() -> Self {
        let render_key = AsciiCanvasRenderKey { hash: 0 };
        Self {
            lines: Vec::new(),
            cells: None,
            grid_size: None,
            sequence: None,
            current_frame: 0,
            clock: None,
            style: Style::default(),
            background: None,
            width: Length::Auto,
            height: Length::Auto,
            gradient: None,
            color_map: None,
            fg_color_map: None,
            bg_color_map: None,
            render_key,
            widget_key: AsciiCanvasWidgetKey {
                render_key,
                width: Length::Auto,
                height: Length::Auto,
            },
        }
    }
}

impl WidgetNode for AsciiCanvasNode {}

impl From<AsciiCanvas> for AsciiCanvasNode {
    fn from(canvas: AsciiCanvas) -> Self {
        let render_key = AsciiCanvasRenderKey::new(&canvas);
        let widget_key = AsciiCanvasWidgetKey::new(&canvas, render_key);
        Self {
            clock: PlaybackClock::new(&canvas),
            lines: canvas.lines,
            cells: canvas.cells,
            grid_size: canvas.grid_size,
            sequence: canvas.sequence,
            current_frame: canvas.current_frame,
            style: canvas.style,
            background: canvas.background,
            width: canvas.width,
            height: canvas.height,
            gradient: canvas.gradient,
            color_map: canvas.color_map,
            fg_color_map: canvas.fg_color_map,
            bg_color_map: canvas.bg_color_map,
            render_key,
            widget_key,
        }
    }
}

impl AsciiCanvasNode {
    pub(crate) fn render_key_for(canvas: &AsciiCanvas) -> AsciiCanvasRenderKey {
        AsciiCanvasRenderKey::new(canvas)
    }

    pub(crate) fn widget_key_for(
        canvas: &AsciiCanvas,
        render_key: AsciiCanvasRenderKey,
    ) -> AsciiCanvasWidgetKey {
        AsciiCanvasWidgetKey::new(canvas, render_key)
    }
}

impl From<AsciiCanvasNode> for NodeKind {
    fn from(node: AsciiCanvasNode) -> Self {
        NodeKind::AsciiCanvas(node)
    }
}

/// A cumulative timeline lets a delayed paint jump straight to its frame, even after
/// many loops. Static sequences allocate no timeline and register no wakeups.
#[derive(Clone)]
pub(crate) struct PlaybackClock {
    ends: Arc<[u128]>,
    looping: bool,
    start: Cell<Option<Duration>>,
    pub(crate) interval: Cell<Option<Duration>>,
    painted: Cell<bool>,
}

impl PlaybackClock {
    pub(super) fn new(canvas: &AsciiCanvas) -> Option<Self> {
        let seq = canvas.sequence.as_ref()?;
        let first = canvas.current_frame;
        if seq.playback == AsciiPlayback::Manual || seq.len() < 2 || first >= seq.len() {
            return None;
        }
        let looping = seq.playback == AsciiPlayback::Loop;
        let count = if looping {
            seq.len()
        } else {
            seq.len() - first - 1
        };
        let mut total = 0u128;
        let mut ends = Vec::new();
        for offset in 0..count {
            let Some(ms) = seq.get((first + offset) % seq.len())?.duration_ms else {
                break;
            };
            total += u128::from(ms.max(1));
            ends.push(total);
        }
        if ends.is_empty() {
            return None;
        }
        Some(Self {
            looping: looping && ends.len() == count,
            ends: ends.into(),
            start: Cell::new(None),
            interval: Cell::new(None),
            painted: Cell::new(false),
        })
    }

    pub(crate) fn full_paint(&self, phase: crate::widgets::label::FullPaint) {
        use crate::widgets::label::FullPaint;
        match phase {
            FullPaint::Begin => self.painted.set(false),
            FullPaint::Finish if !self.painted.get() => self.interval.set(None),
            FullPaint::Finish => {}
        }
    }

    fn offset(&self) -> usize {
        self.painted.set(true);
        let now = crate::animation::registry::render_elapsed();
        let start = self.start.get().unwrap_or(now);
        self.start.set(Some(start));
        let mut elapsed = now.saturating_sub(start).as_millis();
        if self.looping {
            elapsed %= self.ends[self.ends.len() - 1];
        }
        let offset = self.ends.partition_point(|end| *end <= elapsed);
        self.interval.set(
            self.ends
                .get(offset)
                .map(|end| Duration::from_millis((end - elapsed) as u64)),
        );
        offset
    }
}

impl AsciiCanvasNode {
    pub(crate) fn displayed_frame(&self, seq: &FrameSequence) -> usize {
        self.clock.as_ref().map_or(self.current_frame, |clock| {
            (self.current_frame + clock.offset()) % seq.len()
        })
    }
}
