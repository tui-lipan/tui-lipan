use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use tui_lipan::{
    AsciiCanvas, AsciiCell, Callback, Color, Element, KeyCapture, KeyCode, KeyHandler, Length,
    MouseDragEvent, MouseRegion, MouseRegionEvent, SemanticRole, Style, ZStack,
};

use crate::Waveform;

const BAR_LEVELS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

/// An interactive timeline and optional waveform scrubber.
///
/// Supports pointer click-to-seek, pointer drag-to-scrub, and focused keyboard
/// stepping (`Left`/`Right`, `Shift+Left`/`Shift+Right`, `PageUp`/`PageDown`,
/// `Home`/`End`). Works on both native terminals and wasm.
#[derive(Clone)]
pub struct TimelineView {
    position: Duration,
    duration: Duration,
    waveform: Option<Waveform>,
    loop_region: Option<Range<Duration>>,
    columns: u16,
    rows: u16,
    label: Arc<str>,
    step: Duration,
    fine_step: Duration,
    on_seek: Option<Callback<Duration>>,
    on_scrub: Option<Callback<Duration>>,
    disabled: bool,
    played_style: Style,
    unplayed_style: Style,
    playhead_style: Style,
    region_style: Style,
}

impl TimelineView {
    /// Create a timeline at `position` within `duration`. Defaults to 40 × 1 cells.
    pub fn new(position: Duration, duration: Duration) -> Self {
        Self {
            position: position.min(duration),
            duration,
            waveform: None,
            loop_region: None,
            columns: 40,
            rows: 1,
            label: "Timeline".into(),
            step: Duration::from_secs(5),
            fine_step: Duration::from_secs(1),
            on_seek: None,
            on_scrub: None,
            disabled: false,
            played_style: Style::new().fg(Color::Cyan),
            unplayed_style: Style::new().fg(Color::DarkGray),
            playhead_style: Style::new().fg(Color::White).bold(),
            region_style: Style::new().fg(Color::Yellow),
        }
    }

    /// Overlay peak waveform bars across the timeline.
    pub fn waveform(mut self, waveform: Option<&Waveform>) -> Self {
        self.waveform = waveform.filter(|w| !w.is_empty()).cloned();
        self
    }

    /// Highlight an A–B loop region on the timeline.
    pub fn loop_region(mut self, region: Option<Range<Duration>>) -> Self {
        self.loop_region = region;
        self
    }

    /// Set the bounding box in terminal cells. Clamped to 1024 × 16.
    pub fn size(mut self, columns: u16, rows: u16) -> Self {
        self.columns = columns.clamp(1, 1024);
        self.rows = rows.clamp(1, 16);
        self
    }

    /// Set the accessible name of the timeline control.
    pub fn label(mut self, label: impl Into<Arc<str>>) -> Self {
        self.label = label.into();
        self
    }

    /// Set the `Left`/`Right` keyboard seek increment. Defaults to 5 seconds.
    pub fn step(mut self, step: Duration) -> Self {
        self.step = step;
        self
    }

    /// Set the `Shift+Left`/`Shift+Right` keyboard seek increment. Defaults to 1 second.
    pub fn fine_step(mut self, step: Duration) -> Self {
        self.fine_step = step;
        self
    }

    /// Fired when the user clicks, uses keyboard seek keys, or finishes a drag scrub.
    ///
    /// If [`Self::on_scrub`] is not set, drag updates also emit through `on_seek`.
    pub fn on_seek(mut self, callback: Callback<Duration>) -> Self {
        self.on_seek = Some(callback);
        self
    }

    /// Fired continuously while dragging across the timeline.
    ///
    /// When set alongside [`Self::on_seek`], drags emit live updates to
    /// `on_scrub` and commit the final position to `on_seek` on release.
    pub fn on_scrub(mut self, callback: Callback<Duration>) -> Self {
        self.on_scrub = Some(callback);
        self
    }

    /// Disable pointer and keyboard interaction.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Style for the played portion of the track or waveform.
    pub fn played_style(mut self, style: Style) -> Self {
        self.played_style = style;
        self
    }

    /// Style for the unplayed portion of the track or waveform.
    pub fn unplayed_style(mut self, style: Style) -> Self {
        self.unplayed_style = style;
        self
    }

    /// Style for the playhead indicator.
    pub fn playhead_style(mut self, style: Style) -> Self {
        self.playhead_style = style;
        self
    }

    /// Style for cells falling inside an active loop region.
    pub fn region_style(mut self, style: Style) -> Self {
        self.region_style = style;
        self
    }

    /// Map a 0-based column inside a timeline of `width` cells to a media position.
    pub fn position_for_column(column: u16, width: u16, duration: Duration) -> Duration {
        if width <= 1 || duration.is_zero() {
            return Duration::ZERO;
        }
        let max_col = u64::from(width - 1);
        let col = u64::from(column.min(width - 1));
        if col == max_col {
            return duration;
        }
        let nanos = duration.as_nanos() * u128::from(col) / u128::from(max_col);
        Duration::from_nanos_u128(nanos)
    }

    fn column_for_position(position: Duration, duration: Duration, width: u16) -> u16 {
        if width <= 1 || duration.is_zero() {
            return 0;
        }
        let clamped = position.min(duration);
        let max_col = u128::from(width - 1);
        let col = (clamped.as_nanos() * max_col + duration.as_nanos() / 2) / duration.as_nanos();
        col.min(max_col) as u16
    }

    fn region_columns(&self) -> Option<Range<u16>> {
        let region = self.loop_region.as_ref()?;
        if self.duration.is_zero() || region.end <= region.start {
            return None;
        }
        let start = Self::column_for_position(region.start, self.duration, self.columns);
        let end = Self::column_for_position(region.end, self.duration, self.columns)
            .max(start)
            .min(self.columns - 1);
        Some(start..end + 1)
    }

    fn canvas(&self) -> AsciiCanvas {
        let cols = self.columns;
        let rows = self.rows;
        let play_col = Self::column_for_position(self.position, self.duration, cols);
        let region_cols = self.region_columns();
        let peaks = self
            .waveform
            .as_ref()
            .map(|wave| wave.resample(usize::from(cols)));

        let style_for = |x: u16| -> Style {
            let in_region = region_cols.as_ref().is_some_and(|r| r.contains(&x));
            if x == play_col {
                self.playhead_style
            } else if in_region {
                if x < play_col {
                    let mut style = self.played_style;
                    if style.bg.is_none() {
                        style = style.bg(Color::rgb(48, 42, 16));
                    }
                    style
                } else {
                    self.region_style
                }
            } else if x < play_col {
                self.played_style
            } else {
                self.unplayed_style
            }
        };

        if let Some(peaks) = peaks {
            let total_levels = f32::from(rows) * 8.0;
            AsciiCanvas::with_cell_fn(cols, rows, |x, y| {
                let style = style_for(x);
                if x == play_col {
                    return AsciiCell::new('┃').style(style);
                }
                let peak = peaks.get(usize::from(x)).copied().unwrap_or(0.0);
                // Measure filled eighths from the bottom row upward.
                let filled = (peak * total_levels).round().max(1.0) as u16;
                let row_from_bottom = rows - 1 - y;
                let row_floor = row_from_bottom * 8;
                let ch = if filled <= row_floor {
                    if row_from_bottom == 0 { '▁' } else { ' ' }
                } else {
                    let level = (filled - row_floor).min(8) as usize;
                    BAR_LEVELS[level - 1]
                };
                AsciiCell::new(ch).style(style)
            })
        } else {
            let rail_row = rows / 2;
            AsciiCanvas::with_cell_fn(cols, rows, |x, y| {
                if y != rail_row {
                    return AsciiCell::new(' ');
                }
                let style = style_for(x);
                let ch = if x == play_col {
                    '┃'
                } else if x < play_col {
                    '━'
                } else {
                    '─'
                };
                AsciiCell::new(ch).style(style)
            })
        }
    }
}

impl From<TimelineView> for Element {
    fn from(view: TimelineView) -> Self {
        let canvas = view.canvas();
        let duration = view.duration;
        let position = view.position;
        let columns = view.columns;
        let rows = view.rows;
        let interactive = !view.disabled && !duration.is_zero();

        let seek_cb = view.on_seek.clone();
        let scrub_cb = view.on_scrub.clone().or_else(|| view.on_seek.clone());
        let commit_cb = view.on_seek.clone().or_else(|| view.on_scrub.clone());

        let mut region = MouseRegion::new()
            .capture_click(true)
            .drag_threshold(1, 1)
            .disabled(!interactive);

        if interactive {
            if let Some(cb) = seek_cb.clone() {
                region = region.on_click(Callback::new(move |event: MouseRegionEvent| {
                    let width = event.target_w.max(1);
                    cb.emit(TimelineView::position_for_column(
                        event.local_x,
                        width,
                        duration,
                    ));
                }));
            }
            if let Some(cb) = scrub_cb.clone() {
                let start_cb = cb.clone();
                region = region
                    .on_drag_start(Callback::new(move |event: MouseDragEvent| {
                        let width = event.target_w.max(1);
                        start_cb.emit(TimelineView::position_for_column(
                            event.local_x,
                            width,
                            duration,
                        ));
                    }))
                    .on_drag(Callback::new(move |event: MouseDragEvent| {
                        let width = event.target_w.max(1);
                        cb.emit(TimelineView::position_for_column(
                            event.local_x,
                            width,
                            duration,
                        ));
                    }));
            }
            if let Some(cb) = commit_cb {
                region = region.on_drag_end(Callback::new(move |event: MouseDragEvent| {
                    let width = event.target_w.max(1);
                    cb.emit(TimelineView::position_for_column(
                        event.local_x,
                        width,
                        duration,
                    ));
                }));
            }
        }

        let mut key_target = KeyCapture::new()
            .width(Length::Px(columns))
            .height(Length::Px(rows))
            .disabled(!interactive || view.on_seek.is_none());

        if interactive && let Some(cb) = view.on_seek {
            let step = view.step;
            let fine_step = view.fine_step;
            let coarse_step = step.saturating_mul(4);
            let home = view
                .loop_region
                .as_ref()
                .filter(|r| r.end > r.start)
                .map_or(Duration::ZERO, |r| r.start.min(duration));
            key_target = key_target.on_key(KeyHandler::new(move |key| {
                let delta = if key.mods.shift { fine_step } else { step };
                let next = match key.code {
                    KeyCode::Left => position.saturating_sub(delta),
                    KeyCode::Right => position.saturating_add(delta).min(duration),
                    KeyCode::PageDown => position.saturating_sub(coarse_step),
                    KeyCode::PageUp => position.saturating_add(coarse_step).min(duration),
                    KeyCode::Home => home,
                    KeyCode::End => duration,
                    _ => return false,
                };
                cb.emit(next);
                true
            }));
        }

        let content: Element = ZStack::new().child(canvas).child(key_target).into();
        let element: Element = region.child(content).into();
        element
            .semantic_role(SemanticRole::Slider)
            .semantic_name(view.label)
    }
}
