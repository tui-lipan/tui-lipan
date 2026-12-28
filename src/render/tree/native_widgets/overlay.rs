//! Use the overlay's own silhouette for its outer frame. A title, footer or
//! copy action keeps the exact glyphs and hit regions laid out by Frame.
use super::{Control, colors};
use crate::core::node::{NodeKind, NodeTree, ScrollbarAxis};
use crate::host::{NativePrimitive, NativeRect, PresentationFrame};
use crate::overlay::OverlayLayer;
use crate::render::tree::{native_geometry::chrome_rect, surfaces::overlay_key};
use crate::style::{BorderEdges, BorderStyle, Color};
use crate::widgets::internal::{
    FrameLabelEdge, FrameNode, LaidOutLabelPiece, layout_plain_label_row,
};
use crate::widgets::toast::COPY_GLYPH;

pub(super) fn collect(
    tree: &NodeTree,
    frame: &PresentationFrame<'_>,
    output: &mut [Vec<NativePrimitive>],
) {
    for overlay in tree.overlay_roots() {
        // A borderless modal may delegate its whole panel to a child Frame.
        // Follow only unambiguous wrappers, never a sibling or an inset panel.
        if !tree.is_valid(overlay.id) {
            continue;
        }
        let mut node = tree.node(overlay.id);
        while !matches!(&node.kind, NodeKind::Frame(panel) if panel.border) {
            let [child] = node.children.as_slice() else {
                break;
            };
            if !tree.is_valid(*child) {
                break;
            }
            node = tree.node(*child);
        }
        let NodeKind::Frame(panel) = &node.kind else {
            continue;
        };
        if !panel.border
            || panel.border_edges != BorderEdges::All
            || !panel.decorations.is_empty()
            || !panel.tab_titles.is_empty()
            || panel.border_gradient.is_some()
            || panel.compact
        {
            continue;
        }
        let Some(bounds @ (index, rect, clip)) = chrome_rect(tree, node.id, frame) else {
            continue;
        };
        let surface = &frame.surfaces[index];
        if surface.native_owner != Some(overlay_key(overlay))
            || rect != clip
            || rect.x != 0.0
            || rect.y != 0.0
            || node.rect.w != surface.cells.width()
            || node.rect.h != surface.cells.height()
            || node.rect.w < 3
            || node.rect.h < 3
        {
            continue;
        }
        let mut paint = Control::new(node, None, frame, output, bounds);
        let start = paint.output.len();
        if paint
            .outline(panel, surface.corner_radius, overlay.layer)
            .is_none()
        {
            // An overlap or unsupported edge keeps the entire original paint.
            paint.output.truncate(start);
        }
    }
}

impl Control<'_, '_> {
    fn outline(&mut self, panel: &FrameNode, radius: f32, layer: OverlayLayer) -> Option<()> {
        let w = self.grid.width();
        let h = self.grid.height();
        let corner = self.grid.cell(0, 0)?;
        let ink = colors(corner).0;
        ink.to_rgb()?;
        // Focus may override both the color and the line style.
        let style = [panel.focus_border_style(), Some(panel.border_style)]
            .into_iter()
            .flatten()
            .find(|style| style.glyphs().top_left == corner.symbol())?;
        let pixel = (self.cw / 10.0).round().max(1.0);
        let weight = match style {
            BorderStyle::Plain | BorderStyle::Rounded | BorderStyle::Double => pixel,
            BorderStyle::Thick => 2.0 * pixel,
            _ => return None,
        };
        let glyphs = style.glyphs();
        for (x, y, glyph) in [
            (0, 0, glyphs.top_left),
            (w - 1, 0, glyphs.top_right),
            (0, h - 1, glyphs.bottom_left),
            (w - 1, h - 1, glyphs.bottom_right),
        ] {
            let cell = self.grid.cell(x, y)?;
            if cell.symbol() != glyph || colors(cell).0 != ink || cell.is_transparent() {
                return None;
            }
        }
        self.paint(
            self.rect,
            Color::Transparent,
            Some((ink, weight)),
            radius,
            None,
        );
        if style == BorderStyle::Double {
            let gap = 2.0 * pixel;
            self.paint(
                self.rect.inset(gap, gap),
                Color::Transparent,
                Some((ink, weight)),
                (radius - gap).max(0.0),
                None,
            );
        }

        // Vertical masks include the corners. Horizontal masks skip all label
        // spans, even if a title itself contains box drawing characters.
        for (x, glyph) in [(0, glyphs.left), (w - 1, glyphs.right)] {
            let mask = NativeRect::new(f32::from(x) * self.cw, 0.0, self.cw, self.rect.height);
            self.paint(mask, Color::Transparent, None, 0.0, Some(mask));
            self.edge(ScrollbarAxis::Vertical, x, glyph, &[])?;
        }
        for (y, edge, labels, glyph) in [
            (0, FrameLabelEdge::Header, &panel.header, glyphs.top),
            (h - 1, FrameLabelEdge::Footer, &panel.footer, glyphs.bottom),
        ] {
            let slots = layout_plain_label_row(edge, labels, 1, i32::from(y), i32::from(w - 2));
            let mut keep = Vec::new();
            for piece in slots.iter().flat_map(|slot| &slot.pieces) {
                let (x, width) = match *piece {
                    LaidOutLabelPiece::Span { x, width, .. } => (x, width),
                    LaidOutLabelPiece::Ellipsis { x, .. } => (x, 1),
                    LaidOutLabelPiece::Padding { .. } => continue,
                };
                let x = u16::try_from(x).ok()?;
                keep.push(x..x.checked_add(u16::try_from(width).ok()?)?);
            }
            self.edge(ScrollbarAxis::Horizontal, y, glyph, &keep)?;
            // A copyable toast puts a copy glyph in both the title suffix
            // and the right slot. Only the right slot is a click target.
            if layer == OverlayLayer::Toast
                && y == 0
                && let [.., suffix, action] = keep.as_slice()
                && self.grid.cell(action.start, 0)?.symbol() == COPY_GLYPH
                && self.grid.cell(suffix.start, 0)?.symbol() == COPY_GLYPH
                && suffix.len() == 1
            {
                let separator = self.grid.cell(suffix.start - 1, 0)?.symbol() == "─";
                self.hide_rule(0, suffix.start - u16::from(separator), suffix.end);
            }
        }
        Some(())
    }

    fn edge(
        &mut self,
        axis: ScrollbarAxis,
        fixed: u16,
        glyph: &str,
        labels: &[std::ops::Range<u16>],
    ) -> Option<()> {
        let vertical = axis == ScrollbarAxis::Vertical;
        let end = if vertical {
            self.grid.height()
        } else {
            self.grid.width()
        } - 1;
        let mut start = 1;
        let mut i = 1;
        while i < end {
            if labels.iter().any(|label| label.contains(&i)) {
                self.hide_rule(fixed, start, i);
                i += 1;
                start = i;
                continue;
            }
            let at = |i| if vertical { (fixed, i) } else { (i, fixed) };
            let (x, y) = at(i);
            let cell = self.grid.cell(x, y)?;
            if cell.is_transparent() {
                return None;
            }
            // An integrated track can repaint the rule with the unfocused
            // style. Keep the resolved corner color around the whole outline.
            if cell.symbol() == glyph {
                i += 1;
                continue;
            }
            // Integrated thumbs replace the edge in the cell paint. A
            // covered or animating overlay need not own pointer input.
            let color = colors(cell).0;
            color.to_rgb()?;
            let first = i;
            let mut last = cell.symbol();
            while i < end && !labels.iter().any(|label| label.contains(&i)) {
                let (x, y) = at(i);
                let next = self.grid.cell(x, y)?;
                if !matches!(next.symbol(), "█" | "▀" | "▄" | "▌" | "▐")
                    || next.is_transparent()
                    || colors(next).0 != color
                {
                    break;
                }
                last = next.symbol();
                i += 1;
            }
            if first == i {
                return None;
            }
            // One continuous thumb, including half-block endpoints.
            let mut from = f32::from(first);
            let mut to = f32::from(i);
            let (trailing, leading) = if vertical {
                ("▄", "▀")
            } else {
                ("▐", "▌")
            };
            if cell.symbol() == trailing {
                from += 0.5;
            }
            if last == leading {
                to -= 0.5;
            }
            let thickness = self.cw.min(self.ch) * 0.43;
            let thumb = if vertical {
                let x = if fixed == 0 {
                    0.0
                } else {
                    self.rect.width - thickness
                };
                NativeRect::new(x, from * self.ch, thickness, (to - from) * self.ch)
            } else {
                let y = if fixed == 0 {
                    0.0
                } else {
                    self.rect.height - thickness
                };
                NativeRect::new(from * self.cw, y, (to - from) * self.cw, thickness)
            };
            self.pill(thumb, color, None);
        }
        if !vertical {
            self.hide_rule(fixed, start, end);
        }
        Some(())
    }

    fn hide_rule(&mut self, row: u16, start: u16, end: u16) {
        if start < end {
            let mask = NativeRect::new(
                f32::from(start) * self.cw,
                f32::from(row) * self.ch,
                f32::from(end - start) * self.cw,
                self.ch,
            );
            self.paint(mask, Color::Transparent, None, 0.0, Some(mask));
        }
    }
}
