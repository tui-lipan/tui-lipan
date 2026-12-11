use ratatui::buffer::Cell;
use ratatui::style::{Color as RColor, Modifier};

use crate::animation::Easing;
use crate::backend::ratatui_backend::common::{from_ratatui_color, to_ratatui_color};

use super::{Color, EffectAmount, EffectContext, TerminalColor, VisualEffect};

/// Selects which edges receive the configured fade width.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Edges(u8);

impl Edges {
    /// Left edge.
    pub const LEFT: Self = Self(1);
    /// Right edge.
    pub const RIGHT: Self = Self(2);
    /// Top edge.
    pub const TOP: Self = Self(4);
    /// Bottom edge.
    pub const BOTTOM: Self = Self(8);
    /// Left and right edges.
    pub const HORIZONTAL: Self = Self(3);
    /// Top and bottom edges.
    pub const VERTICAL: Self = Self(12);
    /// All four edges.
    pub const ALL: Self = Self(15);
}

impl std::ops::BitOr for Edges {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

/// Color that an [`EdgeFade`] blends foregrounds toward.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FadeTarget {
    /// Use the painted cell's background, or the terminal background when known.
    #[default]
    CellBackground,
    /// Blend toward this color.
    Color(Color),
}

/// Fade foregrounds near the edges of an effect scope or overflowing label.
///
/// A scope fades the configured edges. A label supplies its own overflow edges.
/// If the source or target color is unknown, the fade uses the terminal's dim
/// attribute for cells on the ramp and keeps the original glyphs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct EdgeFade {
    edges: Edges,
    widths: [u16; 4],
    strength: EffectAmount,
    curve: Easing,
    target: FadeTarget,
}

impl Default for EdgeFade {
    fn default() -> Self {
        Self {
            edges: Edges::HORIZONTAL,
            widths: [4; 4],
            strength: EffectAmount::fixed(1.0),
            curve: Easing::Linear,
            target: FadeTarget::CellBackground,
        }
    }
}

impl EdgeFade {
    /// Start with four columns of fade along the left and right edges.
    pub fn new() -> Self {
        Self::default()
    }

    /// Set all ramp widths, in cells.
    pub fn width(mut self, width: u16) -> Self {
        self.widths = [width; 4];
        self
    }

    /// Choose which edges fade.
    pub fn edges(mut self, edges: Edges) -> Self {
        self.edges = edges;
        self
    }

    /// Enable the left edge with the given width in columns.
    pub fn left(mut self, width: u16) -> Self {
        self.edges = self.edges | Edges::LEFT;
        self.widths[0] = width;
        self
    }

    /// Enable the right edge with the given width in columns.
    pub fn right(mut self, width: u16) -> Self {
        self.edges = self.edges | Edges::RIGHT;
        self.widths[1] = width;
        self
    }

    /// Enable the top edge with the given width in rows.
    pub fn top(mut self, width: u16) -> Self {
        self.edges = self.edges | Edges::TOP;
        self.widths[2] = width;
        self
    }

    /// Enable the bottom edge with the given width in rows.
    pub fn bottom(mut self, width: u16) -> Self {
        self.edges = self.edges | Edges::BOTTOM;
        self.widths[3] = width;
        self
    }

    /// Set the maximum blend amount, clamped to 0 through 1.
    ///
    /// The amount may be late-bound, for example from [`crate::Context::animated_amount`].
    pub fn strength(mut self, strength: impl Into<EffectAmount>) -> Self {
        self.strength = strength.into();
        self
    }

    pub(crate) fn with_resolved_strength(self) -> Option<Self> {
        self.strength
            .is_late_bound()
            .then(|| self.strength(self.strength.resolved()))
    }

    /// Set the shape of the spatial fade ramp.
    pub fn curve(mut self, curve: Easing) -> Self {
        self.curve = curve;
        self
    }

    /// Set the destination color for the foreground blend.
    pub fn target(mut self, target: FadeTarget) -> Self {
        self.target = target;
        self
    }

    fn amount(self, ctx: &EffectContext) -> f32 {
        let x = i32::from(ctx.x) - i32::from(ctx.bounds.x);
        let y = i32::from(ctx.y) - i32::from(ctx.bounds.y);
        let distances = [
            x,
            i32::from(ctx.bounds.w) - 1 - x,
            y,
            i32::from(ctx.bounds.h) - 1 - y,
        ];
        let mut widths = self.widths;
        let weights = ctx.label_overflow.map_or([1.0; 4], |overflow| {
            widths[0] = widths[0].min(overflow.edge_columns[0]);
            widths[1] = widths[1].min(overflow.edge_columns[1]);
            [overflow.start_amount, overflow.end_amount, 0.0, 0.0]
        });
        let mut amount: f32 = 0.0;
        for (index, ((distance, width), weight)) in
            distances.into_iter().zip(widths).zip(weights).enumerate()
        {
            if self.edges.0 & (1 << index) == 0 || distance < 0 || distance >= i32::from(width) {
                continue;
            }
            let ramp = 1.0 - (distance as f32 + 0.5) / f32::from(width);
            amount = amount.max(self.curve.apply(ramp).clamp(0.0, 1.0) * weight);
        }
        let strength = self.strength.resting_value();
        amount
            * if strength.is_nan() {
                0.0
            } else {
                strength.clamp(0.0, 1.0)
            }
    }

    pub(crate) fn apply(&self, cell: &mut Cell, ctx: &EffectContext) {
        let amount = self.amount(ctx);
        if amount <= 0.0 {
            return;
        }
        let reversed = cell.modifier.contains(Modifier::REVERSED);
        let (foreground, background) = if reversed {
            (&mut cell.bg, cell.fg)
        } else {
            (&mut cell.fg, cell.bg)
        };
        // The probed terminal background resolves SGR 49, which supplies the
        // displayed foreground on a reversed cell. SGR 39 is a different color.
        let terminal_bg = ctx
            .terminal_bg
            .map_or(RColor::Reset, TerminalColor::to_ratatui);
        let source = if reversed && *foreground == RColor::Reset {
            terminal_bg
        } else {
            *foreground
        };
        let target = match self.target {
            FadeTarget::Color(color) => to_ratatui_color(color),
            FadeTarget::CellBackground if !reversed && background == RColor::Reset => terminal_bg,
            FadeTarget::CellBackground => background,
        };
        if source == RColor::Reset || target == RColor::Reset {
            cell.modifier.insert(Modifier::DIM);
        } else {
            *foreground = to_ratatui_color(
                from_ratatui_color(source).blend_toward(from_ratatui_color(target), amount),
            );
        }
    }
}

impl From<EdgeFade> for VisualEffect {
    fn from(fade: EdgeFade) -> Self {
        Self::edge_fade(fade)
    }
}

impl VisualEffect {
    /// Build a spatial foreground fade that also accepts label overflow metadata.
    pub fn edge_fade(fade: EdgeFade) -> Self {
        Self::EdgeFade(fade)
    }
}
