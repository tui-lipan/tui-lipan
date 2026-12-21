pub(crate) mod animated;
pub(crate) mod ascii_canvas;
#[cfg(feature = "big-text")]
pub(crate) mod big_text;
pub(crate) mod button;
pub(crate) mod chart;
pub(crate) mod checkbox;
pub(crate) mod class_diagram;
pub(crate) mod custom;
pub(crate) mod divider;
pub(crate) mod document_view;
pub(crate) mod draggable_tab_bar;
pub(crate) mod er_diagram;
pub(crate) mod flowchart;
pub(crate) mod frame;
pub(crate) mod gantt_diagram;
pub(crate) mod graph;
pub(crate) mod heatmap;
pub(crate) mod hex_area;
#[cfg(feature = "image")]
pub(crate) mod image;
#[cfg(feature = "image")]
pub(crate) mod image_effects;
pub(crate) mod input;
pub(crate) mod list;
pub(crate) mod mouse_region;
pub(crate) mod progress;
pub(crate) mod scroll_view;
pub(crate) mod scrollbar;
pub(crate) mod sequence_diagram;
pub(crate) mod simple_diagram;
pub(crate) mod slider;
pub(crate) mod sparkline;
pub(crate) mod spinner;
pub(crate) mod splitter;
pub(crate) mod stack;
pub(crate) mod state_diagram;
pub(crate) mod table;
pub(crate) mod tabs;
#[cfg(feature = "terminal-core")]
pub(crate) mod terminal;
pub(crate) mod text;
pub(crate) mod text_area;
pub(crate) mod theme;

#[cfg(feature = "terminal-core")]
pub(crate) use terminal::terminal_cursor_position;
pub(crate) use text_area::{input_cursor_position, text_area_cursor_position};

// Keep paint entry points reachable through the corresponding diagram node only.
use crate::render::Frame;
use crate::style::{Rect, Theme};

pub(crate) type PaintDiagram<N> = fn(&mut Frame<'_>, &N, &Theme, Rect, Rect);
pub(crate) type PaintFocusableDiagram<N> = fn(&mut Frame<'_>, &N, &Theme, Rect, Rect, bool);
pub(crate) type PaintInteractiveDiagram<N> =
    fn(&mut Frame<'_>, &N, &Theme, Rect, Rect, bool, Option<(u16, u16)>);
